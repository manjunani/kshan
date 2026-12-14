//! Folder import for clips from any camera: DJI, Insta360, GoPro SD cards and
//! plain folders. Scans a folder tree, detects the brand from file names, sidecars and
//! ffprobe tags, and reads duration, size and frame rate with ffprobe.

use crate::camera::MediaKind;
use crate::edit::{ff_command, ffmpeg_path, ffprobe_path, probe_path, LOCAL_FILES_ONLY};
use crate::error::{CamError, Result};
use std::path::{Path, PathBuf};
use std::process::Stdio;

/// How deep `import_folder` descends below the chosen folder.
pub const MAX_DEPTH: usize = 4;

pub const LABEL_FOLDER: &str = "Folder";
pub const LABEL_DJI: &str = "DJI";
pub const LABEL_INSTA360: &str = "Insta360";
pub const LABEL_GOPRO: &str = "GoPro (SD card)";

/// Note shown for Insta360 .insv files, which the editor cannot use directly.
pub const INSV_NOTE: &str = "360° file: export a flat MP4 from Insta360 Studio first";

/// One clip or photo found on disk.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct ImportedClip {
    /// Absolute path.
    pub path: String,
    pub name: String,
    pub kind: MediaKind,
    pub created_unix: i64,
    pub size_bytes: u64,
    pub duration_s: Option<f64>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub fps: Option<f64>,
    /// "Folder", "DJI", "Insta360" or "GoPro (SD card)".
    pub source_label: String,
    pub note: Option<String>,
    /// Path of the DJI .SRT flight log next to the clip, when there is one.
    pub flight_log: Option<String>,
}

const EXTENSIONS: [&str; 6] = ["mp4", "mov", "insv", "jpg", "jpeg", "dng"];

fn ext_lower(name: &str) -> String {
    name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default()
}

fn kind_of(name: &str) -> MediaKind {
    match ext_lower(name).as_str() {
        "mp4" | "mov" | "insv" => MediaKind::Video,
        "jpg" | "jpeg" | "dng" => MediaKind::Photo,
        _ => MediaKind::Other,
    }
}

/// Collects importable files under `dir`, at most `MAX_DEPTH` folders deep.
fn scan(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue; // hidden files and macOS "._" sidecars
        }
        let Ok(ft) = entry.file_type() else { continue };
        let path = entry.path();
        if ft.is_dir() {
            if depth < MAX_DEPTH {
                scan(&path, depth + 1, out);
            }
        } else if ft.is_file() && EXTENSIONS.contains(&ext_lower(&name).as_str()) {
            out.push(path);
        }
    }
}

/// The .SRT flight log next to a clip ("DJI_0001.MP4" -> "DJI_0001.SRT" or ".srt").
pub fn sibling_srt(path: &Path) -> Option<PathBuf> {
    ["SRT", "srt"]
        .iter()
        .map(|e| path.with_extension(e))
        .find(|p| p.is_file())
}

fn is_gopro_name(name: &str) -> bool {
    let up = name.to_ascii_uppercase();
    ["GX", "GH", "GOPR", "GP", "GS"].iter().any(|p| {
        up.strip_prefix(p).is_some_and(|rest| rest.chars().next().is_some_and(|c| c.is_ascii_digit()))
    })
}

/// Format and stream tags as one lowercase string, for brand sniffing.
fn tags_text(path: &Path) -> String {
    let out = ff_command(ffprobe_path())
        .args(["-v", "error", "-show_entries", "format_tags:stream_tags", "-of", "default=nw=1"])
        .args(LOCAL_FILES_ONLY)
        .arg(path)
        .stdin(Stdio::null())
        .output();
    match out {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).to_ascii_lowercase(),
        _ => String::new(),
    }
}

/// Brand label for a file: name patterns and sidecars first, ffprobe tags for the ambiguous
/// VID_/IMG_ names that Insta360 and phones share.
pub fn detect_brand(path: &Path, has_srt: bool) -> &'static str {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let up = name.to_ascii_uppercase();
    if ext_lower(&name) == "insv" {
        return LABEL_INSTA360;
    }
    if up.starts_with("DJI_") || has_srt {
        return LABEL_DJI;
    }
    if is_gopro_name(&name) {
        return LABEL_GOPRO;
    }
    if up.starts_with("VID_") || up.starts_with("IMG_") || up.starts_with("LRV_") {
        if tags_text(path).contains("insta360") {
            return LABEL_INSTA360;
        }
    }
    LABEL_FOLDER
}

fn created_unix(meta: &std::fs::Metadata) -> i64 {
    meta.created()
        .or_else(|_| meta.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Builds the record for one file (probes videos and photos, never .insv).
pub fn clip_info(path: &Path) -> Result<ImportedClip> {
    let path = std::path::absolute(path)?;
    let meta = std::fs::metadata(&path)?;
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let kind = kind_of(&name);
    let srt = sibling_srt(&path);
    let label = detect_brand(&path, srt.is_some());
    let is_insv = ext_lower(&name) == "insv";
    let mut clip = ImportedClip {
        path: path.to_string_lossy().into_owned(),
        name,
        kind,
        created_unix: created_unix(&meta),
        size_bytes: meta.len(),
        duration_s: None,
        width: None,
        height: None,
        fps: None,
        source_label: label.to_string(),
        note: is_insv.then(|| INSV_NOTE.to_string()),
        flight_log: srt.map(|p| p.to_string_lossy().into_owned()),
    };
    if !is_insv {
        if let Ok(info) = probe_path(&path) {
            if info.width > 0 {
                clip.width = Some(info.width);
                clip.height = Some(info.height);
            }
            if kind == MediaKind::Video {
                clip.duration_s = (info.duration_s > 0.0).then_some(info.duration_s);
                clip.fps = (info.fps > 0.0).then_some(info.fps);
            }
        }
    }
    Ok(clip)
}

/// Scans a folder (and subfolders up to `MAX_DEPTH`) for clips and photos, oldest first.
pub fn import_folder_path(dir: &Path) -> Result<Vec<ImportedClip>> {
    if !dir.is_dir() {
        return Err(CamError::Io { msg: format!("not a folder: {}", dir.display()) });
    }
    let mut files = Vec::new();
    scan(dir, 0, &mut files);
    let mut out: Vec<ImportedClip> = files.iter().filter_map(|p| clip_info(p).ok()).collect();
    out.sort_by(|a, b| a.created_unix.cmp(&b.created_unix).then_with(|| a.path.cmp(&b.path)));
    Ok(out)
}

/// Cache file of a thumbnail: `data_dir()/thumbs/<sha256 of path, mtime and size>.jpg`. None
/// when the file cannot be read.
fn thumb_cache_file(path: &Path) -> Option<std::path::PathBuf> {
    use sha2::{Digest, Sha256};
    let meta = std::fs::metadata(path).ok()?;
    let mtime = meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos();
    let key = format!("{}\u{1f}{mtime}\u{1f}{}", path.display(), meta.len());
    Some(crate::common::data_dir().join("thumbs").join(format!("{}.jpg", hex::encode(Sha256::digest(key.as_bytes())))))
}

/// One JPEG frame at 10% of the clip, 320 px wide (photos are scaled as they are). Cached on
/// disk by path, modification time and size, so a changed file gets a new thumbnail.
pub fn thumbnail_path(path: &Path) -> Result<Vec<u8>> {
    let cache = thumb_cache_file(path);
    if let Some(jpeg) = cache.as_ref().and_then(|c| std::fs::read(c).ok()).filter(|j| !j.is_empty()) {
        return Ok(jpeg);
    }
    let jpeg = render_thumbnail(path)?;
    if let Some(c) = cache {
        if let Some(dir) = c.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let tmp = c.with_extension("jpg.tmp");
        if std::fs::write(&tmp, &jpeg).is_ok() {
            let _ = std::fs::rename(&tmp, &c);
        }
    }
    Ok(jpeg)
}

fn render_thumbnail(path: &Path) -> Result<Vec<u8>> {
    let mut cmd = ff_command(ffmpeg_path());
    // One decode thread: thumbnails run many at a time in the background.
    cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin", "-threads", "1"]);
    if kind_of(&path.to_string_lossy()) == MediaKind::Video {
        let dur = probe_path(path).map(|i| i.duration_s).unwrap_or(0.0);
        if dur > 0.0 {
            cmd.args(["-ss", &format!("{:.3}", dur * 0.1)]);
        }
        // Decode keyframes only: the nearest keyframe is a fine thumbnail.
        cmd.args(["-skip_frame", "nokey"]);
    }
    let out = cmd
        .args(LOCAL_FILES_ONLY)
        .arg("-i")
        .arg(path)
        .args(["-frames:v", "1", "-vf", "scale=320:-2", "-f", "image2pipe", "-c:v", "mjpeg", "-q:v", "4", "pipe:1"])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| CamError::Ffmpeg { msg: format!("cannot run ffmpeg: {e}") })?;
    if !out.status.success() || out.stdout.is_empty() {
        return Err(CamError::Ffmpeg {
            msg: format!("no thumbnail for {}: {}", path.display(), String::from_utf8_lossy(&out.stderr).trim()),
        });
    }
    Ok(out.stdout)
}

// ---- UniFFI exports ----

/// Scans a folder for clips from any camera.
#[uniffi::export]
pub fn import_folder(path: String) -> Result<Vec<ImportedClip>> {
    import_folder_path(Path::new(&path))
}

/// JPEG thumbnail (320 px wide) of a clip or photo on disk.
#[uniffi::export]
pub fn clip_thumbnail(path: String) -> Result<Vec<u8>> {
    thumbnail_path(Path::new(&path))
}
