# Voice Room Bot

A Windows-compatible Discord voice bot written in Rust. It advertises an unofficial Spotify Connect receiver and can send its audio into one Discord voice channel.

## Commands

- `/join` — join your voice channel and route the Spotify Connect receiver into it.
- `/leave` — stop audio and disconnect from the current voice channel.
- `/status` — show Spotify authentication and voice connection status.
- `/pair` — authorize one Spotify credential transfer for 60 seconds.

## Windows setup

1. Install [Rust](https://www.rust-lang.org/tools/install) with the MSVC toolchain, [CMake](https://cmake.org/download/), and the Visual Studio C++ Build Tools. Songbird builds its Opus codec from source on Windows.
2. Create a Discord application and bot in the [Discord Developer Portal](https://discord.com/developers/applications). Copy its bot token.
3. Invite the bot to your server with the `bot` and `applications.commands` scopes, and grant it View Channels, Connect, and Speak permissions.
4. Run the app and open **Settings** to enter the Discord bot token and authorized Discord user IDs. Optionally set a guild ID and Spotify Connect device name there.
5. Alternatively, copy `.env.example` to `.env` for environment-based configuration, including headless use. Saved settings take precedence over matching environment variables.
6. Spotify Connect requires a Spotify Premium account.
7. From this folder, run:

   ```powershell
   cargo run --release
   ```

The small desktop control panel opens by default. Select **Start bot** to connect Discord and advertise the Spotify receiver; use **Stop bot** to shut both services down cleanly. Settings lets you update the Discord token (masked), authorized users, guild scope, and Spotify device name. Secret credentials are stored in Windows Credential Manager; non-secret settings are stored under `%APPDATA%\VoiceRoomBot`. Keep the Discord bot token private; do not commit `.env` or share the token.

To run without the desktop panel (for example, on a server), use:

```powershell
cargo run --release -- --headless
```

Press Ctrl+C to stop headless mode.

## Logs

The bot writes logs to the console and to plain-text files rotated daily. It keeps up to seven matching daily files; this limits file count, not total disk usage. Log files are stored at:

- Windows: `%LOCALAPPDATA%\VoiceRoomBot\Logs`
- macOS: `~/Library/Logs/VoiceRoomBot`
- Linux and other Unix systems: `$XDG_STATE_HOME/VoiceRoomBot/Logs`, or `~/.local/state/VoiceRoomBot/Logs` when `XDG_STATE_HOME` is unset

By default, the bot logs its own informational events and warnings from dependencies. Set `RUST_LOG` to adjust filtering, for example in PowerShell:

```powershell
$env:RUST_LOG = 'warn,voice_room_bot=debug'
cargo run --release
```

The application does not intentionally log Discord tokens or Spotify credentials. Avoid broad dependency `debug`/`trace` filters when handling logs that may contain sensitive service diagnostics.

## Spotify playback

1. Start the bot. The receiver is advertised on the local network as the configured `SPOTIFY_DEVICE_NAME` (default `Discord Music Receiver`).
2. From an authorized Discord account, run `/pair`, then select the receiver in Spotify within 60 seconds. Each authorization accepts only one credential transfer. Keep the phone and bot on the same LAN and allow the bot through Windows Firewall for private networks; discovery uses mDNS and the receiver also accepts local-network connections.
3. Run `/join` in the Discord server, then start or transfer Spotify playback to the receiver from the app. Use the app for playlist selection, pause, skip, seek, and volume.
4. Run `/leave` from the voice channel where the bot is connected to stop forwarding audio and disconnect.

Spotify Connect credentials are stored in the current Windows user's Credential Manager. New pairings and account changes are accepted only after an authorized `/pair` command; a failed new login does not replace a working session. The Settings panel can show or forget the saved pairing. The receiver's stable device ID is stored under `%APPDATA%\VoiceRoomBot\Spotify`. Spotify Connect is unofficial, depends on Spotify's service behavior, and may stop working if Spotify changes that service. Ensure your use complies with applicable service terms and music-streaming rights.

## Build a standalone executable

```powershell
cargo build --release
```

The executable is `target\release\voice-room-bot.exe`. Keep `.env` alongside it only if relying on environment-based configuration. Spotify device authorization is performed in the Spotify app; desktop audio capture, virtual cables, and FFmpeg are not used.

## Notes

- Required Discord gateway intents: Guilds and Guild Voice States (both are enabled in the app).
- Only IDs listed in `BOT_CONTROL_USER_IDS` can invoke commands. A controller must be in the bot's current voice channel to leave it, and the bot serves one voice channel across all servers at a time.
- Spotify Connect discovery is local-network based. VPNs, guest Wi-Fi isolation, or restrictive firewalls can prevent the phone from seeing the receiver.
