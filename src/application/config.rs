use std::collections::HashSet;

mod error;
pub use error::{ConfigError, ConfigResult};

use crate::{adapters::discord::DiscordConfig, modules::storage::Storage};

const DISCORD_TOKEN_KEY: &str = "Discord Bot Token";
/// Longest Spotify Connect device name accepted, in characters.
pub const MAX_SPOTIFY_DEVICE_NAME_CHARS: usize = 100;

/// Log verbosity chosen in Settings; dependencies always stay at `warn` or quieter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LogLevel {
    Error,
    Warn,
    #[default]
    Info,
    Debug,
    Trace,
}

impl LogLevel {
    pub const ALL: [LogLevel; 5] = [
        LogLevel::Error,
        LogLevel::Warn,
        LogLevel::Info,
        LogLevel::Debug,
        LogLevel::Trace,
    ];

    /// Lowercase name used in the settings file and the dropdown.
    pub fn as_str(self) -> &'static str {
        match self {
            LogLevel::Error => "error",
            LogLevel::Warn => "warn",
            LogLevel::Info => "info",
            LogLevel::Debug => "debug",
            LogLevel::Trace => "trace",
        }
    }

    /// Parse a saved level name, ignoring case.
    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|level| level.as_str().eq_ignore_ascii_case(value.trim()))
    }

    /// Tracing filter for this level: the app at this level, dependencies at `warn` or quieter.
    pub fn filter_spec(self) -> String {
        match self {
            LogLevel::Error => "error".to_owned(),
            level => format!("warn,voice_room_bot={}", level.as_str()),
        }
    }

    /// Read the saved log level, defaulting to `info`.
    pub fn load(storage: &Storage) -> Self {
        storage
            .get_setting("logging", "level")
            .and_then(|value| Self::parse(&value))
            .unwrap_or_default()
    }
}

#[derive(Clone, Debug)]
pub struct Settings {
    pub guild_scope: String,
    pub control_user_ids: String,
    pub spotify_device_name: String,
    pub log_level: LogLevel,
    baseline: SettingsBaseline,
}

#[derive(Clone, Debug)]
struct SettingsBaseline {
    guild_scope: String,
    control_user_ids: String,
    spotify_device_name: String,
    log_level: LogLevel,
}

impl Settings {
    /// Trim and store the Discord bot token in the secret store.
    pub fn save_discord_token(storage: &Storage, token: &str) -> ConfigResult<()> {
        let token = token.trim();
        if token.is_empty() {
            return Err(ConfigError::EmptyDiscordToken);
        }
        storage.set_secret(DISCORD_TOKEN_KEY, token)?;
        Ok(())
    }

    /// Remove the saved Discord bot token from the secret store.
    pub fn delete_discord_token(storage: &Storage) -> ConfigResult<()> {
        storage.delete_secret(DISCORD_TOKEN_KEY)?;
        Ok(())
    }

    /// Report whether a Discord token is saved.
    pub fn has_discord_token(storage: &Storage) -> ConfigResult<bool> {
        Ok(storage
            .get_secret(DISCORD_TOKEN_KEY)?
            .is_some_and(|token| !token.trim().is_empty()))
    }

    /// Read settings from storage, using defaults for anything not saved yet.
    pub fn load(storage: &Storage) -> Self {
        let guild_scope = storage
            .get_setting("discord", "guild_id")
            .unwrap_or_default();
        let control_user_ids = storage
            .get_setting("discord", "control_user_ids")
            .unwrap_or_default();
        let spotify_device_name = storage
            .get_setting("spotify", "device_name")
            .unwrap_or_else(|| "Discord Music Receiver".to_owned());
        let log_level = LogLevel::load(storage);
        Self {
            baseline: SettingsBaseline {
                guild_scope: guild_scope.clone(),
                control_user_ids: control_user_ids.clone(),
                spotify_device_name: spotify_device_name.clone(),
                log_level,
            },
            guild_scope,
            control_user_ids,
            spotify_device_name,
            log_level,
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
        if self.spotify_device_name.trim().chars().count() > MAX_SPOTIFY_DEVICE_NAME_CHARS {
            return Err(ConfigError::SpotifyDeviceNameTooLong {
                max: MAX_SPOTIFY_DEVICE_NAME_CHARS,
            });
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
        if self.log_level != self.baseline.log_level {
            updates.push(("logging", "level", self.log_level.as_str()));
        }
        storage.set_settings(&updates)?;
        self.baseline = SettingsBaseline {
            guild_scope: self.guild_scope.clone(),
            control_user_ids: self.control_user_ids.clone(),
            spotify_device_name: self.spotify_device_name.clone(),
            log_level: self.log_level,
        };
        Ok(())
    }
}

pub struct AppConfig {
    pub discord: DiscordConfig,
    pub spotify_device_name: String,
}

impl AppConfig {
    /// Build the runtime config from the saved token and settings.
    pub fn load(storage: &Storage) -> ConfigResult<Self> {
        let token = storage
            .get_secret(DISCORD_TOKEN_KEY)?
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
    use rstest::rstest;

    #[rstest]
    fn fresh_settings_include_changes_from_another_instance() {
        let first = Storage::in_memory();
        first
            .set_settings(&[
                ("discord", "guild_id", "100"),
                ("discord", "control_user_ids", "200"),
                ("spotify", "device_name", "Old receiver"),
            ])
            .unwrap();
        let second = first.reopen().unwrap();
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
    fn stale_settings_form_only_saves_fields_the_user_changed() {
        let storage = Storage::in_memory();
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

        let reopened = storage.reopen().unwrap();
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
    fn fresh_settings_preserve_storage_error_types_and_sources() {
        let storage = Storage::in_memory();
        storage.set_secret("Settings", "not valid json").unwrap();

        let error = Settings::load_fresh(&storage).unwrap_err();
        assert!(matches!(
            &error,
            ConfigError::Storage(crate::modules::storage::StorageError::ParseSettings(_))
        ));
        assert!(std::error::Error::source(&error).is_some());
    }

    #[rstest]
    fn blank_spotify_device_name_has_a_distinct_error() {
        let storage = Storage::in_memory();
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

    #[rstest]
    fn device_names_over_the_limit_are_rejected() {
        let storage = Storage::in_memory();
        let mut settings = Settings::load(&storage);
        settings.control_user_ids = "1".to_owned();
        settings.spotify_device_name = "\u{e9}".repeat(MAX_SPOTIFY_DEVICE_NAME_CHARS);
        assert!(settings.validate().is_ok());
        settings.spotify_device_name.push('x');
        assert!(matches!(
            settings.validate(),
            Err(ConfigError::SpotifyDeviceNameTooLong { max: 100 })
        ));
    }

    #[rstest]
    fn log_level_round_trips_and_maps_to_a_filter() {
        let storage = Storage::in_memory();
        let mut settings = Settings::load(&storage);
        assert_eq!(settings.log_level, LogLevel::Info);
        settings.control_user_ids = "1".to_owned();
        settings.log_level = LogLevel::Debug;
        settings.save(&storage).unwrap();

        let reopened = storage.reopen().unwrap();
        assert_eq!(LogLevel::load(&reopened), LogLevel::Debug);
        assert_eq!(LogLevel::Debug.filter_spec(), "warn,voice_room_bot=debug");
        assert_eq!(LogLevel::Error.filter_spec(), "error");
        assert_eq!(LogLevel::parse("TRACE"), Some(LogLevel::Trace));
    }
}

#[cfg(test)]
mod token_tests {
    use super::*;

    #[test]
    fn token_is_saved_trimmed_and_can_be_forgotten() {
        let storage = Storage::in_memory();
        assert!(!Settings::has_discord_token(&storage).unwrap());
        assert!(matches!(
            Settings::save_discord_token(&storage, "   "),
            Err(ConfigError::EmptyDiscordToken)
        ));

        Settings::save_discord_token(&storage, "  abc  ").unwrap();
        assert!(Settings::has_discord_token(&storage).unwrap());
        assert_eq!(
            storage.get_secret(DISCORD_TOKEN_KEY).unwrap().as_deref(),
            Some("abc")
        );

        Settings::delete_discord_token(&storage).unwrap();
        assert!(!Settings::has_discord_token(&storage).unwrap());
    }

    #[test]
    fn app_config_requires_a_saved_token() {
        let storage = Storage::in_memory();
        storage
            .set_settings(&[("discord", "control_user_ids", "1")])
            .unwrap();
        assert!(matches!(
            AppConfig::load(&storage),
            Err(ConfigError::MissingDiscordToken)
        ));

        Settings::save_discord_token(&storage, "abc").unwrap();
        let config = AppConfig::load(&storage).unwrap();
        assert_eq!(config.spotify_device_name, "Discord Music Receiver");
    }
}
