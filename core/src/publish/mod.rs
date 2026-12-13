//! Publishing to YouTube, Instagram and X.
//!
//! # Exported UniFFI API (what Swift calls)
//!
//! Editing (in `crate::edit`):
//! - `probe(path) -> ProbeInfo`
//! - `export_trim(input, output, start_s, end_s, sink)` — frame-accurate HEVC trim
//! - `export_vertical(input, output, start_s, end_s, crop_x, sink)` — 1080x1920 H.264
//!
//! Sign-in (OAuth 2.0 authorization code + PKCE, loopback redirect `http://127.0.0.1:<port>/callback`
//! on a fixed port, default `DEFAULT_CALLBACK_PORT`, so it can be registered exactly in each
//! developer app; X and Meta compare the redirect URL character for character):
//! - `get_callback_port() -> u16`, `set_callback_port(port)` — stored in `publish.json`.
//! - `publish_callback_url() -> String` — the URL to register, e.g. `http://127.0.0.1:47863/callback`.
//! - `set_client_config(platform, client_id, client_secret)` — client id goes to
//!   `data_dir()/publish.json`, the secret (when given) to Keychain `<platform>:client_secret`.
//! - `begin_sign_in(platform) -> SignInStart { auth_url, state }` — Swift opens `auth_url`.
//! - `complete_sign_in(platform)` — blocks (max 5 min) for the browser redirect, exchanges the
//!   code and stores tokens in Keychain `<platform>:access|refresh|expires` (never in files).
//! - `sign_out(platform)`, `is_signed_in(platform) -> bool`
//!
//! Queue (SQLite at `data_dir()/publish.db`):
//! - `enqueue_publish(request) -> Vec<i64>` — one job per target
//! - `list_jobs() -> Vec<PublishJob>`
//! - `run_queue(sink)` — blocking; call it on a background thread. Runs every unfinished job;
//!   a failure in one job never stops the others. Returning true from `sink.is_cancelled()`
//!   pauses the queue: jobs keep their state and resume on the next `run_queue`, also after an
//!   app restart.
//! - `retry_job(id)`, `cancel_job(id)`
//!
//! Every base URL is overridable (`Endpoints`, env `CAMHUB_<NAME>_URL`) so tests use local mocks.

pub mod http;
pub mod instagram;
pub mod oauth;
pub mod queue;
pub mod x;
pub mod youtube;

use crate::common::{data_dir, ProgressSink};
use crate::error::{CamError, Result};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

pub use oauth::SignInStart;
pub use queue::PublishQueue;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum PublishPlatform {
    YouTube,
    Instagram,
    X,
}

impl PublishPlatform {
    /// Key used in Keychain account names, the config file and the database.
    pub fn key(self) -> &'static str {
        match self {
            PublishPlatform::YouTube => "youtube",
            PublishPlatform::Instagram => "instagram",
            PublishPlatform::X => "x",
        }
    }
    pub fn from_key(s: &str) -> Option<PublishPlatform> {
        match s {
            "youtube" => Some(PublishPlatform::YouTube),
            "instagram" => Some(PublishPlatform::Instagram),
            "x" => Some(PublishPlatform::X),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum PublishAspect {
    /// 16:9 landscape (the source framing, optionally trimmed).
    Landscape,
    /// 9:16 vertical 1080x1920 crop.
    Vertical,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum PublishPrivacy {
    Public,
    Unlisted,
    Private,
}

impl PublishPrivacy {
    pub fn key(self) -> &'static str {
        match self {
            PublishPrivacy::Public => "public",
            PublishPrivacy::Unlisted => "unlisted",
            PublishPrivacy::Private => "private",
        }
    }
    pub fn from_key(s: &str) -> PublishPrivacy {
        match s {
            "public" => PublishPrivacy::Public,
            "unlisted" => PublishPrivacy::Unlisted,
            _ => PublishPrivacy::Private,
        }
    }
}

/// One destination of a publish request.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct PublishTarget {
    pub platform: PublishPlatform,
    /// YouTube title (ignored by Instagram and X).
    pub title: String,
    /// YouTube description, Instagram caption, X post text.
    pub caption: String,
    /// YouTube privacy (ignored by Instagram and X).
    pub privacy: PublishPrivacy,
    pub aspect: PublishAspect,
    /// Horizontal crop position for `PublishAspect::Vertical`: 0.0 left .. 1.0 right.
    pub crop_x: f64,
}

/// One "Publish" action: a source clip, an optional trim range and its targets.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct PublishRequest {
    pub source_path: String,
    pub trim_start_s: Option<f64>,
    pub trim_end_s: Option<f64>,
    pub targets: Vec<PublishTarget>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum PublishJobStatus {
    Queued,
    Exporting,
    Uploading,
    Processing,
    Done,
    Failed,
    Cancelled,
}

impl PublishJobStatus {
    pub fn key(self) -> &'static str {
        match self {
            PublishJobStatus::Queued => "queued",
            PublishJobStatus::Exporting => "exporting",
            PublishJobStatus::Uploading => "uploading",
            PublishJobStatus::Processing => "processing",
            PublishJobStatus::Done => "done",
            PublishJobStatus::Failed => "failed",
            PublishJobStatus::Cancelled => "cancelled",
        }
    }
    pub fn from_key(s: &str) -> PublishJobStatus {
        match s {
            "exporting" => PublishJobStatus::Exporting,
            "uploading" => PublishJobStatus::Uploading,
            "processing" => PublishJobStatus::Processing,
            "done" => PublishJobStatus::Done,
            "failed" => PublishJobStatus::Failed,
            "cancelled" => PublishJobStatus::Cancelled,
            _ => PublishJobStatus::Queued,
        }
    }
    pub fn is_finished(self) -> bool {
        matches!(self, PublishJobStatus::Done | PublishJobStatus::Failed | PublishJobStatus::Cancelled)
    }
}

/// A job as shown in the app's queue list.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct PublishJob {
    pub id: i64,
    pub request_id: String,
    pub platform: PublishPlatform,
    pub source_path: String,
    pub title: String,
    pub caption: String,
    pub aspect: PublishAspect,
    pub status: PublishJobStatus,
    pub bytes_sent: u64,
    pub total_bytes: u64,
    pub remote_id: Option<String>,
    pub url: Option<String>,
    pub error: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

// ---------------------------------------------------------------------------
// Secrets

/// Where tokens and client secrets live. The app uses the Keychain; tests use memory.
pub trait SecretStore: Send + Sync {
    fn set(&self, account: &str, secret: &str) -> Result<()>;
    fn get(&self, account: &str) -> Result<Option<String>>;
    fn delete(&self, account: &str) -> Result<()>;
}

/// macOS Keychain (service "io.github.manjunani.kshan").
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

/// In-memory store for tests.
#[derive(Default)]
pub struct MemoryStore {
    items: Mutex<HashMap<String, String>>,
}
impl MemoryStore {
    pub fn new() -> Self {
        Self::default()
    }
}
impl SecretStore for MemoryStore {
    fn set(&self, account: &str, secret: &str) -> Result<()> {
        self.items.lock().unwrap().insert(account.into(), secret.into());
        Ok(())
    }
    fn get(&self, account: &str) -> Result<Option<String>> {
        Ok(self.items.lock().unwrap().get(account).cloned())
    }
    fn delete(&self, account: &str) -> Result<()> {
        self.items.lock().unwrap().remove(account);
        Ok(())
    }
}

pub fn account(platform: PublishPlatform, what: &str) -> String {
    format!("{}:{}", platform.key(), what)
}

// ---------------------------------------------------------------------------
// Client config (client ids only; secrets go to the store)

pub fn config_path(dir: &Path) -> PathBuf {
    dir.join("publish.json")
}

fn read_config(dir: &Path) -> Result<serde_json::Map<String, serde_json::Value>> {
    match std::fs::read(config_path(dir)) {
        Ok(b) => Ok(serde_json::from_slice::<serde_json::Value>(&b)?
            .as_object()
            .cloned()
            .unwrap_or_default()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Default::default()),
        Err(e) => Err(e.into()),
    }
}

fn write_config(dir: &Path, cfg: serde_json::Map<String, serde_json::Value>) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join("publish.json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(&serde_json::Value::Object(cfg))?)?;
    std::fs::rename(&tmp, config_path(dir))?;
    Ok(())
}

/// Saves the client id in `dir/publish.json` and the client secret (if any) in the store.
pub fn save_client_config(
    dir: &Path,
    store: &dyn SecretStore,
    platform: PublishPlatform,
    client_id: &str,
    client_secret: Option<&str>,
) -> Result<()> {
    let mut cfg = read_config(dir)?;
    cfg.insert(
        platform.key().into(),
        serde_json::json!({ "client_id": client_id }),
    );
    write_config(dir, cfg)?;
    match client_secret {
        Some(s) if !s.is_empty() => store.set(&account(platform, "client_secret"), s)?,
        _ => store.delete(&account(platform, "client_secret"))?,
    }
    Ok(())
}

/// Default loopback port for the sign-in redirect. Uncommon on purpose: it must be free on
/// the user's Mac and is registered as-is in each developer app.
pub const DEFAULT_CALLBACK_PORT: u16 = 47863;

/// The redirect URL for a port: what the user registers in each developer console.
pub fn callback_url(port: u16) -> String {
    format!("http://127.0.0.1:{port}/callback")
}

/// The sign-in callback port from `dir/publish.json` (`DEFAULT_CALLBACK_PORT` when unset).
pub fn load_callback_port(dir: &Path) -> Result<u16> {
    let cfg = read_config(dir)?;
    Ok(cfg
        .get("callback_port")
        .and_then(|v| v.as_u64())
        .and_then(|n| u16::try_from(n).ok())
        .filter(|&n| n >= 1024)
        .unwrap_or(DEFAULT_CALLBACK_PORT))
}

/// Stores the sign-in callback port in `dir/publish.json`. Ports below 1024 are refused.
pub fn save_callback_port(dir: &Path, port: u16) -> Result<()> {
    if port < 1024 {
        return Err(CamError::Other {
            msg: format!("callback port {port} is not allowed; pick a port from 1024 to 65535"),
        });
    }
    let mut cfg = read_config(dir)?;
    cfg.insert("callback_port".into(), serde_json::json!(port));
    write_config(dir, cfg)
}

/// Client id from `dir/publish.json` and client secret from the store.
pub fn load_client_config(
    dir: &Path,
    store: &dyn SecretStore,
    platform: PublishPlatform,
) -> Result<(String, Option<String>)> {
    let cfg = read_config(dir)?;
    let id = cfg
        .get(platform.key())
        .and_then(|v| v["client_id"].as_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| CamError::Auth {
            platform: platform.key().into(),
            msg: "no client id configured".into(),
        })?
        .to_string();
    let secret = store.get(&account(platform, "client_secret"))?;
    Ok((id, secret))
}

// ---------------------------------------------------------------------------
// Endpoints

/// Every base URL the publishing code talks to. Defaults are the real services;
/// each field can be overridden with env `CAMHUB_<FIELD>_URL` (upper case) or directly in tests.
#[derive(Debug, Clone)]
pub struct Endpoints {
    pub google_auth: String,
    pub google_token: String,
    pub youtube_upload: String,
    pub x_auth: String,
    pub x_token: String,
    pub x_api: String,
    pub instagram_auth: String,
    pub instagram_token: String,
    pub instagram_graph: String,
    pub instagram_rupload: String,
    /// Graph API version used by Instagram calls, e.g. "v24.0".
    pub instagram_version: String,
}

impl Default for Endpoints {
    fn default() -> Self {
        Endpoints {
            google_auth: "https://accounts.google.com/o/oauth2/v2/auth".into(),
            google_token: "https://oauth2.googleapis.com/token".into(),
            youtube_upload: "https://www.googleapis.com/upload/youtube/v3/videos".into(),
            x_auth: "https://x.com/i/oauth2/authorize".into(),
            x_token: "https://api.x.com/2/oauth2/token".into(),
            x_api: "https://api.x.com".into(),
            instagram_auth: "https://www.facebook.com/v24.0/dialog/oauth".into(),
            instagram_token: "https://graph.facebook.com/v24.0/oauth/access_token".into(),
            instagram_graph: "https://graph.facebook.com".into(),
            instagram_rupload: "https://rupload.facebook.com".into(),
            instagram_version: "v24.0".into(),
        }
    }
}

impl Endpoints {
    pub fn from_env() -> Self {
        let mut e = Endpoints::default();
        let ov = |name: &str, field: &mut String| {
            if let Ok(v) = std::env::var(format!("CAMHUB_{name}_URL")) {
                if !v.is_empty() {
                    *field = v;
                }
            }
        };
        ov("GOOGLE_AUTH", &mut e.google_auth);
        ov("GOOGLE_TOKEN", &mut e.google_token);
        ov("YOUTUBE_UPLOAD", &mut e.youtube_upload);
        ov("X_AUTH", &mut e.x_auth);
        ov("X_TOKEN", &mut e.x_token);
        ov("X_API", &mut e.x_api);
        ov("INSTAGRAM_AUTH", &mut e.instagram_auth);
        ov("INSTAGRAM_TOKEN", &mut e.instagram_token);
        ov("INSTAGRAM_GRAPH", &mut e.instagram_graph);
        ov("INSTAGRAM_RUPLOAD", &mut e.instagram_rupload);
        if let Ok(v) = std::env::var("CAMHUB_INSTAGRAM_VERSION") {
            if !v.is_empty() {
                e.instagram_version = v;
            }
        }
        e
    }

    /// All endpoints at one base URL (tests: a single mock server).
    pub fn all_at(base: &str) -> Self {
        let b = base.trim_end_matches('/');
        Endpoints {
            google_auth: format!("{b}/google/auth"),
            google_token: format!("{b}/google/token"),
            youtube_upload: format!("{b}/upload/youtube/v3/videos"),
            x_auth: format!("{b}/x/auth"),
            x_token: format!("{b}/2/oauth2/token"),
            x_api: b.into(),
            instagram_auth: format!("{b}/ig/auth"),
            instagram_token: format!("{b}/oauth/access_token"),
            instagram_graph: b.into(),
            instagram_rupload: b.into(),
            instagram_version: "v24.0".into(),
        }
    }
}

/// Everything the publishing code needs besides the database: endpoints, the secret
/// store, the folder for config and exports, and timing knobs (tests shorten them).
#[derive(Clone)]
pub struct PublishEnv {
    pub endpoints: Endpoints,
    pub store: Arc<dyn SecretStore>,
    pub data_dir: PathBuf,
    /// YouTube chunk size; a multiple of 256 KiB (default 8 MiB).
    pub youtube_chunk: usize,
    /// X append segment size (default 4 MiB).
    pub x_chunk: usize,
    /// Delay between processing-status polls.
    pub poll_interval: std::time::Duration,
    /// Max polls before giving up on processing.
    pub max_polls: u32,
    /// Base delay before retrying a dropped upload request.
    pub retry_delay: std::time::Duration,
}

impl PublishEnv {
    /// The app's environment: Keychain, real endpoints (env-overridable), `data_dir()`.
    pub fn app() -> Self {
        PublishEnv {
            endpoints: Endpoints::from_env(),
            store: Arc::new(KeychainStore),
            data_dir: data_dir(),
            youtube_chunk: 8 * 1024 * 1024,
            x_chunk: 4 * 1024 * 1024,
            poll_interval: std::time::Duration::from_secs(5),
            max_polls: 120,
            retry_delay: std::time::Duration::from_secs(2),
        }
    }

    pub fn http(&self) -> http::Http {
        http::Http::new()
    }
}

/// Result of a finished upload.
#[derive(Debug, Clone, PartialEq)]
pub struct Published {
    pub remote_id: String,
    pub url: String,
}

/// Callbacks from a platform upload back to the queue.
pub trait UploadObserver {
    /// Persist resumable state (session URI, container id, media id ...) as JSON.
    fn save_state(&self, state: &serde_json::Value);
    fn progress(&self, sent: u64, total: u64);
    /// The file is uploaded; the platform is processing it.
    fn processing(&self);
    /// True when the queue is paused or the job cancelled: stop between chunks.
    fn should_stop(&self) -> bool;
}

/// Observer that does nothing (direct use and tests).
pub struct NoObserver;
impl UploadObserver for NoObserver {
    fn save_state(&self, _: &serde_json::Value) {}
    fn progress(&self, _: u64, _: u64) {}
    fn processing(&self) {}
    fn should_stop(&self) -> bool {
        false
    }
}

pub(crate) const STOPPED: &str = "upload paused";

pub(crate) fn stopped(platform: PublishPlatform) -> CamError {
    CamError::Upload { platform: platform.key().into(), msg: STOPPED.into() }
}

pub(crate) fn is_stopped(e: &CamError) -> bool {
    matches!(e, CamError::Upload { msg, .. } if msg == STOPPED)
}

pub(crate) fn upload_err(platform: PublishPlatform, msg: impl Into<String>) -> CamError {
    CamError::Upload { platform: platform.key().into(), msg: msg.into() }
}

// ---------------------------------------------------------------------------
// UniFFI exports (app-wide state)

fn app_env() -> &'static PublishEnv {
    static ENV: OnceLock<PublishEnv> = OnceLock::new();
    ENV.get_or_init(PublishEnv::app)
}

fn app_queue() -> Result<&'static PublishQueue> {
    static Q: OnceLock<PublishQueue> = OnceLock::new();
    if let Some(q) = Q.get() {
        return Ok(q);
    }
    let env = app_env().clone();
    let q = PublishQueue::open(&env.data_dir.join("publish.db"), env)?;
    Ok(Q.get_or_init(|| q))
}

#[uniffi::export]
pub fn set_client_config(platform: PublishPlatform, client_id: String, client_secret: Option<String>) -> Result<()> {
    let env = app_env();
    save_client_config(&env.data_dir, env.store.as_ref(), platform, &client_id, client_secret.as_deref())
}

#[uniffi::export]
pub fn get_callback_port() -> Result<u16> {
    load_callback_port(&app_env().data_dir)
}

#[uniffi::export]
pub fn set_callback_port(port: u16) -> Result<()> {
    save_callback_port(&app_env().data_dir, port)
}

/// The exact redirect URL to register in each developer app.
#[uniffi::export]
pub fn publish_callback_url() -> Result<String> {
    Ok(callback_url(get_callback_port()?))
}

#[uniffi::export]
pub fn begin_sign_in(platform: PublishPlatform) -> Result<SignInStart> {
    oauth::begin_sign_in_with(app_env(), platform)
}

#[uniffi::export]
pub fn complete_sign_in(platform: PublishPlatform) -> Result<()> {
    oauth::complete_sign_in_with(app_env(), platform, std::time::Duration::from_secs(300))
}

#[uniffi::export]
pub fn sign_out(platform: PublishPlatform) -> Result<()> {
    oauth::sign_out_with(app_env().store.as_ref(), platform)
}

#[uniffi::export]
pub fn is_signed_in(platform: PublishPlatform) -> Result<bool> {
    oauth::is_signed_in_with(app_env().store.as_ref(), platform)
}

#[uniffi::export]
pub fn enqueue_publish(request: PublishRequest) -> Result<Vec<i64>> {
    app_queue()?.enqueue(&request)
}

#[uniffi::export]
pub fn list_jobs() -> Result<Vec<PublishJob>> {
    app_queue()?.list_jobs()
}

#[uniffi::export]
pub fn run_queue(sink: Arc<dyn ProgressSink>) -> Result<()> {
    app_queue()?.run(sink.as_ref())
}

#[uniffi::export]
pub fn retry_job(id: i64) -> Result<()> {
    app_queue()?.retry_job(id)
}

#[uniffi::export]
pub fn cancel_job(id: i64) -> Result<()> {
    app_queue()?.cancel_job(id)
}
