use std::collections::HashSet;

use tracing::warn;

mod error;
pub use error::{ConfigError, ConfigResult};

use crate::{
    adapters::discord::DiscordConfig, modules::storage::Storage,
    platform::environment::non_empty_var,
};

const DISCORD_NAMESPACE: &str = "VoiceRoomBot";
const DISCORD_TOKEN_KEY: &str = "Discord Bot Token";

#[derive(Clone, Debug)]
pub struct Settings {
    pub guild_scope: String,
    pub control_user_ids: String,
    pub spotify_device_name: String,
    baseline: SettingsBaseline,
}

#[derive(Clone, Debug)]
struct SettingsBaseline {
    guild_scope: String,
    control_user_ids: String,
    spotify_device_name: String,
}

impl Settings {
    /// Trim and store the Discord bot token in the secret store.
    pub fn save_discord_token(storage: &Storage, token: &str) -> ConfigResult<()> {
        let token = token.trim();
        if token.is_empty() {
            return Err(ConfigError::EmptyDiscordToken);
        }
        storage.set_secret(DISCORD_NAMESPACE, DISCORD_TOKEN_KEY, token)?;
        Ok(())
    }

    /// Remove the saved Discord bot token from the secret store.
    pub fn delete_discord_token(storage: &Storage) -> ConfigResult<()> {
        storage.delete_secret(DISCORD_NAMESPACE, DISCORD_TOKEN_KEY)?;
        Ok(())
    }

    /// Report whether a Discord token is saved or provided by the environment.
    pub fn has_discord_token(storage: &Storage) -> ConfigResult<bool> {
        let fallback_token = non_empty_var("DISCORD_TOKEN");
        let stored_token = match storage.get_secret(DISCORD_NAMESPACE, DISCORD_TOKEN_KEY) {
            Ok(token) => token,
            Err(error) if fallback_token.is_some() => {
                warn!(error = %crate::platform::format_error_chain(&error), "Could not read the saved Discord token; using DISCORD_TOKEN fallback");
                None
            }
            Err(error) => return Err(error.into()),
        };
        Ok(stored_token
            .filter(|token| !token.trim().is_empty())
            .is_some()
            || fallback_token
                .filter(|token| !token.trim().is_empty())
                .is_some())
    }

    /// Read settings from storage, falling back to environment variables and defaults.
    pub fn load(storage: &Storage) -> Self {
        let guild_scope = storage
            .get_setting("discord", "guild_id")
            .or_else(|| non_empty_var("DISCORD_GUILD_ID"))
            .unwrap_or_default();
        let control_user_ids = storage
            .get_setting("discord", "control_user_ids")
            .or_else(|| non_empty_var("BOT_CONTROL_USER_IDS"))
            .unwrap_or_default();
        let spotify_device_name = storage
            .get_setting("spotify", "device_name")
            .or_else(|| non_empty_var("SPOTIFY_DEVICE_NAME"))
            .unwrap_or_else(|| "Discord Music Receiver".to_owned());
        Self {
            baseline: SettingsBaseline {
                guild_scope: guild_scope.clone(),
                control_user_ids: control_user_ids.clone(),
                spotify_device_name: spotify_device_name.clone(),
            },
            guild_scope,
            control_user_ids,
            spotify_device_name,
        }
    }

    /// Read settings from a fresh storage snapshot instead of cached values.
    fn load_fresh(storage: &Storage) -> ConfigResult<Self> {
        Ok(Self::load(&storage.snapshot()?))
    }

    /// Check that the device name, guild ID and control user IDs are usable.
    pub fn validate(&self) -> ConfigResult<()> {
        if self.spotify_device_name.trim().is_empty() {
            return Err(ConfigError::EmptySpotifyDeviceName);
        }
        validate_discord_settings(&self.guild_scope, &self.control_user_ids)?;
        Ok(())
    }

    /// Validate and write only the fields changed since the last load or save.
    pub fn save(&mut self, storage: &Storage) -> ConfigResult<()> {
        self.validate()?;
        let mut updates = Vec::new();
        if self.guild_scope != self.baseline.guild_scope {
            updates.push(("discord", "guild_id", self.guild_scope.trim()));
        }
        if self.control_user_ids != self.baseline.control_user_ids {
            updates.push(("discord", "control_user_ids", self.control_user_ids.trim()));
        }
        if self.spotify_device_name != self.baseline.spotify_device_name {
            updates.push(("spotify", "device_name", self.spotify_device_name.trim()));
        }
        storage.set_settings(&updates)?;
        self.baseline = SettingsBaseline {
            guild_scope: self.guild_scope.clone(),
            control_user_ids: self.control_user_ids.clone(),
            spotify_device_name: self.spotify_device_name.clone(),
        };
        Ok(())
    }
}

pub struct AppConfig {
    pub discord: DiscordConfig,
    pub spotify_device_name: String,
}

impl AppConfig {
    /// Build the runtime config from the stored or environment token and settings.
    pub fn load(storage: &Storage) -> ConfigResult<Self> {
        let fallback_token = non_empty_var("DISCORD_TOKEN");
        let stored_token = match storage.get_secret(DISCORD_NAMESPACE, DISCORD_TOKEN_KEY) {
            Ok(token) => token,
            Err(error) if fallback_token.is_some() => {
                warn!(error = %crate::platform::format_error_chain(&error), "Could not read the saved Discord token; using DISCORD_TOKEN fallback");
                None
            }
            Err(error) => return Err(error.into()),
        };
        let token = stored_token
            .or(fallback_token)
            .filter(|token| !token.trim().is_empty())
            .ok_or(ConfigError::MissingDiscordToken)?;

        let settings = Settings::load_fresh(storage)?;
        settings.validate()?;
        let guild_scope = parse_guild_id(&settings.guild_scope)?;
        let control_user_ids = parse_control_user_ids(&settings.control_user_ids)?;
        Ok(Self {
            discord: DiscordConfig::new(token.trim().to_owned(), guild_scope, control_user_ids),
            spotify_device_name: settings.spotify_device_name,
        })
    }
}

/// Check that the guild ID and control user ID list parse correctly.
fn validate_discord_settings(guild_scope: &str, control_user_ids: &str) -> ConfigResult<()> {
    if !guild_scope.trim().is_empty() {
        guild_scope
            .trim()
            .parse::<u64>()
            .map_err(ConfigError::InvalidGuildId)?;
    }
    parse_control_user_ids(control_user_ids)?;
    Ok(())
}

/// Parse an optional guild ID, treating blank input as unset.
fn parse_guild_id(value: &str) -> ConfigResult<Option<u64>> {
    if value.trim().is_empty() {
        return Ok(None);
    }
    value
        .trim()
        .parse::<u64>()
        .map(Some)
        .map_err(ConfigError::InvalidGuildId)
}

/// Parse a comma-separated list of user IDs, requiring at least one.
fn parse_control_user_ids(value: &str) -> ConfigResult<HashSet<u64>> {
    let ids = value
        .split(',')
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(|id| {
            id.parse::<u64>()
                .map_err(|source| ConfigError::InvalidControlUserId {
                    id: id.to_owned(),
                    source,
                })
        })
        .collect::<ConfigResult<HashSet<_>>>()?;
    if ids.is_empty() {
        return Err(ConfigError::NoAuthorizedControlUsers);
    }
    Ok(ids)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::{fixture, rstest};
    use tempfile::TempDir;

    #[fixture]
    fn settings_dir() -> TempDir {
        tempfile::tempdir().expect("create isolated application settings directory")
    }

    #[rstest]
    fn fresh_settings_include_changes_from_another_instance(settings_dir: TempDir) {
        let path = settings_dir.path().join("settings.json");
        let first = Storage::open_at(path.clone()).unwrap();
        first
            .set_settings(&[
                ("discord", "guild_id", "100"),
                ("discord", "control_user_ids", "200"),
                ("spotify", "device_name", "Old receiver"),
            ])
            .unwrap();
        let second = Storage::open_at(path.clone()).unwrap();
        first
            .set_settings(&[
                ("discord", "guild_id", "101"),
                ("discord", "control_user_ids", "201"),
                ("spotify", "device_name", "New receiver"),
            ])
            .unwrap();

        let settings = Settings::load_fresh(&second).unwrap();
        settings.validate().unwrap();
        assert_eq!(settings.guild_scope, "101");
        assert_eq!(settings.control_user_ids, "201");
        assert_eq!(settings.spotify_device_name, "New receiver");
        assert_eq!(
            second.get_setting("discord", "control_user_ids").as_deref(),
            Some("200")
        );
    }

    #[rstest]
    fn stale_settings_form_only_saves_fields_the_user_changed(settings_dir: TempDir) {
        let path = settings_dir.path().join("settings.json");
        let storage = Storage::open_at(path.clone()).unwrap();
        storage
            .set_settings(&[
                ("discord", "guild_id", "100"),
                ("discord", "control_user_ids", "200"),
                ("spotify", "device_name", "Receiver"),
            ])
            .unwrap();

        let mut first_form = Settings::load(&storage);
        let mut stale_form = Settings::load(&storage);
        first_form.guild_scope = "101".to_owned();
        first_form.save(&storage).unwrap();
        stale_form.spotify_device_name = "New receiver".to_owned();
        stale_form.save(&storage).unwrap();

        let reopened = Storage::open_at(path.clone()).unwrap();
        assert_eq!(
            reopened.get_setting("discord", "guild_id").as_deref(),
            Some("101")
        );
        assert_eq!(
            reopened.get_setting("spotify", "device_name").as_deref(),
            Some("New receiver")
        );
    }

    #[rstest]
    #[case::alphabetic("abc")]
    #[case::overflow("18446744073709551616")]
    fn invalid_guild_ids_have_a_distinct_error(#[case] value: &str) {
        assert!(matches!(
            parse_guild_id(value),
            Err(ConfigError::InvalidGuildId(_))
        ));
    }

    #[test]
    fn invalid_control_user_id_preserves_the_parse_source() {
        let error = parse_control_user_ids("not-an-id").unwrap_err();
        match &error {
            ConfigError::InvalidControlUserId { id, .. } => {
                assert_eq!(id, "not-an-id");
            }
            error => panic!("expected invalid control user id, got {error:?}"),
        }
        assert!(std::error::Error::source(&error).is_some());
    }

    #[test]
    fn empty_authorization_list_has_a_distinct_error() {
        assert!(matches!(
            parse_control_user_ids(" , \t"),
            Err(ConfigError::NoAuthorizedControlUsers)
        ));
    }

    #[rstest]
    fn fresh_settings_preserve_storage_error_types_and_sources(settings_dir: TempDir) {
        let path = settings_dir.path().join("settings.json");
        let storage = Storage::open_at(path.clone()).unwrap();
        std::fs::write(&path, "not valid json").unwrap();

        let error = Settings::load_fresh(&storage).unwrap_err();
        assert!(matches!(
            &error,
            ConfigError::Storage(crate::modules::storage::StorageError::ParseSettings { .. })
        ));
        assert!(std::error::Error::source(&error).is_some());
    }

    #[rstest]
    fn blank_spotify_device_name_has_a_distinct_error(settings_dir: TempDir) {
        let path = settings_dir.path().join("settings.json");
        let storage = Storage::open_at(path).unwrap();
        storage
            .set_settings(&[("discord", "control_user_ids", "123")])
            .unwrap();
        let mut settings = Settings::load(&storage);
        settings.spotify_device_name = " \t".to_owned();

        assert!(matches!(
            settings.validate(),
            Err(ConfigError::EmptySpotifyDeviceName)
        ));
    }
}
