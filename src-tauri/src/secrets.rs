use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use keyring::{Entry, Error as KeyringError};

use crate::error::{HushError, Result};

/// Service identifier used when storing credentials in the OS keyring.
pub const SERVICE_NAME: &str = "app.hush.desktop";
/// Account key for the Subsonic/Navidrome server password.
pub const PASSWORD_KEY: &str = "server-password";
/// Account key for the Subsonic/Navidrome API token.
pub const TOKEN_KEY: &str = "server-token";
/// Account key for the optional Listen Together (`hush-sync`) bearer token.
pub const RELAY_TOKEN_KEY: &str = "session-relay-token";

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

/// Local fallback used when the desktop keyring is unavailable (for example a
/// minimal Linux session without Secret Service). The file lives next to the
/// settings file and is kept private with `0600` permissions on Unix. It never
/// puts credentials in `settings.json`.
///
/// On Windows the file lives in the per-user roaming profile, which inherits an
/// owner-only DACL (only the user, SYSTEM and Administrators can read it), so
/// there is no extra ACL to apply here. Windows normally has Credential
/// Manager, so this path is only a last resort.
pub struct FileSecretStore {
    path: PathBuf,
}

impl FileSecretStore {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    fn read_map(&self) -> Result<HashMap<String, String>> {
        match std::fs::read_to_string(&self.path) {
            Ok(raw) => serde_json::from_str(&raw).map_err(|err| {
                HushError::Config(format!("Could not read the local credential file: {err}"))
            }),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(HashMap::new()),
            Err(err) => Err(HushError::Config(format!(
                "Could not read the local credential file: {err}"
            ))),
        }
    }

    fn write_map(&self, map: &HashMap<String, String>) -> Result<()> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(map)?;
        let tmp = self.path.with_extension("json.tmp");
        #[cfg(unix)]
        {
            use std::io::Write;
            use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&tmp)?;
            // Ensure permissions are 0o600 even if the temp file already existed.
            std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
            file.write_all(json.as_bytes())?;
            file.sync_all()?;
        }
        #[cfg(not(unix))]
        {
            std::fs::write(&tmp, json)?;
        }
        std::fs::rename(&tmp, &self.path)?;
        Ok(())
    }
}

impl SecretStore for FileSecretStore {
    fn get(&self, key: &str) -> Result<Option<String>> {
        Ok(self.read_map()?.remove(key))
    }

    fn set(&self, key: &str, value: &str) -> Result<()> {
        let mut map = self.read_map()?;
        map.insert(key.to_string(), value.to_string());
        self.write_map(&map)
    }

    fn delete(&self, key: &str) -> Result<()> {
        if !self.path.exists() {
            return Ok(());
        }
        let mut map = self.read_map()?;
        if map.remove(key).is_none() {
            return Ok(());
        }
        self.write_map(&map)
    }
}

/// Prefer the OS keyring, but keep working when it is unavailable. Successful
/// keyring writes/removals also clean up any stale fallback value.
pub struct FallbackSecretStore {
    primary: Arc<dyn SecretStore>,
    fallback: Arc<dyn SecretStore>,
    warned: AtomicBool,
}

impl FallbackSecretStore {
    pub fn new(primary: impl SecretStore + 'static, fallback: Arc<dyn SecretStore>) -> Self {
        Self {
            primary: Arc::new(primary),
            fallback,
            warned: AtomicBool::new(false),
        }
    }

    fn warn_once(&self, err: &HushError) {
        if !self.warned.swap(true, Ordering::Relaxed) {
            log::warn!("system keyring unavailable, using the local credential fallback: {err}");
        }
    }
}

impl SecretStore for FallbackSecretStore {
    fn get(&self, key: &str) -> Result<Option<String>> {
        match self.primary.get(key) {
            Ok(Some(value)) => Ok(Some(value)),
            Ok(None) => self.fallback.get(key),
            Err(err) => {
                self.warn_once(&err);
                self.fallback.get(key)
            }
        }
    }

    fn set(&self, key: &str, value: &str) -> Result<()> {
        match self.primary.set(key, value) {
            Ok(()) => {
                let _ = self.fallback.delete(key);
                Ok(())
            }
            Err(err) => {
                self.warn_once(&err);
                self.fallback.set(key, value)
            }
        }
    }

    fn delete(&self, key: &str) -> Result<()> {
        match self.primary.delete(key) {
            Ok(()) => {
                let _ = self.fallback.delete(key);
                Ok(())
            }
            Err(err) => {
                self.warn_once(&err);
                self.fallback.delete(key)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    struct FailingStore;

    impl SecretStore for FailingStore {
        fn get(&self, _key: &str) -> Result<Option<String>> {
            Err(HushError::Config("keyring unavailable".into()))
        }
        fn set(&self, _key: &str, _value: &str) -> Result<()> {
            Err(HushError::Config("keyring unavailable".into()))
        }
        fn delete(&self, _key: &str) -> Result<()> {
            Err(HushError::Config("keyring unavailable".into()))
        }
    }

    fn temp_path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "hush-secrets-test-{name}-{}.json",
            std::process::id()
        ))
    }

    #[test]
    fn file_store_round_trips_and_clears_values() {
        let path = temp_path("roundtrip");
        let _ = std::fs::remove_file(&path);
        let store = FileSecretStore::new(path.clone());
        store.set("token", "abc").unwrap();
        assert_eq!(store.get("token").unwrap().as_deref(), Some("abc"));
        store.delete("token").unwrap();
        assert_eq!(store.get("token").unwrap(), None);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn fallback_uses_file_store_when_primary_fails() {
        let path = temp_path("fallback");
        let _ = std::fs::remove_file(&path);
        let store =
            FallbackSecretStore::new(FailingStore, Arc::new(FileSecretStore::new(path.clone())));
        store.set("token", "fallback-value").unwrap();
        assert_eq!(
            store.get("token").unwrap().as_deref(),
            Some("fallback-value")
        );
        store.delete("token").unwrap();
        assert_eq!(store.get("token").unwrap(), None);
        let _ = std::fs::remove_file(&path);
    }
}
