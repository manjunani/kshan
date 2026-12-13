//! The sign-in callback listens on a fixed, configurable port so the redirect URL can be
//! registered exactly in each developer app (X and Meta compare it character for character).
#[path = "support_publish/mod.rs"]
mod support;

use camhub_core::publish::oauth::begin_sign_in_with;
use camhub_core::publish::{
    callback_url, load_callback_port, save_callback_port, save_client_config, PublishPlatform,
    DEFAULT_CALLBACK_PORT,
};

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn redirect_of(auth_url: &str) -> String {
    let u = url::Url::parse(auth_url).unwrap();
    u.query_pairs().find(|(k, _)| k == "redirect_uri").unwrap().1.into_owned()
}

#[test]
fn port_defaults_and_persists_next_to_client_ids() {
    let dir = support::data_dir();
    assert_eq!(load_callback_port(dir.path()).unwrap(), DEFAULT_CALLBACK_PORT);
    assert_eq!(callback_url(DEFAULT_CALLBACK_PORT), "http://127.0.0.1:47863/callback");
    let (env, store) = support::test_env("http://127.0.0.1:9", dir.path());
    save_client_config(&env.data_dir, store.as_ref(), PublishPlatform::X, "xid", None).unwrap();
    save_callback_port(dir.path(), 50123).unwrap();
    // Saving a client id later keeps the port, and the port keeps the client id.
    save_client_config(&env.data_dir, store.as_ref(), PublishPlatform::YouTube, "yid", None).unwrap();
    assert_eq!(load_callback_port(dir.path()).unwrap(), 50123);
    let cfg: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.path().join("publish.json")).unwrap()).unwrap();
    assert_eq!(cfg["x"]["client_id"], "xid");
    assert_eq!(cfg["callback_port"], 50123);
    assert!(save_callback_port(dir.path(), 80).is_err(), "privileged ports are refused");
}

#[test]
fn redirect_uri_uses_the_configured_port() {
    let dir = support::data_dir();
    let (env, store) = support::test_env("http://127.0.0.1:9", dir.path());
    save_client_config(&env.data_dir, store.as_ref(), PublishPlatform::YouTube, "yid", None).unwrap();
    let port = free_port();
    save_callback_port(&env.data_dir, port).unwrap();
    let start = begin_sign_in_with(&env, PublishPlatform::YouTube).unwrap();
    assert_eq!(redirect_of(&start.auth_url), format!("http://127.0.0.1:{port}/callback"));
    // The callback really listens there.
    assert!(std::net::TcpStream::connect(("127.0.0.1", port)).is_ok());
    // Starting again (a retry) reuses the same port instead of failing as busy.
    let again = begin_sign_in_with(&env, PublishPlatform::YouTube).unwrap();
    assert_eq!(redirect_of(&again.auth_url), format!("http://127.0.0.1:{port}/callback"));
}

#[test]
fn busy_port_gives_a_clear_error() {
    let dir = support::data_dir();
    let (env, store) = support::test_env("http://127.0.0.1:9", dir.path());
    save_client_config(&env.data_dir, store.as_ref(), PublishPlatform::X, "xid", None).unwrap();
    // Another app holds the port.
    let other = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = other.local_addr().unwrap().port();
    save_callback_port(&env.data_dir, port).unwrap();
    let err = begin_sign_in_with(&env, PublishPlatform::X).unwrap_err().to_string();
    assert!(err.contains(&format!("port {port}")), "{err}");
    assert!(err.contains("already in use"), "{err}");
    assert!(err.contains("Settings > Publishing accounts"), "{err}");
    drop(other);
}
