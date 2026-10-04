use std::{io, path::PathBuf};

use thiserror::Error;

use crate::platform::credentials::CredentialError;

#[derive(Debug, Error)]
pub enum StorageError {
    #[error("could not create settings directory {path}")]
    CreateSettingsDirectory {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("could not read settings file {path}")]
    ReadSettings {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("could not parse settings file {path}")]
    ParseSettings {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("could not serialize settings")]
    SerializeSettings(#[source] serde_json::Error),
    #[error("could not create temporary settings file {path}")]
    CreateTemporarySettingsFile {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("could not write temporary settings file {path}")]
    WriteTemporarySettingsFile {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("could not replace settings file {path}")]
    ReplaceSettings {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("could not open settings lock {path}")]
    OpenSettingsLock {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("could not lock settings file {path}")]
    LockSettings {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error(transparent)]
    CredentialStore(#[from] CredentialError),
}
