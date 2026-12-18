use thiserror::Error;

use crate::platform::credentials::CredentialError;

#[derive(Debug, Error)]
pub enum StorageError {
    #[error("could not parse saved settings")]
    ParseSettings(#[source] serde_json::Error),
    #[error("could not serialize settings")]
    SerializeSettings(#[source] serde_json::Error),
    #[error(transparent)]
    CredentialStore(#[from] CredentialError),
}
