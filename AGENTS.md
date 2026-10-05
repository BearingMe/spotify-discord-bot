# AGENTS.md

## Project

Rust 2024 Discord voice bot with an egui desktop controller and a Spotify Connect audio provider. See [architecture](docs/architecture.md), [Rust/egui styleguides](docs/styleguides/), and [testing guidance](docs/testing.md).

## Stack

- Cargo binary crate; Tokio async runtime.
- egui/eframe desktop UI, Serenity/Songbird Discord integration, librespot Spotify integration.
- `thiserror` for typed errors; `anyhow` for application orchestration.

## Commands

```sh
# Run desktop UI or headless mode
cargo run
cargo run -- --headless

# Build and validate
cargo build --release
cargo fmt --check
cargo check --locked
cargo test --locked
cargo test --locked -p librespot-discovery --lib
rustfmt --edition 2024 --config skip_children=true --check vendor/librespot-discovery/src/lib.rs vendor/librespot-discovery/src/server.rs
git diff --check
```

## Rules

- Keep module ownership and dependency direction consistent with `docs/architecture.md`.
- Never log or expose Discord tokens, Spotify credentials, or interaction tokens. Use the platform credential boundary for secrets.
- Keep local Spotify discovery protocol/listener changes inside `vendor/librespot-discovery`; read its README and verify upstream changes before updating the vendored source.
- Do not edit generated `target/` output or commit `.env` files, credentials, or other secrets. Update `Cargo.lock` through Cargo when dependency resolution changes.
- Do not disable tests or weaken assertions to make a validation command pass.

## Completion checks

Run formatting, locked check, both test commands, vendored-source formatting, and `git diff --check` for code changes. Review the final diff and ensure no unrelated files or secrets are included.
