use std::collections::HashSet;

use anyhow::{Context as _, Result, bail};
use tracing::warn;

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
    pub fn save_discord_token(storage: &Storage, token: &str) -> Result<()> {
        let token = token.trim();
        if token.is_empty() {
            bail!("Discord bot token cannot be empty");
        }
        storage.set_secret(DISCORD_NAMESPACE, DISCORD_TOKEN_KEY, token)
    }

    pub fn delete_discord_token(storage: &Storage) -> Result<()> {
        storage.delete_secret(DISCORD_NAMESPACE, DISCORD_TOKEN_KEY)
    }

    pub fn has_discord_token(storage: &Storage) -> Result<bool> {
        let fallback_token = non_empty_var("DISCORD_TOKEN");
        let stored_token = match storage.get_secret(DISCORD_NAMESPACE, DISCORD_TOKEN_KEY) {
            Ok(token) => token,
            Err(error) if fallback_token.is_some() => {
                warn!(%error, "Could not read the saved Discord token; using DISCORD_TOKEN fallback");
                None
            }
            Err(error) => return Err(error),
        };
        Ok(stored_token
            .filter(|token| !token.trim().is_empty())
            .is_some()
            || fallback_token
                .filter(|token| !token.trim().is_empty())
                .is_some())
    }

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

    fn load_fresh(storage: &Storage) -> Result<Self> {
        Ok(Self::load(&storage.snapshot()?))
    }

    pub fn validate(&self) -> Result<()> {
        if self.spotify_device_name.trim().is_empty() {
            bail!("Spotify Connect device name cannot be empty");
        }
        validate_discord_settings(&self.guild_scope, &self.control_user_ids)?;
        Ok(())
    }

    pub fn save(&mut self, storage: &Storage) -> Result<()> {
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
    pub fn load(storage: &Storage) -> Result<Self> {
        let fallback_token = non_empty_var("DISCORD_TOKEN");
        let stored_token = match storage.get_secret(DISCORD_NAMESPACE, DISCORD_TOKEN_KEY) {
            Ok(token) => token,
            Err(error) if fallback_token.is_some() => {
                warn!(%error, "Could not read the saved Discord token; using DISCORD_TOKEN fallback");
                None
            }
            Err(error) => return Err(error),
        };
        let token = stored_token
            .or(fallback_token)
            .filter(|token| !token.trim().is_empty())
            .context("Discord bot token is missing; set it in Settings or DISCORD_TOKEN")?;

        let settings = Settings::load_fresh(storage)?;
        settings.validate()?;
        let guild_scope = (!settings.guild_scope.trim().is_empty())
            .then(|| settings.guild_scope.trim().parse::<u64>())
            .transpose()
            .context("Discord guild ID must be numeric")?;
        let control_user_ids = parse_control_user_ids(&settings.control_user_ids)?;
        Ok(Self {
            discord: DiscordConfig::new(token.trim().to_owned(), guild_scope, control_user_ids),
            spotify_device_name: settings.spotify_device_name,
        })
    }
}

fn validate_discord_settings(guild_scope: &str, control_user_ids: &str) -> Result<()> {
    if !guild_scope.trim().is_empty() {
        guild_scope
            .trim()
            .parse::<u64>()
            .context("Discord guild ID must be numeric")?;
    }
    parse_control_user_ids(control_user_ids)?;
    Ok(())
}

fn parse_control_user_ids(value: &str) -> Result<HashSet<u64>> {
    let ids = value
        .split(',')
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(|id| {
            id.parse::<u64>()
                .with_context(|| format!("invalid Discord user ID: {id}"))
        })
        .collect::<Result<HashSet<_>>>()?;
    if ids.is_empty() {
        bail!("at least one authorized Discord user ID is required");
    }
    Ok(ids)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_TEST_ID: AtomicU64 = AtomicU64::new(0);

    #[test]
    fn fresh_settings_include_changes_from_another_instance() {
        let path = std::env::temp_dir().join(format!(
            "voice-room-bot-app-settings-{}-{}.json",
            std::process::id(),
            NEXT_TEST_ID.fetch_add(1, Ordering::Relaxed)
        ));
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

        std::fs::remove_file(&path).unwrap();
        std::fs::remove_file(path.with_extension("json.lock")).unwrap();
    }

    #[test]
    fn stale_settings_form_only_saves_fields_the_user_changed() {
        let path = std::env::temp_dir().join(format!(
            "voice-room-bot-app-settings-{}-{}.json",
            std::process::id(),
            NEXT_TEST_ID.fetch_add(1, Ordering::Relaxed)
        ));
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

        std::fs::remove_file(&path).unwrap();
        std::fs::remove_file(path.with_extension("json.lock")).unwrap();
    }
}
