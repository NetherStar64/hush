use keyring::{Entry, Error as KeyringError};

use crate::error::{HushError, Result};

/// Service identifier used when storing credentials in the OS keyring.
pub const SERVICE_NAME: &str = "app.hush.desktop";
/// Account key for the Subsonic/Navidrome server password.
pub const PASSWORD_KEY: &str = "server-password";
/// Account key for the Subsonic/Navidrome API token.
pub const TOKEN_KEY: &str = "server-token";

/// Abstraction over secure credential storage so `ConfigStore` can be tested
/// without touching the host OS keyring.
pub trait SecretStore: Send + Sync {
    fn get(&self, key: &str) -> Result<Option<String>>;
    fn set(&self, key: &str, value: &str) -> Result<()>;
    fn delete(&self, key: &str) -> Result<()>;
}

/// OS-backed credential store using the `keyring` crate:
/// - Windows Credential Manager
/// - macOS Keychain
/// - Linux Freedesktop Secret Service (GNOME Keyring, KWallet, etc.)
pub struct KeyringSecretStore {
    service: String,
}

impl Default for KeyringSecretStore {
    fn default() -> Self {
        Self::new(SERVICE_NAME)
    }
}

impl KeyringSecretStore {
    pub fn new(service: impl Into<String>) -> Self {
        Self {
            service: service.into(),
        }
    }

    fn entry(&self, key: &str) -> Result<Entry> {
        Entry::new(&self.service, key).map_err(|err| {
            HushError::Config(format!(
                "Could not access the system credential store: {err}"
            ))
        })
    }
}

impl SecretStore for KeyringSecretStore {
    fn get(&self, key: &str) -> Result<Option<String>> {
        let entry = self.entry(key)?;
        match entry.get_password() {
            Ok(secret) => Ok(Some(secret)),
            Err(KeyringError::NoEntry) => Ok(None),
            Err(err) => Err(HushError::Config(format!(
                "Could not read credential from the system keyring: {err}"
            ))),
        }
    }

    fn set(&self, key: &str, value: &str) -> Result<()> {
        let entry = self.entry(key)?;
        entry.set_password(value).map_err(|err| {
            HushError::Config(format!(
                "Could not save credential to the system keyring: {err}"
            ))
        })
    }

    fn delete(&self, key: &str) -> Result<()> {
        let entry = self.entry(key)?;
        match entry.delete_credential() {
            Ok(()) | Err(KeyringError::NoEntry) => Ok(()),
            Err(err) => Err(HushError::Config(format!(
                "Could not remove credential from the system keyring: {err}"
            ))),
        }
    }
}
