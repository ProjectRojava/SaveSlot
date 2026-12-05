//! Secret storage: OS keychain with an in-memory fallback.

use std::collections::HashMap;
use std::sync::Mutex;

use saveslot_core::Secret;
use uuid::Uuid;

#[derive(Debug, thiserror::Error)]
pub enum SecretError {
    #[error("keychain unavailable: {0}")]
    Unavailable(String),
}

/// Stores one password per profile id.
pub trait SecretStore: Send + Sync {
    fn get(&self, id: Uuid) -> Result<Option<Secret>, SecretError>;
    fn set(&self, id: Uuid, secret: &Secret) -> Result<(), SecretError>;
    fn delete(&self, id: Uuid) -> Result<(), SecretError>;
    /// Whether secrets survive a restart.
    fn is_persistent(&self) -> bool;
}

/// In-memory only: used as a fallback when no keychain exists, and in tests.
#[derive(Default)]
pub struct MemorySecretStore(Mutex<HashMap<Uuid, Secret>>);

impl MemorySecretStore {
    pub fn new() -> Self {
        Self::default()
    }
}

impl SecretStore for MemorySecretStore {
    fn get(&self, id: Uuid) -> Result<Option<Secret>, SecretError> {
        Ok(self
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&id)
            .cloned())
    }
    fn set(&self, id: Uuid, secret: &Secret) -> Result<(), SecretError> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id, secret.clone());
        Ok(())
    }
    fn delete(&self, id: Uuid) -> Result<(), SecretError> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
        Ok(())
    }
    fn is_persistent(&self) -> bool {
        false
    }
}

/// The OS keychain (Keychain / Credential Manager / Secret Service). Service name from ADR-001.
pub struct KeyringSecretStore {
    service: String,
}

impl KeyringSecretStore {
    pub fn new(service: impl Into<String>) -> Self {
        Self {
            service: service.into(),
        }
    }

    fn entry(&self, id: Uuid) -> Result<keyring::Entry, SecretError> {
        keyring::Entry::new(&self.service, &id.to_string())
            .map_err(|e| SecretError::Unavailable(e.to_string()))
    }

    /// Startup probe: write, read back and delete a throwaway entry.
    pub fn probe(&self) -> Result<(), SecretError> {
        let id = Uuid::new_v4();
        let e = self.entry(id)?;
        e.set_password("probe")
            .map_err(|e| SecretError::Unavailable(e.to_string()))?;
        let back = e
            .get_password()
            .map_err(|e| SecretError::Unavailable(e.to_string()))?;
        let _ = e.delete_credential();
        if back == "probe" {
            Ok(())
        } else {
            Err(SecretError::Unavailable("read-back mismatch".into()))
        }
    }
}

impl SecretStore for KeyringSecretStore {
    fn get(&self, id: Uuid) -> Result<Option<Secret>, SecretError> {
        match self.entry(id)?.get_password() {
            Ok(p) => Ok(Some(Secret::new(p))),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(SecretError::Unavailable(e.to_string())),
        }
    }
    fn set(&self, id: Uuid, secret: &Secret) -> Result<(), SecretError> {
        self.entry(id)?
            .set_password(secret.expose())
            .map_err(|e| SecretError::Unavailable(e.to_string()))
    }
    fn delete(&self, id: Uuid) -> Result<(), SecretError> {
        match self.entry(id)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(SecretError::Unavailable(e.to_string())),
        }
    }
    fn is_persistent(&self) -> bool {
        true
    }
}

/// Probe the keychain once; fall back to memory with a flag the UI shows
/// ("Passwords will not be saved").
pub fn open_secret_store(service: &str) -> (Box<dyn SecretStore>, bool) {
    let k = KeyringSecretStore::new(service);
    match k.probe() {
        Ok(()) => (Box::new(k), true),
        Err(e) => {
            tracing::warn!(error = %e, "keychain unavailable; passwords will not be saved");
            (Box::new(MemorySecretStore::new()), false)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_store_round_trip() {
        let s = MemorySecretStore::new();
        let id = Uuid::new_v4();
        assert!(s.get(id).unwrap().is_none());
        s.set(id, &Secret::new("pw")).unwrap();
        assert_eq!(s.get(id).unwrap().unwrap().expose(), "pw");
        s.delete(id).unwrap();
        assert!(s.get(id).unwrap().is_none());
        assert!(!s.is_persistent());
    }
}

#[cfg(test)]
mod keyring_tests {
    use super::*;

    /// Exercises the real keychain when one exists; otherwise checks the fallback path.
    #[test]
    fn keyring_or_fallback() {
        let (store, persistent) = open_secret_store("dev.saveslot.SaveSlot.test");
        let id = Uuid::new_v4();
        store.set(id, &Secret::new("pw")).unwrap();
        assert_eq!(store.get(id).unwrap().unwrap().expose(), "pw");
        store.delete(id).unwrap();
        assert!(store.get(id).unwrap().is_none());
        eprintln!("keychain persistent = {persistent}");
    }
}
