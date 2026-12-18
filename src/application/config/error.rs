use std::num::ParseIntError;

use thiserror::Error;

use crate::modules::storage::StorageError;

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("Discord bot token cannot be empty")]
    EmptyDiscordToken,
    #[error("Discord bot token is missing; set it in Settings")]
    MissingDiscordToken,
    #[error("Spotify Connect device name cannot be empty")]
    EmptySpotifyDeviceName,
    #[error("Spotify Connect device name must be at most {max} characters")]
    SpotifyDeviceNameTooLong { max: usize },
    #[error("Discord guild ID must be numeric")]
    InvalidGuildId(#[source] ParseIntError),
    #[error("invalid Discord user ID: {id}")]
    InvalidControlUserId {
        id: String,
        #[source]
        source: ParseIntError,
    },
    #[error("at least one authorized Discord user ID is required")]
    NoAuthorizedControlUsers,
    #[error(transparent)]
    Storage(#[from] StorageError),
}

pub type ConfigResult<T> = std::result::Result<T, ConfigError>;
