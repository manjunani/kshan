//! Parsing helpers for the camera's media endpoints (/gopro/media/list and /gopro/media/info).

use crate::camera::{MediaDetails, MediaItem, MediaKind};
use crate::error::{CamError, Result};
use serde::Deserialize;

#[derive(Deserialize)]
struct ListResponse {
    #[serde(default)]
    media: Vec<ListFolder>,
}

#[derive(Deserialize)]
struct ListFolder {
    d: String,
    #[serde(default)]
    fs: Vec<ListFile>,
}

#[derive(Deserialize)]
struct ListFile {
    n: String,
    #[serde(default)]
    cre: Option<String>,
    #[serde(default)]
    s: Option<String>,
    #[serde(default)]
    glrv: Option<String>,
}

#[derive(Deserialize)]
struct InfoResponse {
    #[serde(default)]
    dur: Option<String>,
    #[serde(default)]
    w: Option<String>,
    #[serde(default)]
    h: Option<String>,
    #[serde(default)]
    fps: Option<String>,
    #[serde(default)]
    fps_denom: Option<String>,
}

fn num<T: std::str::FromStr>(s: &Option<String>) -> Option<T> {
    s.as_deref().and_then(|v| v.trim().parse().ok())
}

/// Media kind from the file extension: MP4 = video, JPG/GPR = photo.
pub fn kind_for(name: &str) -> MediaKind {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_uppercase()).unwrap_or_default();
    match ext.as_str() {
        "MP4" => MediaKind::Video,
        "JPG" | "JPEG" | "GPR" => MediaKind::Photo,
        _ => MediaKind::Other,
    }
}

/// Name of the low-res preview for a video: "GX011483.MP4" -> "GL011483.LRV" (also GH -> GL).
/// None for anything that is not a GoPro video file name.
pub fn lrv_name(name: &str) -> Option<String> {
    if kind_for(name) != MediaKind::Video {
        return None;
    }
    let (stem, _) = name.rsplit_once('.')?;
    let rest = stem.strip_prefix("GX").or_else(|| stem.strip_prefix("GH"))?;
    Some(format!("GL{rest}.LRV"))
}

/// Same as `lrv_name` but for a "folder/name" path.
pub fn lrv_path(path: &str) -> Option<String> {
    match path.rsplit_once('/') {
        Some((dir, name)) => lrv_name(name).map(|n| format!("{dir}/{n}")),
        None => lrv_name(path),
    }
}

/// Parses the /gopro/media/list JSON into a flat list of items.
pub fn parse_media_list(json: &[u8]) -> Result<Vec<MediaItem>> {
    let resp: ListResponse = serde_json::from_slice(json)?;
    let mut out = Vec::new();
    for folder in resp.media {
        for f in folder.fs {
            // Names come from the camera (or anything answering at its address): never let one
            // carry a path, so it cannot write outside the download folder.
            if !is_safe_name(&f.n) || !is_safe_name(&folder.d) {
                log::warn!("skipping media entry with an unsafe name: {:?}/{:?}", folder.d, f.n);
                continue;
            }
            out.push(MediaItem {
                path: format!("{}/{}", folder.d, f.n),
                folder: folder.d.clone(),
                kind: kind_for(&f.n),
                created_unix: num(&f.cre).unwrap_or(0),
                size_bytes: num(&f.s).unwrap_or(0),
                lrv_size: num(&f.glrv),
                name: f.n,
            });
        }
    }
    Ok(out)
}

/// A single file or folder name: not empty, not "." or "..", no path separators or NUL.
pub fn is_safe_name(n: &str) -> bool {
    !n.is_empty() && n != "." && n != ".." && !n.contains(['/', '\\', '\0'])
}

/// Parses /gopro/media/info JSON. Photos have no duration or frame rate.
pub fn parse_media_info(path: &str, json: &[u8]) -> Result<MediaDetails> {
    let r: InfoResponse = serde_json::from_slice(json)?;
    let fps = match (num::<f64>(&r.fps), num::<f64>(&r.fps_denom)) {
        (Some(n), Some(d)) if d > 0.0 => Some(n / d),
        (Some(n), None) if n > 0.0 => Some(n),
        _ => None,
    };
    if r.w.is_none() && r.h.is_none() && r.dur.is_none() {
        return Err(CamError::Parse { msg: format!("media info for {path} has no dimensions") });
    }
    Ok(MediaDetails {
        path: path.to_string(),
        duration_s: num(&r.dur),
        width: num(&r.w),
        height: num(&r.h),
        fps,
    })
}
