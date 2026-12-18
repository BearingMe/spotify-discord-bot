//! Generic namespaced settings and OS-backed secret storage.

use std::{
    collections::BTreeMap,
    fs::{File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
};

use fs2::FileExt;

use super::{StorageError, StorageResult};
use crate::platform::credentials;

type SettingsMap = BTreeMap<String, BTreeMap<String, String>>;
static NEXT_TEMP_FILE_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[derive(Clone)]
pub struct Storage {
    settings_path: Arc<PathBuf>,
    settings: Arc<Mutex<SettingsMap>>,
}

impl Storage {
    /// Open settings stored at an explicit path, creating its parent directory if needed.
    pub fn open_at(settings_path: impl Into<PathBuf>) -> StorageResult<Self> {
        let settings_path = settings_path.into();
        if let Some(parent) = settings_path.parent() {
            std::fs::create_dir_all(parent).map_err(|source| {
                StorageError::CreateSettingsDirectory {
                    path: parent.to_path_buf(),
                    source,
                }
            })?;
        }
        let settings = match std::fs::read(&settings_path) {
            Ok(contents) => {
                serde_json::from_slice(&contents).map_err(|source| StorageError::ParseSettings {
                    path: settings_path.clone(),
                    source,
                })?
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => SettingsMap::new(),
            Err(source) => {
                return Err(StorageError::ReadSettings {
                    path: settings_path.clone(),
                    source,
                });
            }
        };
        Ok(Self {
            settings_path: Arc::new(settings_path),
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

    /// Read a consistent, independent snapshot of the persisted settings.
    pub fn snapshot(&self) -> StorageResult<Self> {
        let _file_lock = self.lock_settings_file()?;
        let settings = read_settings(&self.settings_path)?;
        Ok(Self {
            settings_path: self.settings_path.clone(),
            settings: Arc::new(Mutex::new(settings)),
        })
    }

    /// Persist one or more settings, merging with the latest file contents.
    pub fn set_settings(&self, values: &[(&str, &str, &str)]) -> StorageResult<()> {
        if values.is_empty() {
            return Ok(());
        }

        let mut settings = lock(&self.settings);
        let _file_lock = self.lock_settings_file()?;
        let mut latest = read_settings(&self.settings_path)?;
        for (namespace, key, value) in values {
            latest
                .entry((*namespace).to_owned())
                .or_default()
                .insert((*key).to_owned(), (*value).to_owned());
        }
        self.persist(&latest)?;
        *settings = latest;
        Ok(())
    }

    /// Read a secret from the operating system's credential store.
    /// `namespace` maps to the credential-store service; `key` maps to its account.
    pub fn get_secret(&self, namespace: &str, key: &str) -> StorageResult<Option<String>> {
        credentials::get(namespace, key).map_err(Into::into)
    }

    /// Store a secret in the operating system's credential store.
    pub fn set_secret(&self, namespace: &str, key: &str, secret: &str) -> StorageResult<()> {
        credentials::set(namespace, key, secret).map_err(Into::into)
    }

    /// Delete a secret from the operating system's credential store.
    pub fn delete_secret(&self, namespace: &str, key: &str) -> StorageResult<()> {
        credentials::delete(namespace, key).map_err(Into::into)
    }

    /// Atomically write the settings map to disk via a temporary file.
    fn persist(&self, settings: &SettingsMap) -> StorageResult<()> {
        let contents =
            serde_json::to_vec_pretty(settings).map_err(StorageError::SerializeSettings)?;
        let (temporary_path, mut file) = loop {
            let sequence = NEXT_TEMP_FILE_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let temporary_path = self.settings_path.with_extension(format!(
                "{}.{}.tmp",
                std::process::id(),
                sequence
            ));
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temporary_path)
            {
                Ok(file) => break (temporary_path, file),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(source) => {
                    return Err(StorageError::CreateTemporarySettingsFile {
                        path: temporary_path,
                        source,
                    });
                }
            }
        };

        if let Err(error) = file.write_all(&contents).and_then(|()| file.sync_all()) {
            drop(file);
            let _ = std::fs::remove_file(&temporary_path);
            return Err(StorageError::WriteTemporarySettingsFile {
                path: temporary_path,
                source: error,
            });
        }
        drop(file);

        if let Err(error) = std::fs::rename(&temporary_path, self.settings_path.as_path()) {
            let _ = std::fs::remove_file(&temporary_path);
            return Err(StorageError::ReplaceSettings {
                path: self.settings_path.as_path().to_path_buf(),
                source: error,
            });
        }
        Ok(())
    }

    /// Open and exclusively lock the settings lock file.
    fn lock_settings_file(&self) -> StorageResult<File> {
        let lock_path = self.settings_path.with_extension("json.lock");
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)
            .map_err(|source| StorageError::OpenSettingsLock {
                path: lock_path,
                source,
            })?;
        file.lock_exclusive()
            .map_err(|source| StorageError::LockSettings {
                path: self.settings_path.as_path().to_path_buf(),
                source,
            })?;
        Ok(file)
    }
}

/// Read and parse the settings file, returning empty settings if absent.
fn read_settings(path: &Path) -> StorageResult<SettingsMap> {
    match std::fs::read(path) {
        Ok(contents) => {
            serde_json::from_slice(&contents).map_err(|source| StorageError::ParseSettings {
                path: path.to_path_buf(),
                source,
            })
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(SettingsMap::new()),
        Err(source) => Err(StorageError::ReadSettings {
            path: path.to_path_buf(),
            source,
        }),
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
    use rstest::{fixture, rstest};
    use tempfile::TempDir;

    #[fixture]
    fn settings_dir() -> TempDir {
        tempfile::tempdir().expect("create isolated settings directory")
    }

    #[rstest]
    fn settings_round_trip_and_keep_namespaces_separate(settings_dir: TempDir) {
        let path = settings_dir.path().join("settings.json");
        let storage = Storage::open_at(path.clone()).unwrap();
        storage
            .set_settings(&[("one", "value", "first"), ("two", "value", "second")])
            .unwrap();
        storage
            .set_settings(&[("one", "value", "updated")])
            .unwrap();

        let reopened = Storage::open_at(path.clone()).unwrap();
        assert_eq!(
            reopened.get_setting("one", "value").as_deref(),
            Some("updated")
        );
        assert_eq!(
            reopened.get_setting("two", "value").as_deref(),
            Some("second")
        );
    }

    #[rstest]
    fn independently_opened_stores_merge_against_latest_file(settings_dir: TempDir) {
        let path = settings_dir.path().join("settings.json");
        let first = Storage::open_at(path.clone()).unwrap();
        let second = Storage::open_at(path.clone()).unwrap();

        first.set_settings(&[("one", "value", "first")]).unwrap();
        second.set_settings(&[("two", "value", "second")]).unwrap();

        let reopened = Storage::open_at(path.clone()).unwrap();
        assert_eq!(
            reopened.get_setting("one", "value").as_deref(),
            Some("first")
        );
        assert_eq!(
            reopened.get_setting("two", "value").as_deref(),
            Some("second")
        );
    }

    #[rstest]
    fn open_at_creates_and_uses_the_supplied_nested_path(settings_dir: TempDir) {
        let path = settings_dir.path().join("custom").join("settings.json");
        let storage = Storage::open_at(path.clone()).unwrap();
        storage
            .set_settings(&[("custom", "location", "preserved")])
            .unwrap();

        let reopened = Storage::open_at(path.clone()).unwrap();
        assert_eq!(
            reopened.get_setting("custom", "location").as_deref(),
            Some("preserved")
        );
    }

    #[rstest]
    fn malformed_settings_report_a_typed_parse_error(settings_dir: TempDir) {
        let path = settings_dir.path().join("settings.json");
        std::fs::write(&path, "not valid json").unwrap();

        let error = match Storage::open_at(path.clone()) {
            Err(error) => error,
            Ok(_) => panic!("malformed settings should fail to open"),
        };
        match error {
            StorageError::ParseSettings {
                path: error_path,
                source,
            } => {
                assert_eq!(error_path, path);
                assert!(source.is_syntax());
            }
            error => panic!("expected settings parse error, got {error:?}"),
        }
    }
}
