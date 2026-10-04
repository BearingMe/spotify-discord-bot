use std::future::Future;

use tokio::{sync::watch, task::JoinHandle};

/// Poll a future until it completes or a shutdown signal is received.
pub(super) async fn future_or_shutdown<T>(
    future: impl Future<Output = T>,
    shutdown: &mut watch::Receiver<bool>,
) -> Option<T> {
    tokio::pin!(future);
    loop {
        if *shutdown.borrow() {
            return None;
        }
        tokio::select! {
            result = &mut future => return Some(result),
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow_and_update() {
                    return None;
                }
            }
        }
    }
}

/// Await the task when present, or remain pending when no task is active.
pub(super) async fn wait_for_optional_task(
    task: &mut Option<JoinHandle<()>>,
) -> std::result::Result<(), tokio::task::JoinError> {
    match task.as_mut() {
        Some(task) => task.await,
        None => std::future::pending().await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn returns_completed_future_value() {
        let (_sender, mut shutdown) = watch::channel(false);
        assert_eq!(
            future_or_shutdown(async { 42 }, &mut shutdown).await,
            Some(42)
        );
    }

    #[tokio::test]
    async fn skips_future_after_shutdown() {
        let (_sender, mut shutdown) = watch::channel(true);
        let result = future_or_shutdown(std::future::pending::<()>(), &mut shutdown).await;
        assert_eq!(result, None);
    }
}
