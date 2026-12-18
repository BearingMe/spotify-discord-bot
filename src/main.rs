mod adapters;
mod application;
mod modules;
mod platform;

/// Start the application.
fn main() -> anyhow::Result<()> {
    application::entry()
}
