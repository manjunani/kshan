//! Trim and vertical export through ffmpeg / ffprobe.
//!
//! Binaries: `CAMHUB_FFMPEG` / `CAMHUB_FFPROBE` when set, else the copy bundled next to
//! the running executable (Kshan.app/Contents/MacOS), else Homebrew's paths when present (an app
//! started from Finder has no Homebrew PATH), else the first match on PATH.
//! Progress comes from `-progress pipe:1` (`out_time_us`). Encoding uses Apple's VideoToolbox
//! only (no GPL encoders); `-allow_sw 1` lets it run on Macs without a hardware encoder.

use crate::common::ProgressSink;
use crate::error::{CamError, Result};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;

/// What ffprobe says about a clip.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct ProbeInfo {
    pub duration_s: f64,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub video_codec: String,
    /// Video bitrate in bits per second (0 when unknown).
    pub bit_rate: u64,
}

/// Picks a tool binary: `env_value` (when non-empty) → `exe_dir/name` → each of `fixed_dirs` →
/// each directory of `path_var`. Falls back to the bare name. Split out so the order is testable.
pub fn resolve_tool(
    env_value: Option<std::ffi::OsString>,
    exe_dir: Option<&Path>,
    fixed_dirs: &[&Path],
    path_var: Option<std::ffi::OsString>,
    name: &str,
) -> PathBuf {
    if let Some(p) = env_value {
        if !p.is_empty() {
            return PathBuf::from(p);
        }
    }
    let mut dirs: Vec<PathBuf> = exe_dir.map(Path::to_path_buf).into_iter().collect();
    dirs.extend(fixed_dirs.iter().map(|d| d.to_path_buf()));
    if let Some(path) = path_var {
        dirs.extend(std::env::split_paths(&path));
    }
    dirs.into_iter()
        .map(|d| d.join(name))
        .find(|p| p.is_file())
        .unwrap_or_else(|| PathBuf::from(name))
}

fn tool(env: &str, name: &str) -> PathBuf {
    let exe_dir = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf));
    resolve_tool(
        std::env::var_os(env),
        exe_dir.as_deref(),
        &[Path::new("/opt/homebrew/bin"), Path::new("/usr/local/bin")],
        std::env::var_os("PATH"),
        name,
    )
}

pub fn ffmpeg_path() -> PathBuf {
    tool("CAMHUB_FFMPEG", "ffmpeg")
}

pub fn ffprobe_path() -> PathBuf {
    tool("CAMHUB_FFPROBE", "ffprobe")
}

/// Input options that let ffmpeg/ffprobe open only local files (no http, tcp, pipe, concat or
/// other protocols an agent-supplied path could smuggle in). Put before each `-i` of a local file
/// (and before the input of ffprobe); never used for live or viewfinder inputs.
pub const LOCAL_FILES_ONLY: [&str; 2] = ["-protocol_whitelist", "file"];

/// Niceness of background ffmpeg/ffprobe work (renders, analysis, thumbnails), so the app and
/// the rest of the Mac stay responsive. Live streaming and the viewfinder keep normal priority.
pub const FF_NICE: i32 = 10;

/// A command for `program` (ffmpeg or ffprobe) that runs at niceness [`FF_NICE`].
pub fn ff_command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut c = Command::new(program);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: setpriority is async-signal-safe; the closure touches nothing else.
        unsafe {
            c.pre_exec(|| {
                libc::setpriority(libc::PRIO_PROCESS, 0, FF_NICE);
                Ok(())
            });
        }
    }
    c
}

/// Runs `cmd` with stdout piped, checking `cancelled` every 100 ms and killing the process when
/// it returns true. Returns (success, stdout), or None when it could not start or was cancelled.
pub fn output_cancellable(cmd: &mut Command, cancelled: &dyn Fn() -> bool) -> Option<(bool, Vec<u8>)> {
    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let mut stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut v = Vec::new();
        let _ = stdout.read_to_end(&mut v);
        v
    });
    loop {
        if cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            let _ = reader.join();
            return None;
        }
        match child.try_wait() {
            Ok(Some(st)) => return Some((st.success(), reader.join().unwrap_or_default())),
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(100)),
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

fn ff_err(msg: impl Into<String>) -> CamError {
    CamError::Ffmpeg { msg: msg.into() }
}

fn parse_rate(s: &str) -> f64 {
    match s.split_once('/') {
        Some((n, d)) => {
            let n: f64 = n.parse().unwrap_or(0.0);
            let d: f64 = d.parse().unwrap_or(0.0);
            if d > 0.0 {
                n / d
            } else {
                0.0
            }
        }
        None => s.parse().unwrap_or(0.0),
    }
}

/// Reads duration, size, frame rate, codec and bitrate of the first video stream.
pub fn probe_path(path: &Path) -> Result<ProbeInfo> {
    let out = ff_command(ffprobe_path())
        .args(["-v", "error", "-print_format", "json", "-show_format", "-show_streams"])
        .args(LOCAL_FILES_ONLY)
        .arg(path)
        .output()
        .map_err(|e| ff_err(format!("cannot run ffprobe: {e}")))?;
    if !out.status.success() {
        return Err(ff_err(format!(
            "ffprobe failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)?;
    let streams = v["streams"].as_array().cloned().unwrap_or_default();
    let video = streams
        .iter()
        .find(|s| s["codec_type"] == "video")
        .ok_or_else(|| ff_err("no video stream"))?;
    let num = |x: &serde_json::Value| -> Option<f64> {
        x.as_str().and_then(|s| s.parse().ok()).or_else(|| x.as_f64())
    };
    let duration_s = num(&v["format"]["duration"])
        .or_else(|| num(&video["duration"]))
        .unwrap_or(0.0);
    let mut fps = parse_rate(video["avg_frame_rate"].as_str().unwrap_or("0/0"));
    if fps <= 0.0 {
        fps = parse_rate(video["r_frame_rate"].as_str().unwrap_or("0/0"));
    }
    let bit_rate = num(&video["bit_rate"])
        .or_else(|| num(&v["format"]["bit_rate"]))
        .unwrap_or(0.0) as u64;
    Ok(ProbeInfo {
        duration_s,
        width: video["width"].as_u64().unwrap_or(0) as u32,
        height: video["height"].as_u64().unwrap_or(0) as u32,
        fps,
        video_codec: video["codec_name"].as_str().unwrap_or("").to_string(),
        bit_rate,
    })
}

/// Runs ffmpeg with `-progress pipe:1`, reporting `out_time_us` against `total_us`.
fn run_ffmpeg(args: &[String], total_us: u64, sink: &dyn ProgressSink) -> Result<()> {
    let mut child = ff_command(ffmpeg_path())
        .args(["-hide_banner", "-nostdin", "-y", "-nostats", "-progress", "pipe:1", "-threads", "4"])
        .args(args)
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
    let stdout = child.stdout.take().unwrap();
    let mut cancelled = false;
    for line in BufReader::new(stdout).lines() {
        let Ok(line) = line else { break };
        if let Some(v) = line.strip_prefix("out_time_us=") {
            if let Ok(us) = v.trim().parse::<i64>() {
                let us = us.max(0) as u64;
                sink.progress("export".into(), us.min(total_us), total_us);
            }
        } else if line == "progress=end" {
            sink.progress("export".into(), total_us, total_us);
        }
        if sink.is_cancelled() {
            cancelled = true;
            let _ = child.kill();
            break;
        }
    }
    let status = child.wait()?;
    let err = err_thread.join().unwrap_or_default();
    if cancelled {
        return Err(ff_err("export cancelled"));
    }
    if !status.success() {
        let tail: String = err.chars().rev().take(1500).collect::<Vec<_>>().into_iter().rev().collect();
        return Err(ff_err(format!("ffmpeg exited with {status}: {}", tail.trim())));
    }
    Ok(())
}

fn check_range(start_s: f64, end_s: f64) -> Result<f64> {
    if !(start_s >= 0.0 && end_s > start_s) {
        return Err(ff_err(format!("invalid trim range {start_s}..{end_s}")));
    }
    Ok(end_s - start_s)
}

fn s(x: impl ToString) -> String {
    x.to_string()
}

/// Arguments after `-c:v` for a VideoToolbox encode at `kbps`. `codec` is
/// `h264_videotoolbox` or `hevc_videotoolbox`.
pub fn videotoolbox_args(codec: &str, kbps: u64) -> Vec<String> {
    vec![
        s(codec), s("-allow_sw"), s("1"),
        s("-b:v"), format!("{kbps}k"), s("-maxrate"), format!("{}k", kbps * 3 / 2), s("-bufsize"), format!("{}k", kbps * 2),
    ]
}

/// Fails with a clear message when this ffmpeg has no VideoToolbox encoder `codec`.
pub fn require_videotoolbox(codec: &str) -> Result<()> {
    let out = ff_command(ffmpeg_path())
        .args(["-hide_banner", "-encoders"])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| ff_err(format!("cannot run ffmpeg: {e}")))?;
    let list = String::from_utf8_lossy(&out.stdout);
    if list.split_whitespace().any(|w| w == codec) {
        Ok(())
    } else {
        Err(ff_err(format!(
            "VideoToolbox encoder {codec} is not available in {}; Kshan encodes only with Apple VideoToolbox",
            ffmpeg_path().display()
        )))
    }
}

/// Runs one VideoToolbox export into a temporary file that is renamed into place only on success.
pub(crate) fn export_vt(
    output: &Path,
    total_us: u64,
    sink: &dyn ProgressSink,
    enc: Vec<String>,
    build: impl Fn(&[String]) -> Vec<String>,
) -> Result<()> {
    require_videotoolbox(&enc[0])?;
    if let Some(dir) = output.parent() {
        if !dir.as_os_str().is_empty() {
            std::fs::create_dir_all(dir)?;
        }
    }
    let tmp = output.with_extension("partial.mp4");
    let mut args = build(&enc);
    args.push(tmp.to_string_lossy().into_owned());
    match run_ffmpeg(&args, total_us, sink) {
        Ok(()) => {
            std::fs::rename(&tmp, output)?;
            Ok(())
        }
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            if sink.is_cancelled() {
                return Err(e);
            }
            Err(ff_err(format!("VideoToolbox ({}) export failed: {e}", enc[0])))
        }
    }
}

/// Frame-accurate trim, re-encoded to HEVC at about the source bitrate, audio as AAC.
pub fn export_trim_path(
    input: &Path,
    output: &Path,
    start_s: f64,
    end_s: f64,
    sink: &dyn ProgressSink,
) -> Result<()> {
    trim_with_codec(input, output, start_s, end_s, false, sink)
}

/// Same trim as `export_trim_path` but H.264, for platforms that want it (X).
pub fn export_trim_h264_path(
    input: &Path,
    output: &Path,
    start_s: f64,
    end_s: f64,
    sink: &dyn ProgressSink,
) -> Result<()> {
    trim_with_codec(input, output, start_s, end_s, true, sink)
}

fn trim_with_codec(
    input: &Path,
    output: &Path,
    start_s: f64,
    end_s: f64,
    h264: bool,
    sink: &dyn ProgressSink,
) -> Result<()> {
    let dur = check_range(start_s, end_s)?;
    let info = probe_path(input)?;
    let mut kbps = if info.bit_rate > 0 { info.bit_rate / 1000 } else { 20_000 }.max(500);
    if h264 {
        kbps = kbps.min(25_000); // X's upload limit is about 25 Mbps
    }
    let (codec, tag) = if h264 { ("h264_videotoolbox", "avc1") } else { ("hevc_videotoolbox", "hvc1") };
    let enc = videotoolbox_args(codec, kbps);
    let input = input.to_string_lossy().into_owned();
    export_vt(output, (dur * 1e6) as u64, sink, enc, |enc| {
        let mut a = vec![
            s("-ss"), format!("{start_s:.6}"), s(LOCAL_FILES_ONLY[0]), s(LOCAL_FILES_ONLY[1]),
            s("-i"), input.clone(), s("-t"), format!("{dur:.6}"),
            s("-map"), s("0:v:0"), s("-map"), s("0:a:0?"), s("-c:v"),
        ];
        a.extend(enc.iter().cloned());
        a.extend([
            s("-tag:v"), s(tag), s("-pix_fmt"), s("yuv420p"),
            s("-c:a"), s("aac"), s("-b:a"), s("192k"),
            s("-map_metadata"), s("0"), s("-movflags"), s("+faststart"),
        ]);
        a
    })
}

/// 1080x1920 H.264 export of a 9:16 crop. `crop_x` places the crop window:
/// 0.0 = left edge of the frame, 1.0 = right edge.
pub fn export_vertical_path(
    input: &Path,
    output: &Path,
    start_s: f64,
    end_s: f64,
    crop_x: f64,
    sink: &dyn ProgressSink,
) -> Result<()> {
    let dur = check_range(start_s, end_s)?;
    let cx = if crop_x.is_finite() { crop_x.clamp(0.0, 1.0) } else { 0.5 };
    let filter = format!(
        "crop=w='min(iw,trunc(ih*9/16/2)*2)':h='min(ih,trunc(iw*16/9/2)*2)':x='(iw-ow)*{cx:.4}':y='(ih-oh)/2',scale=1080:1920,setsar=1,format=yuv420p"
    );
    let mut enc = videotoolbox_args("h264_videotoolbox", 10_000);
    enc.extend([s("-profile:v"), s("high")]);
    let input = input.to_string_lossy().into_owned();
    export_vt(output, (dur * 1e6) as u64, sink, enc, |enc| {
        let mut a = vec![
            s("-ss"), format!("{start_s:.6}"), s(LOCAL_FILES_ONLY[0]), s(LOCAL_FILES_ONLY[1]),
            s("-i"), input.clone(), s("-t"), format!("{dur:.6}"),
            s("-map"), s("0:v:0"), s("-map"), s("0:a:0?"), s("-vf"), filter.clone(), s("-c:v"),
        ];
        a.extend(enc.iter().cloned());
        a.extend([
            s("-c:a"), s("aac"), s("-b:a"), s("128k"), s("-ar"), s("48000"),
            s("-movflags"), s("+faststart"),
        ]);
        a
    })
}

// ---- UniFFI exports ----

/// Joins a rehearsal take's video (MPEG-TS from the viewfinder) with the Mac microphone recording
/// into one MP4 (video copied, audio AAC), ending at the shorter of the two.
#[uniffi::export]
pub fn mux_take(video: String, audio: String, output: String) -> Result<()> {
    let status = ff_command(ffmpeg_path())
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y"])
        .args(["-i", &video, "-i", &audio])
        .args(["-map", "0:v:0", "-map", "1:a:0", "-c:v", "copy", "-c:a", "aac", "-b:a", "128k", "-shortest", "-movflags", "+faststart", &output])
        .status()
        .map_err(|e| ff_err(format!("cannot start ffmpeg: {e}")))?;
    if !status.success() {
        return Err(ff_err(format!("ffmpeg could not join the take ({status})")));
    }
    Ok(())
}

#[uniffi::export]
pub fn probe(path: String) -> Result<ProbeInfo> {
    probe_path(Path::new(&path))
}

#[uniffi::export]
pub fn export_trim(
    input: String,
    output: String,
    start_s: f64,
    end_s: f64,
    sink: Arc<dyn ProgressSink>,
) -> Result<()> {
    export_trim_path(Path::new(&input), Path::new(&output), start_s, end_s, sink.as_ref())
}

#[uniffi::export]
pub fn export_vertical(
    input: String,
    output: String,
    start_s: f64,
    end_s: f64,
    crop_x: f64,
    sink: Arc<dyn ProgressSink>,
) -> Result<()> {
    export_vertical_path(Path::new(&input), Path::new(&output), start_s, end_s, crop_x, sink.as_ref())
}

#[cfg(test)]
mod tests {
    use super::resolve_tool;
    use std::path::Path;

    fn touch(p: &Path) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, b"#!/bin/sh\n").unwrap();
    }

    #[test]
    fn tool_lookup_order() {
        let t = tempfile::tempdir().unwrap();
        let exe = t.path().join("MacOS");
        let brew = t.path().join("brew");
        let local = t.path().join("local");
        let pathdir = t.path().join("path");
        let path_var = Some(std::env::join_paths([&pathdir]).unwrap());
        let fixed = [brew.as_path(), local.as_path()];
        let pick = |env: Option<&str>| {
            resolve_tool(env.map(Into::into), Some(&exe), &fixed, path_var.clone(), "ffmpeg")
        };

        assert_eq!(pick(None), Path::new("ffmpeg"), "nothing found: bare name");
        touch(&pathdir.join("ffmpeg"));
        assert_eq!(pick(None), pathdir.join("ffmpeg"));
        touch(&local.join("ffmpeg"));
        assert_eq!(pick(None), local.join("ffmpeg"));
        touch(&brew.join("ffmpeg"));
        assert_eq!(pick(None), brew.join("ffmpeg"));
        touch(&exe.join("ffmpeg"));
        assert_eq!(pick(None), exe.join("ffmpeg"), "bundled binary wins over Homebrew");
        assert_eq!(pick(Some("/custom/ffmpeg")), Path::new("/custom/ffmpeg"), "env wins");
        assert_eq!(pick(Some("")), exe.join("ffmpeg"), "empty env is ignored");
    }
}
