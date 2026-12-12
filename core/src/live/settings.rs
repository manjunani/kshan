//! Live settings (R-018, R-019, R-025) and stream keys.
//!
//! `data_dir()/live.json` holds the last ticked platforms, the YouTube and X server URLs and
//! the route. Stream keys never go in that file: YouTube and X keys live in the Keychain under
//! `live:<platform>:key`; the Instagram key is pasted per session and stays in memory unless
//! the user explicitly chooses to save it.

use super::Platform;
use crate::error::{CamError, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

pub const YOUTUBE_SERVER: &str = "rtmps://a.rtmps.youtube.com:443/live2";
pub const ROUTE_DIRECT: &str = "direct";
pub const ROUTE_RELAY: &str = "relay";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, uniffi::Record)]
#[serde(default)]
pub struct LiveSettings {
    /// Platforms ticked last time (R-018).
    pub platforms: Vec<Platform>,
    /// YouTube RTMP server; the key is appended.
    pub youtube_server: String,
    /// X RTMP server from X Media Studio Producer; empty until the user pastes it.
    pub x_server: String,
    /// "direct" (Direct from Mac). "relay" is reserved for the cloud relay, coming later.
    pub route: String,
}

impl Default for LiveSettings {
    fn default() -> Self {
        Self {
            platforms: Vec::new(),
            youtube_server: YOUTUBE_SERVER.into(),
            x_server: String::new(),
            route: ROUTE_DIRECT.into(),
        }
    }
}

pub fn settings_path() -> PathBuf {
    crate::common::data_dir().join("live.json")
}

pub fn validate_route(route: &str) -> Result<()> {
    match route {
        ROUTE_DIRECT => Ok(()),
        ROUTE_RELAY => Err(CamError::Live {
            msg: "Cloud relay is coming later; use Direct from Mac".into(),
        }),
        other => Err(CamError::Live { msg: format!("unknown route \"{other}\"") }),
    }
}

pub fn validate_server_url(url: &str) -> Result<()> {
    let u = url.trim();
    if u.starts_with("rtmp://") || u.starts_with("rtmps://") {
        Ok(())
    } else {
        Err(CamError::Live { msg: "stream URL must start with rtmp:// or rtmps://".into() })
    }
}

pub fn validate(s: &LiveSettings) -> Result<()> {
    validate_route(&s.route)?;
    validate_server_url(&s.youtube_server)?;
    if !s.x_server.trim().is_empty() {
        validate_server_url(&s.x_server)?;
    }
    Ok(())
}

/// Reads settings; a missing file gives the defaults.
pub fn load(path: &Path) -> Result<LiveSettings> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(LiveSettings::default()),
        Err(e) => Err(e.into()),
    }
}

/// Validates and writes settings atomically.
pub fn save(path: &Path, s: &LiveSettings) -> Result<()> {
    validate(s)?;
    let mut clean = s.clone();
    let mut uniq = Vec::new();
    for p in &clean.platforms {
        if !uniq.contains(p) {
            uniq.push(*p);
        }
    }
    clean.platforms = uniq;
    clean.youtube_server = clean.youtube_server.trim().to_string();
    clean.x_server = clean.x_server.trim().to_string();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = path.with_extension(format!("json.{}.{n}.tmp", std::process::id()));
    std::fs::write(&tmp, serde_json::to_vec_pretty(&clean)?)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// Where secrets are kept. The app uses the Keychain; tests use [`MemoryStore`].
pub trait SecretStore: Send + Sync {
    fn get(&self, account: &str) -> Result<Option<String>>;
    fn set(&self, account: &str, secret: &str) -> Result<()>;
    fn delete(&self, account: &str) -> Result<()>;
}

pub struct KeychainStore;
impl SecretStore for KeychainStore {
    fn get(&self, account: &str) -> Result<Option<String>> {
        crate::keychain::get_secret(account)
    }
    fn set(&self, account: &str, secret: &str) -> Result<()> {
        crate::keychain::set_secret(account, secret)
    }
    fn delete(&self, account: &str) -> Result<()> {
        crate::keychain::delete_secret(account)
    }
}

#[derive(Default)]
pub struct MemoryStore {
    items: Mutex<HashMap<String, String>>,
}
impl MemoryStore {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn len(&self) -> usize {
        self.items.lock().unwrap().len()
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}
impl SecretStore for MemoryStore {
    fn get(&self, account: &str) -> Result<Option<String>> {
        Ok(self.items.lock().unwrap().get(account).cloned())
    }
    fn set(&self, account: &str, secret: &str) -> Result<()> {
        self.items.lock().unwrap().insert(account.into(), secret.into());
        Ok(())
    }
    fn delete(&self, account: &str) -> Result<()> {
        self.items.lock().unwrap().remove(account);
        Ok(())
    }
}

/// Keychain account for a platform's stream key.
pub fn key_account(p: Platform) -> String {
    format!("live:{}:key", p.id())
}

/// Stream keys: saved ones in a [`SecretStore`], session-only ones in memory.
pub struct StreamKeys {
    store: Arc<dyn SecretStore>,
    session: Mutex<HashMap<Platform, String>>,
}

impl StreamKeys {
    pub fn new(store: Arc<dyn SecretStore>) -> Self {
        Self { store, session: Mutex::new(HashMap::new()) }
    }

    /// `persist = true` saves to the store (Keychain); otherwise memory only, for this session.
    pub fn set(&self, p: Platform, key: &str, persist: bool) -> Result<()> {
        let key = key.trim();
        if key.is_empty() {
            return Err(CamError::Live { msg: "stream key is empty".into() });
        }
        if persist {
            self.store.set(&key_account(p), key)?;
            self.session.lock().unwrap().remove(&p);
        } else {
            self.session.lock().unwrap().insert(p, key.to_string());
        }
        Ok(())
    }

    /// Session key first, then the saved one.
    pub fn get(&self, p: Platform) -> Result<Option<String>> {
        if let Some(k) = self.session.lock().unwrap().get(&p) {
            return Ok(Some(k.clone()));
        }
        self.store.get(&key_account(p))
    }

    pub fn has_saved(&self, p: Platform) -> Result<bool> {
        Ok(self.store.get(&key_account(p))?.is_some())
    }

    pub fn forget_saved(&self, p: Platform) -> Result<()> {
        self.store.delete(&key_account(p))
    }

    pub fn clear_session(&self) {
        self.session.lock().unwrap().clear();
    }
}

/// The app-wide keys, backed by the macOS Keychain.
pub fn global_keys() -> &'static StreamKeys {
    static KEYS: OnceLock<StreamKeys> = OnceLock::new();
    KEYS.get_or_init(|| StreamKeys::new(Arc::new(KeychainStore)))
}
