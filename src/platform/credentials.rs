#[cfg(windows)]
use anyhow::Context as _;
use anyhow::Result;
#[cfg(not(windows))]
use anyhow::bail;

pub(crate) fn get(namespace: &str, key: &str) -> Result<Option<String>> {
    #[cfg(windows)]
    {
        let entry =
            keyring::Entry::new(namespace, key).context("could not open credential-store entry")?;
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

pub(crate) fn set(namespace: &str, key: &str, secret: &str) -> Result<()> {
    #[cfg(windows)]
    {
        let entry =
            keyring::Entry::new(namespace, key).context("could not open credential-store entry")?;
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

pub(crate) fn delete(namespace: &str, key: &str) -> Result<()> {
    #[cfg(windows)]
    {
        let entry =
            keyring::Entry::new(namespace, key).context("could not open credential-store entry")?;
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
