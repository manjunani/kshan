//! Destinations config file and secret storage (R-026, R-028).

use super::Destination;
use crate::error::{CamError, Result};
use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;

/// Where destination passwords and secret keys live. The app uses the Keychain; tests use memory.
pub trait SecretStore: Send + Sync {
    fn set(&self, account: &str, secret: &str) -> Result<()>;
    fn get(&self, account: &str) -> Result<Option<String>>;
    fn delete(&self, account: &str) -> Result<()>;
}

/// macOS Keychain, service "in.kshan.app".
pub struct KeychainStore;

impl SecretStore for KeychainStore {
    fn set(&self, account: &str, secret: &str) -> Result<()> {
        crate::keychain::set_secret(account, secret)
    }
    fn get(&self, account: &str) -> Result<Option<String>> {
        crate::keychain::get_secret(account)
    }
    fn delete(&self, account: &str) -> Result<()> {
        crate::keychain::delete_secret(account)
    }
}

/// In-memory secrets, for tests.
#[derive(Default)]
pub struct MemoryStore(Mutex<HashMap<String, String>>);

impl SecretStore for MemoryStore {
    fn set(&self, account: &str, secret: &str) -> Result<()> {
        self.0.lock().unwrap().insert(account.into(), secret.into());
        Ok(())
    }
    fn get(&self, account: &str) -> Result<Option<String>> {
        Ok(self.0.lock().unwrap().get(account).cloned())
    }
    fn delete(&self, account: &str) -> Result<()> {
        self.0.lock().unwrap().remove(account);
        Ok(())
    }
}

pub(crate) fn new_id() -> String {
    hex::encode(rand::random::<[u8; 16]>())
}

pub(crate) fn load(path: &Path) -> Result<Vec<Destination>> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e.into()),
    }
}

pub(crate) fn save(path: &Path, all: &[Destination]) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(all)?)?;
    std::fs::rename(&tmp, path).map_err(CamError::from)
}
