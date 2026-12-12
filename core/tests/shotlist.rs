//! R-052 to R-054: Claude shot planning (mock Messages API), label matching, arrange.
#[path = "support_publish/mod.rs"]
mod support;

use camhub_core::claude::{parse_response, ClaudeClient};
use camhub_core::common::NoProgress;
use camhub_core::edit::probe_path;
use camhub_core::error::CamError;
use camhub_core::shotlist::{
    arrange, delete_plan, list_plans, match_labels, match_shots, plan_shots_with, save_clip_labels, Shot,
};
use serde_json::json;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use support::{MockServer, Reply};

fn canned_plan() -> serde_json::Value {
    let shot = |name: &str, labels: &[&str]| {
        json!({"name": name, "purpose": format!("{name} purpose"), "hint": format!("{name} hint"), "labels": labels})
    };
    json!({
        "title": "Lake morning",
        "shots": [
            shot("Wide lake", &["Lake", "water", "sky", "tree"]),
            shot("Boat launch", &["boat", "lake", "people"]),
            shot("Breakfast", &["food", "table", "people"]),
            shot("Forest walk", &["tree", "forest", "path"]),
            shot("Sunset", &["sky", "sunset", "cloud"]),
            shot("Dog", &["dog", "grass"]),
        ]
    })
}

fn message(text: String) -> serde_json::Value {
    json!({
        "id": "msg_1", "type": "message", "role": "assistant", "model": "claude-opus-5-5",
        "stop_reason": "end_turn",
        "content": [{"type": "text", "text": text}],
        "usage": {"input_tokens": 10, "output_tokens": 10}
    })
}

/// One test owns the data dir (shared SQLite state).
#[test]
fn plan_match_and_arrange() {
    let dir = tempfile::tempdir().unwrap();
    std::env::set_var("CAMHUB_DATA_DIR", dir.path().join("data"));
    std::env::set_var("ANTHROPIC_API_KEY", "test");

    // First call is overloaded (529, retry-after 0), the retry succeeds.
    let hits = Arc::new(AtomicUsize::new(0));
    let h = hits.clone();
    let server = MockServer::start(move |_req| {
        if h.fetch_add(1, Ordering::SeqCst) == 0 {
            return Reply::json(529, json!({"type": "error", "error": {"type": "overloaded_error", "message": "busy"}}))
                .with_header("retry-after", "0");
        }
        Reply::json(200, message(canned_plan().to_string()))
    });
    let client = ClaudeClient::new(server.url.clone(), "test");
    let plan = plan_shots_with(&client, "  Morning at the lake with friends  ").unwrap();

    // Request shape (R-052).
    let reqs = server.requests();
    assert_eq!(reqs.len(), 2, "one retry");
    let r = &reqs[1];
    assert_eq!((r.method.as_str(), r.path_only()), ("POST", "/v1/messages"));
    assert_eq!(r.header("x-api-key"), Some("test"));
    assert_eq!(r.header("anthropic-version"), Some("2026-10-21"));
    assert_eq!(r.header("anthropic-beta"), Some("server-side-fallback-2026-07-01"));
    assert!(r.header("content-type").unwrap().starts_with("application/json"));
    let body = r.json();
    assert_eq!(body["model"], "claude-opus-5-5");
    assert_eq!(body["max_tokens"], 16000);
    assert_eq!(body["fallbacks"], "default");
    assert_eq!(body["output_config"]["effort"], "medium");
    assert_eq!(body["output_config"]["format"]["type"], "json_schema");
    assert_eq!(body["output_config"]["format"]["schema"]["type"], "object");
    for banned in ["temperature", "top_p", "top_k", "thinking"] {
        assert!(body.get(banned).is_none(), "{banned} must not be sent");
    }
    assert!(body["system"].as_str().unwrap().contains("shot"));
    assert_eq!(body["messages"][0]["role"], "user");
    let content = &body["messages"][0]["content"];
    assert_eq!(content[0]["type"], "text");
    assert!(content[0]["text"].as_str().unwrap().contains("Morning at the lake with friends"));

    // Parsed shots.
    assert_eq!(plan.title, "Lake morning");
    assert_eq!(plan.scene, "Morning at the lake with friends");
    assert_eq!(plan.shots.len(), 6);
    assert_eq!(plan.shots.iter().map(|s| s.id).collect::<Vec<_>>(), vec![1, 2, 3, 4, 5, 6]);
    assert_eq!(plan.shots[0].name, "Wide lake");
    assert_eq!(plan.shots[0].hint, "Wide lake hint");
    assert_eq!(plan.shots[0].labels, vec!["lake", "water", "sky", "tree"], "lowercased");
    assert_eq!(list_plans().unwrap(), vec![plan.clone()]);

    // Matching with fixture labels (R-053): shots 1-4 covered, 5 (sunset) and 6 (dog) missing.
    let a = support::make_clip(dir.path(), "a.mp4", 2, 320, 240);
    let b = support::make_clip(dir.path(), "b.mp4", 2, 640, 360);
    let (a, b) = (a.to_string_lossy().into_owned(), b.to_string_lossy().into_owned());
    save_clip_labels(b.clone(), vec!["Boat".into(), "Lake".into(), "people".into(), "paddle".into()]).unwrap();
    save_clip_labels(a.clone(), vec!["lake".into(), "water".into(), "sky".into(), "mountain".into()]).unwrap();
    save_clip_labels("/clips/brunch.mp4".into(), vec!["food".into(), "plate".into(), "people".into()]).unwrap();
    save_clip_labels("/clips/woods.mp4".into(), vec!["forest".into(), "tree".into()]).unwrap();
    save_clip_labels("/clips/car.mp4".into(), vec!["car".into(), "road".into()]).unwrap();
    let m = match_shots(plan.id).unwrap();
    let paths: Vec<Option<&str>> = m.iter().map(|x| x.clip_path.as_deref()).collect();
    assert_eq!(
        paths,
        vec![Some(a.as_str()), Some(b.as_str()), Some("/clips/brunch.mp4"), Some("/clips/woods.mp4"), None, None],
        "{m:?}"
    );
    assert!(m[..4].iter().all(|x| x.score > 0.0));
    assert!(m[4..].iter().all(|x| x.score == 0.0));
    assert!((m[0].score - 3.0 / 5.0).abs() < 1e-9, "lake water sky / 5 words");

    // Arrange (R-054): only real clips can be joined, so give the plan's other clips no match.
    save_clip_labels("/clips/brunch.mp4".into(), vec!["nothing".into()]).unwrap();
    save_clip_labels("/clips/woods.mp4".into(), vec!["nothing".into()]).unwrap();
    let out = dir.path().join("out/joined.mp4");
    arrange(plan.id, out.to_string_lossy().into_owned(), Arc::new(NoProgress)).unwrap();
    let info = probe_path(&out).unwrap();
    assert!((info.duration_s - 4.0).abs() < 0.2, "joined duration {}", info.duration_s);
    assert_eq!((info.width, info.height, info.video_codec.as_str()), (1920, 1080, "h264"));
    assert!((info.fps - 25.0).abs() < 0.01);

    delete_plan(plan.id).unwrap();
    assert!(list_plans().unwrap().is_empty());
    assert!(match_shots(plan.id).is_err());
}

#[test]
fn matching_uses_each_clip_once() {
    let shot = |id: u32, labels: &[&str]| Shot {
        id,
        name: String::new(),
        purpose: String::new(),
        hint: String::new(),
        labels: labels.iter().map(|s| s.to_string()).collect(),
    };
    let shots = vec![shot(1, &["beach", "sea"]), shot(2, &["beach", "people"])];
    let clips = vec![("/x.mp4".to_string(), vec!["beach".to_string(), "sea".to_string(), "people".to_string()])];
    let m = match_labels(&shots, &clips);
    assert_eq!(m[0].clip_path.as_deref(), Some("/x.mp4"));
    assert_eq!(m[1].clip_path, None, "clip already used");
    assert_eq!(m[1].score, 0.0);
}

#[test]
fn auth_refusal_and_cutoff_errors() {
    let server = MockServer::start(|_| {
        Reply::json(401, json!({"type": "error", "error": {"type": "authentication_error", "message": "invalid x-api-key"}}))
    });
    let err = ClaudeClient::new(server.url.clone(), "bad").post(&json!({})).unwrap_err();
    assert!(matches!(&err, CamError::Auth { platform, .. } if platform == "claude"), "{err:?}");

    let server = MockServer::start(|_| {
        Reply::json(400, json!({"type": "error", "error": {"type": "invalid_request_error", "message": "bad schema"}}))
    });
    let err = ClaudeClient::new(server.url.clone(), "k").post(&json!({})).unwrap_err();
    assert!(err.to_string().contains("bad schema"), "{err}");
    assert_eq!(server.requests().len(), 1, "4xx is not retried");

    let refusal = json!({"stop_reason": "refusal", "stop_details": {"category": "cyber"}, "content": []});
    assert!(parse_response(&refusal).unwrap_err().to_string().contains("cyber"));
    let cut = json!({"stop_reason": "max_tokens", "content": [{"type": "text", "text": "{"}]});
    assert!(parse_response(&cut).unwrap_err().to_string().contains("max_tokens"));
    let thinking_first = json!({"stop_reason": "end_turn", "content": [
        {"type": "thinking", "thinking": "..."}, {"type": "text", "text": "{\"ok\": true}"}]});
    assert_eq!(parse_response(&thinking_first).unwrap(), json!({"ok": true}));
}
