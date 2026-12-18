#[cfg(windows)]
use keyring::Error as KeyringError;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum CredentialError {
    #[cfg(windows)]
    #[error("could not open credential-store entry")]
    Open(#[source] KeyringError),
    #[cfg(windows)]
    #[error("could not read credential-store entry")]
    Read(#[source] KeyringError),
    #[cfg(windows)]
    #[error("could not write credential-store entry")]
    Write(#[source] KeyringError),
    #[cfg(windows)]
    #[error("could not delete credential-store entry")]
    Delete(#[source] KeyringError),
    #[cfg(not(windows))]
    #[error("secure credential storage is not configured for this platform")]
    Unsupported,
}

/// Read a secret from the OS credential store, or None if absent.
pub(crate) fn get(
    namespace: &str,
    key: &str,
) -> std::result::Result<Option<String>, CredentialError> {
    #[cfg(windows)]
    {
        let entry = keyring::Entry::new(namespace, key).map_err(CredentialError::Open)?;
        return match entry.get_password() {
            Ok(secret) => Ok(Some(secret)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(error) => Err(CredentialError::Read(error)),
        };
    }
    #[cfg(not(windows))]
    {
        let _ = (namespace, key);
        Err(CredentialError::Unsupported)
    }
}

/// Store a secret in the OS credential store.
pub(crate) fn set(
    namespace: &str,
    key: &str,
    secret: &str,
) -> std::result::Result<(), CredentialError> {
    #[cfg(windows)]
    {
        let entry = keyring::Entry::new(namespace, key).map_err(CredentialError::Open)?;
        return entry.set_password(secret).map_err(CredentialError::Write);
    }
    #[cfg(not(windows))]
    {
        let _ = (namespace, key, secret);
        Err(CredentialError::Unsupported)
    }
}

/// Remove a secret from the OS credential store, ignoring a missing entry.
pub(crate) fn delete(namespace: &str, key: &str) -> std::result::Result<(), CredentialError> {
    #[cfg(windows)]
    {
        let entry = keyring::Entry::new(namespace, key).map_err(CredentialError::Open)?;
        return match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(error) => Err(CredentialError::Delete(error)),
        };
    }
    #[cfg(not(windows))]
    {
        let _ = (namespace, key);
        Err(CredentialError::Unsupported)
    }
}
