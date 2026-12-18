use anyhow::{Context as _, Result};
use tokio::sync::watch;

use super::status::{AppStatus, StatusReporter};

/// Run the bot without a window, stopping on Ctrl+C.
pub(super) fn run() -> Result<()> {
    let storage = crate::modules::storage::Storage::open()?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("could not start the Tokio runtime")?;

    runtime.block_on(async {
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let (status_tx, _status_rx) = watch::channel(AppStatus::default());
        let reporter = StatusReporter::new(status_tx);
        let application = super::run(storage, shutdown_rx, reporter);
        tokio::pin!(application);

        tokio::select! {
            result = &mut application => result,
            signal = tokio::signal::ctrl_c() => {
                signal.context("could not listen for Ctrl+C")?;
                shutdown_tx.send_replace(true);
                application.await
            }
        }
    })
}
