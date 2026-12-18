# Architecture

## System shape

This is a single Rust binary organized as a modular monolith. `application` composes the runtime and its GUI/headless entry points; Tokio tasks coordinate the Discord adapter, Spotify adapter, and shared modules through channels, watch signals, and audio contracts.

## Modules and ownership

- `src/main.rs` — delegates process startup to `application::entry`; keep application behavior out of `main`.
- `src/application/` — composition root, configuration, status reporting, lifecycle/shutdown orchestration, UI, and headless mode. It owns wiring between adapters and shared modules.
- `src/adapters/discord/` — Discord gateway, slash commands, voice connection, and conversion between Discord/Songbird audio and the shared audio interface.
- `src/adapters/spotify/` — Spotify Connect discovery, pairing, credentials, player/session lifecycle, and conversion of Spotify audio into the shared audio interface.
- `src/modules/audio/` — provider contract and provider-neutral audio bridge/reader. It must not depend on Discord, Spotify, Songbird, or librespot.
- `src/modules/storage/` — the single persistence layer: secrets and the JSON settings document, all kept in the OS credential store through the platform credential boundary. The application has no config files or environment-variable configuration.
- `src/platform/` — operating-system paths, command-line arguments, secure credential storage, and logging. It must not depend on application adapters.

## Dependency rules

- `main` may enter the application, but lower-level modules must not depend on `main`.
- `application` is the composition layer and may depend on adapters, modules, and platform services.
- Adapters may depend on shared module contracts and required platform facilities, but the Discord and Spotify adapters must not depend on each other.
- Shared modules must remain provider-neutral: audio behavior belongs behind `AudioProvider`/`AudioBridge`, not in Discord or Spotify-specific code.
- Storage may use platform credential primitives; production platform code must not depend on storage or application types. Focused `#[cfg(test)]` modules may reference higher-level types when verifying cross-layer behavior.

## Data flow

`application::run` loads configuration, creates the shared audio bridge and provider, then starts the provider and Discord tasks. Spotify supplies decoded PCM through the bridge; Discord/Songbird reads it and sends it to the joined voice channel. Adapter events return to the application over channels and update status. Shutdown is coordinated by the application.

## External boundaries

- Discord gateway and interactions are owned by `adapters/discord`.
- Spotify Connect discovery and playback sessions are owned by `adapters/spotify`, using upstream `librespot-discovery`.
- Operating-system secure credentials and application data/log paths are owned by `platform`.
- Settings serialization and application-level storage behavior are owned by `modules/storage`.
