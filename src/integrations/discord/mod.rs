use std::{collections::HashSet, sync::Arc};

use crate::{
    integrations::discord::audio::pcm_input, libs::audio::AudioBridge, providers::AudioProvider,
};
use anyhow::{Context as _, Result, bail};
use serenity::{
    all::{
        Command, CommandInteraction, CreateCommand, CreateInteractionResponse,
        CreateInteractionResponseMessage, EditInteractionResponse, Interaction, Permissions, Ready,
        VoiceState,
    },
    async_trait,
    gateway::{ConnectionStage, ShardStageUpdateEvent},
    model::gateway::GatewayIntents,
    prelude::{Client, Context, EventHandler},
};
use songbird::SerenityInit;
use tokio::sync::{Mutex, mpsc::UnboundedSender, watch};
use tracing::{error, info, warn};

pub mod audio;

pub struct DiscordConfig {
    token: String,
    pub guild_scope: Option<u64>,
    pub control_user_ids: HashSet<u64>,
}

impl DiscordConfig {
    pub(crate) fn new(
        token: String,
        guild_scope: Option<u64>,
        control_user_ids: HashSet<u64>,
    ) -> Self {
        Self {
            token,
            guild_scope,
            control_user_ids,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiscordEvent {
    Connection(DiscordConnectionState),
    Activity(String),
    Voice(String),
    Error(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiscordConnectionState {
    Connecting,
    Connected,
    Offline,
    Reconnecting,
}

struct Handler {
    config: DiscordConfig,
    audio_bridge: Arc<AudioBridge>,
    provider: Arc<dyn AudioProvider>,
    voice_owner: Arc<Mutex<Option<VoiceOwner>>>,
    voice_operation: Arc<Mutex<()>>,
    provider_context: watch::Sender<Option<Context>>,
    events: UnboundedSender<DiscordEvent>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct VoiceOwner {
    guild_id: serenity::all::GuildId,
    channel_id: serenity::all::ChannelId,
}

fn emit_activity(events: &UnboundedSender<DiscordEvent>, message: impl Into<String>) {
    let _ = events.send(DiscordEvent::Activity(message.into()));
}

pub async fn run(
    config: DiscordConfig,
    audio_bridge: Arc<AudioBridge>,
    provider: Arc<dyn AudioProvider>,
    mut shutdown: watch::Receiver<bool>,
    discontinuities: watch::Receiver<u64>,
    events: UnboundedSender<DiscordEvent>,
) -> Result<()> {
    let voice_owner = Arc::new(Mutex::new(None));
    let (provider_context_sender, provider_context_receiver) = watch::channel(None::<Context>);

    let _ = events.send(DiscordEvent::Connection(DiscordConnectionState::Connecting));

    let intents = GatewayIntents::GUILDS | GatewayIntents::GUILD_VOICE_STATES;
    let mut client = Client::builder(&config.token, intents)
        .event_handler(Handler {
            config,
            audio_bridge: audio_bridge.clone(),
            provider: provider.clone(),
            voice_owner: voice_owner.clone(),
            voice_operation: Arc::new(Mutex::new(())),
            provider_context: provider_context_sender,
            events: events.clone(),
        })
        .register_songbird()
        .await
        .context("could not create the Discord client")?;

    let (route_stop_tx, route_stop_rx) = watch::channel(false);
    let discontinuity_task = tokio::spawn(route_discontinuities(
        discontinuities,
        provider_context_receiver,
        audio_bridge,
        voice_owner,
        shutdown.clone(),
        route_stop_rx,
    ));

    info!("Starting Discord client");
    let shard_manager = client.shard_manager.clone();
    let mut client_start = Box::pin(client.start());
    let result = loop {
        tokio::select! {
            result = &mut client_start => {
                break result.context("Discord client stopped unexpectedly");
            }
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow_and_update() {
                    shard_manager.shutdown_all().await;
                    break client_start.await.context("Discord client stopped unexpectedly");
                }
            }
        }
    };

    route_stop_tx.send_replace(true);
    let _ = discontinuity_task.await;
    let _ = events.send(DiscordEvent::Connection(DiscordConnectionState::Offline));
    result
}

#[async_trait]
impl EventHandler for Handler {
    async fn ready(&self, ctx: Context, ready: Ready) {
        self.provider_context.send_replace(Some(ctx.clone()));
        info!(user = %ready.user.name, "Connected to Discord");
        let _ = self
            .events
            .send(DiscordEvent::Connection(DiscordConnectionState::Connected));
        emit_activity(
            &self.events,
            format!("Connected to Discord as {}", ready.user.name),
        );

        let commands = vec![
            CreateCommand::new("join")
                .description("Join your voice channel and play the configured audio provider"),
            CreateCommand::new("leave").description("Stop audio and leave the voice channel"),
            CreateCommand::new("status").description("Show provider and voice connection status"),
        ];

        let result = if let Some(guild_id) = self.config.guild_scope {
            serenity::all::GuildId::new(guild_id)
                .set_commands(&ctx.http, commands)
                .await
        } else {
            Command::set_global_commands(&ctx.http, commands).await
        };

        if let Err(err) = result {
            error!(%err, "Failed to register slash commands");
            let _ = self.events.send(DiscordEvent::Error(format!(
                "Failed to register slash commands: {err}"
            )));
        }
    }

    async fn shard_stage_update(&self, _ctx: Context, event: ShardStageUpdateEvent) {
        let (state, activity) = match event.new {
            ConnectionStage::Connected => (
                DiscordConnectionState::Connected,
                "Discord connection restored",
            ),
            ConnectionStage::Disconnected => {
                (DiscordConnectionState::Offline, "Discord disconnected")
            }
            _ => (DiscordConnectionState::Reconnecting, "Discord reconnecting"),
        };
        let _ = self.events.send(DiscordEvent::Connection(state));
        emit_activity(&self.events, activity);
    }

    async fn interaction_create(&self, ctx: Context, interaction: Interaction) {
        let Interaction::Command(command) = interaction else {
            return;
        };

        if !self
            .config
            .control_user_ids
            .contains(&command.user.id.get())
        {
            reply(&ctx, &command, "You are not allowed to control this bot.").await;
            return;
        }

        match command.data.name.as_str() {
            "join" => join_command(&ctx, &command, self).await,
            "leave" => leave_command(&ctx, &command, self).await,
            "status" => status_command(&ctx, &command, self).await,
            _ => {}
        }
    }

    async fn voice_state_update(&self, ctx: Context, _old: Option<VoiceState>, new: VoiceState) {
        if new.user_id != ctx.cache.current_user().id {
            return;
        }
        let Some(guild_id) = new.guild_id else {
            return;
        };

        info!(guild_id = %guild_id, channel_id = ?new.channel_id, "Discord bot voice-state update received");
        emit_activity(
            &self.events,
            match new.channel_id {
                Some(channel_id) => format!("Discord placed bot in channel {channel_id}"),
                None => "Discord reports bot left voice".to_owned(),
            },
        );

        let cleared_owner = {
            let mut owner = self.voice_owner.lock().await;
            if owner.is_some_and(|active| {
                active.guild_id == guild_id && new.channel_id != Some(active.channel_id)
            }) {
                let previous = *owner;
                *owner = None;
                previous
            } else {
                None
            }
        };

        if let Some(previous) = cleared_owner {
            self.audio_bridge.detach();
            let _ = self
                .events
                .send(DiscordEvent::Voice("Not connected".to_owned()));
            emit_activity(&self.events, "Bot left its voice channel");
            warn!(%guild_id, old_channel_id = %previous.channel_id, new_channel_id = ?new.channel_id, "Bot left or was moved from its managed voice channel");

            if let Some(manager) = songbird::get(&ctx).await {
                let voice_operation = self.voice_operation.clone();
                tokio::spawn(async move {
                    let _operation = voice_operation.lock().await;
                    if manager.get(guild_id).is_some()
                        && let Err(err) = manager.remove(guild_id).await
                    {
                        warn!(%err, %guild_id, "Failed to clean up the old Discord voice connection");
                    }
                });
            }
        }
    }

    async fn voice_server_update(
        &self,
        _ctx: Context,
        event: serenity::all::VoiceServerUpdateEvent,
    ) {
        // Never log the voice token or endpoint; only record whether Discord supplied them.
        info!(guild_id = ?event.guild_id, endpoint_received = event.endpoint.is_some(), "Discord voice-server update received");
        emit_activity(&self.events, "Discord voice-server update received");
    }
}

async fn route_discontinuities(
    mut discontinuities: watch::Receiver<u64>,
    mut context: watch::Receiver<Option<Context>>,
    audio_bridge: Arc<AudioBridge>,
    voice_owner: Arc<Mutex<Option<VoiceOwner>>>,
    mut shutdown: watch::Receiver<bool>,
    mut stop: watch::Receiver<bool>,
) {
    let mut context_sender_closed = false;
    let mut discontinuities_closed = false;
    let mut last_generation = *discontinuities.borrow_and_update();
    let mut pending_discontinuity = last_generation != 0;

    loop {
        if pending_discontinuity {
            let ready_context = context.borrow_and_update().clone();
            if let Some(ready_context) = ready_context {
                pending_discontinuity = false;
                replace_provider_audio(&ready_context, &audio_bridge, &voice_owner).await;
                continue;
            }
        }

        tokio::select! {
            changed = discontinuities.changed(), if !discontinuities_closed => {
                if changed.is_err() {
                    discontinuities_closed = true;
                } else {
                    let generation = *discontinuities.borrow_and_update();
                    if generation != last_generation {
                        last_generation = generation;
                        pending_discontinuity = true;
                    }
                }
            }
            changed = context.changed(), if pending_discontinuity && !context_sender_closed => {
                if changed.is_err() {
                    context_sender_closed = true;
                }
            }
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow_and_update() {
                    return;
                }
            }
            changed = stop.changed() => {
                if changed.is_err() || *stop.borrow_and_update() {
                    return;
                }
            }
        }
    }
}

async fn replace_provider_audio(
    context: &Context,
    audio_bridge: &Arc<AudioBridge>,
    voice_owner: &Mutex<Option<VoiceOwner>>,
) {
    let Some(owner) = *voice_owner.lock().await else {
        return;
    };
    if !audio_bridge.is_attached() {
        return;
    }

    let Some(manager) = songbird::get(context).await else {
        return;
    };
    if active_channel(&manager, owner.guild_id).await != Some(owner.channel_id) {
        return;
    }
    let Some(call) = manager.get(owner.guild_id) else {
        return;
    };

    // Replacing the whole input discards bytes already read by Songbird's decoder.
    let reader = audio_bridge.attach();
    let input = pcm_input(reader);
    call.lock().await.play_only_input(input);
}

async fn join_command(ctx: &Context, command: &CommandInteraction, handler: &Handler) {
    if command.defer_ephemeral(&ctx.http).await.is_err() {
        warn!("Failed to acknowledge /join interaction");
        return;
    }

    let (guild_id, channel_id) = match caller_voice_channel(ctx, command) {
        Ok(channel) => channel,
        Err(reason) => {
            warn!(guild_id = ?command.guild_id, user_id = %command.user.id, %reason, "Could not resolve /join caller's voice channel");
            emit_activity(
                &handler.events,
                format!("/join could not read caller voice state: {reason}"),
            );
            edit_reply(
                ctx,
                command,
                "I can't see your voice-channel state yet. Rejoin the channel and try `/join` again.",
            )
            .await;
            return;
        }
    };
    let Some(manager) = songbird::get(ctx).await else {
        edit_reply(ctx, command, "Voice support is unavailable right now.").await;
        return;
    };
    let can_speak = match preflight_voice_channel(ctx, guild_id, channel_id, &handler.events).await
    {
        Ok(can_speak) => can_speak,
        Err(err) => {
            emit_activity(
                &handler.events,
                format!("Voice preflight denied join: {err}"),
            );
            edit_reply(ctx, command, format!("I can't join that channel: {err:#}")).await;
            return;
        }
    };

    // Serialize voice commands separately from owner state. Do not hold the
    // owner mutex during Songbird's network handshake or HTTP interaction reply.
    let _operation = handler.voice_operation.lock().await;
    clear_stale_owner(&manager, &handler.voice_owner, &handler.audio_bridge).await;
    let conflict = {
        let active = *handler.voice_owner.lock().await;
        if let Some(active) = active
            && active
                != (VoiceOwner {
                    guild_id,
                    channel_id,
                })
        {
            Some(format!(
                "I'm already serving <#{}>. Use `/leave` there first.",
                active.channel_id
            ))
        } else if let Some(active_channel) = active_channel(&manager, guild_id).await
            && active_channel != channel_id
        {
            Some(format!(
                "I'm already in <#{active_channel}>. Use `/leave` there first."
            ))
        } else {
            None
        }
    };
    if let Some(message) = conflict {
        drop(_operation);
        edit_reply(ctx, command, message).await;
        return;
    }

    info!(%guild_id, caller_id = %command.user.id, %channel_id, "Requesting Discord voice connection");
    emit_activity(
        &handler.events,
        format!("Requesting Discord voice join for channel {channel_id}"),
    );
    match manager.join(guild_id, channel_id).await {
        Ok(call) => {
            handler.audio_bridge.detach();
            let reader = handler.audio_bridge.attach();
            let input = pcm_input(reader);
            call.lock().await.play_only_input(input);
            *handler.voice_owner.lock().await = Some(VoiceOwner {
                guild_id,
                channel_id,
            });
            let _ = handler
                .events
                .send(DiscordEvent::Voice(format!("Channel {channel_id}")));
            emit_activity(
                &handler.events,
                format!("Joined voice channel {channel_id}"),
            );
            info!(%guild_id, %channel_id, "Connected to Discord voice channel");
            let status = if can_speak == Some(false) {
                "I joined, but I don't have Speak permission, so audio will be silent.".to_owned()
            } else if handler.provider.is_connected() {
                format!(
                    "{} is connected. Select it in its app to start playback.",
                    handler.provider.name()
                )
            } else {
                format!(
                    "Joined. {} is starting; select it in its app after it appears.",
                    handler.provider.name()
                )
            };
            drop(_operation);
            edit_reply(ctx, command, format!("Joined <#{channel_id}>. {status}")).await;
        }
        Err(err) => {
            let gateway_response_timeout = err.should_leave_server();
            warn!(%err, %guild_id, %channel_id, gateway_response_timeout, "Discord voice connection failed");
            emit_activity(&handler.events, format!("Discord voice join failed: {err}"));
            if gateway_response_timeout {
                emit_activity(
                    &handler.events,
                    "Discord did not return both voice gateway updates; inspect permission and capacity preflight above",
                );
            }
            if let Err(cleanup_err) = manager.remove(guild_id).await {
                warn!(%cleanup_err, %guild_id, "Failed to clean up after Discord voice connection failure");
            }
            drop(_operation);
            edit_reply(ctx, command, format!("Couldn't join voice channel: {err}")).await;
        }
    }
}

async fn leave_command(ctx: &Context, command: &CommandInteraction, handler: &Handler) {
    if command.defer_ephemeral(&ctx.http).await.is_err() {
        warn!("Failed to acknowledge /leave interaction");
        return;
    }

    let (guild_id, channel_id) = match caller_voice_channel(ctx, command) {
        Ok(channel) => channel,
        Err(reason) => {
            warn!(guild_id = ?command.guild_id, user_id = %command.user.id, %reason, "Could not resolve /leave caller's voice channel");
            edit_reply(
                ctx,
                command,
                "Join the bot's voice channel before using `/leave`.",
            )
            .await;
            return;
        }
    };
    let Some(manager) = songbird::get(ctx).await else {
        edit_reply(ctx, command, "Voice support is unavailable right now.").await;
        return;
    };

    let _operation = handler.voice_operation.lock().await;
    clear_stale_owner(&manager, &handler.voice_owner, &handler.audio_bridge).await;
    let owns_channel = *handler.voice_owner.lock().await
        == Some(VoiceOwner {
            guild_id,
            channel_id,
        });
    if !owns_channel {
        drop(_operation);
        edit_reply(
            ctx,
            command,
            "Use `/leave` from the voice channel currently served by the bot.",
        )
        .await;
        return;
    }

    match manager.remove(guild_id).await {
        Ok(()) => {
            handler.audio_bridge.detach();
            {
                let mut owner = handler.voice_owner.lock().await;
                if *owner
                    == Some(VoiceOwner {
                        guild_id,
                        channel_id,
                    })
                {
                    *owner = None;
                }
            }
            let _ = handler
                .events
                .send(DiscordEvent::Voice("Not connected".to_owned()));
            emit_activity(&handler.events, "Left voice channel");
            drop(_operation);
            edit_reply(ctx, command, "Stopped audio and left the voice channel.").await;
        }
        Err(err) => {
            warn!(%err, %guild_id, %channel_id, "Discord voice leave failed");
            emit_activity(
                &handler.events,
                format!("Discord voice leave failed: {err}"),
            );
            drop(_operation);
            edit_reply(ctx, command, format!("Couldn't leave voice channel: {err}")).await;
        }
    }
}

async fn status_command(ctx: &Context, command: &CommandInteraction, handler: &Handler) {
    let Some(guild_id) = command.guild_id else {
        reply(ctx, command, "This command only works in a server.").await;
        return;
    };
    let Some(manager) = songbird::get(ctx).await else {
        reply(ctx, command, "Voice support is unavailable right now.").await;
        return;
    };

    let voice_status = match active_channel(&manager, guild_id).await {
        Some(channel_id) => format!("Connected to <#{channel_id}>."),
        None => "Not connected to a voice channel.".to_owned(),
    };
    let provider_status = if handler.provider.is_connected() {
        format!(
            "{} is connected; choose its device in the provider app.",
            handler.provider.name()
        )
    } else {
        format!(
            "{} is waiting for its app to select or pair the device.",
            handler.provider.name()
        )
    };
    reply(ctx, command, format!("{voice_status} {provider_status}")).await;
}

async fn clear_stale_owner(
    manager: &songbird::Songbird,
    owner: &Mutex<Option<VoiceOwner>>,
    audio_bridge: &AudioBridge,
) {
    let Some(active) = *owner.lock().await else {
        return;
    };
    if active_channel(manager, active.guild_id).await != Some(active.channel_id) {
        if manager.get(active.guild_id).is_some()
            && let Err(err) = manager.remove(active.guild_id).await
        {
            warn!(%err, guild_id = %active.guild_id, "Failed to remove stale Discord voice connection");
        }
        let mut owner = owner.lock().await;
        if *owner == Some(active) {
            audio_bridge.detach();
            *owner = None;
        }
    }
}

async fn active_channel(
    manager: &songbird::Songbird,
    guild_id: serenity::all::GuildId,
) -> Option<serenity::all::ChannelId> {
    let call = manager.get(guild_id)?;
    call.lock()
        .await
        .current_channel()
        .map(|channel_id| serenity::all::ChannelId::new(channel_id.0.get()))
}

fn caller_voice_channel(
    ctx: &Context,
    command: &CommandInteraction,
) -> Result<(serenity::all::GuildId, serenity::all::ChannelId), &'static str> {
    let guild_id = command.guild_id.ok_or("interaction is not in a server")?;
    let guild = ctx
        .cache
        .guild(guild_id)
        .ok_or("server is not in the guild cache")?;
    let voice_state = guild
        .voice_states
        .get(&command.user.id)
        .ok_or("user voice state is not in the guild cache")?;
    let channel_id = voice_state
        .channel_id
        .ok_or("user is not connected to a voice channel")?;
    Ok((guild_id, channel_id))
}

async fn preflight_voice_channel(
    ctx: &Context,
    guild_id: serenity::all::GuildId,
    channel_id: serenity::all::ChannelId,
    events: &UnboundedSender<DiscordEvent>,
) -> Result<Option<bool>> {
    let bot_id = ctx.cache.current_user().id;
    let member = match guild_id.member(&ctx.http, bot_id).await {
        Ok(member) => member,
        Err(err) => {
            warn!(%err, %guild_id, %channel_id, "Cannot fetch bot membership to calculate voice permissions");
            emit_activity(
                events,
                "Could not calculate bot voice permissions; attempting the Discord join anyway",
            );
            return Ok(None);
        }
    };

    let Some(guild) = ctx.cache.guild(guild_id) else {
        warn!(%guild_id, %channel_id, "Cannot preflight voice permissions because the server is not cached");
        emit_activity(
            events,
            "Could not inspect voice permissions; attempting the Discord join anyway",
        );
        return Ok(None);
    };
    let Some(channel) = guild.channels.get(&channel_id) else {
        warn!(%guild_id, %channel_id, "Cannot preflight voice permissions because the channel is not cached");
        emit_activity(
            events,
            "Could not inspect voice-channel permissions; attempting the Discord join anyway",
        );
        return Ok(None);
    };
    let permissions = guild.user_permissions_in(channel, &member);
    let can_view_channel = permissions.contains(Permissions::VIEW_CHANNEL);
    let can_connect = permissions.contains(Permissions::CONNECT);
    let can_speak = permissions.contains(Permissions::SPEAK);
    let can_move_members = permissions.contains(Permissions::MOVE_MEMBERS);
    let occupants = guild
        .voice_states
        .values()
        .filter(|state| state.channel_id == Some(channel_id))
        .count();
    let user_limit = channel.user_limit.filter(|limit| *limit > 0);
    let bot_already_in_channel = guild
        .voice_states
        .get(&bot_id)
        .is_some_and(|state| state.channel_id == Some(channel_id));

    info!(
        %guild_id,
        %channel_id,
        can_view_channel,
        can_connect,
        can_speak,
        occupants,
        user_limit = ?user_limit,
        "Calculated bot voice-channel permissions and cached occupancy"
    );

    let missing = missing_join_permissions(can_view_channel, can_connect);
    if !missing.is_empty() {
        let message = format!(
            "the bot is missing {} permission in that voice channel; ask a server admin to allow it for the bot or its role",
            missing.join(" and ")
        );
        warn!(%guild_id, %channel_id, missing_permissions = ?missing, "Bot lacks required voice-channel permissions");
        emit_activity(
            events,
            format!("Voice preflight: missing {}", missing.join(" and ")),
        );
        bail!("{message}");
    }

    if !can_speak {
        warn!(%guild_id, %channel_id, "Bot can connect but lacks Speak permission");
        emit_activity(
            events,
            "Bot lacks Speak permission; voice connection may be silent",
        );
    }

    if voice_channel_is_full(
        occupants,
        user_limit,
        bot_already_in_channel,
        can_move_members,
    ) {
        let limit = user_limit.expect("checked above");
        let message = format!(
            "the voice channel appears full ({occupants}/{limit}); free a slot or grant the bot Move Members permission"
        );
        warn!(%guild_id, %channel_id, occupants, limit, "Voice channel appears to be at capacity");
        emit_activity(
            events,
            format!("Voice preflight: channel appears full ({occupants}/{limit})"),
        );
        bail!("{message}");
    }

    Ok(Some(can_speak))
}

fn missing_join_permissions(can_view_channel: bool, can_connect: bool) -> Vec<&'static str> {
    let mut missing = Vec::new();
    if !can_view_channel {
        missing.push("View Channel");
    }
    if !can_connect {
        missing.push("Connect");
    }
    missing
}

fn voice_channel_is_full(
    occupants: usize,
    user_limit: Option<u32>,
    bot_already_in_channel: bool,
    can_move_members: bool,
) -> bool {
    !bot_already_in_channel
        && !can_move_members
        && user_limit
            .filter(|limit| *limit > 0)
            .is_some_and(|limit| occupants >= limit as usize)
}

async fn reply(ctx: &Context, command: &CommandInteraction, content: impl Into<String>) {
    if let Err(err) = command
        .create_response(
            &ctx.http,
            CreateInteractionResponse::Message(
                CreateInteractionResponseMessage::new()
                    .content(content)
                    .ephemeral(true),
            ),
        )
        .await
    {
        warn!(%err, "Failed to send slash-command response");
    }
}

async fn edit_reply(ctx: &Context, command: &CommandInteraction, content: impl Into<String>) {
    if let Err(err) = command
        .edit_response(&ctx.http, EditInteractionResponse::new().content(content))
        .await
    {
        warn!(%err, "Failed to update slash-command response");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn join_preflight_reports_required_permissions() {
        assert!(missing_join_permissions(true, true).is_empty());
        assert_eq!(missing_join_permissions(false, true), ["View Channel"]);
        assert_eq!(missing_join_permissions(true, false), ["Connect"]);
        assert_eq!(
            missing_join_permissions(false, false),
            ["View Channel", "Connect"]
        );
    }

    #[test]
    fn capacity_preflight_accounts_for_existing_bot_and_move_permission() {
        assert!(voice_channel_is_full(5, Some(5), false, false));
        assert!(!voice_channel_is_full(4, Some(5), false, false));
        assert!(!voice_channel_is_full(5, Some(5), true, false));
        assert!(!voice_channel_is_full(5, Some(5), false, true));
        assert!(!voice_channel_is_full(50, Some(0), false, false));
        assert!(!voice_channel_is_full(50, None, false, false));
    }
}
