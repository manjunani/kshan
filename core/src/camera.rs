//! GoPro HERO12 control over the Open GoPro HTTP API (USB network, port 8080).

use crate::common::ProgressSink;
use crate::error::{CamError, Result};
use crate::gpmf::{self, TempSummary};
use crate::media;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

/// Port of the Open GoPro HTTP API.
pub const CAMERA_PORT: u16 = 8080;
/// Timeout for short control and status calls.
const STATUS_TIMEOUT: Duration = Duration::from_secs(5);
/// Download chunk size.
const CHUNK: usize = 1 << 20;
/// Overall limit for one telemetry fetch.
const TELEMETRY_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, uniffi::Record)]
pub struct CameraInfo {
    pub model: String,
    pub firmware: String,
    pub serial: String,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct CameraStatus {
    pub battery_percent: u8,
    pub sd_free_bytes: u64,
    pub encoding: bool,
    pub busy: bool,
    pub system_hot: bool,
    pub active_preset: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum MediaKind {
    Video,
    Photo,
    Other,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct MediaItem {
    /// "100GOPRO/GX011483.MP4"
    pub path: String,
    pub folder: String,
    pub name: String,
    pub kind: MediaKind,
    pub created_unix: i64,
    pub size_bytes: u64,
    /// Size of the low-res preview (.LRV) when the camera reports one.
    pub lrv_size: Option<u64>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct MediaDetails {
    pub path: String,
    pub duration_s: Option<u32>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub fps: Option<f64>,
}

/// One camera preset, for the preset picker.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CameraPreset {
    pub id: i64,
    /// "video", "photo" or "timelapse".
    pub group: String,
    /// The custom name when the user set one, otherwise the camera's title ("Video", "Snow", "TimeWarp").
    pub name: String,
    pub active: bool,
}

/// Recording state for the Camera screen.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RecordingStatus {
    pub encoding: bool,
    /// Seconds recorded so far (status 13).
    pub elapsed_s: u32,
    /// Camera reports system hot (status 6).
    pub system_hot: bool,
    pub battery_percent: u8,
}

/// Name of a preset title id: "PRESET_TITLE_NIGHT_LAPSE" -> "Night Lapse"; a few match the camera's own spelling.
pub fn preset_title_name(title_id: &str) -> String {
    let suffix = title_id.strip_prefix("PRESET_TITLE_").unwrap_or(title_id);
    match suffix {
        "TIME_WARP" => return "TimeWarp".into(),
        "USER_DEFINED_CUSTOM_NAME" => return "Custom".into(),
        "4K_60" => return "4K 60".into(),
        _ => {}
    }
    suffix
        .split('_')
        .filter(|w| !w.is_empty())
        .map(|w| {
            let lower = w.to_lowercase();
            let mut c = lower.chars();
            match c.next() {
                Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Parses /gopro/camera/presets/get; `active_id` is status 97 of the camera state.
pub fn parse_presets(body: &[u8], active_id: Option<i64>) -> Result<Vec<CameraPreset>> {
    let v: serde_json::Value = serde_json::from_slice(body)?;
    let groups = v
        .get("presetGroupArray")
        .and_then(|g| g.as_array())
        .ok_or_else(|| CamError::Parse { msg: "presets response has no presetGroupArray".into() })?;
    let mut out = Vec::new();
    for g in groups {
        let gid = g.get("id").and_then(|x| x.as_str()).unwrap_or_default();
        let group = gid.strip_prefix("PRESET_GROUP_ID_").unwrap_or(gid).to_lowercase();
        for p in g.get("presetArray").and_then(|a| a.as_array()).into_iter().flatten() {
            let Some(id) = p.get("id").and_then(|x| x.as_i64()) else { continue };
            let custom = p.get("customName").and_then(|x| x.as_str()).map(str::trim).filter(|s| !s.is_empty());
            let name = match custom {
                Some(c) => c.to_string(),
                None => preset_title_name(p.get("titleId").and_then(|x| x.as_str()).unwrap_or_default()),
            };
            let active = active_id == Some(id) || p.get("isActive").and_then(|x| x.as_bool()).unwrap_or(false);
            out.push(CameraPreset { id, group: group.clone(), name, active });
        }
    }
    Ok(out)
}

/// Query string for /gopro/camera/set_date_time: local time = `unix_seconds` + `tz_offset_minutes`.
pub fn set_date_time_query(unix_seconds: i64, tz_offset_minutes: i32, dst: bool) -> Result<String> {
    let local = chrono::DateTime::from_timestamp(unix_seconds + tz_offset_minutes as i64 * 60, 0)
        .ok_or_else(|| CamError::Parse { msg: format!("bad time {unix_seconds}") })?;
    Ok(format!(
        "date={}&time={}&tzone={tz_offset_minutes}&dst={}",
        local.format("%Y_%m_%d"),
        local.format("%H_%M_%S"),
        u8::from(dst)
    ))
}

#[derive(uniffi::Object)]
pub struct Camera {
    base_url: String,
    /// Short calls (5 s timeout).
    http: reqwest::blocking::Client,
    /// Large transfers (no overall timeout, 5 s connect timeout).
    bulk: reqwest::blocking::Client,
}

/// Finds the camera address in `ifconfig` output: the interface with an IPv4 address in
/// Percent-encodes a media path for a query string, keeping the "folder/file" slash.
fn query_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'/') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// 172.20.0.0 - 172.29.255.255 is the Mac side of the USB network; the camera is .51 on it.
pub fn camera_ip_from_ifconfig(ifconfig: &str) -> Option<String> {
    for line in ifconfig.lines() {
        let Some(rest) = line.trim().strip_prefix("inet ") else { continue };
        let Some(addr) = rest.split_whitespace().next() else { continue };
        let o: Vec<u8> = addr.split('.').filter_map(|p| p.parse().ok()).collect();
        if o.len() == 4 && o[0] == 172 && (20..=29).contains(&o[1]) {
            return Some(format!("{}.{}.{}.51", o[0], o[1], o[2]));
        }
    }
    None
}

fn map_err(e: reqwest::Error) -> CamError {
    if e.is_connect() || e.is_timeout() {
        CamError::NotConnected { msg: e.to_string() }
    } else {
        CamError::Network { msg: e.to_string() }
    }
}

fn check(resp: reqwest::blocking::Response) -> Result<reqwest::blocking::Response> {
    let status = resp.status();
    if status.is_success() {
        return Ok(resp);
    }
    let body = resp.text().unwrap_or_default();
    let msg = serde_json::from_str::<serde_json::Value>(&body)
        .ok()
        .and_then(|v| v.get("error").or_else(|| v.get("message")).map(|m| m.to_string()))
        .unwrap_or(body);
    Err(CamError::Camera { status: status.as_u16(), msg })
}

impl Camera {
    fn new(base_url: String) -> Self {
        let http = reqwest::blocking::Client::builder()
            .timeout(STATUS_TIMEOUT)
            .connect_timeout(STATUS_TIMEOUT)
            .build()
            .expect("http client");
        let bulk = reqwest::blocking::Client::builder()
            .timeout(None)
            .connect_timeout(STATUS_TIMEOUT)
            .build()
            .expect("http client");
        Self { base_url: base_url.trim_end_matches('/').to_string(), http, bulk }
    }

    fn get_with(&self, client: &reqwest::blocking::Client, path_and_query: &str) -> Result<Vec<u8>> {
        let url = format!("{}{}", self.base_url, path_and_query);
        let resp = check(client.get(url).send().map_err(map_err)?)?;
        Ok(resp.bytes().map_err(map_err)?.to_vec())
    }

    fn get(&self, path_and_query: &str) -> Result<Vec<u8>> {
        self.get_with(&self.http, path_and_query)
    }

    fn get_json(&self, path_and_query: &str) -> Result<serde_json::Value> {
        Ok(serde_json::from_slice(&self.get(path_and_query)?)?)
    }

    /// Opens the full file `path` as an HTTP byte stream; returns it with its Content-Length
    /// (0 when the camera sends none). Shared by downloads and backups.
    pub(crate) fn open_file(&self, path: &str) -> Result<(reqwest::blocking::Response, u64)> {
        let resp = check(self.bulk.get(self.file_url(path.to_string())).send().map_err(map_err)?)?;
        let total = resp.content_length().unwrap_or(0);
        Ok((resp, total))
    }

    /// Opens `path` from byte `offset` with an HTTP `Range: bytes=<offset>-` request. Returns the
    /// stream and the offset it really starts at: `offset` on a 206 answer whose Content-Range
    /// starts there, 0 when the camera ignores the range and sends the whole file (200).
    pub(crate) fn open_file_at(&self, path: &str, offset: u64) -> Result<(reqwest::blocking::Response, u64)> {
        if offset == 0 {
            return Ok((self.open_file(path)?.0, 0));
        }
        let req = self.bulk.get(self.file_url(path.to_string())).header(reqwest::header::RANGE, format!("bytes={offset}-"));
        let resp = check(req.send().map_err(map_err)?)?;
        if resp.status() == reqwest::StatusCode::PARTIAL_CONTENT {
            let starts_at = resp
                .headers()
                .get(reqwest::header::CONTENT_RANGE)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.strip_prefix("bytes "))
                .and_then(|v| v.split('-').next())
                .and_then(|v| v.trim().parse::<u64>().ok());
            if starts_at == Some(offset) {
                return Ok((resp, offset));
            }
            // A range we did not ask for: start again from byte 0.
            drop(resp);
            return Ok((self.open_file(path)?.0, 0));
        }
        Ok((resp, 0))
    }

    fn stream_to(&self, path: &str, dest: &Path, part: &Path, sink: &dyn ProgressSink) -> Result<String> {
        let (mut resp, total) = self.open_file(path)?;
        if let Some(dir) = dest.parent() {
            if !dir.as_os_str().is_empty() {
                std::fs::create_dir_all(dir)?;
            }
        }
        let mut file = std::fs::File::create(part)?;
        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; CHUNK];
        let mut done = 0u64;
        sink.progress(path.to_string(), 0, total);
        loop {
            if sink.is_cancelled() {
                return Err(CamError::Other { msg: format!("download of {path} cancelled") });
            }
            let mut filled = 0;
            while filled < CHUNK {
                let n = resp.read(&mut buf[filled..]).map_err(|e| CamError::Network { msg: e.to_string() })?;
                if n == 0 {
                    break;
                }
                filled += n;
            }
            if filled == 0 {
                break;
            }
            hasher.update(&buf[..filled]);
            file.write_all(&buf[..filled])?;
            done += filled as u64;
            sink.progress(path.to_string(), done, total);
        }
        if total > 0 && done != total {
            return Err(CamError::Network { msg: format!("download of {path} ended at {done} of {total} bytes") });
        }
        file.sync_all()?;
        drop(file);
        std::fs::rename(part, dest)?;
        Ok(hex::encode(hasher.finalize()))
    }
}

#[uniffi::export]
impl Camera {
    /// Finds the camera's USB network interface (172.2X.1YZ.x) and returns a camera at .51:8080.
    #[uniffi::constructor]
    pub fn discover() -> Result<Arc<Self>> {
        let out = std::process::Command::new("/sbin/ifconfig")
            .output()
            .map_err(|e| CamError::NotConnected { msg: format!("cannot run ifconfig: {e}") })?;
        let ip = camera_ip_from_ifconfig(&String::from_utf8_lossy(&out.stdout)).ok_or_else(|| CamError::NotConnected {
            msg: "no GoPro USB network (172.20-29.x.x) found; is the camera plugged in and on?".into(),
        })?;
        Ok(Arc::new(Self::new(format!("http://{ip}:{CAMERA_PORT}"))))
    }

    /// For tests and manual override: e.g. "http://127.0.0.1:18080".
    #[uniffi::constructor]
    pub fn with_base_url(base_url: String) -> Arc<Self> {
        Arc::new(Self::new(base_url))
    }

    pub fn base_url(&self) -> String {
        self.base_url.clone()
    }

    pub fn info(&self) -> Result<CameraInfo> {
        let v = self.get_json("/gopro/camera/info")?;
        let s = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or_default().to_string();
        let info = CameraInfo { model: s("model_name"), firmware: s("firmware_version"), serial: s("serial_number") };
        if info.model.is_empty() {
            return Err(CamError::Parse { msg: "camera info has no model_name".into() });
        }
        Ok(info)
    }

    pub fn status(&self) -> Result<CameraStatus> {
        let v = self.get_json("/gopro/camera/state")?;
        let st = v
            .get("status")
            .and_then(|s| s.as_object())
            .ok_or_else(|| CamError::Parse { msg: "camera state has no status object".into() })?;
        let n = |k: &str| st.get(k).and_then(|x| x.as_i64()).unwrap_or(0);
        Ok(CameraStatus {
            battery_percent: n("70").clamp(0, 100) as u8,
            sd_free_bytes: (n("54").max(0) as u64).saturating_mul(1024),
            encoding: n("10") != 0,
            busy: n("8") != 0,
            system_hot: n("6") != 0,
            active_preset: n("97"),
        })
    }

    pub fn media_list(&self) -> Result<Vec<MediaItem>> {
        media::parse_media_list(&self.get("/gopro/media/list")?)
    }

    pub fn media_details(&self, path: String) -> Result<MediaDetails> {
        let body = self.get(&format!("/gopro/media/info?path={}", query_path(&path)))?;
        media::parse_media_info(&path, &body)
    }

    pub fn thumbnail(&self, path: String) -> Result<Vec<u8>> {
        self.get(&format!("/gopro/media/thumbnail?path={}", query_path(&path)))
    }

    /// URL of the full file, playable by AVPlayer (camera supports HTTP range requests).
    pub fn file_url(&self, path: String) -> String {
        format!("{}/videos/DCIM/{}", self.base_url, path)
    }

    /// URL of the low-res preview for a video ("GX01xxxx.MP4" -> "GL01xxxx.LRV"); None for photos.
    pub fn lrv_url(&self, path: String) -> Option<String> {
        media::lrv_path(&path).map(|p| self.file_url(p))
    }

    /// Downloads `path` to `dest_file`, writing "<dest_file>.part" first and renaming on success.
    /// Returns the SHA-256 hex digest of the bytes written.
    pub fn download_to(&self, path: String, dest_file: String, sink: Arc<dyn ProgressSink>) -> Result<String> {
        let part = format!("{dest_file}.part");
        let r = self.stream_to(&path, Path::new(&dest_file), Path::new(&part), sink.as_ref());
        if r.is_err() {
            let _ = std::fs::remove_file(&part);
        }
        r
    }

    pub fn delete(&self, path: String) -> Result<()> {
        self.get(&format!("/gopro/media/delete/file?path={}", query_path(&path))).map(|_| ())
    }

    /// Full GPMF telemetry of a video, from /gopro/media/telemetry.
    pub fn telemetry(&self, path: String) -> Result<Vec<u8>> {
        // Telemetry is a few MB at most: give it an overall limit, unlike clip downloads.
        let url = format!("{}/gopro/media/telemetry?path={}", self.base_url, query_path(&path));
        let resp = check(self.bulk.get(url).timeout(TELEMETRY_TIMEOUT).send().map_err(map_err)?)?;
        Ok(resp.bytes().map_err(map_err)?.to_vec())
    }

    /// Camera temperature over a clip, from the TMPC samples in its telemetry.
    pub fn temperature(&self, path: String) -> Result<TempSummary> {
        gpmf::summarize(&gpmf::temperatures(&self.telemetry(path)?))
    }

    /// Enables wired USB control; the camera needs this before control commands.
    pub fn enable_wired_control(&self) -> Result<()> {
        self.get("/gopro/camera/control/wired_usb?p=1").map(|_| ())
    }

    /// Starts webcam mode (UDP MPEG-TS to the Mac on port 8554). `resolution`: 4=480p, 7=720p, 12=1080p. `fov`: 0 wide, 4 linear.
    pub fn webcam_start(&self, resolution: u32, fov: u32) -> Result<()> {
        self.enable_wired_control()?;
        self.get(&format!("/gopro/webcam/start?res={resolution}&fov={fov}")).map(|_| ())
    }

    pub fn webcam_stop(&self) -> Result<()> {
        self.get("/gopro/webcam/stop").map(|_| ())
    }

    /// Starts recording a video (or takes a photo in a photo preset).
    pub fn shutter_start(&self) -> Result<()> {
        self.enable_wired_control()?;
        match self.get("/gopro/camera/shutter/start") {
            Ok(_) => Ok(()),
            // After webcam mode the camera refuses the shutter (HTTP 500) until USB control is
            // toggled and the preset reloaded. Do that once and retry.
            Err(CamError::Camera { status: 500, .. }) => {
                let preset = self.status().ok().map(|s| s.active_preset);
                let _ = self.get("/gopro/camera/control/wired_usb?p=0");
                std::thread::sleep(std::time::Duration::from_millis(500));
                self.enable_wired_control()?;
                if let Some(id) = preset {
                    let _ = self.get(&format!("/gopro/camera/presets/load?id={id}"));
                }
                std::thread::sleep(std::time::Duration::from_millis(500));
                self.get("/gopro/camera/shutter/start").map(|_| ())
            }
            Err(e) => Err(e),
        }
    }

    /// Stops recording.
    pub fn shutter_stop(&self) -> Result<()> {
        self.enable_wired_control()?;
        self.get("/gopro/camera/shutter/stop").map(|_| ())
    }

    /// The camera's presets with their names and which one is active.
    pub fn presets(&self) -> Result<Vec<CameraPreset>> {
        let body = self.get("/gopro/camera/presets/get")?;
        let active = self.status().ok().map(|s| s.active_preset);
        parse_presets(&body, active)
    }

    /// Switches to the preset with this id.
    pub fn load_preset(&self, id: i64) -> Result<()> {
        self.enable_wired_control()?;
        self.get(&format!("/gopro/camera/presets/load?id={id}")).map(|_| ())
    }

    /// Sets the camera clock. `tz_offset_minutes` is the Mac's current offset from UTC
    /// (330 for IST); the camera gets the local date and time for that offset.
    pub fn set_clock(&self, unix_seconds: i64, tz_offset_minutes: i32, dst: bool) -> Result<()> {
        let q = set_date_time_query(unix_seconds, tz_offset_minutes, dst)?;
        self.enable_wired_control()?;
        self.get(&format!("/gopro/camera/set_date_time?{q}")).map(|_| ())
    }

    /// Encoding flag, elapsed seconds, heat warning and battery.
    pub fn recording_status(&self) -> Result<RecordingStatus> {
        let v = self.get_json("/gopro/camera/state")?;
        let st = v
            .get("status")
            .and_then(|s| s.as_object())
            .ok_or_else(|| CamError::Parse { msg: "camera state has no status object".into() })?;
        let n = |k: &str| st.get(k).and_then(|x| x.as_i64()).unwrap_or(0);
        Ok(RecordingStatus {
            encoding: n("10") != 0,
            elapsed_s: n("13").clamp(0, u32::MAX as i64) as u32,
            system_hot: n("6") != 0,
            battery_percent: n("70").clamp(0, 100) as u8,
        })
    }

    /// Starts the preview stream (UDP MPEG-TS to the Mac on `port`).
    pub fn preview_stream_start(&self, port: u16) -> Result<()> {
        self.enable_wired_control()?;
        self.get(&format!("/gopro/camera/stream/start?port={port}")).map(|_| ())
    }

    /// Leaves webcam mode so the camera returns to normal recording presets.
    pub fn webcam_exit(&self) -> Result<()> {
        self.get("/gopro/webcam/exit").map(|_| ())
    }

    pub fn preview_stream_stop(&self) -> Result<()> {
        self.get("/gopro/camera/stream/stop").map(|_| ())
    }

    /// Raw /gopro/webcam/status JSON.
    pub fn webcam_status(&self) -> Result<String> {
        Ok(String::from_utf8_lossy(&self.get("/gopro/webcam/status")?).into_owned())
    }
}
