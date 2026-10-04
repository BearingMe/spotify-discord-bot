//! Generic namespaced settings and OS-backed secret storage.

use std::{
    collections::BTreeMap,
    fs::{File, OpenOptions},
    io::Write,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard},
};

#[cfg(not(windows))]
use anyhow::bail;
use anyhow::{Context as _, Result};
use fs2::FileExt;
#[cfg(not(windows))]
use std::path::Path;

type SettingsMap = BTreeMap<String, BTreeMap<String, String>>;
static NEXT_TEMP_FILE_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[derive(Clone)]
pub struct Storage {
    settings_path: Arc<PathBuf>,
    settings: Arc<Mutex<SettingsMap>>,
}

impl Storage {
    pub fn open() -> Result<Self> {
        let settings_path = app_data_dir()?.join("settings.json");
        Self::at_path(settings_path)
    }

    pub(crate) fn at_path(settings_path: PathBuf) -> Result<Self> {
        if let Some(parent) = settings_path.parent() {
            std::fs::create_dir_all(parent).with_context(|| {
                format!("could not create settings directory {}", parent.display())
            })?;
        }
        let settings = match std::fs::read(&settings_path) {
            Ok(contents) => serde_json::from_slice(&contents).with_context(|| {
                format!("could not parse settings file {}", settings_path.display())
            })?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => SettingsMap::new(),
            Err(error) => {
                return Err(error).with_context(|| {
                    format!("could not read settings file {}", settings_path.display())
                });
            }
        };
        Ok(Self {
            settings_path: Arc::new(settings_path),
            settings: Arc::new(Mutex::new(settings)),
        })
    }

    pub fn get_setting(&self, namespace: &str, key: &str) -> Option<String> {
        lock(&self.settings)
            .get(namespace)
            .and_then(|values| values.get(key))
            .cloned()
    }

    /// Read a consistent, independent snapshot of the persisted settings.
    pub fn snapshot(&self) -> Result<Self> {
        let _file_lock = self.lock_settings_file()?;
        let settings = read_settings(&self.settings_path)?;
        Ok(Self {
            settings_path: self.settings_path.clone(),
            settings: Arc::new(Mutex::new(settings)),
        })
    }

    pub fn set_settings(&self, values: &[(&str, &str, &str)]) -> Result<()> {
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
    pub fn get_secret(&self, namespace: &str, key: &str) -> Result<Option<String>> {
        #[cfg(windows)]
        {
            let entry = keyring::Entry::new(namespace, key)
                .context("could not open credential-store entry")?;
            return match entry.get_password() {
                Ok(secret) => Ok(Some(secret)),
                Err(keyring::Error::NoEntry) => Ok(None),
                Err(error) => Err(error).context("could not read credential-store entry"),
            };
        }
        #[cfg(not(windows))]
        {
            let _ = (namespace, key);
            bail!("secure credential storage is not configured for this platform")
        }
    }

    pub fn set_secret(&self, namespace: &str, key: &str, secret: &str) -> Result<()> {
        #[cfg(windows)]
        {
            let entry = keyring::Entry::new(namespace, key)
                .context("could not open credential-store entry")?;
            return entry
                .set_password(secret)
                .context("could not write credential-store entry");
        }
        #[cfg(not(windows))]
        {
            let _ = (namespace, key, secret);
            bail!("secure credential storage is not configured for this platform")
        }
    }

    pub fn delete_secret(&self, namespace: &str, key: &str) -> Result<()> {
        #[cfg(windows)]
        {
            let entry = keyring::Entry::new(namespace, key)
                .context("could not open credential-store entry")?;
            return match entry.delete_credential() {
                Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
                Err(error) => Err(error).context("could not delete credential-store entry"),
            };
        }
        #[cfg(not(windows))]
        {
            let _ = (namespace, key);
            bail!("secure credential storage is not configured for this platform")
        }
    }

    fn persist(&self, settings: &SettingsMap) -> Result<()> {
        let contents =
            serde_json::to_vec_pretty(settings).context("could not serialize settings")?;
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
                Err(error) => {
                    return Err(error).with_context(|| {
                        format!(
                            "could not create temporary settings file {}",
                            temporary_path.display()
                        )
                    });
                }
            }
        };

        if let Err(error) = file.write_all(&contents).and_then(|()| file.sync_all()) {
            drop(file);
            let _ = std::fs::remove_file(&temporary_path);
            return Err(error).with_context(|| {
                format!("could not write settings file {}", temporary_path.display())
            });
        }
        drop(file);

        if let Err(error) = std::fs::rename(&temporary_path, self.settings_path.as_path()) {
            let _ = std::fs::remove_file(&temporary_path);
            return Err(error).with_context(|| {
                format!(
                    "could not replace settings file {}",
                    self.settings_path.display()
                )
            });
        }
        Ok(())
    }

    fn lock_settings_file(&self) -> Result<File> {
        let lock_path = self.settings_path.with_extension("json.lock");
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)
            .with_context(|| format!("could not open settings lock {}", lock_path.display()))?;
        file.lock_exclusive().with_context(|| {
            format!(
                "could not lock settings file {}",
                self.settings_path.display()
            )
        })?;
        Ok(file)
    }
}

fn read_settings(path: &PathBuf) -> Result<SettingsMap> {
    match std::fs::read(path) {
        Ok(contents) => serde_json::from_slice(&contents)
            .with_context(|| format!("could not parse settings file {}", path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(SettingsMap::new()),
        Err(error) => {
            Err(error).with_context(|| format!("could not read settings file {}", path.display()))
        }
    }
}

fn app_data_dir() -> Result<PathBuf> {
    #[cfg(windows)]
    let root = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .context("APPDATA is unavailable")?;

    #[cfg(not(windows))]
    let root = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| Path::new(&home).join(".config")))
        .context("could not determine the application settings directory")?;

    Ok(root.join("VoiceRoomBot"))
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_TEST_ID: AtomicU64 = AtomicU64::new(0);

    fn test_path() -> PathBuf {
        std::env::temp_dir().join(format!(
            "voice-room-bot-storage-{}-{}.json",
            std::process::id(),
            NEXT_TEST_ID.fetch_add(1, Ordering::Relaxed)
        ))
    }

    #[test]
    fn settings_round_trip_and_keep_namespaces_separate() {
        let path = test_path();
        let storage = Storage::at_path(path.clone()).unwrap();
        storage
            .set_settings(&[("one", "value", "first"), ("two", "value", "second")])
            .unwrap();
        storage
            .set_settings(&[("one", "value", "updated")])
            .unwrap();

        let reopened = Storage::at_path(path.clone()).unwrap();
        assert_eq!(
            reopened.get_setting("one", "value").as_deref(),
            Some("updated")
        );
        assert_eq!(
            reopened.get_setting("two", "value").as_deref(),
            Some("second")
        );

        std::fs::remove_file(&path).unwrap();
        std::fs::remove_file(path.with_extension("json.lock")).unwrap();
    }

    #[test]
    fn independently_opened_stores_merge_against_latest_file() {
        let path = test_path();
        let first = Storage::at_path(path.clone()).unwrap();
        let second = Storage::at_path(path.clone()).unwrap();

        first.set_settings(&[("one", "value", "first")]).unwrap();
        second.set_settings(&[("two", "value", "second")]).unwrap();

        let reopened = Storage::at_path(path.clone()).unwrap();
        assert_eq!(
            reopened.get_setting("one", "value").as_deref(),
            Some("first")
        );
        assert_eq!(
            reopened.get_setting("two", "value").as_deref(),
            Some("second")
        );

        std::fs::remove_file(&path).unwrap();
        std::fs::remove_file(path.with_extension("json.lock")).unwrap();
    }
}
