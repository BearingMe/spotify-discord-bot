mod bot;
mod config;
mod discord_audio;
mod libs;
mod spotify;
mod spotify_sink;
mod ui;

use anyhow::{Context as _, Result};
use bot::{BotStatus, StatusReporter};
use config::Config;
use tokio::sync::watch;
use tracing_subscriber::EnvFilter;

fn main() -> Result<()> {
    dotenvy::dotenv().ok();
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    if std::env::args().any(|arg| arg == "--headless") {
        run_headless()
    } else {
        ui::launch()
    }
}

fn run_headless() -> Result<()> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("could not start the Tokio runtime")?;

    runtime.block_on(async {
        let config = Config::load()?;
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let (status_tx, _status_rx) = watch::channel(BotStatus::default());
        let reporter = StatusReporter::new(status_tx);
        let bot = bot::run(config, shutdown_rx, reporter);
        tokio::pin!(bot);

        tokio::select! {
            result = &mut bot => result,
            signal = tokio::signal::ctrl_c() => {
                signal.context("could not listen for Ctrl+C")?;
                shutdown_tx.send_replace(true);
                bot.await
            }
        }
    })
}
