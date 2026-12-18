use std::{
    io::{self, IsTerminal, Write},
    path::{Path, PathBuf},
};

use anyhow::Context as _;
use tracing_appender::{
    non_blocking::{ErrorCounter, NonBlockingBuilder, WorkerGuard},
    rolling::{RollingFileAppender, Rotation},
};
use tracing_subscriber::{EnvFilter, fmt, layer::SubscriberExt, util::SubscriberInitExt};

use super::paths;

const LOG_FILE_PREFIX: &str = "voice-room-bot-log";
const LOG_FILE_SUFFIX: &str = "log";
const MAX_LOG_FILES: usize = 7;
const BUFFERED_LINES_LIMIT: usize = 8_192;

pub(crate) struct LoggingGuard {
    _worker: Option<WorkerGuard>,
    error_counter: Option<ErrorCounter>,
    log_directory: Option<PathBuf>,
}

impl LoggingGuard {
    /// Return the directory log files are written to, if file logging is active.
    pub(crate) fn log_directory(&self) -> Option<&Path> {
        self.log_directory.as_deref()
    }
}

impl Drop for LoggingGuard {
    /// Report how many log lines were dropped when the guard is released.
    fn drop(&mut self) {
        let Some(counter) = &self.error_counter else {
            return;
        };
        let dropped_lines = counter.dropped_lines();
        if dropped_lines > 0 {
            let _ = writeln!(
                io::stderr().lock(),
                "Warning: {dropped_lines} log lines were dropped because the logging queue was full"
            );
        }
    }
}

/// Set up console and file logging and return a guard that keeps it alive.
pub(crate) fn initialize() -> LoggingGuard {
    dotenvy::dotenv().ok();
    let filter = configured_filter();
    let console_layer = fmt::layer()
        .with_writer(io::stderr)
        .with_ansi(io::stderr().is_terminal());

    let file_setup = paths::log_dir()
        .map_err(anyhow::Error::new)
        .and_then(|directory| {
            build_file_appender(&directory).map(|appender| (directory, appender))
        });
    let (file_layer, worker, error_counter, log_directory) = match file_setup {
        Ok((directory, appender)) => {
            let (writer, worker) = NonBlockingBuilder::default()
                .buffered_lines_limit(BUFFERED_LINES_LIMIT)
                .lossy(true)
                .finish(appender);
            let error_counter = writer.error_counter();
            let layer = fmt::layer().with_writer(writer).with_ansi(false);
            (
                Some(layer),
                Some(worker),
                Some(error_counter),
                Some(directory),
            )
        }
        Err(error) => {
            eprintln!("File logging unavailable ({error:#}); continuing with console logging");
            (None, None, None, None)
        }
    };

    let subscriber = tracing_subscriber::registry()
        .with(filter)
        .with(console_layer)
        .with(file_layer);
    if let Err(error) = subscriber.try_init() {
        eprintln!("Could not initialize the tracing subscriber: {error}");
    }

    LoggingGuard {
        _worker: worker,
        error_counter,
        log_directory,
    }
}

/// Join an error and all its sources into one message.
pub(crate) fn format_error_chain(error: &(dyn std::error::Error + 'static)) -> String {
    let mut message = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        message.push_str(": ");
        message.push_str(&cause.to_string());
        source = cause.source();
    }
    message
}

/// Build the log filter from RUST_LOG, or the defaults.
fn configured_filter() -> EnvFilter {
    match std::env::var("RUST_LOG") {
        Ok(specification) => filter_from_spec(Some(&specification)),
        Err(std::env::VarError::NotPresent) => filter_from_spec(None),
        Err(std::env::VarError::NotUnicode(_)) => {
            eprintln!("Invalid RUST_LOG filter; using the default logging levels");
            default_filter()
        }
    }
}

/// Build a log filter from a spec, adding the sensitive-target block.
fn filter_from_spec(specification: Option<&str>) -> EnvFilter {
    let filter = match specification {
        Some(specification) => match EnvFilter::try_new(specification) {
            Ok(filter) => filter,
            Err(_) => {
                eprintln!("Invalid RUST_LOG filter; using the default logging levels");
                default_filter()
            }
        },
        None => default_filter(),
    };
    // librespot's login5 trace event prints its access token with Debug.
    filter.add_directive(
        "librespot_core::login5=off"
            .parse()
            .expect("the sensitive-target filter directive is valid"),
    )
}

/// Return the default log levels for the app and dependencies.
fn default_filter() -> EnvFilter {
    // Keep this application informative while making dependency logs opt-in.
    EnvFilter::new("warn,voice_room_bot=info")
}

/// Create the log directory and a daily rolling file appender.
fn build_file_appender(directory: &Path) -> anyhow::Result<RollingFileAppender> {
    std::fs::create_dir_all(directory)
        .with_context(|| format!("could not create logging directory {}", directory.display()))?;
    RollingFileAppender::builder()
        .rotation(Rotation::DAILY)
        .filename_prefix(LOG_FILE_PREFIX)
        .filename_suffix(LOG_FILE_SUFFIX)
        .max_log_files(MAX_LOG_FILES)
        .build(directory)
        .context("could not initialize the rolling log file")
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
    };

    use super::*;
    use tempfile::TempDir;
    use tracing::{Event, Subscriber};
    use tracing_subscriber::{Layer, layer::Context};

    struct TargetCapture {
        secret_target_seen: Arc<AtomicBool>,
        safe_target_seen: Arc<AtomicBool>,
    }

    impl<S: Subscriber> Layer<S> for TargetCapture {
        fn on_event(&self, event: &Event<'_>, _context: Context<'_, S>) {
            match event.metadata().target() {
                "librespot_core::login5" => self.secret_target_seen.store(true, Ordering::Relaxed),
                "safe_target" => self.safe_target_seen.store(true, Ordering::Relaxed),
                _ => {}
            }
        }
    }

    fn log_contents(directory: &Path) -> String {
        let log_path = fs::read_dir(directory)
            .unwrap()
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .find(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with(LOG_FILE_PREFIX) && name.ends_with(".log"))
            })
            .expect("rolling appender creates a log file");
        fs::read_to_string(log_path).unwrap()
    }

    #[test]
    fn file_output_is_plain_text_filtered_and_flushed_when_the_guard_drops() {
        let directory = TempDir::new().unwrap();
        let appender = build_file_appender(directory.path()).unwrap();
        let (writer, worker) = NonBlockingBuilder::default()
            .buffered_lines_limit(128)
            .finish(appender);
        let subscriber = tracing_subscriber::registry()
            .with(EnvFilter::new("warn,voice_room_bot=info"))
            .with(fmt::layer().with_writer(writer).with_ansi(false));

        tracing::subscriber::with_default(subscriber, || {
            tracing::info!(target: "voice_room_bot::test", "application info marker");
            tracing::debug!(target: "voice_room_bot::test", "application debug marker");
            tracing::info!(target: "serenity", "dependency info marker");
            tracing::warn!(target: "serenity", "dependency warning marker");
        });
        drop(worker);

        let contents = log_contents(directory.path());
        assert!(contents.contains("application info marker"));
        assert!(!contents.contains("application debug marker"));
        assert!(!contents.contains("dependency info marker"));
        assert!(contents.contains("dependency warning marker"));
        assert!(!contents.contains('\u{1b}'));
    }

    #[test]
    fn invalid_filter_falls_back_to_application_info_and_dependency_warnings() {
        assert_eq!(
            filter_from_spec(Some("voice_room_bot=not-a-level")).to_string(),
            filter_from_spec(None).to_string()
        );
        assert!(
            filter_from_spec(None)
                .to_string()
                .contains("librespot_core::login5=off")
        );
    }

    #[test]
    fn sensitive_librespot_login_target_stays_disabled_with_trace_filter() {
        let secret_target_seen = Arc::new(AtomicBool::new(false));
        let safe_target_seen = Arc::new(AtomicBool::new(false));
        let subscriber = tracing_subscriber::registry()
            .with(filter_from_spec(Some("trace")))
            .with(TargetCapture {
                secret_target_seen: secret_target_seen.clone(),
                safe_target_seen: safe_target_seen.clone(),
            });

        tracing::subscriber::with_default(subscriber, || {
            tracing::trace!(target: "librespot_core::login5", "fake Spotify access token");
            tracing::trace!(target: "safe_target", "safe diagnostic marker");
        });

        assert!(!secret_target_seen.load(Ordering::Relaxed));
        assert!(safe_target_seen.load(Ordering::Relaxed));
    }

    #[test]
    fn retention_removes_only_old_app_log_files() {
        let directory = TempDir::new().unwrap();
        for day in 1..=10 {
            fs::write(
                directory
                    .path()
                    .join(format!("{LOG_FILE_PREFIX}.2000-01-{day:02}.log")),
                "old log",
            )
            .unwrap();
        }
        let unrelated = directory.path().join("voice-room-bot-other.2000-01-01.log");
        fs::write(&unrelated, "not ours").unwrap();

        let appender = build_file_appender(directory.path()).unwrap();
        drop(appender);

        let app_logs = fs::read_dir(directory.path())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| {
                entry
                    .file_name()
                    .to_str()
                    .is_some_and(|name| name.starts_with(LOG_FILE_PREFIX) && name.ends_with(".log"))
            })
            .count();
        assert!(app_logs <= MAX_LOG_FILES);
        assert!(app_logs >= MAX_LOG_FILES - 1);
        assert_eq!(fs::read_to_string(unrelated).unwrap(), "not ours");
    }

    #[test]
    fn simultaneous_file_appenders_write_to_the_same_daily_log() {
        let directory = TempDir::new().unwrap();
        let mut first = build_file_appender(directory.path()).unwrap();
        let mut second = build_file_appender(directory.path()).unwrap();
        writeln!(first, "first instance marker").unwrap();
        writeln!(second, "second instance marker").unwrap();
        first.flush().unwrap();
        second.flush().unwrap();

        let contents = log_contents(directory.path());
        assert!(contents.contains("first instance marker"));
        assert!(contents.contains("second instance marker"));
    }

    #[test]
    fn invalid_log_directory_can_be_reported_for_console_fallback() {
        let directory = TempDir::new().unwrap();
        let not_a_directory = directory.path().join("file");
        fs::write(&not_a_directory, "block directory creation").unwrap();

        let error = build_file_appender(&not_a_directory).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("could not create logging directory")
        );
    }

    #[test]
    fn error_chain_formatter_includes_nested_storage_causes() {
        let error = crate::application::config::ConfigError::Storage(
            crate::modules::storage::StorageError::ReadSettings {
                path: "settings.json".into(),
                source: io::Error::new(io::ErrorKind::PermissionDenied, "access denied"),
            },
        );

        assert_eq!(
            format_error_chain(&error),
            "could not read settings file settings.json: access denied"
        );
    }
}
