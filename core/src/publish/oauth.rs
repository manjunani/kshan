//! OAuth 2.0 sign-in: authorization code + PKCE with a loopback redirect.
//!
//! Tokens are stored only through `SecretStore` (the Keychain in the app) under
//! `<platform>:access`, `<platform>:refresh`, `<platform>:expires` (unix seconds).
//! `access_token` refreshes automatically when the token is about to expire.

use super::http::{with_query, Body, Http};
use super::{account, callback_url, load_callback_port, load_client_config, Endpoints, PublishPlatform, PublishEnv, SecretStore};
use crate::error::{CamError, Result};
use base64::Engine;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct SignInStart {
    /// URL to open in the browser.
    pub auth_url: String,
    /// Anti-CSRF value echoed back by the platform.
    pub state: String,
}

struct Pending {
    listener: TcpListener,
    verifier: String,
    state: String,
    redirect_uri: String,
    port: u16,
    attempt: u64,
}

/// Latest sign-in attempt per callback port. A newer `begin_sign_in` on the same port makes an
/// older `complete_sign_in` stop waiting, so a retry is never blocked by an abandoned attempt.
fn attempts() -> &'static Mutex<HashMap<u16, u64>> {
    static A: std::sync::OnceLock<Mutex<HashMap<u16, u64>>> = std::sync::OnceLock::new();
    A.get_or_init(Default::default)
}

fn is_current(port: u16, attempt: u64) -> bool {
    attempts().lock().unwrap().get(&port) == Some(&attempt)
}

/// Message for a callback port that another app holds.
pub fn port_busy_message(port: u16) -> String {
    format!(
        "port {port} is already in use by another app, so the sign-in callback cannot start. \
         Quit the app using port {port}, or change the callback port in Settings > Publishing accounts \
         and register the new callback URL in your developer app."
    )
}

/// Binds the loopback callback on `port`. Waits briefly for an older attempt of this app to let
/// go of the port; then fails with a message that names the port.
fn bind_callback(p: PublishPlatform, port: u16) -> Result<TcpListener> {
    let deadline = Instant::now() + Duration::from_millis(600);
    loop {
        match TcpListener::bind(("127.0.0.1", port)) {
            Ok(l) => return Ok(l),
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
                if Instant::now() > deadline {
                    return Err(auth_err(p, port_busy_message(port)));
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => return Err(auth_err(p, format!("cannot open the sign-in callback on port {port}: {e}"))),
        }
    }
}

fn pending() -> &'static Mutex<HashMap<PublishPlatform, Pending>> {
    static P: std::sync::OnceLock<Mutex<HashMap<PublishPlatform, Pending>>> = std::sync::OnceLock::new();
    P.get_or_init(Default::default)
}

fn auth_err(p: PublishPlatform, msg: impl Into<String>) -> CamError {
    CamError::Auth { platform: p.key().into(), msg: msg.into() }
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

fn random_string(len: usize) -> String {
    const CHARS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-._~";
    (0..len)
        .map(|_| CHARS[rand::random_range(0..CHARS.len())] as char)
        .collect()
}

/// PKCE S256 challenge for a verifier.
pub fn pkce_challenge(verifier: &str) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

fn scopes(p: PublishPlatform) -> &'static str {
    match p {
        PublishPlatform::YouTube => "https://www.googleapis.com/auth/youtube.upload",
        PublishPlatform::X => "tweet.read tweet.write users.read media.write offline.access",
        // Facebook Login for Business.
        PublishPlatform::Instagram => "instagram_basic,instagram_content_publish,pages_show_list,business_management",
    }
}

fn auth_endpoint(e: &Endpoints, p: PublishPlatform) -> &str {
    match p {
        PublishPlatform::YouTube => &e.google_auth,
        PublishPlatform::X => &e.x_auth,
        PublishPlatform::Instagram => &e.instagram_auth,
    }
}

/// Builds the authorization URL for a platform.
pub fn build_auth_url(
    e: &Endpoints,
    p: PublishPlatform,
    client_id: &str,
    redirect_uri: &str,
    state: &str,
    verifier: &str,
) -> Result<String> {
    let challenge = pkce_challenge(verifier);
    let mut q: Vec<(&str, &str)> = vec![
        ("response_type", "code"),
        ("client_id", client_id),
        ("redirect_uri", redirect_uri),
        ("scope", scopes(p)),
        ("state", state),
        ("code_challenge", &challenge),
        ("code_challenge_method", "S256"),
    ];
    if p == PublishPlatform::YouTube {
        q.push(("access_type", "offline"));
        q.push(("prompt", "consent"));
    }
    with_query(auth_endpoint(e, p), &q)
}

pub fn begin_sign_in_with(env: &PublishEnv, p: PublishPlatform) -> Result<SignInStart> {
    let (client_id, _) = load_client_config(&env.data_dir, env.store.as_ref(), p)?;
    let port = load_callback_port(&env.data_dir)?;
    // Supersede any earlier attempt on this port (any platform) and drop its listener.
    let attempt = {
        let mut a = attempts().lock().unwrap();
        let n = a.get(&port).copied().unwrap_or(0) + 1;
        a.insert(port, n);
        n
    };
    pending().lock().unwrap().retain(|_, v| v.port != port);
    let listener = bind_callback(p, port)?;
    let redirect_uri = callback_url(port);
    let verifier = random_string(64);
    let state = random_string(32);
    let auth_url = build_auth_url(&env.endpoints, p, &client_id, &redirect_uri, &state, &verifier)?;
    pending().lock().unwrap().insert(
        p,
        Pending { listener, verifier, state: state.clone(), redirect_uri, port, attempt },
    );
    Ok(SignInStart { auth_url, state })
}

/// Reads one HTTP request from the browser; returns the query parameters of its path.
fn read_callback(stream: &mut TcpStream) -> Result<Option<HashMap<String, String>>> {
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    let mut buf = Vec::new();
    let mut tmp = [0u8; 2048];
    while !buf.windows(4).any(|w| w == b"\r\n\r\n") && buf.len() < 64 * 1024 {
        let n = stream.read(&mut tmp)?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&tmp[..n]);
    }
    let head = String::from_utf8_lossy(&buf);
    let line = head.lines().next().unwrap_or("");
    let path = line.split_whitespace().nth(1).unwrap_or("");
    if !path.starts_with("/callback") {
        let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        return Ok(None);
    }
    let u = url::Url::parse(&format!("http://127.0.0.1{path}"))
        .map_err(|e| CamError::Parse { msg: e.to_string() })?;
    Ok(Some(u.query_pairs().into_owned().collect()))
}

fn reply_page(stream: &mut TcpStream, ok: bool) {
    let body = if ok {
        "<html><body><h2>Signed in to Kshan.</h2><p>You can close this window.</p></body></html>"
    } else {
        "<html><body><h2>Sign-in failed.</h2><p>Return to Kshan and try again.</p></body></html>"
    };
    let _ = write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
}

/// Waits for the browser redirect, checks `state`, exchanges the code and stores the tokens.
pub fn complete_sign_in_with(env: &PublishEnv, p: PublishPlatform, timeout: Duration) -> Result<()> {
    let pend = pending()
        .lock()
        .unwrap()
        .remove(&p)
        .ok_or_else(|| auth_err(p, "sign-in was not started"))?;
    pend.listener.set_nonblocking(true)?;
    let deadline = Instant::now() + timeout;
    let params = loop {
        match pend.listener.accept() {
            Ok((mut stream, _)) => {
                stream.set_nonblocking(false)?;
                match read_callback(&mut stream) {
                    Ok(Some(q)) => {
                        let ok = q.get("state") == Some(&pend.state) && q.contains_key("code");
                        reply_page(&mut stream, ok);
                        break q;
                    }
                    _ => continue,
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                if !is_current(pend.port, pend.attempt) {
                    return Err(auth_err(p, "sign-in was restarted"));
                }
                if Instant::now() > deadline {
                    return Err(auth_err(p, "timed out waiting for the browser"));
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(e) => return Err(e.into()),
        }
    };
    if let Some(err) = params.get("error") {
        let desc = params.get("error_description").cloned().unwrap_or_default();
        return Err(auth_err(p, format!("{err} {desc}").trim().to_string()));
    }
    if params.get("state") != Some(&pend.state) {
        return Err(auth_err(p, "state mismatch"));
    }
    // Instagram appends "#_" to the code.
    let code = params
        .get("code")
        .ok_or_else(|| auth_err(p, "no code in redirect"))?
        .trim_end_matches("#_")
        .to_string();
    exchange_code(env, p, &code, &pend.verifier, &pend.redirect_uri)
}

fn basic_auth(id: &str, secret: &str) -> String {
    format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode(format!("{id}:{secret}"))
    )
}

fn store_tokens(store: &dyn SecretStore, p: PublishPlatform, v: &serde_json::Value) -> Result<()> {
    let access = v["access_token"]
        .as_str()
        .ok_or_else(|| auth_err(p, format!("no access_token in response: {v}")))?;
    store.set(&account(p, "access"), access)?;
    if let Some(r) = v["refresh_token"].as_str() {
        store.set(&account(p, "refresh"), r)?;
    }
    let expires_in = v["expires_in"].as_i64().unwrap_or(3600);
    store.set(&account(p, "expires"), &(now() + expires_in).to_string())?;
    Ok(())
}

/// Posts to a token endpoint with the platform's client authentication.
fn token_request(
    http: &Http,
    url: &str,
    p: PublishPlatform,
    client_id: &str,
    secret: Option<&str>,
    mut form: Vec<(String, String)>,
) -> Result<serde_json::Value> {
    let mut headers = vec![("Accept", "application/json".to_string())];
    match (p, secret) {
        // X: confidential clients use HTTP Basic; public clients send client_id in the body.
        (PublishPlatform::X, Some(s)) => headers.push(("Authorization", basic_auth(client_id, s))),
        (PublishPlatform::X, None) => form.push(("client_id".into(), client_id.into())),
        (_, s) => {
            form.push(("client_id".into(), client_id.into()));
            if let Some(s) = s {
                form.push(("client_secret".into(), s.into()));
            }
        }
    }
    let r = http.send("POST", url, &headers, Body::Form(form))?;
    if !r.ok() {
        return Err(auth_err(p, format!("token endpoint returned {}: {}", r.status, r.text())));
    }
    r.json()
}

fn exchange_code(env: &PublishEnv, p: PublishPlatform, code: &str, verifier: &str, redirect: &str) -> Result<()> {
    let (client_id, secret) = load_client_config(&env.data_dir, env.store.as_ref(), p)?;
    let http = env.http();
    let e = &env.endpoints;
    let store = env.store.as_ref();
    let mut form = vec![
        ("grant_type".to_string(), "authorization_code".to_string()),
        ("code".to_string(), code.to_string()),
        ("redirect_uri".to_string(), redirect.to_string()),
    ];
    match p {
        PublishPlatform::YouTube | PublishPlatform::X => {
            form.push(("code_verifier".into(), verifier.into()));
            let url = if p == PublishPlatform::YouTube { &e.google_token } else { &e.x_token };
            let v = token_request(&http, url, p, &client_id, secret.as_deref(), form)?;
            store_tokens(store, p, &v)
        }
        PublishPlatform::Instagram => {
            // Facebook Login for Business: code -> short-lived user token -> long-lived
            // (about 60 days) -> IG business account id from the user's Pages.
            let secret = secret.ok_or_else(|| auth_err(p, "Instagram (Facebook Login) needs the app secret"))?;
            let url = with_query(
                &e.instagram_token,
                &[
                    ("client_id", client_id.as_str()),
                    ("client_secret", secret.as_str()),
                    ("redirect_uri", redirect),
                    ("code", code),
                    ("code_verifier", verifier),
                ],
            )?;
            let r = http.send("GET", &url, &[("Accept", "application/json".into())], Body::Empty)?;
            if !r.ok() {
                return Err(auth_err(p, format!("token endpoint returned {}: {}", r.status, r.text())));
            }
            let v = r.json()?;
            let short = v["access_token"]
                .as_str()
                .ok_or_else(|| auth_err(p, "no access_token in response"))?;
            let long = fb_exchange(&http, e, &client_id, &secret, short)?;
            store_tokens(store, p, &long)?;
            let token = long["access_token"].as_str().unwrap_or(short);
            let uid = ig_client(&http, e, token).user_id()?;
            store.set(&account(p, "user_id"), &uid)
        }
    }
}

/// Facebook long-lived user token (`grant_type=fb_exchange_token`); a missing `expires_in`
/// becomes 60 days.
fn fb_exchange(http: &Http, e: &Endpoints, client_id: &str, secret: &str, token: &str) -> Result<serde_json::Value> {
    let p = PublishPlatform::Instagram;
    let url = with_query(
        &e.instagram_token,
        &[
            ("grant_type", "fb_exchange_token"),
            ("client_id", client_id),
            ("client_secret", secret),
            ("fb_exchange_token", token),
        ],
    )?;
    let r = http.send("GET", &url, &[("Accept", "application/json".into())], Body::Empty)?;
    if !r.ok() {
        return Err(auth_err(p, format!("long-lived token exchange returned {}: {}", r.status, r.text())));
    }
    let mut v = r.json()?;
    if v["expires_in"].as_i64().is_none() {
        v["expires_in"] = serde_json::json!(60 * 86400);
    }
    Ok(v)
}

fn ig_client<'a>(http: &'a Http, e: &'a Endpoints, token: &'a str) -> super::instagram::InstagramClient<'a> {
    super::instagram::InstagramClient {
        http,
        graph: &e.instagram_graph,
        rupload: &e.instagram_rupload,
        version: &e.instagram_version,
        token,
        poll_interval: Duration::from_secs(5),
        max_polls: 1,
        retry_delay: Duration::from_secs(1),
    }
}

pub fn sign_out_with(store: &dyn SecretStore, p: PublishPlatform) -> Result<()> {
    for what in ["access", "refresh", "expires", "user_id"] {
        store.delete(&account(p, what))?;
    }
    Ok(())
}

pub fn is_signed_in_with(store: &dyn SecretStore, p: PublishPlatform) -> Result<bool> {
    Ok(store.get(&account(p, "access"))?.is_some()
        && (p == PublishPlatform::Instagram || store.get(&account(p, "refresh"))?.is_some()))
}

/// A valid access token, refreshed first when it expires within a minute
/// (Instagram long-lived tokens: within a week).
pub fn access_token(env: &PublishEnv, p: PublishPlatform) -> Result<String> {
    let store = env.store.as_ref();
    let access = store
        .get(&account(p, "access"))?
        .ok_or_else(|| auth_err(p, "not signed in"))?;
    let expires: i64 = store
        .get(&account(p, "expires"))?
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let margin = if p == PublishPlatform::Instagram { 7 * 86400 } else { 60 };
    if now() + margin < expires {
        return Ok(access);
    }
    refresh(env, p, &access)?;
    store
        .get(&account(p, "access"))?
        .ok_or_else(|| auth_err(p, "not signed in"))
}

fn refresh(env: &PublishEnv, p: PublishPlatform, access: &str) -> Result<()> {
    let http = env.http();
    let e = &env.endpoints;
    let store = env.store.as_ref();
    if p == PublishPlatform::Instagram {
        // Facebook has no refresh token: a still-valid long-lived token is exchanged again.
        let (client_id, secret) = load_client_config(&env.data_dir, store, p)?;
        let secret = secret.ok_or_else(|| auth_err(p, "Instagram (Facebook Login) needs the app secret"))?;
        let v = fb_exchange(&http, e, &client_id, &secret, access)
            .map_err(|_| auth_err(p, "Facebook session expired; sign in again"))?;
        return store_tokens(store, p, &v);
    }
    let refresh = store
        .get(&account(p, "refresh"))?
        .ok_or_else(|| auth_err(p, "session expired; sign in again"))?;
    let (client_id, secret) = load_client_config(&env.data_dir, store, p)?;
    let url = if p == PublishPlatform::YouTube { &e.google_token } else { &e.x_token };
    let form = vec![
        ("grant_type".to_string(), "refresh_token".to_string()),
        ("refresh_token".to_string(), refresh),
    ];
    let v = token_request(&http, url, p, &client_id, secret.as_deref(), form)?;
    store_tokens(store, p, &v)
}
