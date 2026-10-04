#[cfg(not(windows))]
use std::path::Path;
use std::path::PathBuf;

use anyhow::{Context as _, Result};

pub(crate) fn roaming_app_data_dir() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(PathBuf::from)
}

pub(crate) fn config_dir() -> Result<PathBuf> {
    #[cfg(windows)]
    let root = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .context("APPDATA is unavailable")?;

    #[cfg(not(windows))]
    let root = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| Path::new(&home).join(".config")))
        .context("could not determine the application settings directory")?;

    Ok(root)
}
