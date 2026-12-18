use anyhow::{Context as _, Result};
use uuid::Uuid;

use crate::modules::storage::Storage;

/// Load the saved Spotify Connect device ID, generating and saving a new one if absent.
pub(super) fn load_or_create_device_id(storage: &Storage) -> Result<String> {
    if let Some(value) = storage.get_setting("spotify", "device_id") {
        Uuid::parse_str(value.trim()).context("saved Spotify device ID is invalid")?;
        return Ok(value.trim().to_owned());
    }
    let device_id = Uuid::new_v4().to_string();
    storage
        .set_settings(&[("spotify", "device_id", &device_id)])
        .context("could not save Spotify device ID")?;
    Ok(device_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_id_is_generated_once_and_then_reused() {
        let storage = Storage::in_memory();
        let first = load_or_create_device_id(&storage).unwrap();
        let second = load_or_create_device_id(&storage.reopen().unwrap()).unwrap();
        assert_eq!(first, second);
        assert!(Uuid::parse_str(&first).is_ok());
    }
}
