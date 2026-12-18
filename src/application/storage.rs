use std::path::{Path, PathBuf};

use anyhow::Result;

use crate::{modules::storage::Storage, platform::paths};

const SETTINGS_DIRECTORY: &str = "VoiceRoomBot";
const SETTINGS_FILE: &str = "settings.json";

/// Open the settings store at its default location.
pub(super) fn open() -> Result<Storage> {
    Ok(Storage::open_at(settings_path()?)?)
}

/// Return the default settings file path under the config directory.
fn settings_path() -> Result<PathBuf> {
    Ok(settings_path_under(&paths::config_dir()?))
}

/// Build the settings file path under the given config directory.
fn settings_path_under(config_dir: &Path) -> PathBuf {
    config_dir.join(SETTINGS_DIRECTORY).join(SETTINGS_FILE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_path_is_composed_from_the_generic_config_directory() {
        let config_dir = PathBuf::from("user-config");
        assert_eq!(
            settings_path_under(&config_dir),
            config_dir.join("VoiceRoomBot").join("settings.json")
        );
    }
}
