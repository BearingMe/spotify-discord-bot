use std::{
    collections::HashSet,
    env,
    path::{Path, PathBuf},
};

use anyhow::{Context as _, Result, bail};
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
use songbird::{
    SerenityInit,
    input::{
        File, Input,
        codecs::{get_codec_registry, get_probe},
    },
};
use tokio::sync::Mutex;
use tracing::{error, info, warn};
use tracing_subscriber::EnvFilter;

struct Handler {
    guild_scope: Option<u64>,
    control_user_ids: HashSet<u64>,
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

    let token = env::var("DISCORD_TOKEN")
        .context("DISCORD_TOKEN is missing; copy .env.example to .env and set it")?;
    let guild_scope = env::var("DISCORD_GUILD_ID")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .map(|value| {
            value
                .parse::<u64>()
                .context("DISCORD_GUILD_ID must be a numeric server ID")
        })
        .transpose()?;
    let control_user_ids = env::var("BOT_CONTROL_USER_IDS")
        .context("BOT_CONTROL_USER_IDS is missing; configure comma-separated Discord user IDs")?
        .split(',')
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(|id| {
            id.parse::<u64>()
                .with_context(|| format!("invalid Discord user ID in BOT_CONTROL_USER_IDS: {id}"))
        })
        .collect::<Result<HashSet<_>>>()?;
    if control_user_ids.is_empty() {
        bail!("BOT_CONTROL_USER_IDS must contain at least one Discord user ID");
    }

    std::fs::create_dir_all("music").context("could not create the music folder")?;

    let intents = GatewayIntents::GUILDS | GatewayIntents::GUILD_VOICE_STATES;
    let mut client = Client::builder(token, intents)
        .event_handler(Handler {
            guild_scope,
            control_user_ids,
            voice_command_lock: Mutex::new(()),
        })
        .register_songbird()
        .await
        .context("could not create the Discord client")?;

    info!("Starting Windows-compatible Discord voice bot");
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

        let result = if let Some(guild_id) = self.guild_scope {
            serenity::all::GuildId::new(guild_id)
                .set_commands(&ctx.http, commands)
                .await
        } else {
            Command::set_global_commands(&ctx.http, commands).await
        };

        if let Err(err) = result {
            error!(%err, "Failed to register slash commands");
        } else if self.guild_scope.is_some() {
            info!("Registered server-scoped slash commands");
        } else {
            info!("Registered global slash commands (Discord may take a while to publish them)");
        }
    }

    async fn interaction_create(&self, ctx: Context, interaction: Interaction) {
        let Interaction::Command(command) = interaction else {
            return;
        };

        if !self.control_user_ids.contains(&command.user.id.get()) {
            reply(&ctx, &command, "You are not allowed to control this bot.").await;
            return;
        }

        match command.data.name.as_str() {
            "join" => join_command(&ctx, &command, &self.voice_command_lock).await,
            "leave" => leave_command(&ctx, &command, &self.voice_command_lock).await,
            "status" => status_command(&ctx, &command).await,
            "play" => play_command(&ctx, &command, &self.voice_command_lock).await,
            _ => {}
        }
    }
}

async fn join_command(ctx: &Context, command: &CommandInteraction, voice_command_lock: &Mutex<()>) {
    if command.defer_ephemeral(&ctx.http).await.is_err() {
        warn!("Failed to acknowledge /join interaction");
        return;
    }
    let _voice_command_guard = voice_command_lock.lock().await;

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

    if let Some(active_channel) = conflicting_channel(&manager, guild_id, channel_id).await {
        edit_reply(
            ctx,
            command,
            format!("I'm already in <#{active_channel}>. Use `/leave` there first."),
        )
        .await;
        return;
    };

    match manager.join(guild_id, channel_id).await {
        Ok(_) => edit_reply(ctx, command, format!("Joined <#{channel_id}>.")).await,
        Err(err) => {
            edit_reply(
                ctx,
                command,
                format!("Couldn't join that voice channel: {err}"),
            )
            .await
        }
    }
}

async fn leave_command(
    ctx: &Context,
    command: &CommandInteraction,
    voice_command_lock: &Mutex<()>,
) {
    if command.defer_ephemeral(&ctx.http).await.is_err() {
        warn!("Failed to acknowledge /leave interaction");
        return;
    }
    let _voice_command_guard = voice_command_lock.lock().await;

    let Some((guild_id, caller_channel)) = caller_voice_channel(ctx, command) else {
        edit_reply(
            ctx,
            command,
            "Join the bot's voice channel before using `/leave`.",
        )
        .await;
        return;
    };
    let Some(manager) = songbird::get(ctx).await else {
        edit_reply(ctx, command, "Voice support is unavailable right now.").await;
        return;
    };

    let Some(call) = manager.get(guild_id) else {
        edit_reply(ctx, command, "I'm not in a voice channel.").await;
        return;
    };
    let active_channel = call.lock().await.current_channel();
    if active_channel != Some(caller_channel) {
        edit_reply(
            ctx,
            command,
            "Join the bot's current voice channel before using `/leave`.",
        )
        .await;
        return;
    }

    match manager.remove(guild_id).await {
        Ok(()) => edit_reply(ctx, command, "Left the voice channel.").await,
        Err(err) => {
            edit_reply(
                ctx,
                command,
                format!("Couldn't leave the voice channel: {err}"),
            )
            .await
        }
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

    let Some(call) = manager.get(guild_id) else {
        reply(ctx, command, "I'm not in a voice channel. Use `/join`.").await;
        return;
    };
    let channel_id = call.lock().await.current_channel();
    match channel_id {
        Some(channel_id) => reply(ctx, command, format!("Connected to <#{channel_id}>.")).await,
        None => {
            reply(
                ctx,
                command,
                "I'm not connected to a voice channel. Use `/join`.",
            )
            .await
        }
    }
}

async fn play_command(ctx: &Context, command: &CommandInteraction, voice_command_lock: &Mutex<()>) {
    if let Err(err) = command
        .create_response(
            &ctx.http,
            CreateInteractionResponse::Defer(
                CreateInteractionResponseMessage::new().ephemeral(true),
            ),
        )
        .await
    {
        warn!(%err, "Failed to acknowledge /play interaction");
        return;
    }
    let _voice_command_guard = voice_command_lock.lock().await;

    let result = play_local_file(ctx, command).await;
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
) -> Result<(PathBuf, serenity::all::ChannelId)> {
    let (guild_id, channel_id) =
        caller_voice_channel(ctx, command).context("join a voice channel first")?;

    let manager = songbird::get(ctx)
        .await
        .context("voice support is unavailable")?;
    if let Some(active_channel) = conflicting_channel(&manager, guild_id, channel_id).await {
        bail!("the bot is already active in <#{active_channel}>; join that channel first");
    }

    let requested_name = command
        .data
        .options
        .iter()
        .find(|option| option.name == "file")
        .and_then(|option| option.value.as_str())
        .context("select a file name")?;
    let path = resolve_audio_file(requested_name)?;

    let input: Input = File::new(path.clone()).into();
    let playable = input
        .make_playable_async(get_codec_registry(), get_probe())
        .await
        .context("unsupported or unreadable audio file")?;

    let call = manager
        .join(guild_id, channel_id)
        .await
        .context("could not connect to your voice channel")?;
    call.lock().await.play_only_input(playable);

    Ok((path, channel_id))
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

async fn conflicting_channel(
    manager: &songbird::Songbird,
    guild_id: serenity::all::GuildId,
    target_channel: serenity::all::ChannelId,
) -> Option<serenity::all::ChannelId> {
    let call = manager.get(guild_id)?;
    call.lock()
        .await
        .current_channel()
        .filter(|active_channel| *active_channel != target_channel)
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
