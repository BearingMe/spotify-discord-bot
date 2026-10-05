# Testing

## Stack

- Language/runtime: Rust 2024 edition.
- Unit and integration: Rust's built-in test harness (`#[test]`), `rstest` for fixtures and parameterized cases, and `#[tokio::test]` for async behavior.
- Dedicated end-to-end framework: none currently.
- Test commands are maintained in the root `AGENTS.md`.

## Test scope

- Keep focused unit tests in `#[cfg(test)] mod tests` beside the implementation. Test observable behavior, boundary values, error variants/source chains, and state transitions.
- Use async tests for Tokio task/channel/shutdown behavior. Assert ordering and outcomes through channels or watch state rather than depending on scheduler timing.
- Use isolated temporary directories for filesystem and settings behavior. Test real serialization and file operations there; do not use a developer's home directory or stored credentials.
- Add a local integration-style test when a real boundary matters, such as exercising the discovery HTTP listener over loopback. Do not require Discord/Spotify accounts or external network services for automated tests.
- There is no `tests/` integration-test directory or GUI e2e harness today. Keep tests in the owning module unless a public crate boundary or separate process behavior needs exercising.

## Test conventions

- Name tests for the condition and expected behavior, such as `unauthorized_pairing_is_rejected_before_payload_parsing`.
- Use `rstest` when a fixture is reused or a set of input cases should be reported as independent tests. Keep simple setup local rather than creating a fixture for one trivial value.
- Prefer real in-memory channels and small test implementations of local traits over a mocking framework; no general-purpose mock framework is configured.
- Use explicit assertions for returned values and typed failures. Test error sources when preserving a cause is part of the contract.
- Put bounded timeouts around async tests that wait for events so a regression fails rather than hanging the suite. Avoid arbitrary sleeps as synchronization.
- Tests may use `unwrap`/`expect` for setup and assertions; production error-handling rules are in `docs/styleguides/rust.md`.

## What not to test

- Do not unit-test Tokio, egui, Discord, Songbird, librespot, or serialization-library internals; test this application's contracts at the relevant boundary.
- Do not duplicate the same behavior test at unit, local integration, and GUI levels without a distinct risk each layer covers.
- Do not use live service credentials, real Discord/Spotify APIs, or external network availability as test prerequisites.

## Flakiness and coverage

- No retry/quarantine policy or enforced coverage percentage is configured. Fix nondeterministic tests at their source rather than masking them with retries or sleeps.
- When behavior depends on timing, prefer controllable signals and bounded waits. Tokio's paused-time support requires an additional feature that this repository does not currently enable; do not assume it is available.
