//! Harness rules: Allow / Ask / Never per tool, per-agent sets, quiet hours, the daily GB limit,
//! allowed backup destinations, protections no rule can weaken, and storage. Offline, no camera.

use camhub_core::harness::rules::{self, Gate, GB};
use camhub_core::harness::{AgentRules, HarnessRules, RuleLimits, RuleMode, ToolRule};
use chrono::{NaiveDate, NaiveDateTime};
use serde_json::json;

fn at(h: u32, m: u32) -> NaiveDateTime {
    NaiveDate::from_ymd_opt(2026, 12, 14).unwrap().and_hms_opt(h, m, 0).unwrap()
}

fn noon() -> NaiveDateTime {
    at(12, 0)
}

fn set(r: &mut AgentRules, tool: &str, mode: RuleMode) {
    match r.tools.iter_mut().find(|t| t.tool == tool) {
        Some(t) => t.mode = mode,
        None => r.tools.push(ToolRule { tool: tool.into(), mode }),
    }
}

fn eval(r: &HarnessRules, caller: &str, tool: &str) -> Gate {
    rules::evaluate(r, caller, tool, &json!({}), 0, noon())
}

#[test]
fn defaults_keep_todays_behaviour() {
    let r = rules::default_rules();
    let a = "claude-code (self-reported)";
    for t in ["camera_status", "list_clips", "find_highlights", "propose_edit", "backup_status", "start_backup", "list_library", "get_rules", "start_video_job", "claim_task"] {
        assert_eq!(eval(&r, a, t), Gate::Run, "{t}");
    }
    for t in ["snapshot", "record_clip", "render_edit", "publish_video", "delete_from_camera", "add_source", "export_clip", "set_recipe_enabled"] {
        assert_eq!(eval(&r, a, t), Gate::Ask, "{t}");
    }
    // Unknown tools are treated as actions that ask.
    assert_eq!(eval(&r, a, "something_new"), Gate::Ask);
    // Every catalog tool has a plain label and a kind.
    for t in rules::tools() {
        assert!(!t.label.is_empty() && ["read", "action", "delete"].contains(&t.kind.as_str()), "{t:?}");
    }
}

#[test]
fn allow_ask_never_and_per_agent_sets() {
    let mut r = rules::default_rules();
    set(&mut r.default_rules, "record_clip", RuleMode::Never);
    let mut scout = AgentRules { agent: "Scout (self-reported)".into(), tools: vec![], limits: RuleLimits::default() };
    set(&mut scout, "record_clip", RuleMode::Allow);
    set(&mut scout, "list_clips", RuleMode::Never);
    r.agents.push(scout);
    let r = rules::normalize(r).unwrap();
    assert_eq!(r.agents[0].agent, "Scout", "the self-reported mark is not part of the name");

    // Scout's own set wins; a tool it does not list follows the rules for everyone.
    assert_eq!(eval(&r, "scout (self-reported)", "record_clip"), Gate::Run);
    assert!(matches!(eval(&r, "Scout (self-reported)", "list_clips"), Gate::Refuse(m) if m.contains("never")));
    assert_eq!(eval(&r, "scout (self-reported)", "snapshot"), Gate::Ask);
    // Everyone else: Never.
    match eval(&r, "other (self-reported)", "record_clip") {
        Gate::Refuse(m) => assert!(m.contains("never") && m.contains("record a clip"), "{m}"),
        g => panic!("{g:?}"),
    }
    assert_eq!(eval(&r, "other (self-reported)", "list_clips"), Gate::Run);
    // Recipes are matched by their caller name too.
    assert!(matches!(eval(&r, "Recipe: Back up", "record_clip"), Gate::Refuse(_)));
}

#[test]
fn quiet_hours_stop_actions_not_reads() {
    let mut r = rules::default_rules();
    r.default_rules.limits.quiet_start_minute = Some(22 * 60);
    r.default_rules.limits.quiet_end_minute = Some(7 * 60);
    let r = rules::normalize(r).unwrap();
    let ev = |t: &str, when| rules::evaluate(&r, "a", t, &json!({}), 0, when);
    for when in [at(23, 30), at(0, 0), at(6, 59)] {
        match ev("start_backup", when) {
            Gate::Refuse(m) => assert!(m.contains("Quiet hours") && m.contains("22:00") && m.contains("07:00"), "{m}"),
            g => panic!("{when}: {g:?}"),
        }
        assert_eq!(ev("list_clips", when), Gate::Run, "reading stays allowed");
    }
    assert_eq!(ev("start_backup", at(7, 0)), Gate::Run);
    assert_eq!(ev("start_backup", at(21, 59)), Gate::Run);

    // A window inside one day.
    let mut d = rules::default_rules();
    d.default_rules.limits.quiet_start_minute = Some(9 * 60);
    d.default_rules.limits.quiet_end_minute = Some(17 * 60);
    assert!(matches!(rules::evaluate(&d, "a", "record_clip", &json!({}), 0, noon()), Gate::Refuse(_)));
    assert_eq!(rules::evaluate(&d, "a", "record_clip", &json!({}), 0, at(18, 0)), Gate::Ask);
}

#[test]
fn daily_limit_and_destinations() {
    let mut r = rules::default_rules();
    r.default_rules.limits.max_gb_per_day = Some(1.0);
    r.default_rules.limits.allowed_destination_ids = Some(vec!["nas".into()]);
    let r = rules::normalize(r).unwrap();
    let used = GB as u64;
    for t in ["start_backup", "render_edit", "export_clip"] {
        match rules::evaluate(&r, "a", t, &json!({}), used, noon()) {
            Gate::Refuse(m) => assert!(m.contains("Daily limit"), "{m}"),
            g => panic!("{t}: {g:?}"),
        }
    }
    assert_eq!(rules::evaluate(&r, "a", "list_clips", &json!({}), used, noon()), Gate::Run);
    assert_eq!(rules::evaluate(&r, "a", "start_backup", &json!({}), used / 2, noon()), Gate::Run);
    assert!(rules::over_limit(&r, "a", used / 2, used).is_some());
    assert!(rules::over_limit(&r, "a", used / 2, used / 4).is_none());

    let ok = json!({ "destination_ids": ["nas"] });
    let bad = json!({ "destination_ids": ["nas", "s3-cloud"] });
    assert_eq!(rules::evaluate(&r, "a", "start_backup", &ok, 0, noon()), Gate::Run);
    match rules::evaluate(&r, "a", "start_backup", &bad, 0, noon()) {
        Gate::Refuse(m) => assert!(m.contains("s3-cloud") && !m.contains("nas,"), "{m}"),
        g => panic!("{g:?}"),
    }
    assert_eq!(rules::allowed_destinations(&r, "a"), Some(vec!["nas".to_string()]));
}

#[test]
fn protections_cannot_be_weakened() {
    let mut r = rules::default_rules();
    set(&mut r.default_rules, "publish_video", RuleMode::Allow);
    set(&mut r.default_rules, "delete_from_camera", RuleMode::Allow);
    let r = rules::normalize(r).unwrap();
    let ev = |args| rules::evaluate(&r, "a", "publish_video", &args, 0, noon());
    assert_eq!(ev(json!({ "privacy": "private" })), Gate::Run);
    assert_eq!(ev(json!({ "privacy": "unlisted" })), Gate::Run);
    assert_eq!(ev(json!({ "privacy": "public" })), Gate::Ask, "public uploads always ask");
    // Delete may be allowed; the checked-copy rule lives in the backup module and is shown here.
    assert_eq!(eval(&r, "a", "delete_from_camera"), Gate::Run);
    let note = rules::tools().into_iter().find(|t| t.tool == "delete_from_camera").unwrap().note.unwrap();
    assert!(note.contains("checked backup copy"), "{note}");
    // Agents read rules, and are told they cannot change them.
    let j = rules::rules_json(&r, "a (self-reported)");
    assert_eq!(j["tools"].as_array().unwrap().len(), rules::tools().len());
    assert!(j["fixed"].to_string().contains("cannot change"));
    assert!(!rules::tools().iter().any(|t| t.tool.contains("set_rules")), "no tool changes rules");
}

#[test]
fn normalize_rejects_bad_rules() {
    let mut r = rules::default_rules();
    r.default_rules.tools.retain(|t| t.tool != "snapshot");
    r.default_rules.tools.push(ToolRule { tool: "made_up".into(), mode: RuleMode::Allow });
    let n = rules::normalize(r.clone()).unwrap();
    assert!(n.default_rules.tools.iter().any(|t| t.tool == "snapshot" && t.mode == RuleMode::Ask), "missing tools get their default");
    assert!(!n.default_rules.tools.iter().any(|t| t.tool == "made_up"));

    let mut dup = rules::default_rules();
    for name in ["Bot", "bot (self-reported)"] {
        dup.agents.push(AgentRules { agent: name.into(), tools: vec![], limits: RuleLimits::default() });
    }
    assert!(rules::normalize(dup).is_err());
    let mut half = rules::default_rules();
    half.default_rules.limits.quiet_start_minute = Some(60);
    assert!(rules::normalize(half).is_err());
    let mut zero = rules::default_rules();
    zero.default_rules.limits.max_gb_per_day = Some(0.0);
    assert!(rules::normalize(zero).is_err());
    let mut late = rules::default_rules();
    late.default_rules.limits.quiet_start_minute = Some(24 * 60);
    late.default_rules.limits.quiet_end_minute = Some(0);
    assert!(rules::normalize(late).is_err());
}

#[test]
fn storage_and_usage() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(rules::load_in(dir.path()), rules::default_rules());
    let mut r = rules::default_rules();
    set(&mut r.default_rules, "snapshot", RuleMode::Never);
    r.default_rules.limits.max_gb_per_day = Some(2.5);
    let saved = rules::save_in(dir.path(), r).unwrap();
    assert_eq!(rules::load_in(dir.path()), saved);
    // A broken file falls back to the defaults, never to fewer protections.
    std::fs::write(dir.path().join("rules.json"), b"{ not json").unwrap();
    assert_eq!(rules::load_in(dir.path()), rules::default_rules());

    rules::add_usage_in(dir.path(), "Bot (self-reported)", 100, noon()).unwrap();
    rules::add_usage_in(dir.path(), "bot", 50, at(13, 0)).unwrap();
    assert_eq!(rules::usage_in(dir.path(), "BOT", noon()), 150);
    assert_eq!(rules::usage_in(dir.path(), "other", noon()), 0);
    let tomorrow = at(12, 0) + chrono::Duration::days(1);
    assert_eq!(rules::usage_in(dir.path(), "bot", tomorrow), 0, "a new day starts at zero");
    rules::add_usage_in(dir.path(), "bot", 7, tomorrow).unwrap();
    assert_eq!(rules::usage_in(dir.path(), "bot", tomorrow), 7);
}
