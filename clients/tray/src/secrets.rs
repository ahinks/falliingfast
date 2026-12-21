//! Keys and tokens in the OS keyring (Secret Service on Linux, Credential
//! Manager on Windows). Nothing here writes a secret to a file; the account
//! names are the brain's environment variable names (`OPENROUTER_API_KEY`, ...).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

const SERVICE: &str = "freefall-tray";

#[derive(Clone)]
enum Store {
    Keyring,
    /// Tests only: nothing touches the real keyring.
    Memory(Arc<Mutex<HashMap<String, String>>>),
    /// Tests only: a keyring that is locked or has no Secret Service.
    Failing,
    /// Tests only: works, except that this one account cannot be deleted.
    Stubborn(Arc<Mutex<HashMap<String, String>>>, String),
}

#[derive(Clone)]
pub struct Secrets(Store);

impl Secrets {
    pub fn failing() -> Self {
        Self(Store::Failing)
    }

    /// Tests only: an in-memory keyring that refuses to delete `account`.
    pub fn stubborn(account: &str) -> Self {
        Self(Store::Stubborn(Arc::default(), account.to_owned()))
    }

    pub fn os() -> Self {
        Self(Store::Keyring)
    }

    pub fn in_memory() -> Self {
        Self(Store::Memory(Arc::default()))
    }

    /// `Ok(None)` when nothing is saved under `account`.
    pub fn get(&self, account: &str) -> Result<Option<String>, String> {
        match &self.0 {
            Store::Memory(map) | Store::Stubborn(map, _) => Ok(lock(map).get(account).cloned()),
            Store::Failing => Err(UNAVAILABLE.into()),
            Store::Keyring => match entry(account)?.get_password() {
                Ok(v) => Ok(Some(v)),
                Err(keyring::Error::NoEntry) => Ok(None),
                Err(e) => Err(describe(&e)),
            },
        }
    }

    pub fn set(&self, account: &str, value: &str) -> Result<(), String> {
        match &self.0 {
            Store::Memory(map) | Store::Stubborn(map, _) => {
                lock(map).insert(account.to_owned(), value.to_owned());
                Ok(())
            }
            Store::Failing => Err(UNAVAILABLE.into()),
            Store::Keyring => entry(account)?.set_password(value).map_err(|e| describe(&e)),
        }
    }

    /// Deleting something that is not there is fine.
    pub fn delete(&self, account: &str) -> Result<(), String> {
        match &self.0 {
            Store::Memory(map) => {
                lock(map).remove(account);
                Ok(())
            }
            Store::Stubborn(_, stuck) if stuck == account => Err(UNAVAILABLE.into()),
            Store::Stubborn(map, _) => {
                lock(map).remove(account);
                Ok(())
            }
            Store::Failing => Err(UNAVAILABLE.into()),
            Store::Keyring => match entry(account)?.delete_credential() {
                Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
                Err(e) => Err(describe(&e)),
            },
        }
    }

    /// A saved, non-empty value.
    pub fn has(&self, account: &str) -> bool {
        matches!(self.get(account), Ok(Some(v)) if !v.is_empty())
    }
}

const UNAVAILABLE: &str =
    "The system keyring is not available (locked or not running). Falling Fast cannot save or read keys without it.";

fn lock(map: &Mutex<HashMap<String, String>>) -> std::sync::MutexGuard<'_, HashMap<String, String>> {
    map.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn entry(account: &str) -> Result<keyring::Entry, String> {
    keyring::Entry::new(SERVICE, account).map_err(|e| describe(&e))
}

/// Plain words; the keyring's own errors never carry the secret.
fn describe(e: &keyring::Error) -> String {
    format!("The system keyring is not available ({e}). Falling Fast cannot save or read keys without it.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_get_delete_round_trip() {
        let s = Secrets::in_memory();
        assert_eq!(s.get("A_KEY"), Ok(None));
        s.set("A_KEY", "v1").unwrap();
        assert_eq!(s.get("A_KEY"), Ok(Some("v1".into())));
        assert!(s.has("A_KEY"));
        s.delete("A_KEY").unwrap();
        assert_eq!(s.get("A_KEY"), Ok(None));
        s.delete("A_KEY").unwrap();
    }

    #[test]
    fn clones_share_one_store() {
        let a = Secrets::in_memory();
        let b = a.clone();
        a.set("K", "v").unwrap();
        assert!(b.has("K"));
    }
}
