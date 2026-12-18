# Voice Room Bot

[![Build](https://github.com/BearingMe/spotify-discord-bot/actions/workflows/build.yml/badge.svg)](https://github.com/BearingMe/spotify-discord-bot/actions/workflows/build.yml)
[![Release](https://img.shields.io/github/v/release/BearingMe/spotify-discord-bot)](https://github.com/BearingMe/spotify-discord-bot/releases/latest)

Play Spotify into a Discord voice channel, controlled from the Spotify app you already use.

The bot shows up in Spotify as a **Spotify Connect speaker**. Pick it like you would a TV or smart speaker, then run `/join` in Discord: whatever you play is streamed straight into your voice channel. Playlists, skip, seek and volume all stay in Spotify. No virtual audio cables, no desktop capture, no FFmpeg.

<p align="center">
  <img src="docs/images/control-panel.png" alt="Dashboard" width="400">
  &nbsp;
  <img src="docs/images/settings.png" alt="Settings" width="400">
</p>

## Features

- 🎧 **Spotify Connect receiver**: appears on your local network as a playback device.
- 🔊 **Direct audio streaming** into one Discord voice channel through Songbird.
- 🖥️ **Small desktop control panel** to start, stop and configure the bot, plus a `--headless` mode.
- 🔐 **Everything stored in Windows Credential Manager**: token, Spotify session and settings, encrypted for your Windows account. No config files.
- 👥 **Allow-list**: only the Discord user IDs you configure can control the bot.
- 📜 **Daily rotating log files** for troubleshooting.

## Requirements

- Windows 10/11 (x64)
- **Spotify Premium** (Spotify Connect requires it)
- A Discord bot application (free, see the [usage guide](docs/usage.md))
- The bot and your Spotify app on the **same local network**

## Usage

1. **Download** `voice-room-bot.exe` from the [latest release](https://github.com/BearingMe/spotify-discord-bot/releases/latest) and run it.
2. **Settings** tab: enter your Discord bot token and your Discord user ID, then **Save settings**.
3. **Dashboard** tab: click **Start bot** and allow it through the firewall on private networks.
4. In **Spotify**, pick **Discord Music Receiver** from the device list.
5. In **Discord**, join a voice channel, run `/join`, and press play in Spotify.

New to Discord bots? The [usage guide](docs/usage.md) walks through creating the bot, inviting it, and finding each ID.

## Commands

| Command   | What it does                                         |
|-----------|------------------------------------------------------|
| `/join`   | Join your voice channel and start streaming Spotify. |
| `/leave`  | Stop audio and leave the voice channel.              |
| `/status` | Show the Spotify and voice connection status.        |

Only allow-listed users can run commands. The bot serves one voice channel at a time.

## Configuration

Everything is set from the **Settings** tab; see the [usage guide](docs/usage.md#4-fill-in-settings) for what each field means. There are no config files or environment variables to manage. To run without the window, configure it once in the app, then start it with `--headless`.

### Where data is stored

- **Everything you configure** (Discord token, Spotify session, settings): Windows Credential Manager, under entries ending in `.VoiceRoomBot`. Credential Manager encrypts them for your Windows account, and they persist across restarts and updates.
- **Logs** (rotated daily, last 7 kept): `%APPDATA%\VoiceRoomBot\Logs`

## Troubleshooting

- **The receiver doesn't appear in Spotify**: make sure both devices are on the same network, and that VPNs, guest Wi-Fi isolation or the firewall aren't blocking mDNS.
- **The bot joins but is silent**: check that it has the *Speak* permission in that channel.
- **Slash commands don't show up**: global commands can take a while to appear; set a **Server ID** in Settings for instant registration.
- **Need to re-pair Spotify**: click **Forget** next to *Pairing* in Settings, restart the bot and select it again in Spotify.

## Building from source

Install [Rust](https://www.rust-lang.org/tools/install) (MSVC toolchain), [CMake](https://cmake.org/download/) and the Visual Studio C++ Build Tools (Opus is compiled from source), then run:

```powershell
cargo run --release              # desktop panel
cargo run --release -- --headless
cargo test
```

The exe is written to `target\release\voice-room-bot.exe`. Pushing a `v*` tag builds it in CI and publishes a GitHub release. See [`docs/architecture.md`](docs/architecture.md) for how the code is organized.

## Changelog

See [CHANGELOG.md](CHANGELOG.md) for what changed in each release.

## License

[MIT](LICENSE)

## Disclaimer

This project is not affiliated with Spotify or Discord. It relies on an unofficial Spotify Connect implementation ([librespot](https://github.com/librespot-org/librespot)), which may stop working if Spotify changes its service. It is meant for personal use on your own network. Make sure your use complies with Spotify's and Discord's terms of service.
