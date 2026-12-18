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
    #[error("could not determine the application log directory")]
    LogDirectoryUnavailable,
    #[error("APPDATA is unavailable; the Spotify receiver requires a Windows user profile")]
    RoamingAppDataUnavailable,
}

/// Return the APPDATA directory, failing when it is unset.
pub(crate) fn roaming_app_data_dir() -> Result<PathBuf, PathError> {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .ok_or(PathError::RoamingAppDataUnavailable)
}

/// Return the platform config directory for settings.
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

/// Return the platform log directory.
pub(crate) fn log_dir() -> Result<PathBuf, PathError> {
    #[cfg(windows)]
    let root = non_empty_env_path("LOCALAPPDATA").ok_or(PathError::LogDirectoryUnavailable)?;

    #[cfg(target_os = "macos")]
    let root = non_empty_env_path("HOME")
        .map(|home| home.join("Library").join("Logs").join("VoiceRoomBot"))
        .ok_or(PathError::LogDirectoryUnavailable)?;

    #[cfg(all(not(windows), not(target_os = "macos")))]
    let root = non_empty_env_path("XDG_STATE_HOME")
        .or_else(|| non_empty_env_path("HOME").map(|home| home.join(".local").join("state")))
        .ok_or(PathError::LogDirectoryUnavailable)?;

    #[cfg(target_os = "macos")]
    {
        Ok(root)
    }

    #[cfg(not(target_os = "macos"))]
    {
        Ok(log_dir_under(&root))
    }
}

/// Build the log directory under the given state root.
fn log_dir_under(root: &Path) -> PathBuf {
    root.join("VoiceRoomBot").join("Logs")
}

/// Read an environment variable as a path, ignoring empty values.
fn non_empty_env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_directory_is_scoped_under_the_platform_state_root() {
        let root = PathBuf::from("user-state");
        assert_eq!(log_dir_under(&root), root.join("VoiceRoomBot").join("Logs"));
    }
}
