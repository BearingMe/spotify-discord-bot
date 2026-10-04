use anyhow::Result;
use librespot_discovery::Credentials;
use tracing::warn;

use crate::modules::storage::Storage;

const CREDENTIAL_NAMESPACE: &str = "VoiceRoomBot";
const CREDENTIAL_KEY: &str = "Spotify Connect";

pub(super) fn load_saved_credentials(storage: &Storage) -> Option<Credentials> {
    match storage.get_secret(CREDENTIAL_NAMESPACE, CREDENTIAL_KEY) {
        Ok(Some(value)) => match serde_json::from_str(&value) {
            Ok(credentials) => Some(credentials),
            Err(err) => {
                warn!(error = %crate::platform::format_error_chain(&err), "Saved Spotify credentials are invalid; pair the receiver again");
                None
            }
        },
        Ok(None) => None,
        Err(err) => {
            warn!(error = %crate::platform::format_error_chain(&err), "Could not read saved Spotify credentials; pair the receiver again");
            None
        }
    }
}

pub(crate) fn has_saved_credentials(storage: &Storage) -> Result<bool> {
    Ok(storage
        .get_secret(CREDENTIAL_NAMESPACE, CREDENTIAL_KEY)?
        .is_some())
}

pub(crate) fn forget_saved_credentials(storage: &Storage) -> Result<()> {
    storage.delete_secret(CREDENTIAL_NAMESPACE, CREDENTIAL_KEY)?;
    Ok(())
}

pub(super) fn store_credentials(storage: &Storage, credentials: &Credentials) {
    let result = (|| -> Result<()> {
        let serialized = serde_json::to_string(credentials)?;
        storage.set_secret(CREDENTIAL_NAMESPACE, CREDENTIAL_KEY, &serialized)?;
        Ok(())
    })();
    if let Err(err) = result {
        warn!(error = %format!("{err:#}"), "Could not persist Spotify credentials in the credential store");
    }
}
