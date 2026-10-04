mod adapters;
mod application;
mod modules;
mod platform;

fn main() -> anyhow::Result<()> {
    application::entry()
}
