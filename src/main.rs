mod audio_bridge;
mod config;
mod spotify;

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{Context as _, Result, bail};
use audio_bridge::AudioBridge;
use config::Config;
use serenity::{
    all::{
        Command, CommandInteraction, CommandOptionType, CreateCommand, CreateCommandOption,
        CreateInteractionResponse, CreateInteractionResponseMessage, EditInteractionResponse,
        Interaction, Ready, VoiceState,
    },
    async_trait,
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
use spotify::SpotifyReceiver;
use tokio::sync::Mutex;
use tracing::{error, info, warn};
use tracing_subscriber::EnvFilter;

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
    spotify_seek_receiver: Mutex<Option<tokio::sync::mpsc::UnboundedReceiver<()>>>,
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
    let (spotify_seek_sender, spotify_seek_receiver) = tokio::sync::mpsc::unbounded_channel();
    let spotify_receiver = Arc::new(SpotifyReceiver::new(
        config.spotify_device_name.clone(),
        audio_bridge.clone(),
        spotify_seek_sender,
    ));
    let receiver_task = spotify_receiver.clone();
    tokio::spawn(async move {
        loop {
            if let Err(err) = receiver_task.start().await {
                error!(%err, "Spotify Connect receiver stopped; retrying in 10 seconds");
                tokio::time::sleep(std::time::Duration::from_secs(10)).await;
            }
        }
    });

    let intents = GatewayIntents::GUILDS | GatewayIntents::GUILD_VOICE_STATES;
    let mut client = Client::builder(&config.discord_token, intents)
        .event_handler(Handler {
            config,
            audio_bridge,
            spotify_receiver,
            voice_owner: Arc::new(Mutex::new(None)),
            spotify_seek_receiver: Mutex::new(Some(spotify_seek_receiver)),
        })
        .register_songbird()
        .await
        .context("could not create the Discord client")?;

    info!("Starting Discord voice bot with Spotify Connect receiver");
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

                let owner_guard = voice_owner.lock().await;
                let Some(owner) = *owner_guard else {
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

        let mut owner = self.voice_owner.lock().await;
        if owner.is_some_and(|active| {
            active.guild_id == guild_id && new.channel_id != Some(active.channel_id)
        }) {
            if let Some(manager) = songbird::get(&ctx).await {
                let _ = manager.remove(guild_id).await;
            }
            self.audio_bridge.detach();
            *owner = None;
            warn!(%guild_id, "Bot left or was moved from its managed voice channel");
        }
    }
}

async fn join_command(ctx: &Context, command: &CommandInteraction, handler: &Handler) {
    if command.defer_ephemeral(&ctx.http).await.is_err() {
        warn!("Failed to acknowledge /join interaction");
        return;
    }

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

    let mut owner = handler.voice_owner.lock().await;
    clear_stale_owner(&manager, &mut owner, &handler.audio_bridge).await;
    if let Some(active) = *owner
        && active
            != (VoiceOwner {
                guild_id,
                channel_id,
            })
    {
        edit_reply(
            ctx,
            command,
            format!(
                "I'm already serving <#{}>. Use `/leave` there first.",
                active.channel_id
            ),
        )
        .await;
        return;
    }
    if let Some(active_channel) = active_channel(&manager, guild_id).await
        && active_channel != channel_id
    {
        edit_reply(
            ctx,
            command,
            format!("I'm already in <#{active_channel}>. Use `/leave` there first."),
        )
        .await;
        return;
    }

    match manager.join(guild_id, channel_id).await {
        Ok(call) => {
            handler.audio_bridge.detach();
            let reader = handler.audio_bridge.attach();
            let input: Input = RawAdapter::new(reader, 44_100, 2).into();
            call.lock().await.play_only_input(input);
            *owner = Some(VoiceOwner {
                guild_id,
                channel_id,
            });
            let status = if handler.spotify_receiver.is_connected() {
                "Spotify is connected. Select the receiver in Spotify to start playback."
            } else {
                "Joined. Spotify Connect is starting; select the receiver in Spotify after it appears."
            };
            edit_reply(ctx, command, format!("Joined <#{channel_id}>. {status}")).await;
        }
        Err(err) => {
            let _ = manager.remove(guild_id).await;
            edit_reply(ctx, command, format!("Couldn't join voice channel: {err}")).await;
        }
    }
}

async fn leave_command(ctx: &Context, command: &CommandInteraction, handler: &Handler) {
    if command.defer_ephemeral(&ctx.http).await.is_err() {
        warn!("Failed to acknowledge /leave interaction");
        return;
    }

    let Some((guild_id, channel_id)) = caller_voice_channel(ctx, command) else {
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

    let mut owner = handler.voice_owner.lock().await;
    clear_stale_owner(&manager, &mut owner, &handler.audio_bridge).await;
    if *owner
        != Some(VoiceOwner {
            guild_id,
            channel_id,
        })
    {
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
            *owner = None;
            edit_reply(ctx, command, "Stopped audio and left the voice channel.").await;
        }
        Err(err) => {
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
    let (guild_id, channel_id) =
        caller_voice_channel(ctx, command).context("join a voice channel first")?;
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
    let mut owner = handler.voice_owner.lock().await;
    clear_stale_owner(&manager, &mut owner, &handler.audio_bridge).await;
    if let Some(active) = *owner
        && active
            != (VoiceOwner {
                guild_id,
                channel_id,
            })
    {
        bail!(
            "the bot is already serving <#{}>; join that channel first",
            active.channel_id
        );
    }
    if let Some(active_channel) = active_channel(&manager, guild_id).await
        && active_channel != channel_id
    {
        bail!("the bot is already in <#{active_channel}>; join that channel first");
    }

    let call = match manager.join(guild_id, channel_id).await {
        Ok(call) => call,
        Err(err) => {
            let _ = manager.remove(guild_id).await;
            return Err(err).context("could not connect to your voice channel");
        }
    };
    handler.audio_bridge.detach();
    call.lock().await.play_only_input(playable);
    *owner = Some(VoiceOwner {
        guild_id,
        channel_id,
    });
    Ok((path, channel_id))
}

async fn clear_stale_owner(
    manager: &songbird::Songbird,
    owner: &mut Option<VoiceOwner>,
    audio_bridge: &AudioBridge,
) {
    let Some(active) = *owner else {
        return;
    };
    if active_channel(manager, active.guild_id).await != Some(active.channel_id) {
        let _ = manager.remove(active.guild_id).await;
        audio_bridge.detach();
        *owner = None;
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
