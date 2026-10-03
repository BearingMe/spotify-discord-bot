mod audio_bridge;
mod config;
mod spotify;

use anyhow::{Context as _, Result};
use audio_bridge::AudioBridge;
use config::Config;
use serenity::{
    all::{
        Command, CommandInteraction, CommandOptionType, CreateCommand, CreateCommandOption,
        CreateInteractionResponse, CreateInteractionResponseMessage, EditInteractionResponse,
        Interaction, Ready,
    },
    async_trait,
    model::gateway::GatewayIntents,
    prelude::{Client, Context, EventHandler},
};
use songbird::SerenityInit;
use spotify::SpotifyReceiver;
use std::sync::Arc;
use tokio::sync::Mutex;
use tracing::{error, info, warn};
use tracing_subscriber::EnvFilter;

struct Handler {
    config: Config,
    audio_bridge: Arc<AudioBridge>,
    voice_command_lock: Mutex<()>,
}

#[tokio::main]
async fn main() -> Result<()> {
    dotenvy::dotenv().ok();
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let config = Config::load()?;
    std::fs::create_dir_all("music").context("could not create the music folder")?;

    let audio_bridge = Arc::new(AudioBridge::new());
    let spotify_receiver =
        SpotifyReceiver::new(config.spotify_device_name.clone(), audio_bridge.clone());

    // Spawn Spotify receiver in the background task
    tokio::spawn(async move {
        if let Err(err) = spotify_receiver.start().await {
            error!(%err, "Spotify Connect receiver error");
        }
    });

    let intents = GatewayIntents::GUILDS | GatewayIntents::GUILD_VOICE_STATES;
    let mut client = Client::builder(&config.discord_token, intents)
        .event_handler(Handler {
            config,
            audio_bridge,
            voice_command_lock: Mutex::new(()),
        })
        .register_songbird()
        .await
        .context("could not create the Discord client")?;

    info!("Starting Discord voice bot with Spotify integration capability");
    client
        .start()
        .await
        .context("Discord client stopped unexpectedly")?;
    Ok(())
}

#[async_trait]
impl EventHandler for Handler {
    async fn ready(&self, ctx: Context, ready: Ready) {
        info!(user = %ready.user.name, "Connected to Discord");

        let commands = vec![
            CreateCommand::new("join").description("Join the voice channel you are in"),
            CreateCommand::new("leave").description("Leave the current voice channel"),
            CreateCommand::new("status").description("Show the bot's voice connection status"),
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
            "join" => join_command(&ctx, &command, &self.voice_command_lock).await,
            "leave" => {
                leave_command(&ctx, &command, &self.voice_command_lock, &self.audio_bridge).await
            }
            "status" => status_command(&ctx, &command).await,
            _ => {}
        }
    }
}

async fn join_command(ctx: &Context, command: &CommandInteraction, voice_command_lock: &Mutex<()>) {
    if command.defer_ephemeral(&ctx.http).await.is_err() {
        return;
    }
    let _guard = voice_command_lock.lock().await;

    let Some((guild_id, channel_id)) = caller_voice_channel(ctx, command) else {
        edit_reply(
            ctx,
            command,
            "Join a voice channel first, then use `/join`.",
        )
        .await;
        return;
    };

    let Some(manager) = songbird::get(ctx).await else {
        edit_reply(ctx, command, "Voice support is unavailable right now.").await;
        return;
    };

    match manager.join(guild_id, channel_id).await {
        Ok(_) => edit_reply(ctx, command, format!("Joined <#{channel_id}>.")).await,
        Err(err) => edit_reply(ctx, command, format!("Couldn't join voice channel: {err}")).await,
    }
}

async fn leave_command(
    ctx: &Context,
    command: &CommandInteraction,
    voice_command_lock: &Mutex<()>,
    audio_bridge: &AudioBridge,
) {
    if command.defer_ephemeral(&ctx.http).await.is_err() {
        return;
    }
    let _guard = voice_command_lock.lock().await;

    let Some((guild_id, _)) = caller_voice_channel(ctx, command) else {
        edit_reply(ctx, command, "Join the bot's voice channel first.").await;
        return;
    };

    let Some(manager) = songbird::get(ctx).await else {
        edit_reply(ctx, command, "Voice support is unavailable right now.").await;
        return;
    };

    audio_bridge.clear();
    match manager.remove(guild_id).await {
        Ok(()) => edit_reply(ctx, command, "Left the voice channel.").await,
        Err(err) => edit_reply(ctx, command, format!("Couldn't leave voice channel: {err}")).await,
    }
}

async fn status_command(ctx: &Context, command: &CommandInteraction) {
    let Some(guild_id) = command.guild_id else {
        reply(ctx, command, "This command only works in a server.").await;
        return;
    };
    let Some(manager) = songbird::get(ctx).await else {
        reply(ctx, command, "Voice support is unavailable right now.").await;
        return;
    };

    if let Some(call) = manager.get(guild_id) {
        if let Some(channel_id) = call.lock().await.current_channel() {
            reply(ctx, command, format!("Connected to <#{channel_id}>.")).await;
            return;
        }
    }
    reply(ctx, command, "I'm not connected to a voice channel.").await;
}

fn caller_voice_channel(
    ctx: &Context,
    command: &CommandInteraction,
) -> Option<(serenity::all::GuildId, serenity::all::ChannelId)> {
    let guild_id = command.guild_id?;
    let channel_id = ctx
        .cache
        .guild(guild_id)?
        .voice_states
        .get(&command.user.id)?
        .channel_id?;
    Some((guild_id, channel_id))
}

async fn reply(ctx: &Context, command: &CommandInteraction, content: impl Into<String>) {
    let _ = command
        .create_response(
            &ctx.http,
            CreateInteractionResponse::Message(
                CreateInteractionResponseMessage::new()
                    .content(content)
                    .ephemeral(true),
            ),
        )
        .await;
}

async fn edit_reply(ctx: &Context, command: &CommandInteraction, content: impl Into<String>) {
    let _ = command
        .edit_response(&ctx.http, EditInteractionResponse::new().content(content))
        .await;
}
