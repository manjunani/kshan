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

    // Scout's own set can only be stricter: its Allow cannot lift everyone's Never (and saving
    // already tightened it); a tool it does not list follows the rules for everyone.
    assert_eq!(r.agents[0].tools.iter().find(|t| t.tool == "record_clip").unwrap().mode, RuleMode::Never);
    assert!(matches!(eval(&r, "scout (self-reported)", "record_clip"), Gate::Refuse(m) if m.contains("never")));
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

#[test]
fn agent_sets_are_never_looser_even_unsaved() {
    // Rules built in memory (not normalized): evaluation itself takes the stricter of both.
    let mut r = rules::default_rules();
    set(&mut r.default_rules, "record_clip", RuleMode::Never);
    set(&mut r.default_rules, "snapshot", RuleMode::Ask);
    r.default_rules.limits = RuleLimits {
        max_gb_per_day: Some(1.0),
        quiet_start_minute: Some(22 * 60),
        quiet_end_minute: Some(23 * 60),
        allowed_destination_ids: Some(vec!["nas".into(), "usb".into()]),
    };
    let mut bot = AgentRules { agent: "bot".into(), tools: vec![], limits: RuleLimits::default() };
    set(&mut bot, "record_clip", RuleMode::Allow);
    set(&mut bot, "snapshot", RuleMode::Allow);
    set(&mut bot, "list_clips", RuleMode::Ask);
    bot.limits = RuleLimits {
        max_gb_per_day: Some(5.0),
        quiet_start_minute: Some(9 * 60),
        quiet_end_minute: Some(10 * 60),
        allowed_destination_ids: Some(vec!["usb".into(), "s3".into()]),
    };
    r.agents.push(bot);
    let a = "Bot (self-reported)";
    assert!(matches!(eval(&r, a, "record_clip"), Gate::Refuse(_)), "Allow does not lift Never");
    assert_eq!(eval(&r, a, "snapshot"), Gate::Ask, "Allow does not lift Ask");
    assert_eq!(eval(&r, a, "list_clips"), Gate::Ask, "a stricter mode applies");
    assert_eq!(rules::mode_for(&r, a, "snapshot"), RuleMode::Ask);
    // Both quiet hours apply.
    for when in [at(9, 30), at(22, 30)] {
        assert!(matches!(rules::evaluate(&r, a, "start_backup", &json!({}), 0, when), Gate::Refuse(m) if m.contains("Quiet")), "{when}");
    }
    // The lower daily limit (everyone's 1 GB) applies, not the agent's 5 GB.
    let gb = GB as u64;
    assert!(matches!(rules::evaluate(&r, a, "start_backup", &json!({}), gb, noon()), Gate::Refuse(m) if m.contains("Daily limit")));
    assert!(rules::over_limit(&r, a, 0, 2 * gb).is_some());
    // Destinations: only those both allow.
    assert_eq!(rules::allowed_destinations(&r, a), Some(vec!["usb".to_string()]));
    assert!(matches!(rules::evaluate(&r, a, "start_backup", &json!({ "destination_ids": ["s3"] }), 0, noon()), Gate::Refuse(_)));
    assert!(matches!(rules::evaluate(&r, a, "start_backup", &json!({ "destination_ids": ["nas"] }), 0, noon()), Gate::Refuse(_)));
    assert_eq!(rules::evaluate(&r, a, "start_backup", &json!({ "destination_ids": ["usb"] }), 0, noon()), Gate::Run);
    // get_rules shows what really applies.
    let j = rules::rules_json(&r, a);
    assert_eq!(j["limits"]["max_gb_per_day"], 1.0);
    assert_eq!(j["limits"]["allowed_destination_ids"], json!(["usb"]));

    // Saving tightens the agent's set: stricter modes, lower limit, destinations both allow.
    let n = rules::normalize(r).unwrap();
    let b = &n.agents[0];
    assert_eq!(b.tools.iter().find(|t| t.tool == "record_clip").unwrap().mode, RuleMode::Never);
    assert_eq!(b.tools.iter().find(|t| t.tool == "snapshot").unwrap().mode, RuleMode::Ask);
    assert_eq!(b.tools.iter().find(|t| t.tool == "list_clips").unwrap().mode, RuleMode::Ask);
    assert_eq!(b.limits.max_gb_per_day, Some(1.0));
    assert_eq!(b.limits.allowed_destination_ids, Some(vec!["usb".to_string()]));
}

#[test]
fn everyone_limit_counts_all_names_together() {
    let dir = tempfile::tempdir().unwrap();
    let mut r = rules::default_rules();
    r.default_rules.limits.max_gb_per_day = Some(1.0);
    let mut own = AgentRules { agent: "named".into(), tools: vec![], limits: RuleLimits::default() };
    own.limits.max_gb_per_day = Some(0.5);
    r.agents.push(own);
    rules::save_in(dir.path(), r).unwrap();
    let r = rules::load_in(dir.path());
    let gb = GB as u64;

    rules::add_usage_in(dir.path(), "first (self-reported)", gb / 2, noon()).unwrap();
    rules::add_usage_in(dir.path(), "second (self-reported)", gb / 2, noon()).unwrap();
    // A brand-new name does not get a fresh allowance.
    let fresh = rules::day_usage_in(dir.path(), "third (self-reported)", noon());
    assert_eq!((fresh.mine, fresh.everyone), (0, gb));
    assert!(matches!(rules::evaluate(&r, "third (self-reported)", "render_edit", &json!({}), fresh, noon()), Gate::Refuse(m) if m.contains("Daily limit")));
    // A per-agent set counts under its own key and the shared one; the shared limit still applies.
    let n = rules::day_usage_in(dir.path(), "named (self-reported)", noon());
    assert_eq!((n.mine, n.everyone), (0, gb));
    assert!(matches!(rules::evaluate(&r, "named (self-reported)", "export_clip", &json!({}), n, noon()), Gate::Refuse(_)));
    assert!(rules::reserve_usage_in(dir.path(), "named (self-reported)", 1, noon()).is_err(), "shared limit reached");

    // Next day: the agent's own 0.5 GB limit applies to its own count.
    let tomorrow = noon() + chrono::Duration::days(1);
    rules::reserve_usage_in(dir.path(), "named (self-reported)", gb / 2, tomorrow).unwrap();
    let n = rules::day_usage_in(dir.path(), "named", tomorrow);
    assert_eq!((n.mine, n.everyone), (gb / 2, gb / 2));
    let err = rules::reserve_usage_in(dir.path(), "named", 1, tomorrow).unwrap_err();
    assert!(err.contains("Daily limit"), "{err}");
    // Others still have the rest of the shared GB.
    rules::reserve_usage_in(dir.path(), "other", gb / 4, tomorrow).unwrap();
}

#[test]
fn reservations_are_atomic_and_settled() {
    let dir = tempfile::tempdir().unwrap();
    let mut r = rules::default_rules();
    r.default_rules.limits.max_gb_per_day = Some(1.0);
    rules::save_in(dir.path(), r).unwrap();
    let gb = GB as u64;
    // Ten parallel reservations of 0.3 GB: at most three fit in 1 GB.
    let ok = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|s| {
        for i in 0..10 {
            let (dir, ok) = (dir.path(), &ok);
            s.spawn(move || {
                if rules::reserve_usage_in(dir, &format!("agent-{i}"), gb * 3 / 10, noon()).is_ok() {
                    ok.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                }
            });
        }
    });
    assert_eq!(ok.load(std::sync::atomic::Ordering::SeqCst), 3);
    let u = rules::day_usage_in(dir.path(), "x", noon());
    assert_eq!(u.everyone, gb * 9 / 10);
    // The real size replaces the estimate, in both counts.
    rules::settle_usage_in(dir.path(), "agent-0", gb * 3 / 10, 1000, noon()).unwrap();
    let u = rules::day_usage_in(dir.path(), "agent-0", noon());
    assert!(u.everyone < gb * 9 / 10 && u.mine <= 1000, "{u:?}");
}

#[test]
fn mcp_names_cannot_pose_as_recipes_or_the_owner() {
    assert_eq!(rules::mcp_caller("claude-code"), "claude-code (self-reported)");
    assert_eq!(rules::mcp_caller("  bot\u{7}\n "), "bot (self-reported)");
    for bad in ["Recipe: Back up", "  recipe:x", "RECIPE:", "you", "You", "Kshan", "kshan (built-in)", "you (self-reported)", "\u{202E}", ""] {
        assert_eq!(rules::mcp_caller(bad), "unknown agent (self-reported)", "{bad:?}");
    }
    // A recipe's rule set is never matched by an MCP name.
    let mut r = rules::default_rules();
    let mut rec = AgentRules { agent: "Recipe: Back up".into(), tools: vec![], limits: RuleLimits::default() };
    set(&mut rec, "snapshot", RuleMode::Never);
    r.agents.push(rec);
    assert_eq!(eval(&r, &rules::mcp_caller("Recipe: Back up"), "snapshot"), Gate::Ask);
    assert!(rules::mcp_caller(&"a".repeat(100)).starts_with(&"a".repeat(60)));
}
