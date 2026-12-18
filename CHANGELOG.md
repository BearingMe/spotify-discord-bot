# Changelog

All notable changes to this project are documented here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow [Semantic Versioning](https://semver.org/).

## [1.1.0] - 2026-12-18

### Added

- **Settings tab**: settings now have their own page, grouped into Discord, Spotify and Logging, with a single Save button.
- **Log level dropdown** (error, warn, info, debug, trace). It applies after restarting the app.
- **Usage guide** ([`docs/usage.md`](docs/usage.md)): creating the Discord bot, inviting it, and finding each ID.
- Screenshots of the Dashboard and Settings pages in the README.

### Changed

- **All configuration is stored in Windows Credential Manager**: the bot token, the Spotify session, and the other settings (user IDs, server ID, device name, log level, Spotify device ID). There are no config files anymore.
- Log files moved to `%APPDATA%\VoiceRoomBot\Logs`.
- The Spotify Connect device name is limited to 100 characters.
- Shorter README with a brief Usage section; detailed setup moved to the usage guide.

### Removed

- `.env` files and environment-variable configuration (`DISCORD_TOKEN`, `BOT_CONTROL_USER_IDS`, `DISCORD_GUILD_ID`, `SPOTIFY_DEVICE_NAME`, `RUST_LOG`). Configure the bot in the app; headless mode uses the same saved settings.

### Upgrading from 1.0.0

Settings saved in a 1.0.0 `settings.json` or `.env` are **not** imported. Open the **Settings** tab once, re-enter the bot token and your user ID, and click **Save settings**. Spotify may show the receiver as a new device the first time. Log files left in `%LOCALAPPDATA%\VoiceRoomBot\Logs` and the `%APPDATA%\VoiceRoomBot\settings.json` and `Spotify` folder can be deleted.

## [1.0.0] - 2026-12-18

First public release.

### Added

- Spotify Connect receiver that streams into a Discord voice channel, with `/join`, `/leave` and `/status` commands.
- Desktop control panel and `--headless` mode.
- Discord token and Spotify session stored in Windows Credential Manager.
- Allow-list of Discord users who can control the bot.
- Daily rotating log files.
- GitHub Actions build of the Windows exe; `v*` tags publish a GitHub release.
- MIT license.

### Removed

- The `/pair` command and the patched `librespot-discovery` copy. The bot is meant for use on your own local network, where any Spotify app can pair with it.

[1.1.0]: https://github.com/BearingMe/spotify-discord-bot/compare/v1.0.0...v1.1.0
[1.0.0]: https://github.com/BearingMe/spotify-discord-bot/releases/tag/v1.0.0
