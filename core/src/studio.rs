//! Agent editing studio: non-destructive edit plans that an agent proposes and Kshan renders.
//!
//! An `EditPlan` is plain JSON: an output name, an aspect ("16:9", "9:16" or "1:1") and an ordered list of
//! segments, each a local clip with an in and out point in seconds. Validation checks every segment
//! against the clip itself (ffprobe); rendering trims each segment and joins them in one ffmpeg run
//! (argument vector, never a shell) into `<data dir>/exports/studio/`. Sources are only read.
//! Encoding is H.264 through Apple VideoToolbox, audio AAC.

use crate::common::{data_dir, ProgressSink};
use crate::edit::{export_vt, probe_path, videotoolbox_args, LOCAL_FILES_ONLY};
use crate::error::{CamError, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Aspects a plan may ask for: wide, vertical and square.
pub const ASPECTS: [&str; 3] = ["16:9", "9:16", "1:1"];
/// Most segments one plan may have.
pub const MAX_SEGMENTS: usize = 20;
/// Longest edit, in seconds (10 minutes).
pub const MAX_TOTAL_S: f64 = 600.0;
/// Longest output name, in characters.
pub const MAX_NAME_CHARS: usize = 80;
/// Clip file extensions the studio reads (lower case).
pub const VIDEO_EXTENSIONS: [&str; 9] = ["mp4", "mov", "m4v", "mts", "m2ts", "ts", "mkv", "avi", "insv"];
/// Out points may pass the probed duration by this much (container rounding).
const DURATION_SLACK_S: f64 = 0.05;
const FPS: u32 = 30;
/// Target video bitrate of rendered edits, kbit/s (peaks at 1.5x, see `videotoolbox_args`).
pub const RENDER_KBPS: u64 = 10_000;
/// Audio bitrate of rendered edits, kbit/s.
const AUDIO_KBPS: u64 = 192;

/// One piece of a clip.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EditSegment {
    /// Absolute path of a local clip (downloaded or imported).
    pub path: String,
    pub in_s: f64,
    pub out_s: f64,
}

/// A non-destructive edit: segments are played in order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EditPlan {
    /// Output file name without extension: letters, digits, spaces, `-`, `_` and `.`.
    pub name: String,
    /// "16:9" (1920x1080), "9:16" (1080x1920, centre crop) or "1:1" (1080x1080, centre crop).
    pub aspect: String,
    pub segments: Vec<EditSegment>,
}

/// A plan that passed validation.
#[derive(Debug, Clone, PartialEq)]
pub struct CheckedPlan {
    pub plan: EditPlan,
    /// Sum of all segment lengths in seconds.
    pub total_s: f64,
    /// Number of different source clips.
    pub clips: usize,
}

/// A finished render.
#[derive(Debug, Clone, PartialEq)]
pub struct RenderedEdit {
    pub path: PathBuf,
    pub total_s: f64,
}

/// Folder rendered edits are written to: `<data dir>/exports/studio`.
pub fn studio_dir() -> PathBuf {
    data_dir().join("exports").join("studio")
}

fn name_ok(name: &str) -> bool {
    let n = name.trim();
    !n.is_empty()
        && n == name
        && name.chars().count() <= MAX_NAME_CHARS
        && !name.starts_with('.')
        && name.chars().all(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.'))
}

fn video_ext(p: &Path) -> bool {
    let ext = p.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).unwrap_or_default();
    VIDEO_EXTENSIONS.contains(&ext.as_str())
}

/// The local clip file a segment names (symlinks resolved), or why it cannot be used. Both the
/// name given and the real file must have a video extension, so a link named `.mp4` that points
/// at something else is refused.
pub fn clip_file(path: &str) -> std::result::Result<PathBuf, String> {
    let p = Path::new(path);
    if !p.is_absolute() {
        return Err(format!("{path}: must be an absolute path to a local clip"));
    }
    if !video_ext(p) {
        return Err(format!("{path}: not a video file (allowed: {})", VIDEO_EXTENSIONS.join(", ")));
    }
    let real = std::fs::canonicalize(p).map_err(|_| format!("{path}: no such local file"))?;
    if !video_ext(&real) {
        return Err(format!("{path}: points to {}, which is not a video file", real.display()));
    }
    if !real.is_file() {
        return Err(format!("{path}: not a file"));
    }
    Ok(real)
}

/// Validates `plan`, reading each clip's duration with `duration_of`. Returns every problem found.
/// Split from `check_plan` so the rules are testable without ffprobe.
pub fn check_plan_with(
    plan: &EditPlan,
    duration_of: impl Fn(&Path) -> Result<f64>,
) -> std::result::Result<CheckedPlan, Vec<String>> {
    let mut errors = Vec::new();
    if !name_ok(&plan.name) {
        errors.push(format!(
            "name must be 1 to {MAX_NAME_CHARS} characters of letters, digits, spaces, '-', '_' or '.', not starting with '.'"
        ));
    }
    if !ASPECTS.contains(&plan.aspect.as_str()) {
        errors.push(format!("aspect must be \"16:9\", \"9:16\" or \"1:1\", not {:?}", plan.aspect));
    }
    if plan.segments.is_empty() {
        errors.push("an edit needs at least one segment".into());
    }
    if plan.segments.len() > MAX_SEGMENTS {
        errors.push(format!("{} segments; at most {MAX_SEGMENTS}", plan.segments.len()));
    }
    let mut durations: HashMap<PathBuf, std::result::Result<f64, String>> = HashMap::new();
    let mut total = 0.0;
    for (i, seg) in plan.segments.iter().enumerate().take(MAX_SEGMENTS) {
        let at = format!("segment {}", i + 1);
        let file = match clip_file(&seg.path) {
            Ok(f) => f,
            Err(e) => {
                errors.push(format!("{at}: {e}"));
                continue;
            }
        };
        if !(seg.in_s.is_finite() && seg.out_s.is_finite() && seg.in_s >= 0.0 && seg.in_s < seg.out_s) {
            errors.push(format!("{at}: needs 0 <= in_s < out_s (got {} to {})", seg.in_s, seg.out_s));
            continue;
        }
        let dur = durations
            .entry(file.clone())
            .or_insert_with(|| duration_of(&file).map_err(|e| e.to_string()))
            .clone();
        match dur {
            Err(e) => errors.push(format!("{at}: cannot read {}: {e}", seg.path)),
            Ok(d) if d <= 0.0 => errors.push(format!("{at}: {} has no known duration", seg.path)),
            Ok(d) if seg.out_s > d + DURATION_SLACK_S => {
                errors.push(format!("{at}: out_s {} is past the end of the clip ({d:.2} s)", seg.out_s))
            }
            Ok(_) => total += seg.out_s - seg.in_s,
        }
    }
    if total > MAX_TOTAL_S + 1e-6 {
        errors.push(format!("the edit is {total:.1} s; at most {MAX_TOTAL_S:.0} s (10 minutes)"));
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    Ok(CheckedPlan { plan: plan.clone(), total_s: total, clips: durations.len() })
}

/// Validates `plan` against the clips on disk (ffprobe).
pub fn check_plan(plan: &EditPlan) -> std::result::Result<CheckedPlan, Vec<String>> {
    check_plan_with(plan, |p| probe_path(p).map(|i| i.duration_s))
}

/// Parses a plan from JSON (a string or an object).
pub fn parse_plan(v: &serde_json::Value) -> std::result::Result<EditPlan, String> {
    let parsed = match v {
        serde_json::Value::String(s) => serde_json::from_str(s),
        other => serde_json::from_value(other.clone()),
    };
    parsed.map_err(|e| format!("plan is not a valid edit plan: {e}"))
}

/// First free `<dir>/<name>.mp4`, else `<name> 2.mp4`, `<name> 3.mp4` and so on. Never overwrites.
fn free_output(dir: &Path, name: &str) -> PathBuf {
    let first = dir.join(format!("{name}.mp4"));
    if !first.exists() {
        return first;
    }
    (2..).map(|n| dir.join(format!("{name} {n}.mp4"))).find(|p| !p.exists()).expect("unbounded")
}

/// ffmpeg arguments (without the output file) for a checked plan.
fn render_args(c: &CheckedPlan, enc: &[String]) -> Vec<String> {
    let (w, h) = match c.plan.aspect.as_str() {
        "9:16" => (1080, 1920),
        "1:1" => (1080, 1080),
        _ => (1920, 1080),
    };
    let fit = if c.plan.aspect == "9:16" {
        // Centre crop to 9:16, then scale.
        format!(
            "crop=w='min(iw,trunc(ih*9/16/2)*2)':h='min(ih,trunc(iw*16/9/2)*2)':x='(iw-ow)/2':y='(ih-oh)/2',scale={w}:{h}"
        )
    } else if c.plan.aspect == "1:1" {
        // Centre crop to a square, then scale.
        format!("crop=w='trunc(min(iw,ih)/2)*2':h='trunc(min(iw,ih)/2)*2':x='(iw-ow)/2':y='(ih-oh)/2',scale={w}:{h}")
    } else {
        format!("scale={w}:{h}:force_original_aspect_ratio=decrease,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2")
    };
    let mut args: Vec<String> = Vec::new();
    let mut filter = String::new();
    let mut pairs = String::new();
    let mut next = 0usize;
    for (i, seg) in c.plan.segments.iter().enumerate() {
        let len = seg.out_s - seg.in_s;
        let src = clip_file(&seg.path).map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| seg.path.clone());
        args.extend(["-ss".into(), format!("{:.3}", seg.in_s), "-t".into(), format!("{len:.3}")]);
        args.extend(LOCAL_FILES_ONLY.map(String::from));
        args.extend(["-i".into(), src.clone()]);
        let v_in = next;
        next += 1;
        let a_label = if crate::highlights::has_audio(Path::new(&src)) {
            format!("{v_in}:a:0")
        } else {
            args.extend([
                "-f".into(), "lavfi".into(), "-t".into(), format!("{len:.3}"),
                "-i".into(), "anullsrc=r=48000:cl=stereo".into(),
            ]);
            next += 1;
            format!("{}:a:0", next - 1)
        };
        filter.push_str(&format!(
            "[{v_in}:v:0]{fit},setsar=1,fps={FPS},format=yuv420p,setpts=PTS-STARTPTS[v{i}];\
             [{a_label}]aresample=48000,aformat=sample_fmts=fltp:channel_layouts=stereo,\
             apad,atrim=0:{len:.3},asetpts=PTS-STARTPTS[a{i}];"
        ));
        pairs.push_str(&format!("[v{i}][a{i}]"));
    }
    filter.push_str(&format!("{pairs}concat=n={}:v=1:a=1[v][a]", c.plan.segments.len()));
    args.extend(["-filter_complex".into(), filter, "-map".into(), "[v]".into(), "-map".into(), "[a]".into(), "-c:v".into()]);
    args.extend(enc.iter().cloned());
    args.extend(
        [
            "-profile:v", "high", "-r", &FPS.to_string(), "-pix_fmt", "yuv420p", "-tag:v", "avc1",
            "-c:a", "aac", "-b:a", "192k", "-ar", "48000", "-movflags", "+faststart",
            "-t", &format!("{:.3}", c.total_s),
        ]
        .iter()
        .map(|s| s.to_string()),
    );
    args
}

/// Validates and renders `plan` into `out_dir` (a new file; sources are never written).
pub fn render_plan_into(plan: &EditPlan, out_dir: &Path, sink: &dyn ProgressSink) -> Result<RenderedEdit> {
    let checked = check_plan(plan).map_err(|e| CamError::Other { msg: format!("invalid edit plan: {}", e.join("; ")) })?;
    std::fs::create_dir_all(out_dir)?;
    let output = free_output(out_dir, &checked.plan.name);
    let enc = videotoolbox_args("h264_videotoolbox", RENDER_KBPS);
    export_vt(&output, (checked.total_s * 1e6) as u64, sink, enc, |enc| render_args(&checked, enc))?;
    Ok(RenderedEdit { path: output, total_s: checked.total_s })
}

/// Validates and renders `plan` into `studio_dir()`.
pub fn render_plan(plan: &EditPlan, sink: &dyn ProgressSink) -> Result<RenderedEdit> {
    render_plan_into(plan, &studio_dir(), sink)
}

/// A generous estimate of the bytes a render of `c` writes: the whole edit at the encoder's peak
/// rate (1.5x the target) plus audio, plus 2 MB for the container. Counted against the daily
/// limit before the render and corrected to the real size after it.
pub fn estimate_bytes(c: &CheckedPlan) -> u64 {
    let kbps = RENDER_KBPS * 3 / 2 + AUDIO_KBPS;
    let secs = if c.total_s.is_finite() { c.total_s.max(0.0).ceil() as u64 + 1 } else { MAX_TOTAL_S as u64 };
    secs * kbps * 1000 / 8 + 2_000_000
}

/// One line for the approval prompt, for example
/// `<caller> wants to render a 42-second 9:16 edit from 3 clips ("Beach day")`.
pub fn approval_summary(caller: &str, c: &CheckedPlan) -> String {
    let secs = c.total_s.round().max(1.0) as u64;
    let clips = if c.clips == 1 { "1 clip".to_string() } else { format!("{} clips", c.clips) };
    format!("{caller} wants to render a {secs}-second {} edit from {clips} (\"{}\")", c.plan.aspect, c.plan.name)
}
