# Voice Room Bot

A Windows-compatible Discord voice bot written in Rust. It can join your current voice channel and play local audio files placed in `music/`.

**This bot does not connect to Spotify or relay Spotify audio.** Use `/play` with audio you own or are otherwise authorized to stream.

## Commands

- `/join` — join the voice channel you are currently in.
- `/leave` — disconnect from the current voice channel.
- `/status` — show the current voice connection.
- `/play file:<name>` — play a local audio file from `music/` (AAC, FLAC, M4A, MP3, OGG, or WAV). The bot joins your current voice channel automatically.

## Windows setup

1. Install [Rust](https://www.rust-lang.org/tools/install) with the MSVC toolchain, [CMake](https://cmake.org/download/), and the Visual Studio C++ Build Tools. Songbird builds its Opus codec from source on Windows.
2. Create a Discord application and bot in the [Discord Developer Portal](https://discord.com/developers/applications). Copy its bot token.
3. Invite the bot to your server with the `bot` and `applications.commands` scopes, and grant it View Channels, Connect, and Speak permissions.
4. Copy `.env.example` to `.env`, set `DISCORD_TOKEN`, and add the Discord user IDs allowed to control the bot to `BOT_CONTROL_USER_IDS` (comma-separated).
5. Optionally set `DISCORD_GUILD_ID` to your server ID. Guild-scoped commands appear quickly; global slash-command registration can take longer.
6. Put authorized audio files in `music/`.
7. From this folder, run:

   ```powershell
   cargo run --release
   ```

The bot process must stay running while in use. Its Discord bot token is private; do not commit `.env` or share the token.

## Build a standalone executable

```powershell
cargo build --release
```

The executable is `target\release\voice-room-bot.exe`. Keep `.env` and the `music` folder alongside it when launching. No Spotify login, desktop audio capture, virtual cable, or FFmpeg installation is used by this app.

## Notes

- Required Discord gateway intents: Guilds and Guild Voice States (both are enabled in the app).
- Voice playback currently accepts local files only; it has no queue or playback controls beyond starting another file and `/leave`.
- The bot joins the invoking user's current voice channel for `/play`.
- Only IDs listed in `BOT_CONTROL_USER_IDS` can invoke commands. A controller must be in the bot's current voice channel to leave it, and commands will not move an active session to another channel.
