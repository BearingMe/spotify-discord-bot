use std::sync::Arc;

use crate::modules::audio::{AudioBridge, AudioProvider};
use anyhow::{Context as _, Result};
use serenity::{
    all::{Command, CreateCommand, Interaction, Ready, VoiceState},
    async_trait,
    gateway::{ConnectionStage, ShardStageUpdateEvent},
    model::gateway::GatewayIntents,
    prelude::{Client, Context, EventHandler},
};
use songbird::SerenityInit;
use tokio::sync::{mpsc::UnboundedSender, watch};
use tracing::{error, info};

use super::voice;
use super::{DiscordConfig, DiscordConnectionState, DiscordEvent, emit_activity};

pub(super) struct Handler {
    pub(super) config: DiscordConfig,
    pub(super) audio_bridge: Arc<AudioBridge>,
    pub(super) provider: Arc<dyn AudioProvider>,
    pub(super) voice: voice::VoiceState,
    provider_context: watch::Sender<Option<Context>>,
    pub(super) events: UnboundedSender<DiscordEvent>,
}

/// Runs the Discord client until shutdown or a fatal stop, emitting connection events.
pub(crate) async fn run(
    config: DiscordConfig,
    audio_bridge: Arc<AudioBridge>,
    provider: Arc<dyn AudioProvider>,
    mut shutdown: watch::Receiver<bool>,
    discontinuities: watch::Receiver<u64>,
    events: UnboundedSender<DiscordEvent>,
) -> Result<()> {
    let voice = voice::VoiceState::new();
    let (provider_context_sender, provider_context_receiver) = watch::channel(None::<Context>);

    let _ = events.send(DiscordEvent::Connection(DiscordConnectionState::Connecting));

    let intents = GatewayIntents::GUILDS | GatewayIntents::GUILD_VOICE_STATES;
    let mut client = Client::builder(&config.token, intents)
        .event_handler(Handler {
            config,
            audio_bridge: audio_bridge.clone(),
            provider: provider.clone(),
            voice: voice.clone(),
            provider_context: provider_context_sender,
            events: events.clone(),
        })
        .register_songbird()
        .await
        .context("could not create the Discord client")?;

    let (route_stop_tx, route_stop_rx) = watch::channel(false);
    let discontinuity_task = tokio::spawn(voice::route_discontinuities(
        discontinuities,
        provider_context_receiver,
        audio_bridge,
        voice,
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
    /// Publishes the ready context and registers the slash commands.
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
            error!(error = %crate::platform::format_error_chain(&err), "Failed to register slash commands");
            let _ = self.events.send(DiscordEvent::Error(format!(
                "Failed to register slash commands: {err}"
            )));
        }
    }

    /// Maps a shard stage change to a connection state and reports it.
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

    /// Routes slash commands from allowed users to their handlers.
    async fn interaction_create(&self, ctx: Context, interaction: Interaction) {
        let Interaction::Command(command) = interaction else {
            return;
        };

        if !self
            .config
            .control_user_ids
            .contains(&command.user.id.get())
        {
            super::commands::reply(&ctx, &command, "You are not allowed to control this bot.")
                .await;
            return;
        }

        match command.data.name.as_str() {
            "join" => super::commands::join_command(&ctx, &command, self).await,
            "leave" => super::commands::leave_command(&ctx, &command, self).await,
            "status" => super::commands::status_command(&ctx, &command, self).await,
            _ => {}
        }
    }

    /// Forwards the bot's own voice-state changes to the voice module.
    async fn voice_state_update(&self, ctx: Context, _old: Option<VoiceState>, new: VoiceState) {
        if new.user_id != ctx.cache.current_user().id {
            return;
        }
        let Some(guild_id) = new.guild_id else {
            return;
        };

        voice::on_bot_voice_state_update(
            &ctx,
            guild_id,
            new.channel_id,
            &self.voice,
            &self.audio_bridge,
            &self.events,
        )
        .await;
    }

    /// Records that Discord sent a voice server update, without logging its details.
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
