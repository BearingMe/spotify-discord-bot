# egui Style Guide

Source: [official egui README](https://github.com/emilk/egui) and the [eframe `App` API](https://docs.rs/eframe/latest/eframe/trait.App.html).

## Immediate-mode UI

- Describe the currently visible UI during each `eframe::App::update` call. Keep durable application state in the app/controller model, not in widget handles or retained callbacks.
- Use `Response::clicked()` and related responses inline with the widget that produces them. Keep action handling close to the control so state checks and effects are easy to follow.
- Compose layouts with egui containers and scoped closures (`CentralPanel`, panels, `ScrollArea`, `horizontal`, `columns`, and collapsing sections) rather than building a separate retained widget tree.
- Extract a helper when a display element is reused or has meaningful layout logic; keep one-off labels and controls inline.

## State and application actions

- Treat `update` as rendering and input handling. Read the latest shared status snapshot and derive displayed state from it rather than keeping a second copy that can drift.
- Send longer-lived bot actions through the existing controller command channel. Do not start network sessions or take ownership of bot lifecycle tasks directly from a widget handler.
- Disable controls when the current application phase makes an action invalid, following the existing `add_enabled` pattern.
- Use `Context::request_repaint_after` for periodic status refresh; request immediate/continuous repaint only when the UI has a concrete need for it.
- Keep sensitive values masked in text inputs and clear secret input state after successful storage, following the Discord token settings flow.

## Anti-patterns

- Do not block a frame waiting for network, audio, or long-running task completion; communicate with the background controller and render its reported status.
- Do not retain `Ui`, `Response`, or other frame-scoped values for use in a later frame.
- Do not persist transient UI state as application settings unless it is intentionally part of the product configuration.
