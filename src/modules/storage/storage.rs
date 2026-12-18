//! Settings and secrets, all kept in the operating system's credential store.
//!
//! Secrets each get their own credential entry. Non-secret settings are stored
//! together as one JSON document in a single entry, so there is exactly one
//! place where the application persists configuration.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, MutexGuard},
};

use super::{StorageError, StorageResult};
use crate::platform::credentials;

type SettingsMap = BTreeMap<String, BTreeMap<String, String>>;

/// Credential-store service name used for every entry this application owns.
const NAMESPACE: &str = "VoiceRoomBot";
/// Credential-store account holding the JSON settings document.
const SETTINGS_KEY: &str = "Settings";

#[derive(Clone)]
enum Backend {
    CredentialStore,
    #[cfg(test)]
    Memory(Arc<Mutex<BTreeMap<(String, String), String>>>),
}

impl Backend {
    /// Read one entry, or None if it does not exist.
    fn get(&self, namespace: &str, key: &str) -> StorageResult<Option<String>> {
        match self {
            Backend::CredentialStore => credentials::get(namespace, key).map_err(Into::into),
            #[cfg(test)]
            Backend::Memory(entries) => Ok(lock(entries)
                .get(&(namespace.to_owned(), key.to_owned()))
                .cloned()),
        }
    }

    /// Create or replace one entry.
    fn set(&self, namespace: &str, key: &str, value: &str) -> StorageResult<()> {
        match self {
            Backend::CredentialStore => credentials::set(namespace, key, value).map_err(Into::into),
            #[cfg(test)]
            Backend::Memory(entries) => {
                lock(entries).insert((namespace.to_owned(), key.to_owned()), value.to_owned());
                Ok(())
            }
        }
    }

    /// Remove one entry, ignoring a missing one.
    fn delete(&self, namespace: &str, key: &str) -> StorageResult<()> {
        match self {
            Backend::CredentialStore => credentials::delete(namespace, key).map_err(Into::into),
            #[cfg(test)]
            Backend::Memory(entries) => {
                lock(entries).remove(&(namespace.to_owned(), key.to_owned()));
                Ok(())
            }
        }
    }
}

#[derive(Clone)]
pub struct Storage {
    backend: Backend,
    settings: Arc<Mutex<SettingsMap>>,
}

impl Storage {
    /// Open the application's storage in the OS credential store.
    pub fn open() -> StorageResult<Self> {
        Self::with_backend(Backend::CredentialStore)
    }

    /// Open an isolated in-memory store for tests.
    #[cfg(test)]
    pub fn in_memory() -> Self {
        Self::with_backend(Backend::Memory(Arc::default())).expect("empty memory store opens")
    }

    /// Open another handle on the same backing store with its own cached settings.
    #[cfg(test)]
    pub fn reopen(&self) -> StorageResult<Self> {
        Self::with_backend(self.backend.clone())
    }

    /// Load the settings document from the backend into a new handle.
    fn with_backend(backend: Backend) -> StorageResult<Self> {
        let settings = read_settings(&backend)?;
        Ok(Self {
            backend,
            settings: Arc::new(Mutex::new(settings)),
        })
    }

    /// Look up a setting value in the in-memory settings.
    pub fn get_setting(&self, namespace: &str, key: &str) -> Option<String> {
        lock(&self.settings)
            .get(namespace)
            .and_then(|values| values.get(key))
            .cloned()
    }

    /// Read a fresh, independent copy of the persisted settings.
    pub fn snapshot(&self) -> StorageResult<Self> {
        Self::with_backend(self.backend.clone())
    }

    /// Persist one or more settings, merging with the latest stored document.
    pub fn set_settings(&self, values: &[(&str, &str, &str)]) -> StorageResult<()> {
        if values.is_empty() {
            return Ok(());
        }

        let mut settings = lock(&self.settings);
        let mut latest = read_settings(&self.backend)?;
        for (namespace, key, value) in values {
            latest
                .entry((*namespace).to_owned())
                .or_default()
                .insert((*key).to_owned(), (*value).to_owned());
        }
        let document = serde_json::to_string(&latest).map_err(StorageError::SerializeSettings)?;
        self.backend.set(NAMESPACE, SETTINGS_KEY, &document)?;
        *settings = latest;
        Ok(())
    }

    /// Read a secret stored under `key`.
    pub fn get_secret(&self, key: &str) -> StorageResult<Option<String>> {
        self.backend.get(NAMESPACE, key)
    }

    /// Store a secret under `key`.
    pub fn set_secret(&self, key: &str, secret: &str) -> StorageResult<()> {
        self.backend.set(NAMESPACE, key, secret)
    }

    /// Delete the secret stored under `key`.
    pub fn delete_secret(&self, key: &str) -> StorageResult<()> {
        self.backend.delete(NAMESPACE, key)
    }
}

/// Read and parse the settings document, returning empty settings if absent.
fn read_settings(backend: &Backend) -> StorageResult<SettingsMap> {
    match backend.get(NAMESPACE, SETTINGS_KEY)? {
        Some(document) => serde_json::from_str(&document).map_err(StorageError::ParseSettings),
        None => Ok(SettingsMap::new()),
    }
}

/// Lock a mutex, recovering the guard even if it was poisoned.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip_and_keep_namespaces_separate() {
        let storage = Storage::in_memory();
        storage
            .set_settings(&[("one", "value", "first"), ("two", "value", "second")])
            .unwrap();
        storage
            .set_settings(&[("one", "value", "updated")])
            .unwrap();

        let reopened = storage.reopen().unwrap();
        assert_eq!(
            reopened.get_setting("one", "value").as_deref(),
            Some("updated")
        );
        assert_eq!(
            reopened.get_setting("two", "value").as_deref(),
            Some("second")
        );
    }

    #[test]
    fn independently_opened_handles_merge_against_the_latest_document() {
        let first = Storage::in_memory();
        let second = first.reopen().unwrap();

        first.set_settings(&[("one", "value", "first")]).unwrap();
        second.set_settings(&[("two", "value", "second")]).unwrap();

        let reopened = first.reopen().unwrap();
        assert_eq!(
            reopened.get_setting("one", "value").as_deref(),
            Some("first")
        );
        assert_eq!(
            reopened.get_setting("two", "value").as_deref(),
            Some("second")
        );
    }

    #[test]
    fn secrets_are_separate_from_settings_and_can_be_deleted() {
        let storage = Storage::in_memory();
        storage.set_secret("Token", "s3cret").unwrap();
        storage.set_settings(&[("a", "b", "c")]).unwrap();

        assert_eq!(
            storage.get_secret("Token").unwrap().as_deref(),
            Some("s3cret")
        );
        storage.delete_secret("Token").unwrap();
        assert_eq!(storage.get_secret("Token").unwrap(), None);
        assert_eq!(storage.get_setting("a", "b").as_deref(), Some("c"));
    }

    #[test]
    fn malformed_settings_report_a_typed_parse_error() {
        let storage = Storage::in_memory();
        storage
            .backend
            .set(NAMESPACE, SETTINGS_KEY, "not valid json")
            .unwrap();

        match storage.reopen() {
            Err(StorageError::ParseSettings(source)) => assert!(source.is_syntax()),
            Err(error) => panic!("expected settings parse error, got {error:?}"),
            Ok(_) => panic!("malformed settings should fail to open"),
        }
    }
}
