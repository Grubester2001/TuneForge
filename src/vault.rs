//! Secrets out of config.json: the API server's signing key, the Last.fm
//! session key, the ListenBrainz token and the Jellyfin access token live in
//! the OS credential store
//! (Windows Credential Manager, encrypted to the signed-in Windows user; the
//! Secret Service on Linux, i.e. GNOME Keyring or KWallet; the macOS
//! Keychain).
//!
//! config.json keeps a reference in their place, `"vault:"` and the first 8
//! hex digits of the secret's SHA-256. The digits change with the secret, so
//! the settings window changing a token still changes the file, and the app
//! (which watches the file) picks the new token up. 32 bits of a hash of a
//! random token give nothing away.
//!
//! [`Vault::seal`] runs on every save and [`Vault::unseal`] on every load,
//! on the JSON text, so the rest of the app only ever sees plain secrets in
//! [`crate::config::Config`]. A secret still written plainly in the file (an
//! older version's file, or a hand edit) is moved into the store at the next
//! save. Where there is no credential store (a Linux desktop without a
//! Secret Service running), it stays in the file, as before.

use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

/// The credential store's name for TuneForge's entries.
const SERVICE: &str = "TuneForge";

/// What a sealed secret is replaced with in config.json, before its fingerprint.
const REFERENCE_PREFIX: &str = "vault:";

/// Each secret: its name in the credential store, and where it sits in
/// config.json (a JSON pointer, like a path: `/plugins/<plugin>/<key>`).
const SECRETS: [(&str, &str); 4] = [
    ("api-server-secret", "/plugins/api-server/secret"),
    (
        "lastfm-session-key",
        "/plugins/scrobbler/scrobblers/lastfm/sessionKey",
    ),
    (
        "listenbrainz-token",
        "/plugins/scrobbler/scrobblers/listenbrainz/token",
    ),
    ("jellyfin-token", "/jellyfin/accessToken"),
];

/// Why the credential store could not be used.
#[derive(Debug, thiserror::Error)]
pub enum VaultError {
    /// This system has no credential store TuneForge can use.
    #[error("no credential store is available: {0}")]
    Unavailable(String),
    /// The store refused to read, write or delete an entry.
    #[error("the credential store failed: {0}")]
    Store(String),
}

/// A place secrets are kept by name: the OS credential store, or a fake in
/// tests.
///
/// `Send + Sync` (safe to move to and share between threads) because the
/// app's one [`Vault`] is a global that any thread may save the config from.
pub trait SecretStore: Send + Sync {
    /// The secret called `name`, or `None` if there is none.
    ///
    /// # Errors
    ///
    /// Returns a [`VaultError`] if the store cannot be read.
    fn get(&self, name: &str) -> Result<Option<String>, VaultError>;

    /// Keep `secret` under `name`, replacing any earlier one.
    ///
    /// # Errors
    ///
    /// Returns a [`VaultError`] if the store cannot be written.
    fn set(&self, name: &str, secret: &str) -> Result<(), VaultError>;

    /// Remove the secret called `name`; removing a missing one succeeds.
    ///
    /// # Errors
    ///
    /// Returns a [`VaultError`] if the store refuses.
    fn delete(&self, name: &str) -> Result<(), VaultError>;
}

/// The OS credential store, through the `keyring` crate.
#[derive(Debug, Clone, Copy, Default)]
pub struct OsStore;

impl OsStore {
    fn entry(name: &str) -> Result<keyring::Entry, VaultError> {
        keyring::Entry::new(SERVICE, name).map_err(|e| match e {
            keyring::Error::NoDefaultStore => VaultError::Unavailable(e.to_string()),
            other => VaultError::Store(other.to_string()),
        })
    }
}

impl SecretStore for OsStore {
    fn get(&self, name: &str) -> Result<Option<String>, VaultError> {
        match Self::entry(name)?.get_password() {
            Ok(secret) => Ok(Some(secret)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(VaultError::Store(e.to_string())),
        }
    }

    fn set(&self, name: &str, secret: &str) -> Result<(), VaultError> {
        Self::entry(name)?
            .set_password(secret)
            .map_err(|e| VaultError::Store(e.to_string()))
    }

    fn delete(&self, name: &str) -> Result<(), VaultError> {
        match Self::entry(name)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(VaultError::Store(e.to_string())),
        }
    }
}

/// What this process last knew of one secret in the store.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Known {
    /// Stored, with this fingerprint: saving the same secret again is skipped.
    Stored(String),
    /// Not in the store.
    Absent,
    /// Its reference could not be read (the store failed): this reference is
    /// written back on save, so the secret is not dropped from the file.
    Unreadable(String),
}

/// Moves secrets between config.json and a [`SecretStore`], remembering
/// what it stored so unchanged secrets are not written again on every save.
pub struct Vault {
    store: Box<dyn SecretStore>,
    known: Mutex<HashMap<&'static str, Known>>,
}

/// The app's vault, on the OS credential store. `LazyLock` builds it on
/// first use (like a module-level singleton in Python).
static OS_VAULT: LazyLock<Vault> = LazyLock::new(|| Vault::new(Box::new(OsStore)));

impl Vault {
    /// A vault on `store`.
    pub fn new(store: Box<dyn SecretStore>) -> Self {
        Self {
            store,
            known: Mutex::new(HashMap::new()),
        }
    }

    /// The vault on the OS credential store that config.json is saved with.
    pub fn os() -> &'static Vault {
        &OS_VAULT
    }

    /// Before config.json is written: put each plain secret in the store and
    /// its reference in `json` instead. A secret the store refuses stays
    /// plain; a secret that is gone (signed out) is deleted from the store.
    ///
    /// # Arguments
    ///
    /// * `json` - The whole config, as it is about to be written
    pub fn seal(&self, json: &mut Value) {
        let mut known = self.lock();
        for (name, pointer) in SECRETS {
            let Some(slot) = json.pointer_mut(pointer) else {
                // Unreadable when loaded: put its reference back.
                if let Some(Known::Unreadable(reference)) = known.get(name) {
                    insert_at(json, pointer, reference.clone());
                } else {
                    self.forget_if_stored(&mut known, name);
                }
                continue;
            };
            match slot.as_str().filter(|s| !s.is_empty()) {
                // Already a reference: a secret this process could not read.
                Some(text) if text.starts_with(REFERENCE_PREFIX) => {}
                Some(secret) => {
                    let fingerprint = fingerprint(secret);
                    let stored = known.get(name) == Some(&Known::Stored(fingerprint.clone()));
                    if !stored {
                        if let Err(e) = self.store.set(name, secret) {
                            // Logged by name only, never the secret.
                            eprintln!("[vault] keeping {name} in config.json: {e}");
                            continue;
                        }
                        known.insert(name, Known::Stored(fingerprint.clone()));
                    }
                    *slot = Value::String(format!("{REFERENCE_PREFIX}{fingerprint}"));
                }
                None => {
                    if let Some(Known::Unreadable(reference)) = known.get(name) {
                        *slot = Value::String(reference.clone());
                    } else {
                        self.forget_if_stored(&mut known, name);
                    }
                }
            }
        }
    }

    /// After config.json is read: put each referenced secret back from the
    /// store. A reference whose secret is missing is removed, so the setting
    /// takes its default (no secret); one the store cannot read now is
    /// removed too, but written back on the next save.
    ///
    /// # Arguments
    ///
    /// * `json` - The whole config, as read from the file
    pub fn unseal(&self, json: &mut Value) {
        let mut known = self.lock();
        for (name, pointer) in SECRETS {
            let Some(slot) = json.pointer_mut(pointer) else {
                continue;
            };
            let Some(reference) = slot.as_str().filter(|s| s.starts_with(REFERENCE_PREFIX)) else {
                continue;
            };
            let reference = reference.to_owned();
            match self.store.get(name) {
                Ok(Some(secret)) => {
                    known.insert(name, Known::Stored(fingerprint(&secret)));
                    *slot = Value::String(secret);
                }
                Ok(None) => {
                    eprintln!("[vault] {name} is missing from the credential store");
                    known.insert(name, Known::Absent);
                    remove_at(json, pointer);
                }
                Err(e) => {
                    eprintln!("[vault] cannot read {name}: {e}");
                    known.insert(name, Known::Unreadable(reference));
                    remove_at(json, pointer);
                }
            }
        }
    }

    /// Delete `name` from the store, unless this process knows it is not there.
    fn forget_if_stored(&self, known: &mut HashMap<&'static str, Known>, name: &'static str) {
        if matches!(known.get(name), Some(Known::Absent | Known::Unreadable(_))) {
            return;
        }
        // Nothing known means a fresh process with no such secret: as likely
        // absent, but an old entry may linger from a sign-out by hand.
        match self.store.delete(name) {
            Ok(()) => {
                known.insert(name, Known::Absent);
            }
            Err(e) => eprintln!("[vault] cannot remove {name}: {e}"),
        }
    }

    /// The memory of what is stored. A panic while it was held cannot leave
    /// it half-changed in a harmful way, so a poisoned lock is used anyway.
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<&'static str, Known>> {
        self.known
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// `pointer` split into its parent object's pointer and its own key.
fn split(pointer: &str) -> (&str, &str) {
    pointer.rsplit_once('/').unwrap_or(("", pointer))
}

/// Remove the value at `pointer` from its parent object.
fn remove_at(json: &mut Value, pointer: &str) {
    let (parent, key) = split(pointer);
    if let Some(object) = json.pointer_mut(parent).and_then(Value::as_object_mut) {
        object.remove(key);
    }
}

/// Put `text` at `pointer`, if its parent object exists.
fn insert_at(json: &mut Value, pointer: &str, text: String) {
    let (parent, key) = split(pointer);
    if let Some(object) = json.pointer_mut(parent).and_then(Value::as_object_mut) {
        object.insert(key.to_owned(), Value::String(text));
    }
}

/// The first 8 hex digits of `secret`'s SHA-256.
fn fingerprint(secret: &str) -> String {
    Sha256::digest(secret.as_bytes())
        .iter()
        .take(4)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// An in-memory vault for other modules' tests.
#[cfg(test)]
pub(crate) fn memory_vault() -> Vault {
    /// Secrets kept in a map, as the OS store would keep them.
    #[derive(Default)]
    struct MemoryStore(Mutex<HashMap<String, String>>);

    impl SecretStore for MemoryStore {
        fn get(&self, name: &str) -> Result<Option<String>, VaultError> {
            Ok(self.0.lock().expect("lock").get(name).cloned())
        }
        fn set(&self, name: &str, secret: &str) -> Result<(), VaultError> {
            self.0
                .lock()
                .expect("lock")
                .insert(name.into(), secret.into());
            Ok(())
        }
        fn delete(&self, name: &str) -> Result<(), VaultError> {
            self.0.lock().expect("lock").remove(name);
            Ok(())
        }
    }

    Vault::new(Box::<MemoryStore>::default())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    /// An in-memory store that counts writes and can be made to fail.
    #[derive(Default)]
    struct FakeStore {
        secrets: Mutex<HashMap<String, String>>,
        writes: AtomicUsize,
        broken: AtomicBool,
    }

    impl FakeStore {
        fn check(&self) -> Result<(), VaultError> {
            if self.broken.load(Ordering::SeqCst) {
                Err(VaultError::Unavailable("no store in this test".into()))
            } else {
                Ok(())
            }
        }
        fn value(&self, name: &str) -> Option<String> {
            self.secrets.lock().expect("lock").get(name).cloned()
        }
    }

    impl SecretStore for Arc<FakeStore> {
        fn get(&self, name: &str) -> Result<Option<String>, VaultError> {
            self.check()?;
            Ok(self.value(name))
        }
        fn set(&self, name: &str, secret: &str) -> Result<(), VaultError> {
            self.check()?;
            self.writes.fetch_add(1, Ordering::SeqCst);
            self.secrets
                .lock()
                .expect("lock")
                .insert(name.into(), secret.into());
            Ok(())
        }
        fn delete(&self, name: &str) -> Result<(), VaultError> {
            self.check()?;
            self.secrets.lock().expect("lock").remove(name);
            Ok(())
        }
    }

    fn vault() -> (Vault, Arc<FakeStore>) {
        let store = Arc::new(FakeStore::default());
        (Vault::new(Box::new(Arc::clone(&store))), store)
    }

    fn config(token: Value) -> Value {
        json!({ "plugins": {
            "api-server": { "secret": "abc123" },
            "scrobbler": { "scrobblers": { "listenbrainz": { "token": token } } },
        } })
    }

    #[test]
    fn secrets_leave_the_file_and_come_back() {
        let (vault, store) = vault();
        let mut json = config(json!("lb-token"));

        vault.seal(&mut json);

        let text = json.to_string();
        assert!(
            !text.contains("abc123") && !text.contains("lb-token"),
            "{text}"
        );
        assert_eq!(
            json["plugins"]["api-server"]["secret"],
            format!("vault:{}", fingerprint("abc123"))
        );
        assert_eq!(
            store.value("listenbrainz-token").as_deref(),
            Some("lb-token")
        );

        vault.unseal(&mut json);
        assert_eq!(json, config(json!("lb-token")));
    }

    #[test]
    fn an_unchanged_secret_is_not_written_again() {
        let (vault, store) = vault();
        vault.seal(&mut config(json!("lb-token")));
        let writes = store.writes.load(Ordering::SeqCst);

        vault.seal(&mut config(json!("lb-token")));
        assert_eq!(store.writes.load(Ordering::SeqCst), writes);

        let mut changed = config(json!("new-token"));
        vault.seal(&mut changed);
        assert_eq!(store.writes.load(Ordering::SeqCst), writes + 1);
        assert_eq!(
            store.value("listenbrainz-token").as_deref(),
            Some("new-token")
        );
    }

    #[test]
    fn a_removed_secret_is_deleted_from_the_store() {
        let (vault, store) = vault();
        vault.seal(&mut config(json!("lb-token")));
        vault.seal(&mut config(Value::Null));
        assert_eq!(store.value("listenbrainz-token"), None);
    }

    #[test]
    fn without_a_store_secrets_stay_in_the_file() {
        let (vault, store) = vault();
        store.broken.store(true, Ordering::SeqCst);
        let mut json = config(json!("lb-token"));
        vault.seal(&mut json);
        assert_eq!(json, config(json!("lb-token")));
    }

    #[test]
    fn an_unreadable_reference_is_kept_for_the_next_save() {
        let (vault, store) = vault();
        let mut json = config(json!("lb-token"));
        vault.seal(&mut json);
        let reference = json["plugins"]["api-server"]["secret"].clone();

        store.broken.store(true, Ordering::SeqCst);
        vault.unseal(&mut json);
        assert_eq!(json["plugins"]["api-server"].get("secret"), None);

        vault.seal(&mut json);
        assert_eq!(json["plugins"]["api-server"]["secret"], reference);
    }

    #[test]
    fn a_missing_secret_reads_as_empty() {
        let (vault, _store) = vault();
        let mut json = config(json!("vault:00000000"));
        vault.unseal(&mut json);
        let listenbrainz = &json["plugins"]["scrobbler"]["scrobblers"]["listenbrainz"];
        assert_eq!(listenbrainz.get("token"), None);
    }
}
