//! R-018, R-019, R-025: settings round-trip, relay route rejected, Instagram key never on disk.
//! Uses a temp data dir and an in-memory secret store (never the real Keychain).

use camhub_core::live::settings::{self, key_account, MemoryStore, SecretStore, StreamKeys};
use camhub_core::live::{LiveSettings, Platform};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

/// Tests that use the shared data dir run one at a time.
fn lock() -> MutexGuard<'static, ()> {
    static L: Mutex<()> = Mutex::new(());
    L.lock().unwrap_or_else(|e| e.into_inner())
}

/// One temp data dir for the whole test binary (env vars are process-wide).
fn data_dir() -> PathBuf {
    static DIR: OnceLock<tempfile::TempDir> = OnceLock::new();
    let d = DIR.get_or_init(|| tempfile::tempdir().unwrap());
    std::env::set_var("CAMHUB_DATA_DIR", d.path());
    d.path().to_path_buf()
}

fn all_bytes_under(dir: &std::path::Path) -> Vec<u8> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            out.extend(all_bytes_under(&p));
        } else {
            out.extend(std::fs::read(&p).unwrap());
        }
    }
    out
}

#[test]
fn settings_round_trip_through_exported_api() {
    let _g = lock();
    std::fs::remove_file(data_dir().join("live.json")).ok();
    let dir = data_dir();
    assert_eq!(settings::settings_path(), dir.join("live.json"));
    let first = camhub_core::live::live_settings_get().unwrap();
    assert_eq!(first.route, "direct", "default route is Direct from Mac");
    assert_eq!(first.youtube_server, "rtmps://a.rtmps.youtube.com:443/live2");

    let s = LiveSettings {
        platforms: vec![Platform::Youtube, Platform::X, Platform::X],
        youtube_server: "rtmp://a.rtmp.youtube.com/live2".into(),
        x_server: " rtmps://va.pscp.tv:443/x ".into(),
        route: "direct".into(),
    };
    camhub_core::live::live_settings_set(s).unwrap();
    let back = camhub_core::live::live_settings_get().unwrap();
    assert_eq!(back.platforms, vec![Platform::Youtube, Platform::X]);
    assert_eq!(back.x_server, "rtmps://va.pscp.tv:443/x");
    assert_eq!(back.route, "direct");
}

#[test]
fn relay_route_is_rejected_as_coming_later() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("live.json");
    let s = LiveSettings { route: "relay".into(), ..LiveSettings::default() };
    let err = settings::save(&path, &s).unwrap_err().to_string();
    assert!(err.contains("coming later"), "{err}");
    assert!(!path.exists(), "nothing written");
    assert!(settings::save(&path, &LiveSettings { route: "carrier pigeon".into(), ..Default::default() }).is_err());
    assert!(settings::save(&path, &LiveSettings { x_server: "http://nope".into(), ..Default::default() }).is_err());
    settings::save(&path, &LiveSettings::default()).unwrap();
    assert_eq!(settings::load(&path).unwrap(), LiveSettings::default());
}

#[test]
fn missing_file_gives_defaults() {
    let tmp = tempfile::tempdir().unwrap();
    assert_eq!(settings::load(&tmp.path().join("none.json")).unwrap(), LiveSettings::default());
}

#[test]
fn instagram_session_key_is_never_written_to_disk_or_keychain() {
    let _g = lock();
    let dir = data_dir();
    let store = Arc::new(MemoryStore::new());
    let keys = StreamKeys::new(store.clone());
    let secret = "IGLiveKey-123-do-not-store";

    keys.set(Platform::Instagram, secret, false).unwrap();
    assert_eq!(keys.get(Platform::Instagram).unwrap().as_deref(), Some(secret));
    assert!(store.is_empty(), "session key reached the secret store");
    assert!(!keys.has_saved(Platform::Instagram).unwrap());

    // Saving settings after the key was set must not leak it into live.json.
    settings::save(&settings::settings_path(), &LiveSettings {
        platforms: vec![Platform::Instagram],
        ..Default::default()
    })
    .unwrap();
    let bytes = all_bytes_under(&dir);
    assert!(!bytes.windows(secret.len()).any(|w| w == secret.as_bytes()), "key found on disk");

    keys.clear_session();
    assert_eq!(keys.get(Platform::Instagram).unwrap(), None, "gone after the session");
}

#[test]
fn saved_keys_go_to_the_secret_store_under_live_account() {
    let store = Arc::new(MemoryStore::new());
    let keys = StreamKeys::new(store.clone());
    keys.set(Platform::Youtube, "  yt-key  ", true).unwrap();
    assert_eq!(key_account(Platform::Youtube), "live:youtube:key");
    assert_eq!(store.get("live:youtube:key").unwrap().as_deref(), Some("yt-key"));
    assert!(keys.has_saved(Platform::Youtube).unwrap());
    // A session key overrides the saved one for this session only.
    keys.set(Platform::Youtube, "temp", false).unwrap();
    assert_eq!(keys.get(Platform::Youtube).unwrap().as_deref(), Some("temp"));
    keys.clear_session();
    assert_eq!(keys.get(Platform::Youtube).unwrap().as_deref(), Some("yt-key"));
    assert!(keys.set(Platform::X, "   ", true).is_err(), "empty key rejected");
    keys.forget_saved(Platform::Youtube).unwrap();
    assert!(!keys.has_saved(Platform::Youtube).unwrap());
}
