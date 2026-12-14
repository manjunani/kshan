//! Shot list: Claude plans shots for a scene, clips are matched to shots by
//! on-device Vision labels, and "Arrange" joins the matched clips in shot order.
//!
//! Plans, clip labels and assignments live in `data_dir()/shotlist.db`.

use crate::claude::ClaudeClient;
use crate::common::{data_dir, ProgressSink};
use crate::edit::{ff_command, ffmpeg_path, ffprobe_path, probe_path, require_videotoolbox, videotoolbox_args};
use crate::error::{CamError, Result};
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;

const MIN_SHOTS: usize = 5;
const MAX_SHOTS: usize = 10;
const MAX_LABELS: usize = 6;

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct Shot {
    /// 1-based position in the plan.
    pub id: u32,
    pub name: String,
    pub purpose: String,
    pub hint: String,
    /// Lowercase visual keywords, as Apple Vision image classification might produce.
    pub labels: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct ShotPlan {
    pub id: i64,
    /// Unix seconds.
    pub created_at: i64,
    pub scene: String,
    pub title: String,
    pub shots: Vec<Shot>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct ShotMatch {
    pub shot_id: u32,
    /// None when no clip matches (shown as missing).
    pub clip_path: Option<String>,
    /// Jaccard overlap of label words, 0..1; 0 means missing.
    pub score: f64,
}

const SYSTEM: &str = "You are a shot planner for a solo creator filming with a GoPro HERO12. \
Given a scene, plan the shots they should capture so the footage cuts into one short video. \
Return between 5 and 10 shots in the order they should appear in the edit. For each shot give a \
short name, its purpose in the story, and a practical hint for framing or camera position. \
For `labels` give 3 to 6 lowercase single-word visual keywords that an on-device image \
classifier (Apple Vision VNClassifyImageRequest) would likely produce for a frame of that shot, \
for example lake, boat, people, sky, food, tree, beach, road, car, building, dog.";

/// JSON schema for the planner's structured output.
pub fn plan_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "title": {"type": "string"},
            "shots": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "name": {"type": "string"},
                        "purpose": {"type": "string"},
                        "hint": {"type": "string"},
                        "labels": {"type": "array", "items": {"type": "string"}}
                    },
                    "required": ["name", "purpose", "hint", "labels"],
                    "additionalProperties": false
                }
            }
        },
        "required": ["title", "shots"],
        "additionalProperties": false
    })
}

fn norm_labels(labels: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for l in labels {
        let l = l.trim().to_lowercase();
        if !l.is_empty() && !out.contains(&l) {
            out.push(l);
        }
    }
    out
}

/// Turns the model's JSON into shots (ids 1..n, at most 10, labels cleaned).
pub fn parse_plan(v: &Value) -> Result<(String, Vec<Shot>)> {
    let title = v["title"].as_str().unwrap_or("Shot list").trim().to_string();
    let arr = v["shots"].as_array().ok_or_else(|| CamError::Parse { msg: "plan has no shots".into() })?;
    let mut shots = Vec::new();
    for s in arr.iter().take(MAX_SHOTS) {
        let text = |k: &str| s[k].as_str().unwrap_or("").trim().to_string();
        let labels: Vec<String> = s["labels"]
            .as_array()
            .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
            .unwrap_or_default();
        let mut labels = norm_labels(&labels);
        labels.truncate(MAX_LABELS);
        shots.push(Shot { id: shots.len() as u32 + 1, name: text("name"), purpose: text("purpose"), hint: text("hint"), labels });
    }
    if shots.is_empty() {
        return Err(CamError::Parse { msg: "Claude returned no shots".into() });
    }
    if shots.len() < MIN_SHOTS {
        log::warn!("shot plan has only {} shots", shots.len());
    }
    Ok((title, shots))
}

fn open_db() -> Result<Connection> {
    let dir = data_dir();
    std::fs::create_dir_all(&dir)?;
    let conn = Connection::open(dir.join("shotlist.db"))?;
    conn.busy_timeout(std::time::Duration::from_secs(10))?;
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS plans (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            created_at INTEGER NOT NULL,
            scene TEXT NOT NULL,
            title TEXT NOT NULL);
         CREATE TABLE IF NOT EXISTS shots (
            plan_id INTEGER NOT NULL,
            shot_id INTEGER NOT NULL,
            name TEXT NOT NULL,
            purpose TEXT NOT NULL,
            hint TEXT NOT NULL,
            labels TEXT NOT NULL,
            PRIMARY KEY (plan_id, shot_id));
         CREATE TABLE IF NOT EXISTS clip_labels (
            clip_path TEXT PRIMARY KEY,
            labels TEXT NOT NULL);
         CREATE TABLE IF NOT EXISTS assignments (
            plan_id INTEGER NOT NULL,
            shot_id INTEGER NOT NULL,
            clip_path TEXT,
            score REAL NOT NULL,
            PRIMARY KEY (plan_id, shot_id));",
    )?;
    Ok(conn)
}

/// Stores a plan and returns it with its id.
pub fn save_plan(scene: &str, title: &str, shots: Vec<Shot>) -> Result<ShotPlan> {
    let mut conn = open_db()?;
    let created_at = chrono::Utc::now().timestamp();
    let tx = conn.transaction()?;
    tx.execute("INSERT INTO plans (created_at, scene, title) VALUES (?1, ?2, ?3)", params![created_at, scene, title])?;
    let id = tx.last_insert_rowid();
    for s in &shots {
        tx.execute(
            "INSERT INTO shots (plan_id, shot_id, name, purpose, hint, labels) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![id, s.id, s.name, s.purpose, s.hint, serde_json::to_string(&s.labels)?],
        )?;
    }
    tx.commit()?;
    Ok(ShotPlan { id, created_at, scene: scene.to_string(), title: title.to_string(), shots })
}

/// Plans shots with the given client and stores the plan (Rust entry point, used by tests).
pub fn plan_shots_with(client: &ClaudeClient, scene: &str) -> Result<ShotPlan> {
    let text = format!("Scene: {}\n\nPlan the shot list.", scene.trim());
    let v = client.structured(SYSTEM, &text, &[], &plan_schema())?;
    let (title, shots) = parse_plan(&v)?;
    save_plan(scene.trim(), &title, shots)
}

/// Asks Claude for a 5 to 10 shot list for `scene` and stores it.
#[uniffi::export]
pub fn plan_shots(scene: String) -> Result<ShotPlan> {
    plan_shots_with(&ClaudeClient::from_env()?, &scene)
}

fn load_shots(conn: &Connection, plan_id: i64) -> Result<Vec<Shot>> {
    let mut st = conn.prepare("SELECT shot_id, name, purpose, hint, labels FROM shots WHERE plan_id = ?1 ORDER BY shot_id")?;
    let rows = st.query_map(params![plan_id], |r| {
        Ok((r.get::<_, u32>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?, r.get::<_, String>(4)?))
    })?;
    let mut out = Vec::new();
    for row in rows {
        let (id, name, purpose, hint, labels) = row?;
        out.push(Shot { id, name, purpose, hint, labels: serde_json::from_str(&labels)? });
    }
    Ok(out)
}

/// All plans, newest first.
#[uniffi::export]
pub fn list_plans() -> Result<Vec<ShotPlan>> {
    let conn = open_db()?;
    let mut st = conn.prepare("SELECT id, created_at, scene, title FROM plans ORDER BY id DESC")?;
    let heads: Vec<(i64, i64, String, String)> = st
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
        .collect::<std::result::Result<_, _>>()?;
    heads
        .into_iter()
        .map(|(id, created_at, scene, title)| Ok(ShotPlan { id, created_at, scene, title, shots: load_shots(&conn, id)? }))
        .collect()
}

#[uniffi::export]
pub fn delete_plan(id: i64) -> Result<()> {
    let conn = open_db()?;
    conn.execute("DELETE FROM shots WHERE plan_id = ?1", params![id])?;
    conn.execute("DELETE FROM assignments WHERE plan_id = ?1", params![id])?;
    conn.execute("DELETE FROM plans WHERE id = ?1", params![id])?;
    Ok(())
}

/// Stores the on-device labels of a clip (Swift classifies 3 sampled frames).
#[uniffi::export]
pub fn save_clip_labels(clip_path: String, labels: Vec<String>) -> Result<()> {
    open_db()?.execute(
        "INSERT OR REPLACE INTO clip_labels (clip_path, labels) VALUES (?1, ?2)",
        params![clip_path, serde_json::to_string(&norm_labels(&labels))?],
    )?;
    Ok(())
}

/// Lowercase words of a label list ("blue_sky", "sailing boat" -> blue, sky, sailing, boat).
fn words(labels: &[String]) -> BTreeSet<String> {
    labels
        .iter()
        .flat_map(|l| l.split(|c: char| !c.is_alphanumeric()).map(str::to_lowercase).collect::<Vec<_>>())
        .filter(|w| !w.is_empty())
        .collect()
}

fn jaccard(a: &BTreeSet<String>, b: &BTreeSet<String>) -> f64 {
    let union = a.union(b).count();
    if union == 0 {
        return 0.0;
    }
    a.intersection(b).count() as f64 / union as f64
}

/// Best clip per shot by label overlap, each clip used once (greedy on score). Pure.
pub fn match_labels(shots: &[Shot], clips: &[(String, Vec<String>)]) -> Vec<ShotMatch> {
    let shot_words: Vec<BTreeSet<String>> = shots.iter().map(|s| words(&s.labels)).collect();
    let clip_words: Vec<BTreeSet<String>> = clips.iter().map(|(_, l)| words(l)).collect();
    let mut pairs = Vec::new();
    for (si, sw) in shot_words.iter().enumerate() {
        for (ci, cw) in clip_words.iter().enumerate() {
            let score = jaccard(sw, cw);
            if score > 0.0 {
                pairs.push((score, si, ci));
            }
        }
    }
    pairs.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)).then(clips[a.2].0.cmp(&clips[b.2].0)));
    let mut out: Vec<ShotMatch> = shots.iter().map(|s| ShotMatch { shot_id: s.id, clip_path: None, score: 0.0 }).collect();
    let mut clip_used = vec![false; clips.len()];
    for (score, si, ci) in pairs {
        if out[si].clip_path.is_none() && !clip_used[ci] {
            clip_used[ci] = true;
            out[si].clip_path = Some(clips[ci].0.clone());
            out[si].score = score;
        }
    }
    out
}

/// Matches all labelled clips to the plan's shots and stores the assignments.
#[uniffi::export]
pub fn match_shots(plan_id: i64) -> Result<Vec<ShotMatch>> {
    let mut conn = open_db()?;
    let shots = load_shots(&conn, plan_id)?;
    if shots.is_empty() {
        return Err(CamError::Other { msg: format!("shot plan {plan_id} not found") });
    }
    let clips: Vec<(String, Vec<String>)> = {
        let mut st = conn.prepare("SELECT clip_path, labels FROM clip_labels ORDER BY clip_path")?;
        let rows: Vec<(String, String)> =
            st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<std::result::Result<_, _>>()?;
        rows.into_iter().map(|(p, l)| Ok((p, serde_json::from_str(&l)?))).collect::<Result<_>>()?
    };
    let matches = match_labels(&shots, &clips);
    let tx = conn.transaction()?;
    tx.execute("DELETE FROM assignments WHERE plan_id = ?1", params![plan_id])?;
    for m in &matches {
        tx.execute(
            "INSERT INTO assignments (plan_id, shot_id, clip_path, score) VALUES (?1, ?2, ?3, ?4)",
            params![plan_id, m.shot_id, m.clip_path, m.score],
        )?;
    }
    tx.commit()?;
    Ok(matches)
}

fn ff_err(msg: impl Into<String>) -> CamError {
    CamError::Ffmpeg { msg: msg.into() }
}

fn has_audio(path: &Path) -> Result<bool> {
    let out = ff_command(ffprobe_path())
        .args(["-v", "error", "-select_streams", "a", "-show_entries", "stream=index", "-of", "csv=p=0"])
        .args(crate::edit::LOCAL_FILES_ONLY)
        .arg(path)
        .output()
        .map_err(|e| ff_err(format!("cannot run ffprobe: {e}")))?;
    Ok(out.status.success() && !String::from_utf8_lossy(&out.stdout).trim().is_empty())
}

/// Joins clips in order into one 1920x1080 25 fps H.264 + AAC file (mixed sources are
/// scaled and padded). Rust entry point, used by `arrange` and tests.
pub fn join_clips(clips: &[String], output: &Path, sink: &dyn ProgressSink) -> Result<()> {
    if clips.is_empty() {
        return Err(ff_err("no clips to join"));
    }
    let mut args: Vec<String> = vec![];
    let mut filter = String::new();
    let mut total_s = 0.0;
    let mut next_input = 0usize;
    let mut pairs = String::new();
    for (i, clip) in clips.iter().enumerate() {
        let path = Path::new(clip);
        let info = probe_path(path)?;
        total_s += info.duration_s;
        args.extend(crate::edit::LOCAL_FILES_ONLY.map(String::from));
        args.extend(["-i".into(), clip.clone()]);
        let v_in = next_input;
        next_input += 1;
        let a_label = if has_audio(path)? {
            format!("{v_in}:a:0")
        } else {
            args.extend([
                "-f".into(), "lavfi".into(), "-t".into(), format!("{:.3}", info.duration_s.max(0.1)),
                "-i".into(), "anullsrc=r=48000:cl=stereo".into(),
            ]);
            next_input += 1;
            format!("{}:a:0", next_input - 1)
        };
        filter.push_str(&format!(
            "[{v_in}:v:0]scale=1920:1080:force_original_aspect_ratio=decrease,\
             pad=1920:1080:(ow-iw)/2:(oh-ih)/2,setsar=1,fps=25,format=yuv420p[v{i}];\
             [{a_label}]aresample=48000,aformat=sample_fmts=fltp:channel_layouts=stereo[a{i}];"
        ));
        pairs.push_str(&format!("[v{i}][a{i}]"));
    }
    filter.push_str(&format!("{pairs}concat=n={}:v=1:a=1[v][a]", clips.len()));
    if let Some(dir) = output.parent() {
        if !dir.as_os_str().is_empty() {
            std::fs::create_dir_all(dir)?;
        }
    }
    let tmp = output.with_extension("partial.mp4");
    // VideoToolbox only: 8 Mbps H.264 suits 1080p25.
    require_videotoolbox("h264_videotoolbox")?;
    args.extend(["-filter_complex", &filter, "-map", "[v]", "-map", "[a]", "-c:v"].iter().map(|s| s.to_string()));
    args.extend(videotoolbox_args("h264_videotoolbox", 8_000));
    args.extend(
        ["-profile:v", "high", "-r", "25", "-pix_fmt", "yuv420p", "-c:a", "aac", "-b:a", "192k", "-movflags", "+faststart"]
            .iter()
            .map(|s| s.to_string()),
    );
    args.push(tmp.to_string_lossy().into_owned());

    let total_us = (total_s * 1e6) as u64;
    let mut child = ff_command(ffmpeg_path())
        .args(["-hide_banner", "-nostdin", "-y", "-nostats", "-progress", "pipe:1", "-threads", "4"])
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| ff_err(format!("cannot run ffmpeg: {e}")))?;
    let mut stderr = child.stderr.take().unwrap();
    let err_thread = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = stderr.read_to_string(&mut s);
        s
    });
    let mut cancelled = false;
    for line in BufReader::new(child.stdout.take().unwrap()).lines() {
        let Ok(line) = line else { break };
        if let Some(v) = line.strip_prefix("out_time_us=") {
            if let Ok(us) = v.trim().parse::<i64>() {
                sink.progress("arrange".into(), (us.max(0) as u64).min(total_us), total_us);
            }
        } else if line == "progress=end" {
            sink.progress("arrange".into(), total_us, total_us);
        }
        if sink.is_cancelled() {
            cancelled = true;
            let _ = child.kill();
            break;
        }
    }
    let status = child.wait()?;
    let err = err_thread.join().unwrap_or_default();
    if cancelled || !status.success() {
        let _ = std::fs::remove_file(&tmp);
        if cancelled {
            return Err(ff_err("arrange cancelled"));
        }
        let tail: String = err.chars().rev().take(1500).collect::<Vec<_>>().into_iter().rev().collect();
        return Err(ff_err(format!("ffmpeg exited with {status}: {}", tail.trim())));
    }
    std::fs::rename(&tmp, output)?;
    Ok(())
}

/// Joins the plan's matched clips in shot order into `output_path`.
#[uniffi::export]
pub fn arrange(plan_id: i64, output_path: String, sink: Arc<dyn ProgressSink>) -> Result<()> {
    let clips: Vec<String> = match_shots(plan_id)?.into_iter().filter_map(|m| m.clip_path).collect();
    if clips.is_empty() {
        return Err(CamError::Other { msg: "no clips match this shot list yet".into() });
    }
    join_clips(&clips, Path::new(&output_path), sink.as_ref())
}
