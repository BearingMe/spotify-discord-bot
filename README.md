# Voice Room Bot

[![Build](https://github.com/BearingMe/spotify-discord-bot/actions/workflows/build.yml/badge.svg)](https://github.com/BearingMe/spotify-discord-bot/actions/workflows/build.yml)
[![Release](https://img.shields.io/github/v/release/BearingMe/spotify-discord-bot)](https://github.com/BearingMe/spotify-discord-bot/releases/latest)

Play Spotify into a Discord voice channel, controlled from the Spotify app you already use.

The bot shows up in Spotify as a **Spotify Connect speaker**. Pick it like you would a TV or smart speaker, then run `/join` in Discord: whatever you play is streamed straight into your voice channel. Playlists, skip, seek and volume all stay in Spotify. No virtual audio cables, no desktop capture, no FFmpeg.

<p align="center">
  <img src="docs/images/control-panel.png" alt="Voice Room Bot desktop control panel" width="420">
</p>

## Features

- 🎧 **Spotify Connect receiver**: appears on your local network as a playback device.
- 🔊 **Direct audio streaming** into one Discord voice channel through Songbird.
- 🖥️ **Small desktop control panel** to start, stop and configure the bot, plus a `--headless` mode.
- 🔐 **Secrets stay in Windows Credential Manager**: Discord token and Spotify session are never written to plain files.
- 👥 **Allow-list**: only the Discord user IDs you configure can control the bot.
- 📜 **Daily rotating log files** for troubleshooting.

## Requirements

- Windows 10/11 (x64)
- **Spotify Premium** (Spotify Connect requires it)
- A Discord bot application (free, see below)
- The bot and your Spotify app on the **same local network**

## Quick start

1. **Download** `voice-room-bot.exe` from the [latest release](https://github.com/BearingMe/spotify-discord-bot/releases/latest).
2. **Create a Discord bot** in the [Developer Portal](https://discord.com/developers/applications) and copy its token.
3. **Invite it** to your server with the `bot` and `applications.commands` scopes and the *View Channels*, *Connect* and *Speak* permissions.
4. **Run the exe**, open **Settings**, and enter the bot token and your Discord user ID (enable Developer Mode in Discord → right-click your name → *Copy User ID*).
5. Click **Start bot**. Allow it through Windows Firewall for **private networks** when prompted.
6. In Spotify, open the device picker and choose **Discord Music Receiver**.
7. Join a voice channel in Discord and run `/join`. Press play in Spotify.

## Commands

| Command   | What it does                                         |
|-----------|------------------------------------------------------|
| `/join`   | Join your voice channel and start streaming Spotify. |
| `/leave`  | Stop audio and leave the voice channel.              |
| `/status` | Show the Spotify and voice connection status.        |

Only allow-listed users can run commands. The bot serves one voice channel at a time.

## Configuration

Everything can be set from the **Settings** panel. Alternatively, copy [`.env.example`](.env.example) to `.env` next to the exe (useful for headless mode). Saved settings take precedence over environment variables.

| Variable                | Description                                                      |
|-------------------------|------------------------------------------------------------------|
| `DISCORD_TOKEN`         | Discord bot token.                                               |
| `BOT_CONTROL_USER_IDS`  | Comma-separated Discord user IDs allowed to control the bot.     |
| `SPOTIFY_DEVICE_NAME`   | Name shown in Spotify (default `Discord Music Receiver`).       |
| `DISCORD_GUILD_ID`      | Optional server ID for instant slash-command registration.       |
| `RUST_LOG`              | Log filter, e.g. `warn,voice_room_bot=debug`.                    |

Run without the window with `voice-room-bot.exe --headless` (Ctrl+C to stop).

### Where data is stored

- **Secrets** (Discord token, Spotify session): Windows Credential Manager
- **Settings and Spotify device ID**: `%APPDATA%\VoiceRoomBot`
- **Logs** (rotated daily, last 7 kept): `%LOCALAPPDATA%\VoiceRoomBot\Logs`

## Troubleshooting

- **The receiver doesn't appear in Spotify**: make sure both devices are on the same network, and that VPNs, guest Wi-Fi isolation or the firewall aren't blocking mDNS.
- **The bot joins but is silent**: check that it has the *Speak* permission in that channel.
- **Slash commands don't show up**: global commands can take a while to appear; set `DISCORD_GUILD_ID` for instant registration.
- **Need to re-pair Spotify**: use **Forget Spotify pairing** in Settings, restart the bot and select it again in Spotify.

## Building from source

Install [Rust](https://www.rust-lang.org/tools/install) (MSVC toolchain), [CMake](https://cmake.org/download/) and the Visual Studio C++ Build Tools (Opus is compiled from source), then run:

```powershell
cargo run --release              # desktop panel
cargo run --release -- --headless
cargo test
```

The exe is written to `target\release\voice-room-bot.exe`. Pushing a `v*` tag builds it in CI and publishes a GitHub release. See [`docs/architecture.md`](docs/architecture.md) for how the code is organized.

## License

[MIT](LICENSE)

## Disclaimer

This project is not affiliated with Spotify or Discord. It relies on an unofficial Spotify Connect implementation ([librespot](https://github.com/librespot-org/librespot)), which may stop working if Spotify changes its service. It is meant for personal use on your own network. Make sure your use complies with Spotify's and Discord's terms of service.
