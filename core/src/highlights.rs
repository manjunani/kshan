//! Highlight finder and reels.
//!
//! Signals, each on a 0.5 s grid and normalised to 0-1 over the clip:
//! - GoPro GPMF ACCL (m/s²): deviation from 1 g ("impact"), near free fall ("jump").
//! - GoPro GPMF GYRO (rad/s): rotation rate ("fast turn").
//! - DJI flight log speed ("fast flight").
//! - Audio RMS level from ffmpeg astats ("loud moment").
//!
//! Combined score = max(motion, audio), plus a small bonus when both are high. Peaks are at
//! least 4 s apart, each grows into a 3-8 s window, up to 8 highlights, best first.
//! Reels are re-encoded with h264_videotoolbox + AAC only (VideoToolbox).

use crate::common::ProgressSink;
use crate::djisrt::{parse_srt, FlightSample};
use crate::edit::{ff_command, ffmpeg_path, ffprobe_path, output_cancellable, probe_path, LOCAL_FILES_ONLY};
use crate::error::{CamError, Result};
use crate::gpmf::for_each_klv;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;

/// Width of one analysis window in seconds.
pub const STEP_S: f64 = 0.5;
pub const MAX_HIGHLIGHTS: usize = 8;
pub const MIN_SPACING_S: f64 = 4.0;
pub const MIN_LEN_S: f64 = 3.0;
pub const MAX_LEN_S: f64 = 8.0;
/// Peaks below this combined score are not highlights.
pub const MIN_SCORE: f64 = 0.45;
/// Longest reel `make_reel` writes.
pub const MAX_REEL_S: f64 = 60.0;

const G: f64 = 9.80665;

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct Highlight {
    pub start_s: f64,
    pub end_s: f64,
    /// 0-1.
    pub score: f64,
    /// "jump", "fast turn", "loud moment", "fast flight" or "impact".
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct ReelPart {
    pub path: String,
    pub start_s: f64,
    pub end_s: f64,
}

fn ff_err(msg: impl Into<String>) -> CamError {
    CamError::Ffmpeg { msg: msg.into() }
}

// ---- GPMF motion ----

/// Three-axis samples of one GPMF sensor stream, with timestamps in seconds.
#[derive(Debug, Clone, Default)]
pub struct Imu {
    pub t_s: Vec<f64>,
    /// Vector magnitude of each sample in the stream's unit (m/s² or rad/s).
    pub mag: Vec<f64>,
}

fn read_int(data: &[u8], typ: u8, i: usize) -> Option<f64> {
    Some(match typ {
        b's' => i16::from_be_bytes(data.get(i * 2..i * 2 + 2)?.try_into().ok()?) as f64,
        b'S' => u16::from_be_bytes(data.get(i * 2..i * 2 + 2)?.try_into().ok()?) as f64,
        b'l' => i32::from_be_bytes(data.get(i * 4..i * 4 + 4)?.try_into().ok()?) as f64,
        b'L' => u32::from_be_bytes(data.get(i * 4..i * 4 + 4)?.try_into().ok()?) as f64,
        b'f' => f32::from_be_bytes(data.get(i * 4..i * 4 + 4)?.try_into().ok()?) as f64,
        _ => return None,
    })
}

fn type_size(typ: u8) -> usize {
    match typ {
        b's' | b'S' => 2,
        b'l' | b'L' | b'f' => 4,
        _ => 0,
    }
}

/// Reads ACCL and GYRO (in that order) from GPMF bytes. Each payload covers about one second,
/// so sample j of payload p sits at p + j/n seconds.
pub fn imu_streams(gpmf: &[u8]) -> (Imu, Imu) {
    let mut accl = Imu::default();
    let mut gyro = Imu::default();
    let mut scal: Vec<f64> = vec![1.0];
    let (mut pa, mut pg) = (0usize, 0usize);
    for_each_klv(gpmf, &mut |k| {
        if &k.key == b"SCAL" {
            let n = type_size(k.typ);
            if n > 0 {
                let count = k.data.len() / n;
                scal = (0..count).filter_map(|i| read_int(k.data, k.typ, i)).collect();
                if scal.is_empty() {
                    scal = vec![1.0];
                }
            }
            return;
        }
        let (imu, payload) = match &k.key {
            b"ACCL" => (&mut accl, &mut pa),
            b"GYRO" => (&mut gyro, &mut pg),
            _ => return,
        };
        let sz = type_size(k.typ);
        if sz == 0 || k.struct_size as usize != sz * 3 || k.repeat == 0 {
            return;
        }
        let n = k.repeat as usize;
        for j in 0..n {
            let mut sum = 0.0;
            for axis in 0..3 {
                let raw = read_int(k.data, k.typ, j * 3 + axis).unwrap_or(0.0);
                let sc = scal.get(axis).or(scal.first()).copied().unwrap_or(1.0);
                let v = if sc != 0.0 { raw / sc } else { raw };
                sum += v * v;
            }
            imu.t_s.push(*payload as f64 + j as f64 / n as f64);
            imu.mag.push(sum.sqrt());
        }
        *payload += 1;
    });
    (accl, gyro)
}

/// Per-window motion values: max |a - 1 g|, a free-fall flag and mean rotation rate.
struct Motion {
    accel: Vec<f64>,
    freefall: Vec<bool>,
    gyro: Vec<f64>,
}

fn bins(len: usize) -> Vec<Vec<f64>> {
    vec![Vec::new(); len]
}

fn motion_windows(accl: &Imu, gyro: &Imu, n: usize) -> Motion {
    let mut a_bins = bins(n);
    let mut g_bins = bins(n);
    for (t, m) in accl.t_s.iter().zip(&accl.mag) {
        if let Some(b) = a_bins.get_mut((t / STEP_S) as usize) {
            b.push(*m);
        }
    }
    for (t, m) in gyro.t_s.iter().zip(&gyro.mag) {
        if let Some(b) = g_bins.get_mut((t / STEP_S) as usize) {
            b.push(*m);
        }
    }
    let accel = a_bins
        .iter()
        .map(|b| b.iter().map(|m| (m - G).abs()).fold(0.0, f64::max))
        .collect();
    // Free fall: at least a fifth of the window under 0.3 g.
    let freefall = a_bins
        .iter()
        .map(|b| !b.is_empty() && b.iter().filter(|&&m| m < 0.3 * G).count() * 5 >= b.len())
        .collect();
    let gyro = g_bins
        .iter()
        .map(|b| if b.is_empty() { 0.0 } else { b.iter().sum::<f64>() / b.len() as f64 })
        .collect();
    Motion { accel, freefall, gyro }
}

/// Scales to 0-1 by the clip maximum, but never by less than `floor` so a calm clip stays low.
fn normalise(v: &[f64], floor: f64) -> Vec<f64> {
    let max = v.iter().copied().fold(0.0, f64::max).max(floor);
    v.iter().map(|x| (x / max).clamp(0.0, 1.0)).collect()
}

fn speed_windows(log: &[FlightSample], n: usize) -> Vec<f64> {
    let mut out = vec![0.0; n];
    for (i, s) in log.iter().enumerate() {
        let Some(v) = s.speed_mps else { continue };
        let end = log.get(i + 1).map(|x| x.t_s).unwrap_or(s.t_s + 1.0);
        let (a, b) = ((s.t_s / STEP_S) as usize, ((end / STEP_S).ceil() as usize).min(n));
        for w in out.iter_mut().take(b).skip(a) {
            *w = v;
        }
    }
    out
}

// ---- audio ----

/// RMS level (dBFS) of each 0.5 s window of the first audio track; empty when there is none
/// or when `cancelled` turns true (ffmpeg is then killed).
pub fn audio_levels(path: &Path, cancelled: &dyn Fn() -> bool) -> Vec<f64> {
    let rate = 8000;
    let filter = format!(
        "aresample={rate},aformat=channel_layouts=mono,asetnsamples=n={}:p=0,\
         astats=metadata=1:reset=1,ametadata=print:key=lavfi.astats.Overall.RMS_level:file=-",
        (rate as f64 * STEP_S) as u32
    );
    let mut cmd = ff_command(ffmpeg_path());
    cmd.args(["-hide_banner", "-nostdin", "-loglevel", "error", "-threads", "4"])
        .args(LOCAL_FILES_ONLY)
        .arg("-i")
        .arg(path)
        .args(["-vn", "-map", "0:a:0", "-af", &filter, "-f", "null", "-"]);
    let Some((true, stdout)) = output_cancellable(&mut cmd, cancelled) else { return vec![] };
    String::from_utf8_lossy(&stdout)
        .lines()
        .filter_map(|l| l.strip_prefix("lavfi.astats.Overall.RMS_level="))
        .map(|v| v.trim().parse::<f64>().ok().filter(|x| x.is_finite()).unwrap_or(-120.0).max(-120.0))
        .collect()
}

/// Loudness above the clip's median, 0-1. Flat audio (peak under 6 dB over median) gives zeros.
fn normalise_audio(db: &[f64]) -> Vec<f64> {
    if db.is_empty() {
        return vec![];
    }
    let mut sorted = db.to_vec();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let median = sorted[sorted.len() / 2];
    let max = *sorted.last().unwrap();
    let span = max - median;
    if span < 6.0 {
        return vec![0.0; db.len()];
    }
    db.iter().map(|x| ((x - median) / span).clamp(0.0, 1.0)).collect()
}

// ---- telemetry from the clip itself ----

/// The GPMF track of a GoPro MP4 ("gpmd" data stream), when the file has one. None also when
/// `cancelled` turns true (the tool is then killed).
fn embedded_gpmf(path: &Path, cancelled: &dyn Fn() -> bool) -> Option<Vec<u8>> {
    let mut probe = ff_command(ffprobe_path());
    probe
        .args(["-v", "error", "-show_entries", "stream=index,codec_tag_string", "-of", "csv=p=0"])
        .args(LOCAL_FILES_ONLY)
        .arg(path);
    let (_, probe_out) = output_cancellable(&mut probe, cancelled)?;
    let idx = String::from_utf8_lossy(&probe_out)
        .lines()
        .find_map(|l| l.split_once(',').filter(|(_, tag)| tag.trim() == "gpmd").map(|(i, _)| i.trim().to_string()))?;
    let mut cmd = ff_command(ffmpeg_path());
    cmd.args(["-hide_banner", "-nostdin", "-loglevel", "error"])
        .args(LOCAL_FILES_ONLY)
        .arg("-i")
        .arg(path)
        .args(["-map", &format!("0:{idx}"), "-c", "copy", "-f", "rawvideo", "pipe:1"]);
    let (ok, out) = output_cancellable(&mut cmd, cancelled)?;
    (ok && !out.is_empty()).then_some(out)
}

// ---- scoring and peaks ----

/// Per-window inputs, all 0-1 (empty vectors mean "no such signal").
#[derive(Debug, Clone, Default)]
pub struct Signals {
    pub accel: Vec<f64>,
    pub freefall: Vec<bool>,
    pub gyro: Vec<f64>,
    pub speed: Vec<f64>,
    pub audio: Vec<f64>,
}

fn at(v: &[f64], i: usize) -> f64 {
    v.get(i).copied().unwrap_or(0.0)
}

/// Combined score and reason for one window.
fn score_at(s: &Signals, i: usize) -> (f64, &'static str) {
    let (a, g, sp, au) = (at(&s.accel, i), at(&s.gyro, i), at(&s.speed, i), at(&s.audio, i));
    let near_freefall = (i.saturating_sub(2)..=i + 2).any(|j| s.freefall.get(j).copied().unwrap_or(false));
    let mut motion = a;
    let mut reason = if near_freefall { "jump" } else { "impact" };
    if g > motion {
        motion = g;
        reason = "fast turn";
    }
    if sp > motion {
        motion = sp;
        reason = "fast flight";
    }
    if near_freefall && a > 0.3 {
        reason = "jump";
    }
    let mut score = motion.max(au);
    if au > motion {
        reason = "loud moment";
    }
    if motion > 0.3 && au > 0.3 {
        score += 0.15 * motion.min(au);
    }
    (score.min(1.0), reason)
}

/// Picks up to 8 highlights from per-window signals over `duration_s` seconds.
pub fn pick_highlights(sig: &Signals, duration_s: f64) -> Vec<Highlight> {
    let n = [sig.accel.len(), sig.gyro.len(), sig.speed.len(), sig.audio.len()]
        .into_iter()
        .max()
        .unwrap_or(0)
        .min((duration_s / STEP_S).ceil().max(0.0) as usize);
    let scored: Vec<(f64, &'static str)> = (0..n).map(|i| score_at(sig, i)).collect();
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&a, &b| scored[b].0.total_cmp(&scored[a].0).then(a.cmp(&b)));
    let mut peaks: Vec<usize> = Vec::new();
    for i in order {
        if peaks.len() >= MAX_HIGHLIGHTS || scored[i].0 < MIN_SCORE {
            break;
        }
        let t = (i as f64 + 0.5) * STEP_S;
        if peaks.iter().all(|&p| ((p as f64 + 0.5) * STEP_S - t).abs() >= MIN_SPACING_S) {
            peaks.push(i);
        }
    }
    let max_w = (MAX_LEN_S / STEP_S) as usize;
    let min_w = (MIN_LEN_S / STEP_S) as usize;
    peaks
        .into_iter()
        .map(|p| {
            let (score, reason) = scored[p];
            // Grow while neighbours stay above half the peak, up to 8 s.
            let (mut lo, mut hi) = (p, p);
            while hi - lo + 1 < max_w {
                let left = (lo > 0).then(|| scored[lo - 1].0).filter(|&s| s >= score * 0.5);
                let right = (hi + 1 < n).then(|| scored[hi + 1].0).filter(|&s| s >= score * 0.5);
                match (left, right) {
                    (Some(l), Some(r)) if l >= r => lo -= 1,
                    (_, Some(_)) => hi += 1,
                    (Some(_), None) => lo -= 1,
                    (None, None) => break,
                }
            }
            // At least 3 s, centred on the peak, kept inside the clip.
            while hi - lo + 1 < min_w && (lo > 0 || hi + 1 < n) {
                if lo > 0 && (p - lo <= hi - p || hi + 1 >= n) {
                    lo -= 1;
                } else {
                    hi += 1;
                }
            }
            let start_s = lo as f64 * STEP_S;
            let end_s = ((hi + 1) as f64 * STEP_S).min(duration_s);
            Highlight { start_s, end_s, score: (score * 1000.0).round() / 1000.0, reason: reason.to_string() }
        })
        .collect()
}

/// Builds the per-window signals from raw inputs.
pub fn build_signals(gpmf: Option<&[u8]>, flight: &[FlightSample], audio_db: &[f64]) -> (Signals, f64) {
    let (accl, gyro) = gpmf.map(imu_streams).unwrap_or_default();
    let imu_end = accl.t_s.last().copied().unwrap_or(0.0).max(gyro.t_s.last().copied().unwrap_or(0.0));
    let flight_end = flight.last().map(|s| s.t_s + 1.0).unwrap_or(0.0);
    let audio_end = audio_db.len() as f64 * STEP_S;
    let duration = imu_end.max(flight_end).max(audio_end);
    let n = (duration / STEP_S).ceil() as usize;
    let mut sig = Signals::default();
    if !accl.mag.is_empty() || !gyro.mag.is_empty() {
        let m = motion_windows(&accl, &gyro, n);
        sig.accel = normalise(&m.accel, 2.0 * G);
        sig.gyro = normalise(&m.gyro, 3.0);
        sig.freefall = m.freefall;
    }
    if !flight.is_empty() {
        sig.speed = normalise(&speed_windows(flight, n), 8.0);
    }
    sig.audio = normalise_audio(audio_db);
    (sig, duration)
}

/// Rust entry point for `find_highlights`.
pub fn find_highlights_path(
    path: &Path,
    gpmf: Option<Vec<u8>>,
    flight_log: Option<&Path>,
    sink: &dyn ProgressSink,
) -> Result<Vec<Highlight>> {
    let label = || "highlights".to_string();
    sink.progress(label(), 0, 3);
    let gpmf = gpmf.filter(|g| !g.is_empty()).or_else(|| path.is_file().then(|| embedded_gpmf(path, &|| sink.is_cancelled())).flatten());
    let flight = match flight_log {
        Some(p) => parse_srt(&String::from_utf8_lossy(&std::fs::read(p)?)),
        None => vec![],
    };
    if sink.is_cancelled() {
        return Err(CamError::Other { msg: "highlights cancelled".into() });
    }
    sink.progress(label(), 1, 3);
    let audio = if path.is_file() { audio_levels(path, &|| sink.is_cancelled()) } else { vec![] };
    if sink.is_cancelled() {
        return Err(CamError::Other { msg: "highlights cancelled".into() });
    }
    sink.progress(label(), 2, 3);
    let (sig, mut duration) = build_signals(gpmf.as_deref(), &flight, &audio);
    if sig.accel.is_empty() && sig.gyro.is_empty() && sig.speed.is_empty() && audio.is_empty() {
        return Err(CamError::Other { msg: "no motion, speed or audio data in this clip".into() });
    }
    if let Ok(info) = probe_path(path) {
        if info.duration_s > 0.0 {
            duration = info.duration_s;
        }
    }
    let out = pick_highlights(&sig, duration);
    sink.progress(label(), 3, 3);
    Ok(out)
}

// ---- reels ----

pub(crate) fn has_audio(path: &Path) -> bool {
    ff_command(ffprobe_path())
        .args(["-v", "error", "-select_streams", "a", "-show_entries", "stream=index", "-of", "csv=p=0"])
        .args(LOCAL_FILES_ONLY)
        .arg(path)
        .stdin(Stdio::null())
        .output()
        .map(|o| o.status.success() && !String::from_utf8_lossy(&o.stdout).trim().is_empty())
        .unwrap_or(false)
}

/// Parts clamped to their clips and cut so the reel is at most 60 s. Returns (path, start, len).
pub fn plan_reel(parts: &[ReelPart]) -> Result<Vec<(String, f64, f64)>> {
    let mut out = Vec::new();
    let mut total = 0.0;
    for p in parts {
        if total >= MAX_REEL_S - 0.05 {
            break;
        }
        let dur = probe_path(Path::new(&p.path))?.duration_s;
        let start = p.start_s.max(0.0);
        let end = if dur > 0.0 { p.end_s.min(dur) } else { p.end_s };
        if !(end > start + 0.05) {
            continue;
        }
        let len = (end - start).min(MAX_REEL_S - total);
        total += len;
        out.push((p.path.clone(), start, len));
    }
    if out.is_empty() {
        return Err(ff_err("no usable parts for the reel"));
    }
    Ok(out)
}

/// Joins highlight parts into one 1920x1080 25 fps H.264 (VideoToolbox) + AAC reel, ≤ 60 s.
pub fn make_reel_path(parts: &[ReelPart], output: &Path, sink: &dyn ProgressSink) -> Result<()> {
    let plan = plan_reel(parts)?;
    let mut args: Vec<String> = Vec::new();
    let mut filter = String::new();
    let mut pairs = String::new();
    let mut next = 0usize;
    let mut total_s = 0.0;
    for (i, (path, start, len)) in plan.iter().enumerate() {
        total_s += len;
        args.extend(["-ss".into(), format!("{start:.3}"), "-t".into(), format!("{len:.3}")]);
        args.extend(LOCAL_FILES_ONLY.map(String::from));
        args.extend(["-i".into(), path.clone()]);
        let v_in = next;
        next += 1;
        let a_label = if has_audio(Path::new(path)) {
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
            "[{v_in}:v:0]scale=1920:1080:force_original_aspect_ratio=decrease,\
             pad=1920:1080:(ow-iw)/2:(oh-ih)/2,setsar=1,fps=25,format=yuv420p,setpts=PTS-STARTPTS[v{i}];\
             [{a_label}]aresample=48000,aformat=sample_fmts=fltp:channel_layouts=stereo,\
             apad,atrim=0:{len:.3},asetpts=PTS-STARTPTS[a{i}];"
        ));
        pairs.push_str(&format!("[v{i}][a{i}]"));
    }
    filter.push_str(&format!("{pairs}concat=n={}:v=1:a=1[v][a]", plan.len()));
    if let Some(dir) = output.parent() {
        if !dir.as_os_str().is_empty() {
            std::fs::create_dir_all(dir)?;
        }
    }
    let tmp = output.with_extension("partial.mp4");
    args.extend(
        [
            "-filter_complex", &filter, "-map", "[v]", "-map", "[a]",
            "-c:v", "h264_videotoolbox", "-allow_sw", "1", "-b:v", "10M", "-profile:v", "high",
            "-r", "25", "-pix_fmt", "yuv420p", "-tag:v", "avc1",
            "-c:a", "aac", "-b:a", "192k", "-ar", "48000", "-movflags", "+faststart",
            "-t", &format!("{:.3}", total_s.min(MAX_REEL_S)),
        ]
        .iter()
        .map(|s| s.to_string()),
    );
    args.push(tmp.to_string_lossy().into_owned());
    match run_ffmpeg(&args, (total_s * 1e6) as u64, sink) {
        Ok(()) => {
            std::fs::rename(&tmp, output)?;
            Ok(())
        }
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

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
    let mut cancelled = false;
    for line in BufReader::new(child.stdout.take().unwrap()).lines() {
        let Ok(line) = line else { break };
        if let Some(v) = line.strip_prefix("out_time_us=") {
            if let Ok(us) = v.trim().parse::<i64>() {
                sink.progress("reel".into(), (us.max(0) as u64).min(total_us), total_us);
            }
        } else if line == "progress=end" {
            sink.progress("reel".into(), total_us, total_us);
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
        return Err(ff_err("reel cancelled"));
    }
    if !status.success() {
        let tail: String = err.chars().rev().take(1500).collect::<Vec<_>>().into_iter().rev().collect();
        return Err(ff_err(format!("ffmpeg exited with {status}: {}", tail.trim())));
    }
    Ok(())
}

// ---- UniFFI exports ----

/// Finds up to 8 highlights in a clip from GoPro telemetry, a DJI flight log and the audio
///. `gpmf` may be None: a GoPro MP4's own telemetry track is then used when present.
#[uniffi::export]
pub fn find_highlights(
    path: String,
    gpmf: Option<Vec<u8>>,
    flight_log: Option<String>,
    sink: Arc<dyn ProgressSink>,
) -> Result<Vec<Highlight>> {
    find_highlights_path(Path::new(&path), gpmf, flight_log.as_deref().map(Path::new), sink.as_ref())
}

/// Joins highlight parts into one reel of at most 60 s.
#[uniffi::export]
pub fn make_reel(clips: Vec<ReelPart>, output: String, sink: Arc<dyn ProgressSink>) -> Result<()> {
    make_reel_path(&clips, Path::new(&output), sink.as_ref())
}
