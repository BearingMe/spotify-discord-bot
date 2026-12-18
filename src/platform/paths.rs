use std::path::Path;
use std::path::PathBuf;

use thiserror::Error;

#[derive(Debug, Error)]
pub(crate) enum PathError {
    #[cfg(windows)]
    #[error("APPDATA is unavailable")]
    ConfigDirectoryUnavailable,
    #[cfg(not(windows))]
    #[error("could not determine the application settings directory")]
    ConfigDirectoryUnavailable,
}

/// Return the per-user application data directory (APPDATA on Windows).
pub(crate) fn config_dir() -> Result<PathBuf, PathError> {
    #[cfg(windows)]
    let root = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .ok_or(PathError::ConfigDirectoryUnavailable)?;

    #[cfg(not(windows))]
    let root = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| Path::new(&home).join(".config")))
        .ok_or(PathError::ConfigDirectoryUnavailable)?;

    Ok(root)
}

/// Return the log directory, kept next to the settings file under the config directory.
pub(crate) fn log_dir() -> Result<PathBuf, PathError> {
    Ok(log_dir_under(&config_dir()?))
}

/// Build the log directory under the given config root.
fn log_dir_under(root: &Path) -> PathBuf {
    root.join("VoiceRoomBot").join("Logs")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_directory_sits_next_to_the_settings_under_the_config_root() {
        let root = PathBuf::from("user-config");
        assert_eq!(log_dir_under(&root), root.join("VoiceRoomBot").join("Logs"));
    }
}
