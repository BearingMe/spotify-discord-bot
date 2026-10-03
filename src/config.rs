use anyhow::{Context as _, Result, bail};
use std::collections::HashSet;

pub struct Config {
    pub discord_token: String,
    pub guild_scope: Option<u64>,
    pub control_user_ids: HashSet<u64>,
    pub spotify_device_name: String,
}

impl Config {
    pub fn load() -> Result<Self> {
        let discord_token = std::env::var("DISCORD_TOKEN")
            .context("DISCORD_TOKEN is missing; copy .env.example to .env and set it")?;

        let guild_scope = std::env::var("DISCORD_GUILD_ID")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .map(|v| v.parse::<u64>().context("DISCORD_GUILD_ID must be numeric"))
            .transpose()?;

        let control_user_ids = std::env::var("BOT_CONTROL_USER_IDS")
            .context("BOT_CONTROL_USER_IDS is missing")?
            .split(',')
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(|id| {
                id.parse::<u64>().with_context(|| {
                    format!("invalid Discord user ID in BOT_CONTROL_USER_IDS: {id}")
                })
            })
            .collect::<Result<HashSet<_>>>()?;

        if control_user_ids.is_empty() {
            bail!("BOT_CONTROL_USER_IDS must contain at least one Discord user ID");
        }

        let spotify_device_name = std::env::var("SPOTIFY_DEVICE_NAME")
            .unwrap_or_else(|_| "Discord Music Receiver".to_string());

        Ok(Self {
            discord_token,
            guild_scope,
            control_user_ids,
            spotify_device_name,
        })
    }
}
