//! Reels via Facebook Login for Business against a mock; asserts the call sequences
//! of sign-in (code -> long-lived token -> IG business account) and the resumable publish.
#[path = "support_publish/mod.rs"]
mod support;

use camhub_core::publish::instagram::{self, InstagramClient};
use camhub_core::publish::oauth::{begin_sign_in_with, build_auth_url, complete_sign_in_with};
use camhub_core::publish::{account, save_callback_port, save_client_config, Endpoints, NoObserver, PublishPlatform, SecretStore};
use std::io::{Read, Write};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Duration;
use support::{MockServer, Reply};

fn accounts_reply() -> Reply {
    Reply::json(
        200,
        serde_json::json!({ "data": [
            { "id": "P0", "name": "No IG page" },
            { "id": "P1", "name": "Rides", "instagram_business_account": { "id": "1784" } }
        ] }),
    )
}

#[test]
fn auth_url_is_facebook_login_for_business() {
    let e = Endpoints::default();
    let url = build_auth_url(&e, PublishPlatform::Instagram, "app1", "http://127.0.0.1:9/callback", "st", "ver").unwrap();
    assert!(url.starts_with("https://www.facebook.com/v24.0/dialog/oauth?"), "{url}");
    let u = url::Url::parse(&url).unwrap();
    let scope = u.query_pairs().find(|(k, _)| k == "scope").unwrap().1.into_owned();
    assert_eq!(scope, "instagram_basic,instagram_content_publish,pages_show_list,business_management");
    assert_eq!(e.instagram_token, "https://graph.facebook.com/v24.0/oauth/access_token");
    assert_eq!(e.instagram_graph, "https://graph.facebook.com");
}

#[test]
fn sign_in_exchanges_code_and_finds_ig_account() {
    let mock = MockServer::start(|req| match (req.method.as_str(), req.path_only()) {
        ("GET", "/oauth/access_token") if req.query("code").is_some() => {
            assert_eq!(req.query("code").as_deref(), Some("CODE"));
            assert_eq!(req.query("client_id").as_deref(), Some("app1"));
            assert_eq!(req.query("client_secret").as_deref(), Some("sec"));
            assert!(req.query("redirect_uri").unwrap().ends_with("/callback"));
            Reply::json(200, serde_json::json!({ "access_token": "short", "token_type": "bearer", "expires_in": 3600 }))
        }
        ("GET", "/oauth/access_token") => {
            assert_eq!(req.query("grant_type").as_deref(), Some("fb_exchange_token"));
            assert_eq!(req.query("fb_exchange_token").as_deref(), Some("short"));
            Reply::json(200, serde_json::json!({ "access_token": "long", "token_type": "bearer" }))
        }
        ("GET", "/v24.0/me/accounts") => {
            assert_eq!(req.header("authorization"), Some("Bearer long"));
            accounts_reply()
        }
        _ => Reply::empty(404),
    });
    let dir = support::data_dir();
    let (env, store) = support::test_env(&mock.url, dir.path());
    save_client_config(&env.data_dir, store.as_ref(), PublishPlatform::Instagram, "app1", Some("sec")).unwrap();
    // A free port, so this test never depends on the default port being free.
    let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    save_callback_port(&env.data_dir, free).unwrap();
    let start = begin_sign_in_with(&env, PublishPlatform::Instagram).unwrap();
    let u = url::Url::parse(&start.auth_url).unwrap();
    let redirect = u.query_pairs().find(|(k, _)| k == "redirect_uri").unwrap().1.into_owned();
    let state = start.state.clone();
    // The "browser": follows the redirect with a code.
    let browser = std::thread::spawn(move || {
        let r = url::Url::parse(&redirect).unwrap();
        let mut s = std::net::TcpStream::connect((r.host_str().unwrap(), r.port().unwrap())).unwrap();
        write!(s, "GET /callback?code=CODE%23_&state={state} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
        let mut page = String::new();
        let _ = s.read_to_string(&mut page);
        page
    });
    complete_sign_in_with(&env, PublishPlatform::Instagram, Duration::from_secs(10)).unwrap();
    assert!(browser.join().unwrap().contains("Signed in"));
    assert_eq!(store.get(&account(PublishPlatform::Instagram, "access")).unwrap().as_deref(), Some("long"));
    assert_eq!(store.get(&account(PublishPlatform::Instagram, "user_id")).unwrap().as_deref(), Some("1784"));
    let expires: i64 = store.get(&account(PublishPlatform::Instagram, "expires")).unwrap().unwrap().parse().unwrap();
    assert!(expires > chrono::Utc::now().timestamp() + 59 * 86400, "long-lived token defaults to 60 days");
    assert_eq!(mock.calls(), vec!["GET /oauth/access_token", "GET /oauth/access_token", "GET /v24.0/me/accounts"]);
}

#[test]
fn reel_happy_path() {
    let dir = tempfile::tempdir().unwrap();
    let file = support::make_blob(dir.path(), "vertical.mp4", 300_000);
    let expected = std::fs::read(&file).unwrap();
    let polls = Arc::new(AtomicU32::new(0));
    let p2 = polls.clone();
    let mock = MockServer::start(move |req| match (req.method.as_str(), req.path_only()) {
        ("GET", "/v24.0/me/accounts") => accounts_reply(),
        ("POST", "/v24.0/1784/media") => {
            let v = req.json();
            assert_eq!(v["media_type"], "REELS");
            assert_eq!(v["upload_type"], "resumable");
            assert_eq!(req.query("upload_type").as_deref(), Some("resumable"));
            assert_eq!(v["caption"], "Sunset ride #gopro");
            assert_eq!(req.header("authorization"), Some("Bearer tok"));
            Reply::json(200, serde_json::json!({ "id": "C1", "uri": "https://rupload.facebook.com/ig-api-upload/v24.0/C1" }))
        }
        ("POST", "/ig-api-upload/v24.0/C1") => {
            assert_eq!(req.header("authorization"), Some("OAuth tok"));
            assert_eq!(req.header("offset"), Some("0"));
            assert_eq!(req.header("file_size"), Some("300000"));
            Reply::json(200, serde_json::json!({ "success": true, "message": "Upload successful." }))
        }
        ("GET", "/v24.0/C1") => {
            assert!(req.query("fields").unwrap().contains("status_code"));
            let n = p2.fetch_add(1, Ordering::SeqCst);
            let code = if n == 0 { "IN_PROGRESS" } else { "FINISHED" };
            Reply::json(200, serde_json::json!({ "id": "C1", "status_code": code }))
        }
        ("POST", "/v24.0/1784/media_publish") => {
            assert_eq!(req.json()["creation_id"], "C1");
            Reply::json(200, serde_json::json!({ "id": "M9" }))
        }
        ("GET", "/v24.0/M9") => Reply::json(200, serde_json::json!({ "permalink": "https://www.instagram.com/reel/abc/" })),
        _ => Reply::empty(404),
    });
    let http = camhub_core::publish::http::Http::new();
    let client = InstagramClient {
        http: &http,
        graph: &mock.url,
        rupload: &mock.url,
        version: "v24.0",
        token: "tok",
        poll_interval: Duration::from_millis(5),
        max_polls: 10,
        retry_delay: Duration::from_millis(5),
    };
    // No saved user id: it is looked up from the user's Pages first.
    let out = instagram::publish(&client, None, &file, "Sunset ride #gopro", &serde_json::json!({}), &NoObserver).unwrap();
    assert_eq!(out.remote_id, "M9");
    assert_eq!(out.url, "https://www.instagram.com/reel/abc/");
    assert_eq!(
        mock.calls(),
        vec![
            "GET /v24.0/me/accounts",
            "POST /v24.0/1784/media",
            "POST /ig-api-upload/v24.0/C1",
            "GET /v24.0/C1",
            "GET /v24.0/C1",
            "POST /v24.0/1784/media_publish",
            "GET /v24.0/M9",
        ]
    );
    let upload = &mock.requests()[2];
    assert!(upload.body == expected);
}
