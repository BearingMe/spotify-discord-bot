use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{Arc, Mutex as StdMutex},
    time::Duration,
};

use crate::{audio_bridge::AudioBridge, config::Config, spotify::SpotifyReceiver};
use anyhow::{Context as _, Result, bail};
use serenity::{
    all::{
        Command, CommandInteraction, CommandOptionType, CreateCommand, CreateCommandOption,
        CreateInteractionResponse, CreateInteractionResponseMessage, EditInteractionResponse,
        Interaction, Permissions, Ready, VoiceState,
    },
    async_trait,
    gateway::{ConnectionStage, ShardStageUpdateEvent},
    model::gateway::GatewayIntents,
    prelude::{Client, Context, EventHandler},
};
use songbird::{
    SerenityInit,
    input::{
        File, Input, RawAdapter,
        codecs::{get_codec_registry, get_probe},
    },
};
use tokio::sync::{Mutex, watch};
use tracing::{error, info, warn};

#[derive(Clone, Copy, PartialEq, Eq)]
struct VoiceOwner {
    guild_id: serenity::all::GuildId,
    channel_id: serenity::all::ChannelId,
}

struct Handler {
    config: Config,
    audio_bridge: Arc<AudioBridge>,
    spotify_receiver: Arc<SpotifyReceiver>,
    voice_owner: Arc<Mutex<Option<VoiceOwner>>>,
    voice_operation: Arc<Mutex<()>>,
    spotify_seek_receiver: Mutex<Option<tokio::sync::mpsc::UnboundedReceiver<()>>>,
    reporter: StatusReporter,
}

#[derive(Clone, Debug)]
pub struct BotStatus {
    pub phase: String,
    pub discord: String,
    pub spotify: String,
    pub voice: String,
    pub error: Option<String>,
    pub activity: VecDeque<String>,
}

impl Default for BotStatus {
    fn default() -> Self {
        Self {
            phase: "Stopped".to_owned(),
            discord: "Offline".to_owned(),
            spotify: "Stopped".to_owned(),
            voice: "Not connected".to_owned(),
            error: None,
            activity: VecDeque::new(),
        }
    }
}

#[derive(Clone)]
pub struct StatusReporter {
    state: Arc<StdMutex<BotStatus>>,
    sender: watch::Sender<BotStatus>,
}

impl StatusReporter {
    pub fn new(sender: watch::Sender<BotStatus>) -> Self {
        let initial = BotStatus::default();
        sender.send_replace(initial.clone());
        let state = Arc::new(StdMutex::new(initial));
        Self { state, sender }
    }

    fn update(&self, update: impl FnOnce(&mut BotStatus)) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        update(&mut state);
        self.sender.send_replace(state.clone());
    }

    pub fn set_phase(&self, phase: impl Into<String>) {
        let phase = phase.into();
        self.update(|status| status.phase = phase);
    }

    pub fn set_error(&self, error: Option<String>) {
        self.update(|status| status.error = error);
    }

    pub fn event(&self, message: impl Into<String>) {
        let message = message.into();
        self.update(|status| {
            status.activity.push_back(message);
            while status.activity.len() > 8 {
                status.activity.pop_front();
            }
        });
    }

    fn set_discord(&self, discord: impl Into<String>) {
        let discord = discord.into();
        self.update(|status| status.discord = discord);
    }

    fn set_spotify(&self, spotify: impl Into<String>) {
        let spotify = spotify.into();
        self.update(|status| status.spotify = spotify);
    }

    fn set_voice(&self, voice: impl Into<String>) {
        let voice = voice.into();
        self.update(|status| status.voice = voice);
    }
}

pub async fn run(
    config: Config,
    mut shutdown: watch::Receiver<bool>,
    reporter: StatusReporter,
) -> Result<()> {
    reporter.set_phase("Starting");
    reporter.set_error(None);
    reporter.set_discord("Connecting");
    reporter.set_spotify("Starting");
    reporter.set_voice("Not connected");
    std::fs::create_dir_all("music").context("could not create the music folder")?;

    let audio_bridge = Arc::new(AudioBridge::new());
    let (spotify_seek_sender, spotify_seek_receiver) = tokio::sync::mpsc::unbounded_channel();
    let spotify_receiver = Arc::new(SpotifyReceiver::new(
        config.spotify_device_name.clone(),
        audio_bridge.clone(),
        spotify_seek_sender,
        reporter.clone(),
    ));

    let intents = GatewayIntents::GUILDS | GatewayIntents::GUILD_VOICE_STATES;
    let mut client = Client::builder(&config.discord_token, intents)
        .event_handler(Handler {
            config,
            audio_bridge,
            spotify_receiver: spotify_receiver.clone(),
            voice_owner: Arc::new(Mutex::new(None)),
            voice_operation: Arc::new(Mutex::new(())),
            spotify_seek_receiver: Mutex::new(Some(spotify_seek_receiver)),
            reporter: reporter.clone(),
        })
        .register_songbird()
        .await
        .context("could not create the Discord client")?;

    let (spotify_shutdown_tx, spotify_shutdown_rx) = watch::channel(false);
    let receiver_task = spotify_receiver.clone();
    let receiver_reporter = reporter.clone();
    let spotify_task = tokio::spawn(async move {
        let mut spotify_shutdown_rx = spotify_shutdown_rx;
        loop {
            if *spotify_shutdown_rx.borrow() {
                break;
            }
            if let Err(err) = receiver_task.start(&mut spotify_shutdown_rx).await {
                if *spotify_shutdown_rx.borrow() {
                    break;
                }
                error!(%err, "Spotify Connect receiver stopped; retrying in 10 seconds");
                receiver_reporter.event(format!("Spotify receiver retrying: {err}"));
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(10)) => {},
                    changed = spotify_shutdown_rx.changed() => {
                        if changed.is_err() || *spotify_shutdown_rx.borrow_and_update() {
                            break;
                        }
                    }
                }
            }
        }
    });

    info!("Starting Discord voice bot with Spotify Connect receiver");
    let shard_manager = client.shard_manager.clone();
    let mut client_start = Box::pin(client.start());
    let mut status_tick = tokio::time::interval(Duration::from_millis(500));
    let result = loop {
        tokio::select! {
            result = &mut client_start => {
                break result.context("Discord client stopped unexpectedly");
            }
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow_and_update() {
                    reporter.set_phase("Stopping");
                    spotify_shutdown_tx.send_replace(true);
                    shard_manager.shutdown_all().await;
                    break client_start.await.context("Discord client stopped unexpectedly");
                }
            }
            _ = status_tick.tick() => {
                reporter.set_spotify(if spotify_receiver.is_connected() {
                    "Connected"
                } else {
                    "Waiting for Spotify app"
                });
            }
        }
    };

    spotify_shutdown_tx.send_replace(true);
    let _ = spotify_task.await;
    reporter.set_discord("Offline");
    reporter.set_spotify("Stopped");
    reporter.set_voice("Not connected");
    match result {
        Ok(()) => {
            reporter.set_phase("Stopped");
            reporter.event("Bot stopped");
            Ok(())
        }
        Err(err) => {
            reporter.set_phase("Error");
            reporter.set_error(Some(format!("{err:#}")));
            reporter.event(format!("Bot error: {err}"));
            Err(err)
        }
    }
}

#[async_trait]
impl EventHandler for Handler {
    async fn ready(&self, ctx: Context, ready: Ready) {
        info!(user = %ready.user.name, "Connected to Discord");
        self.reporter.set_phase("Running");
        self.reporter.set_discord("Connected");
        self.reporter
            .event(format!("Connected to Discord as {}", ready.user.name));

        let commands = vec![
            CreateCommand::new("join")
                .description("Join your voice channel and play the Spotify Connect receiver"),
            CreateCommand::new("leave").description("Stop audio and leave the voice channel"),
            CreateCommand::new("status").description("Show Spotify and voice connection status"),
            CreateCommand::new("play")
                .description("Play a local audio file from the music folder")
                .add_option(
                    CreateCommandOption::new(
                        CommandOptionType::String,
                        "file",
                        "File name in the music folder, including its extension",
                    )
                    .required(true),
                ),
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
        }

        let Some(mut seek_receiver) = self.spotify_seek_receiver.lock().await.take() else {
            return;
        };
        let ctx = ctx.clone();
        let audio_bridge = self.audio_bridge.clone();
        let voice_owner = self.voice_owner.clone();
        tokio::spawn(async move {
            while seek_receiver.recv().await.is_some() {
                // Coalesce rapid seek/scrub events into one source replacement.
                while seek_receiver.try_recv().is_ok() {}

                let Some(owner) = *voice_owner.lock().await else {
                    continue;
                };
                if !audio_bridge.is_attached() {
                    continue;
                }

                let Some(manager) = songbird::get(&ctx).await else {
                    continue;
                };
                if active_channel(&manager, owner.guild_id).await != Some(owner.channel_id) {
                    continue;
                }
                let Some(call) = manager.get(owner.guild_id) else {
                    continue;
                };

                // Replacing the whole input also discards any stale bytes that
                // Songbird's decoder had already read beyond the bridge queue.
                let reader = audio_bridge.attach();
                let input: Input = RawAdapter::new(reader, 44_100, 2).into();
                call.lock().await.play_only_input(input);
            }
        });
    }

    async fn shard_stage_update(&self, _ctx: Context, event: ShardStageUpdateEvent) {
        let (label, activity) = match event.new {
            ConnectionStage::Connected => ("Connected", "Discord connection restored"),
            ConnectionStage::Disconnected => ("Offline", "Discord disconnected"),
            _ => ("Reconnecting", "Discord reconnecting"),
        };
        self.reporter.set_discord(label);
        self.reporter.event(activity);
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
            "play" => play_command(&ctx, &command, self).await,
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
        self.reporter.event(match new.channel_id {
            Some(channel_id) => format!("Discord placed bot in channel {channel_id}"),
            None => "Discord reports bot left voice".to_owned(),
        });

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
            self.reporter.set_voice("Not connected");
            self.reporter.event("Bot left its voice channel");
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
        self.reporter.event("Discord voice-server update received");
    }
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
            handler
                .reporter
                .event(format!("/join could not read caller voice state: {reason}"));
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
    let can_speak =
        match preflight_voice_channel(ctx, guild_id, channel_id, &handler.reporter).await {
            Ok(can_speak) => can_speak,
            Err(err) => {
                handler
                    .reporter
                    .event(format!("Voice preflight denied join: {err}"));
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
    handler.reporter.event(format!(
        "Requesting Discord voice join for channel {channel_id}"
    ));
    match manager.join(guild_id, channel_id).await {
        Ok(call) => {
            handler.audio_bridge.detach();
            let reader = handler.audio_bridge.attach();
            let input: Input = RawAdapter::new(reader, 44_100, 2).into();
            call.lock().await.play_only_input(input);
            *handler.voice_owner.lock().await = Some(VoiceOwner {
                guild_id,
                channel_id,
            });
            handler.reporter.set_voice(format!("Channel {channel_id}"));
            handler
                .reporter
                .event(format!("Joined voice channel {channel_id}"));
            info!(%guild_id, %channel_id, "Connected to Discord voice channel");
            let status = if can_speak == Some(false) {
                "I joined, but I don't have Speak permission, so audio will be silent."
            } else if handler.spotify_receiver.is_connected() {
                "Spotify is connected. Select the receiver in Spotify to start playback."
            } else {
                "Joined. Spotify Connect is starting; select the receiver in Spotify after it appears."
            };
            drop(_operation);
            edit_reply(ctx, command, format!("Joined <#{channel_id}>. {status}")).await;
        }
        Err(err) => {
            let gateway_response_timeout = err.should_leave_server();
            warn!(%err, %guild_id, %channel_id, gateway_response_timeout, "Discord voice connection failed");
            handler
                .reporter
                .event(format!("Discord voice join failed: {err}"));
            if gateway_response_timeout {
                handler.reporter.event(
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
            handler.reporter.set_voice("Not connected");
            handler.reporter.event("Left voice channel");
            drop(_operation);
            edit_reply(ctx, command, "Stopped audio and left the voice channel.").await;
        }
        Err(err) => {
            warn!(%err, %guild_id, %channel_id, "Discord voice leave failed");
            handler
                .reporter
                .event(format!("Discord voice leave failed: {err}"));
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
    let spotify_status = if handler.spotify_receiver.is_connected() {
        "Spotify Connect is authenticated; choose the device in the Spotify app."
    } else {
        "Spotify Connect is waiting for the app to select/pair the receiver."
    };
    reply(ctx, command, format!("{voice_status} {spotify_status}")).await;
}

async fn play_command(ctx: &Context, command: &CommandInteraction, handler: &Handler) {
    if command.defer_ephemeral(&ctx.http).await.is_err() {
        warn!("Failed to acknowledge /play interaction");
        return;
    }

    let result = play_local_file(ctx, command, handler).await;
    let message = match result {
        Ok((path, channel_id)) => format!(
            "Playing `{}` in <#{channel_id}>.",
            path.file_name().unwrap_or_default().to_string_lossy()
        ),
        Err(err) => format!("Couldn't play that file: {err:#}"),
    };
    edit_reply(ctx, command, message).await;
}

async fn play_local_file(
    ctx: &Context,
    command: &CommandInteraction,
    handler: &Handler,
) -> Result<(PathBuf, serenity::all::ChannelId)> {
    let (guild_id, channel_id) = caller_voice_channel(ctx, command)
        .map_err(anyhow::Error::msg)
        .context("join a voice channel first")?;
    let requested_name = command
        .data
        .options
        .iter()
        .find(|option| option.name == "file")
        .and_then(|option| option.value.as_str())
        .context("select a file name")?;
    let path = resolve_audio_file(requested_name)?;
    let playable: Input = File::new(path.clone()).into();
    let playable = playable
        .make_playable_async(get_codec_registry(), get_probe())
        .await
        .context("unsupported or unreadable audio file")?;

    let Some(manager) = songbird::get(ctx).await else {
        bail!("voice support is unavailable");
    };
    preflight_voice_channel(ctx, guild_id, channel_id, &handler.reporter).await?;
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
                "the bot is already serving <#{}>; join that channel first",
                active.channel_id
            ))
        } else if let Some(active_channel) = active_channel(&manager, guild_id).await
            && active_channel != channel_id
        {
            Some(format!(
                "the bot is already in <#{active_channel}>; join that channel first"
            ))
        } else {
            None
        }
    };
    if let Some(message) = conflict {
        bail!("{message}");
    }

    info!(%guild_id, caller_id = %command.user.id, %channel_id, "Requesting Discord voice connection for local playback");
    let call = match manager.join(guild_id, channel_id).await {
        Ok(call) => call,
        Err(err) => {
            let gateway_response_timeout = err.should_leave_server();
            warn!(%err, %guild_id, %channel_id, gateway_response_timeout, "Discord voice connection for local playback failed");
            handler
                .reporter
                .event(format!("Local playback voice join failed: {err}"));
            if let Err(cleanup_err) = manager.remove(guild_id).await {
                warn!(%cleanup_err, %guild_id, "Failed to clean up after Discord voice connection failure");
            }
            return Err(err).context("could not connect to your voice channel");
        }
    };
    handler.audio_bridge.detach();
    call.lock().await.play_only_input(playable);
    *handler.voice_owner.lock().await = Some(VoiceOwner {
        guild_id,
        channel_id,
    });
    handler.reporter.set_voice(format!("Channel {channel_id}"));
    handler
        .reporter
        .event(format!("Playing local audio in channel {channel_id}"));
    Ok((path, channel_id))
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

fn resolve_audio_file(file_name: &str) -> Result<PathBuf> {
    let requested = Path::new(file_name);
    if requested.components().count() != 1 || requested.file_name().is_none() {
        bail!("provide a file name only, not a path");
    }

    let extension = requested
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if !matches!(
        extension.as_str(),
        "aac" | "flac" | "m4a" | "mp3" | "ogg" | "wav"
    ) {
        bail!("supported file types are AAC, FLAC, M4A, MP3, OGG, and WAV");
    }

    let path = Path::new("music").join(requested);
    let metadata =
        std::fs::symlink_metadata(&path).context("file not found in the music folder")?;
    if !metadata.file_type().is_file() {
        bail!("the selected item is not a regular file");
    }
    Ok(path)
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
    reporter: &StatusReporter,
) -> Result<Option<bool>> {
    let bot_id = ctx.cache.current_user().id;
    let member = match guild_id.member(&ctx.http, bot_id).await {
        Ok(member) => member,
        Err(err) => {
            warn!(%err, %guild_id, %channel_id, "Cannot fetch bot membership to calculate voice permissions");
            reporter.event(
                "Could not calculate bot voice permissions; attempting the Discord join anyway",
            );
            return Ok(None);
        }
    };

    let Some(guild) = ctx.cache.guild(guild_id) else {
        warn!(%guild_id, %channel_id, "Cannot preflight voice permissions because the server is not cached");
        reporter.event("Could not inspect voice permissions; attempting the Discord join anyway");
        return Ok(None);
    };
    let Some(channel) = guild.channels.get(&channel_id) else {
        warn!(%guild_id, %channel_id, "Cannot preflight voice permissions because the channel is not cached");
        reporter.event(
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
        reporter.event(format!(
            "Voice preflight: missing {}",
            missing.join(" and ")
        ));
        bail!("{message}");
    }

    if !can_speak {
        warn!(%guild_id, %channel_id, "Bot can connect but lacks Speak permission");
        reporter.event("Bot lacks Speak permission; voice connection may be silent");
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
        reporter.event(format!(
            "Voice preflight: channel appears full ({occupants}/{limit})"
        ));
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
