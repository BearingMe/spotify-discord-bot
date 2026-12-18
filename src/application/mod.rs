use std::{sync::Arc, time::Duration};

use anyhow::{Context as _, Result};
use tokio::sync::{mpsc, watch};
use tracing::{error, info, warn};

use crate::{
    adapters::{
        discord::{self, DiscordConnectionState, DiscordEvent},
        spotify::SpotifyProvider,
    },
    modules::{
        audio::{AudioBridge, AudioProvider, ProviderEvent},
        storage::Storage,
    },
};

pub mod config;
mod headless;
pub mod status;
pub mod ui;

use self::{config::AppConfig, status::StatusReporter};

/// Initialize logging and start headless or GUI mode based on the arguments.
pub fn entry() -> Result<()> {
    // Logging is not up yet, so a settings read failure here just means default levels.
    let log_filter = Storage::open()
        .map(|storage| config::LogLevel::load(&storage))
        .unwrap_or_default()
        .filter_spec();
    let logging_guard = crate::platform::initialize(&log_filter);
    let headless = crate::platform::environment::has_argument("--headless");
    info!(
        version = env!("CARGO_PKG_VERSION"),
        mode = if headless { "headless" } else { "gui" },
        process_id = std::process::id(),
        log_directory = ?logging_guard.log_directory(),
        "Starting Voice Room Bot"
    );

    let result = if headless {
        headless::run()
    } else {
        ui::launch()
    };
    if let Err(error) = &result {
        error!(error = %format!("{error:#}"), "Application exited with an error");
    }
    result
}

/// Run the bot until Discord stops or shutdown is requested, then report status.
pub async fn run(
    storage: Storage,
    mut shutdown: watch::Receiver<bool>,
    reporter: StatusReporter,
) -> Result<()> {
    reporter.set_phase("Starting");
    reporter.set_error(None);
    reporter.set_discord("Connecting");
    reporter.set_provider("Starting");
    reporter.set_voice("Not connected");
    if *shutdown.borrow() {
        reporter.set_phase("Stopped");
        reporter.set_discord("Offline");
        reporter.set_provider("Stopped");
        reporter.event("Bot stopped");
        return Ok(());
    }

    let config = match AppConfig::load(&storage) {
        Ok(config) => config,
        Err(error) => {
            let error = anyhow::Error::new(error);
            reporter.set_phase("Error");
            reporter.set_error(Some(format!("{error:#}")));
            reporter.event(format!("Configuration error: {error:#}"));
            return Err(error);
        }
    };

    let audio_bridge = Arc::new(AudioBridge::new());
    let provider: Arc<dyn AudioProvider> =
        Arc::new(SpotifyProvider::new(config.spotify_device_name, storage));

    let (provider_event_sender, provider_event_receiver) = mpsc::unbounded_channel();
    let (discord_event_sender, discord_event_receiver) = mpsc::unbounded_channel();
    let (discontinuity_sender, discontinuity_receiver) = watch::channel(0_u64);
    let (provider_shutdown_sender, provider_shutdown_receiver) = watch::channel(false);
    let (forwarder_stop_sender, forwarder_stop_receiver) = watch::channel(false);

    let provider_forwarder = tokio::spawn(forward_provider_events(
        provider_event_receiver,
        discontinuity_sender,
        reporter.clone(),
        forwarder_stop_receiver.clone(),
    ));
    let discord_forwarder = tokio::spawn(forward_discord_events(
        discord_event_receiver,
        reporter.clone(),
        forwarder_stop_receiver,
    ));

    let provider_task = tokio::spawn(run_provider(
        provider.clone(),
        audio_bridge.clone(),
        provider_event_sender.clone(),
        provider_shutdown_receiver,
        reporter.clone(),
    ));
    drop(provider_event_sender);

    let mut discord_task = tokio::spawn(discord::run(
        config.discord,
        audio_bridge,
        provider.clone(),
        shutdown.clone(),
        discontinuity_receiver,
        discord_event_sender,
    ));

    let mut status_tick = tokio::time::interval(Duration::from_millis(500));
    let mut result = loop {
        tokio::select! {
            result = &mut discord_task => {
                break match result {
                    Ok(result) => result.context("Discord integration task failed"),
                    Err(error) => Err(task_join_error("Discord integration task failed", error)),
                };
            }
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow_and_update() {
                    reporter.set_phase("Stopping");
                    break stop_provider_and_wait_for_discord(
                        &provider_shutdown_sender,
                        discord_task,
                    ).await;
                }
            }
            _ = status_tick.tick() => {
                reporter.set_provider(if provider.is_connected() {
                    "Connected"
                } else {
                    "Waiting for app"
                });
            }
        }
    };

    provider_shutdown_sender.send_replace(true);
    if let Err(error) = provider_task.await {
        let error = task_join_error("audio provider task failed", error);
        if result.is_ok() {
            result = Err(error);
        } else {
            warn!(error = %format!("{error:#}"), "Audio provider task failed during shutdown");
        }
    }

    forwarder_stop_sender.send_replace(true);
    if let Err(error) = provider_forwarder.await {
        warn!(error = %crate::platform::format_error_chain(&error), "Provider event forwarder failed");
    }
    if let Err(error) = discord_forwarder.await {
        warn!(error = %crate::platform::format_error_chain(&error), "Discord event forwarder failed");
    }

    reporter.set_discord("Offline");
    reporter.set_provider("Stopped");
    reporter.set_voice("Not connected");
    match result {
        Ok(()) => {
            reporter.set_phase("Stopped");
            reporter.set_error(None);
            reporter.event("Bot stopped");
            Ok(())
        }
        Err(error) => {
            reporter.set_phase("Error");
            reporter.set_error(Some(format!("{error:#}")));
            reporter.event(format!("Bot error: {error:#}"));
            Err(error)
        }
    }
}

/// Signal the audio provider to stop and wait for the Discord task to finish.
async fn stop_provider_and_wait_for_discord(
    provider_shutdown: &watch::Sender<bool>,
    discord_task: tokio::task::JoinHandle<Result<()>>,
) -> Result<()> {
    provider_shutdown.send_replace(true);
    match discord_task.await {
        Ok(result) => result.context("Discord integration task failed"),
        Err(error) => Err(task_join_error("Discord integration task failed", error)),
    }
}

/// Wrap a failed task join in an error with the given context.
fn task_join_error(context: &'static str, error: tokio::task::JoinError) -> anyhow::Error {
    anyhow::Error::new(error).context(context)
}

/// Run the audio provider, restarting it after errors until shutdown.
async fn run_provider(
    provider: Arc<dyn AudioProvider>,
    audio_bridge: Arc<AudioBridge>,
    events: mpsc::UnboundedSender<ProviderEvent>,
    mut shutdown: watch::Receiver<bool>,
    reporter: StatusReporter,
) {
    loop {
        if *shutdown.borrow() {
            break;
        }
        if let Err(error) = provider
            .start(audio_bridge.clone(), events.clone(), &mut shutdown)
            .await
        {
            if *shutdown.borrow() {
                break;
            }
            let provider_name = provider.name();
            error!(error = %format!("{error:#}"), provider = provider_name, "Audio provider stopped; retrying in 10 seconds");
            reporter.event(format!("{provider_name} retrying: {error:#}"));
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(10)) => {},
                changed = shutdown.changed() => {
                    if changed.is_err() || *shutdown.borrow_and_update() {
                        break;
                    }
                }
            }
        }
    }
}

/// Forward provider activity to the status reporter and track playback discontinuities.
async fn forward_provider_events(
    mut events: mpsc::UnboundedReceiver<ProviderEvent>,
    discontinuities: watch::Sender<u64>,
    reporter: StatusReporter,
    mut stop: watch::Receiver<bool>,
) {
    let mut generation = *discontinuities.borrow();
    loop {
        tokio::select! {
            event = events.recv() => match event {
                Some(ProviderEvent::Activity(message)) => reporter.event(message),
                Some(ProviderEvent::PlaybackDiscontinuity) => {
                    generation = generation.wrapping_add(1);
                    discontinuities.send_replace(generation);
                }
                None => return,
            },
            changed = stop.changed() => {
                if changed.is_err() || *stop.borrow_and_update() {
                    return;
                }
            }
        }
    }
}

/// Forward Discord connection, activity, voice and error events to the status reporter.
async fn forward_discord_events(
    mut events: mpsc::UnboundedReceiver<DiscordEvent>,
    reporter: StatusReporter,
    mut stop: watch::Receiver<bool>,
) {
    loop {
        tokio::select! {
            event = events.recv() => match event {
                Some(DiscordEvent::Connection(state)) => {
                    reporter.set_discord(match state {
                        DiscordConnectionState::Connecting => "Connecting",
                        DiscordConnectionState::Connected => "Connected",
                        DiscordConnectionState::Offline => "Offline",
                        DiscordConnectionState::Reconnecting => "Reconnecting",
                    });
                    if state == DiscordConnectionState::Connected {
                        reporter.set_phase("Running");
                    }
                }
                Some(DiscordEvent::Activity(message)) => reporter.event(message),
                Some(DiscordEvent::Voice(state)) => reporter.set_voice(state),
                Some(DiscordEvent::Error(error)) => {
                    reporter.set_error(Some(error.clone()));
                    reporter.event(error);
                }
                None => return,
            },
            changed = stop.changed() => {
                if changed.is_err() || *stop.borrow_and_update() {
                    return;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn task_join_context_retains_the_join_error_as_source() {
        let task = tokio::spawn(std::future::pending::<()>());
        task.abort();
        let error = task_join_error("worker failed", task.await.unwrap_err());

        assert_eq!(error.to_string(), "worker failed");
        assert_eq!(error.chain().count(), 2);
    }

    #[tokio::test]
    async fn provider_shutdown_precedes_discord_completion() {
        let (provider_shutdown, mut provider_receiver) = watch::channel(false);
        let (finish_discord, discord_finished) = tokio::sync::oneshot::channel();
        let discord_task = tokio::spawn(async move {
            discord_finished.await.unwrap();
            Ok(())
        });
        let stopping = tokio::spawn(async move {
            stop_provider_and_wait_for_discord(&provider_shutdown, discord_task).await
        });

        tokio::time::timeout(Duration::from_secs(1), provider_receiver.changed())
            .await
            .unwrap()
            .unwrap();
        assert!(*provider_receiver.borrow_and_update());
        assert!(!stopping.is_finished());
        finish_discord.send(()).unwrap();
        stopping.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn provider_events_are_forwarded_before_discord_is_ready() {
        let (status_sender, mut status_receiver) = watch::channel(status::AppStatus::default());
        let reporter = StatusReporter::new(status_sender);
        status_receiver.borrow_and_update();

        let (event_sender, event_receiver) = mpsc::unbounded_channel();
        let (discontinuity_sender, mut discontinuity_receiver) = watch::channel(0);
        let (stop_sender, stop_receiver) = watch::channel(false);
        let task = tokio::spawn(forward_provider_events(
            event_receiver,
            discontinuity_sender,
            reporter,
            stop_receiver,
        ));

        event_sender
            .send(ProviderEvent::Activity("early provider event".to_owned()))
            .unwrap();
        tokio::time::timeout(Duration::from_secs(1), status_receiver.changed())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            status_receiver
                .borrow_and_update()
                .activity
                .back()
                .map(String::as_str),
            Some("early provider event")
        );

        for _ in 0..3 {
            event_sender
                .send(ProviderEvent::PlaybackDiscontinuity)
                .unwrap();
        }
        tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                discontinuity_receiver.changed().await.unwrap();
                if *discontinuity_receiver.borrow_and_update() == 3 {
                    break;
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(*discontinuity_receiver.borrow_and_update(), 3);

        event_sender
            .send(ProviderEvent::Activity("activity after seek".to_owned()))
            .unwrap();
        tokio::time::timeout(Duration::from_secs(1), status_receiver.changed())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            status_receiver
                .borrow_and_update()
                .activity
                .back()
                .map(String::as_str),
            Some("activity after seek")
        );

        stop_sender.send_replace(true);
        task.await.unwrap();
    }
}
