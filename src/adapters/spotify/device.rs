use anyhow::{Context as _, Result};
use uuid::Uuid;

use crate::platform::paths;

/// Return the app data directory where Spotify state is kept.
pub(super) fn data_dir() -> Result<std::path::PathBuf> {
    let app_data = paths::roaming_app_data_dir()?;
    Ok(app_data.join("VoiceRoomBot").join("Spotify"))
}

/// Load the cached device ID, generating and saving a new one if absent.
pub(super) fn load_or_create_device_id(data_dir: &std::path::Path) -> Result<String> {
    let path = data_dir.join("device-id");
    match std::fs::read_to_string(&path) {
        Ok(value) => {
            let value = value.trim();
            Uuid::parse_str(value).context("cached Spotify device ID is invalid")?;
            Ok(value.to_owned())
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            let device_id = Uuid::new_v4().to_string();
            std::fs::write(&path, &device_id).context("could not save Spotify device ID")?;
            Ok(device_id)
        }
        Err(err) => Err(err).context("could not read Spotify device ID"),
    }
}
