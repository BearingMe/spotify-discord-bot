# Rust Style Guide

Sources: [Rust API Guidelines](https://rust-lang.github.io/api-guidelines/), [Rust error handling](https://doc.rust-lang.org/std/error/index.html), and [Tokio task and synchronization documentation](https://docs.rs/tokio/latest/tokio/).

## Naming and visibility

- Follow Rust casing: `snake_case` for modules, functions, methods, and values; `UpperCamelCase` for types, traits, and enum variants; `SCREAMING_SNAKE_CASE` for constants.
- Prefer narrow visibility (`private` by default, then `pub(super)`/`pub(crate)` where needed). Avoid expanding a module's public surface without a caller that needs it.
- Use conventional conversion names: `as_` for cheap borrowed views, `to_` for conversions that may allocate, and `into_` when consuming the value.

## Error handling

- Use `thiserror` for domain and adapter error enums; retain underlying causes with `#[source]` or `#[from]`.
- Use `anyhow::Result` and `.context(...)` for application orchestration where errors are propagated across tasks or startup/shutdown flows.
- Keep errors typed while crossing internal boundaries. Convert them to strings at user-feedback or logging boundaries, not earlier.
- Prefer `?` and explicit recovery for expected runtime failures. Reserve `unwrap`/`expect` for tests or invariants that cannot fail by construction.

## Async and shared state

- Use Tokio tasks for concurrent long-running adapters and communicate with the existing channel contracts (`mpsc` for events/commands, `watch` for current state and shutdown).
- Select on shutdown signals alongside long waits so adapters can stop promptly; coordinate task completion instead of detaching work that owns application state.
- Do not perform blocking work on a Tokio worker. Use an existing dedicated thread or an appropriate blocking-task boundary when an operation is synchronous and potentially slow.
- Keep async trait contracts object-safe using the repository's boxed-future pattern when a trait object is required; use ordinary `async fn` for concrete implementations.
- Avoid holding synchronous locks across `.await`; keep lock scopes short and synchronous.

## Idioms

- Prefer explicit enums and newtypes for state with a finite meaning instead of encoding it in loosely related strings or booleans.
- Borrow when a value is only inspected; clone when ownership must cross a task or outlive the current scope, and make that ownership transfer visible.
- Give every function and method outside `#[cfg(test)]` a one- or two-line `///` comment saying what it does, in plain words. Skip `# Examples`/`# Arguments` sections and don't just restate the name.
- Document public contracts and non-obvious invariants with rustdoc/comments; do not repeat implementation details that are clear from the code.
- Let `rustfmt` define layout; do not add competing manual formatting rules.
