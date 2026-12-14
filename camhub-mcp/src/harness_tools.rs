//! Tools that give agents what the app can already do: SD cards and folders (list_sources,
//! add_source, remove_source), the whole library (list_library), trimmed exports (export_clip),
//! recipes (list_recipes, set_recipe_enabled) and the owner's rules (get_rules, read-only).

use crate::backup_tools::str_list;
use camhub_core::agentlink;
use camhub_core::backup::BackupManager;
use camhub_core::camera::MediaKind;
use camhub_core::harness::{self, recipes};
use camhub_core::sources;
use camhub_core::studio;
use serde_json::{json, Value};

/// Most folder clips list_library returns.
pub const MAX_FOLDER_CLIPS: usize = 500;

fn str_arg(args: &Value, key: &str) -> Result<String, String> {
    args.get(key).and_then(|v| v.as_str()).map(String::from).ok_or_else(|| format!("{key} is required"))
}

pub fn list_sources() -> Result<String, String> {
    let all = sources::list_sources().map_err(|e| e.to_string())?;
    let out: Vec<Value> = all.iter().map(|s| json!({ "id": s.id, "path": s.path, "label": s.label, "added_unix": s.added_unix })).collect();
    Ok(Value::Array(out).to_string())
}

/// add_source's arguments with the folder resolved to its real path (symlinks followed) and
/// checked (exists, is a folder, not the disk, home or a system folder, not added yet). Run
/// before the approval, so the owner sees the real folder.
pub fn source_args(args: &Value) -> Result<Value, String> {
    let path = str_arg(args, "path")?;
    let real = sources::source_folder(&path).map_err(|e| e.to_string())?.to_string_lossy().into_owned();
    if let Some(s) = sources::list_sources().map_err(|e| e.to_string())?.into_iter().find(|s| s.path == real) {
        return Err(format!("already added: {} is the source \"{}\" (id {})", sources::visible_text(&real), s.label, s.id));
    }
    let mut out = args.clone();
    out["path"] = json!(real);
    Ok(out)
}

/// (result JSON, audit note). `args` come from `source_args`: the folder must still resolve to
/// the path the owner approved.
pub fn add_source(args: &Value) -> Result<(String, String), String> {
    let path = str_arg(args, "path")?;
    let now = sources::source_folder(&path).map_err(|e| e.to_string())?;
    if now.to_string_lossy() != path.as_str() {
        return Err(format!("not added: {} changed after it was approved", sources::visible_text(&path)));
    }
    let label = args.get("label").and_then(|l| l.as_str()).unwrap_or_default().to_string();
    let s = sources::add_source(path, label).map_err(|e| e.to_string())?;
    let note = format!("added source {}: {}", s.id, s.path);
    Ok((json!({ "id": s.id, "path": s.path, "label": s.label, "added_unix": s.added_unix }).to_string(), note))
}

pub fn remove_source(args: &Value) -> Result<(String, String), String> {
    let id = str_arg(args, "id")?;
    sources::remove_source(id.clone()).map_err(|e| e.to_string())?;
    Ok((json!({ "id": id, "removed": true, "message": "Removed from Kshan; the files are still there." }).to_string(), format!("removed source {id}")))
}

/// Camera clips with backup status, folder clips, and backed-up copies on this Mac. `include`
/// narrows it to some of "camera", "folders", "backups".
pub fn list_library(args: &Value) -> Result<String, String> {
    let include = str_list(args, "include")?.unwrap_or_else(|| vec!["camera".into(), "folders".into(), "backups".into()]);
    for i in &include {
        if !["camera", "folders", "backups"].contains(&i.as_str()) {
            return Err(format!("include takes camera, folders and backups, not {i:?}"));
        }
    }
    let want = |k: &str| include.iter().any(|i| i == k);
    let m = BackupManager::system();
    let mut out = serde_json::Map::new();
    if want("camera") {
        match agentlink::camera().and_then(|cam| m.clip_backup_status(cam.as_ref(), None)) {
            Ok(st) => {
                let clips: Vec<Value> = st
                    .iter()
                    .map(|c| json!({ "path": c.path, "name": c.name, "size_bytes": c.size_bytes,
                        "backed_up": !c.verified_destination_ids.is_empty(),
                        "verified_destination_ids": c.verified_destination_ids, "missing_destination_ids": c.missing_destination_ids }))
                    .collect();
                out.insert("camera_connected".into(), json!(true));
                out.insert("camera".into(), Value::Array(clips));
            }
            Err(e) => {
                out.insert("camera_connected".into(), json!(false));
                out.insert("camera".into(), json!([]));
                out.insert("camera_note".into(), json!(format!("camera not reachable: {e}")));
            }
        }
    }
    if want("folders") {
        let mut clips = Vec::new();
        let mut truncated = false;
        for s in sources::list_sources().map_err(|e| e.to_string())? {
            let found = sources::source_clips(s.id.clone()).unwrap_or_default();
            for c in found {
                if clips.len() >= MAX_FOLDER_CLIPS {
                    truncated = true;
                    break;
                }
                let kind = match c.kind {
                    MediaKind::Video => "video",
                    MediaKind::Photo => "photo",
                    MediaKind::Other => "other",
                };
                clips.push(json!({ "source_id": s.id, "source_label": s.label, "path": c.path, "name": c.name, "kind": kind,
                    "size_bytes": c.size_bytes, "duration_s": c.duration_s, "created_unix": c.created_unix }));
            }
        }
        out.insert("folders".into(), Value::Array(clips));
        if truncated {
            out.insert("folders_note".into(), json!(format!("only the first {MAX_FOLDER_CLIPS} folder clips")));
        }
    }
    if want("backups") {
        let b: Vec<Value> = m
            .local_backups()
            .map_err(|e| e.to_string())?
            .iter()
            .map(|b| json!({ "clip_path": b.clip_path, "destination_id": b.destination_id, "destination_name": b.destination_name,
                "local_file": b.local_file, "size_bytes": b.size_bytes, "verified_at": b.verified_at }))
            .collect();
        out.insert("backups".into(), Value::Array(b));
    }
    Ok(Value::Object(out).to_string())
}

/// export_clip's one-segment edit plan, checked against the clip (before any approval).
pub fn export_plan(args: &Value) -> Result<studio::CheckedPlan, String> {
    let path = str_arg(args, "path")?;
    let num = |k: &str| args.get(k).and_then(|v| v.as_f64()).ok_or_else(|| format!("{k} is required (seconds)"));
    let (start, end) = (num("start_s")?, num("end_s")?);
    let aspect = args.get("aspect").and_then(|a| a.as_str()).unwrap_or("16:9");
    let stem = std::path::Path::new(&path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "clip".into());
    let clean: String = stem.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.')).take(60).collect();
    let name = args.get("name").and_then(|n| n.as_str()).map(String::from).unwrap_or_else(|| format!("{} export", if clean.is_empty() { "clip" } else { &clean }));
    let plan = studio::parse_plan(&json!({ "name": name, "aspect": aspect, "segments": [{ "path": path, "in_s": start, "out_s": end }] }))?;
    studio::check_plan(&plan).map_err(|errors| format!("export_clip was not run: {}", errors.join("; ")))
}

pub fn list_recipes() -> Result<String, String> {
    let all = recipes::load_in(&harness::harness_dir());
    let out: Vec<Value> = all
        .iter()
        .map(|r| json!({ "id": r.id, "name": r.name, "enabled": r.enabled, "when": r.when.words(), "does": r.words(),
            "last_run": r.last_run, "last_result": r.last_result }))
        .collect();
    Ok(Value::Array(out).to_string())
}

pub fn set_recipe_enabled(caller: &str, args: &Value) -> Result<(String, String), String> {
    let id = str_arg(args, "id")?;
    let enabled = args.get("enabled").and_then(|e| e.as_bool()).ok_or("enabled is required (true or false)")?;
    let r = recipes::set_enabled_in(&harness::harness_dir(), caller, &id, enabled).map_err(|e| e.to_string())?;
    let note = format!("turned {} recipe {}", if enabled { "on" } else { "off" }, r.id);
    Ok((json!({ "id": r.id, "name": r.name, "enabled": r.enabled }).to_string(), note))
}

pub fn get_rules(caller: &str) -> Result<String, String> {
    Ok(harness::rules_json_for(caller).to_string())
}
