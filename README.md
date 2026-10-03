# Voice Room Bot

A Windows-compatible Discord voice bot written in Rust. It advertises an unofficial Spotify Connect receiver and can send its audio into one Discord voice channel. It can also play local audio files from `music/`.

## Commands

- `/join` — join your voice channel and route the Spotify Connect receiver into it.
- `/leave` — stop audio and disconnect from the current voice channel.
- `/status` — show Spotify authentication and voice connection status.
- `/play file:<name>` — play a local audio file from `music/` (AAC, FLAC, M4A, MP3, OGG, or WAV). The bot joins your current voice channel automatically.

## Windows setup

1. Install [Rust](https://www.rust-lang.org/tools/install) with the MSVC toolchain, [CMake](https://cmake.org/download/), and the Visual Studio C++ Build Tools. Songbird builds its Opus codec from source on Windows.
2. Create a Discord application and bot in the [Discord Developer Portal](https://discord.com/developers/applications). Copy its bot token.
3. Invite the bot to your server with the `bot` and `applications.commands` scopes, and grant it View Channels, Connect, and Speak permissions.
4. Copy `.env.example` to `.env`, set `DISCORD_TOKEN`, and add the Discord user IDs allowed to control the bot to `BOT_CONTROL_USER_IDS` (comma-separated). Optionally set `SPOTIFY_DEVICE_NAME`.
5. Optionally set `DISCORD_GUILD_ID` to your server ID. Guild-scoped commands appear quickly; global slash-command registration can take longer.
6. Spotify Connect requires a Spotify Premium account. Put authorized local audio files in `music/` if you also want to use `/play`.
7. From this folder, run:

   ```powershell
   cargo run --release
   ```

The small desktop control panel opens by default. Select **Start bot** to connect Discord and advertise the Spotify receiver; use **Stop bot** to shut both services down cleanly. The panel shows connection status and reads settings from `.env` without displaying secrets. Keep the Discord bot token private; do not commit `.env` or share the token.

To run without the desktop panel (for example, on a server), use:

```powershell
cargo run --release -- --headless
```

Press Ctrl+C to stop headless mode.

## Spotify playback

1. Start the bot. The receiver is advertised on the local network as the configured `SPOTIFY_DEVICE_NAME` (default `Discord Music Receiver`).
2. On first use, select that device in the Spotify app to authorize the receiver. Keep the phone and bot on the same LAN and allow the bot through Windows Firewall for private networks; discovery uses mDNS and the receiver also accepts local-network connections.
3. Run `/join` in the Discord server, then start or transfer Spotify playback to the receiver from the app. Use the app for playlist selection, pause, skip, seek, and volume.
4. Run `/leave` from the voice channel where the bot is connected to stop forwarding audio and disconnect.

Spotify credentials are stored in the current Windows user's Credential Manager. The receiver's stable device ID is stored under `%APPDATA%\VoiceRoomBot\Spotify`. Remove the `VoiceRoomBot` / `Spotify Connect` credential from Windows Credential Manager to pair a different Spotify account. Spotify Connect is unofficial, depends on Spotify's service behavior, and may stop working if Spotify changes that service. Ensure your use complies with applicable service terms and music-streaming rights.

## Build a standalone executable

```powershell
cargo build --release
```

The executable is `target\release\voice-room-bot.exe`. Keep `.env` and the `music` folder alongside it when launching. Spotify device authorization is performed in the Spotify app; desktop audio capture, virtual cables, and FFmpeg are not used.

## Notes

- Required Discord gateway intents: Guilds and Guild Voice States (both are enabled in the app).
- Local playback accepts AAC, FLAC, M4A, MP3, OGG, and WAV files. `/play` replaces the current audio source; there is no local-file queue.
- Only IDs listed in `BOT_CONTROL_USER_IDS` can invoke commands. A controller must be in the bot's current voice channel to leave it, and the bot serves one voice channel across all servers at a time.
- Spotify Connect discovery is local-network based. VPNs, guest Wi-Fi isolation, or restrictive firewalls can prevent the phone from seeing the receiver.
