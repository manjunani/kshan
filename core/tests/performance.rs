//! Performance checks for CI (issue #21): scrubbing under 200 ms, no dropped frames at 4K,
//! and a live bitrate drop within 5 seconds on a slow network.
//!
//! Scrubbing in the app is an AVPlayer seek in Swift, which cannot run in a Rust test, so the
//! scrub check measures the equivalent core-side work: a random-access seek to a timestamp plus
//! decoding the frame that lands there. That includes the ffmpeg process spawn, so the number
//! is conservative for an in-process player seek. The budget is checked on the median sample
//! after warmups, not the worst sample, so one hiccup on a shared CI runner does not flake the
//! build; every sample is printed (run with `--nocapture`) so spikes stay visible.
//!
//! The 4K check decodes a generated 3840x2160 clip to the null sink and requires both the full
//! frame count and a wall time within the clip duration: a decoder that keeps up with real time
//! never has to drop a frame to stay in sync.
//!
//! The bitrate check runs the live supervisor on a manual clock. The app ticks the supervisor
//! about once a second (see `live/mod.rs`), so simulated seconds are wall-clock seconds there.
//!
//! Timing-sensitive tests take the same lock, and the CI `perf` job also runs this binary with
//! `--test-threads=1`, so the checks never measure each other's fixture work.

use camhub_core::edit::{ffmpeg_path, probe_path};
use camhub_core::error::Result;
use camhub_core::live::planner::plan;
use camhub_core::live::supervisor::{Clock, ManualClock};
use camhub_core::live::{OutputHealth, PlannedOutput, Platform, StreamOutput, Supervisor};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Scrubbing budget: a seek plus the landed frame decoded, per the issue.
const SCRUB_BUDGET: Duration = Duration::from_millis(200);
/// Live bitrate budget on a slow network, per the issue.
const BITRATE_BUDGET: Duration = Duration::from_secs(5);

const UHD_WIDTH: u32 = 3840;
const UHD_HEIGHT: u32 = 2160;
const UHD_FPS: u32 = 30;
const UHD_SECS: u32 = 2;

static SERIAL: Mutex<()> = Mutex::new(());

fn serial() -> MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(|e| e.into_inner())
}

/// Writes a `secs`-second testsrc2 clip at `fps` into `dir`.
///
/// Uses VideoToolbox when this ffmpeg has it (the macOS CI runners), like the other test
/// fixtures. The native mpeg4 encoder is only a fixture fallback for machines without
/// VideoToolbox; product encoding stays in `edit.rs` and is VideoToolbox-only.
fn make_clip(dir: &Path, name: &str, secs: u32, fps: u32, w: u32, h: u32, kbps: u32) -> PathBuf {
    let out = dir.join(name);
    let encoders = Command::new(ffmpeg_path())
        .args(["-hide_banner", "-encoders"])
        .output()
        .expect("run ffmpeg -encoders");
    let has_videotoolbox = String::from_utf8_lossy(&encoders.stdout)
        .split_whitespace()
        .any(|t| t == "h264_videotoolbox");
    let mut cmd = Command::new(ffmpeg_path());
    cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y"])
        .args([
            "-f",
            "lavfi",
            "-i",
            &format!("testsrc2=size={w}x{h}:rate={fps}:duration={secs}"),
        ]);
    if has_videotoolbox {
        cmd.args([
            "-c:v",
            "h264_videotoolbox",
            "-allow_sw",
            "1",
            "-b:v",
            &format!("{kbps}k"),
            "-pix_fmt",
            "yuv420p",
        ]);
    } else {
        cmd.args(["-c:v", "mpeg4", "-q:v", "3"]);
    }
    let status = cmd
        .args(["-g", &fps.to_string()])
        .arg(&out)
        .status()
        .expect("run ffmpeg");
    assert!(status.success(), "ffmpeg fixture {name} failed");
    out
}

/// Wall time to seek to `at_s` and decode one frame there (the scrub landing path).
fn seek_one_frame(clip: &Path, at_s: f64) -> Duration {
    let start = Instant::now();
    let out = Command::new(ffmpeg_path())
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-nostdin",
            "-ss",
            &at_s.to_string(),
            "-i",
        ])
        .arg(clip)
        .args(["-frames:v", "1", "-f", "null", "-"])
        .output()
        .expect("run ffmpeg");
    assert!(
        out.status.success(),
        "ffmpeg seek to {at_s}s failed: {}",
        String::from_utf8_lossy(&out.stderr).trim()
    );
    start.elapsed()
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

/// Last `frame=` count in ffmpeg's stats output.
fn decoded_frames(stderr: &str) -> Option<u64> {
    stderr
        .match_indices("frame=")
        .filter_map(|(i, _)| {
            stderr[i + "frame=".len()..]
                .chars()
                .skip_while(|c| c.is_whitespace())
                .take_while(|c| c.is_ascii_digit())
                .collect::<String>()
                .parse()
                .ok()
        })
        .last()
}

#[test]
fn scrubbing_lands_on_a_frame_under_200ms() {
    let _guard = serial();
    let dir = tempfile::tempdir().unwrap();
    let clip = make_clip(dir.path(), "scrub.mp4", 8, 25, 640, 360, 2_000);
    let info = probe_path(&clip).unwrap();
    assert!(
        (info.duration_s - 8.0).abs() < 0.1,
        "fixture duration {}",
        info.duration_s
    );

    // Warmups pay for process start and page-cache misses; they are not measured.
    for at in [1.0, 5.0] {
        seek_one_frame(&clip, at);
    }
    let targets = [0.5, 2.0, 4.0, 6.0, 7.5];
    let mut samples: Vec<Duration> = (0..9)
        .map(|i| seek_one_frame(&clip, targets[i % targets.len()]))
        .collect();
    samples.sort_unstable();
    let median = samples[samples.len() / 2];
    let worst = *samples.last().unwrap();
    eprintln!(
        "scrub seek+decode samples (ms): {:?} median {:.1} worst {:.1} budget {} ms",
        samples
            .iter()
            .map(|d| (ms(*d) * 10.0).round() / 10.0)
            .collect::<Vec<_>>(),
        ms(median),
        ms(worst),
        SCRUB_BUDGET.as_millis()
    );
    assert!(
        median < SCRUB_BUDGET,
        "scrubbing median {:?} is not under the {} ms budget (worst {:?})",
        median,
        SCRUB_BUDGET.as_millis(),
        worst
    );
}

#[test]
fn no_dropped_frames_at_4k() {
    let _guard = serial();
    let dir = tempfile::tempdir().unwrap();
    let clip = make_clip(
        dir.path(),
        "uhd.mp4",
        UHD_SECS,
        UHD_FPS,
        UHD_WIDTH,
        UHD_HEIGHT,
        20_000,
    );
    let info = probe_path(&clip).unwrap();
    assert_eq!((info.width, info.height), (UHD_WIDTH, UHD_HEIGHT));
    assert!(
        (info.fps - UHD_FPS as f64).abs() < 0.01,
        "fixture fps {}",
        info.fps
    );
    assert!(
        (info.duration_s - UHD_SECS as f64).abs() < 0.1,
        "fixture duration {}",
        info.duration_s
    );
    let expected_frames = (UHD_FPS * UHD_SECS) as u64;

    let start = Instant::now();
    let out = Command::new(ffmpeg_path())
        .args(["-hide_banner", "-nostdin", "-i"])
        .arg(&clip)
        .args(["-f", "null", "-"])
        .output()
        .expect("run ffmpeg");
    let elapsed = start.elapsed();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "ffmpeg 4K decode failed: {}",
        stderr.trim()
    );

    let frames = decoded_frames(&stderr).expect("ffmpeg reported no frame count");
    assert_eq!(
        frames, expected_frames,
        "decoded {frames} of {expected_frames} 4K frames"
    );
    let decoded_fps = frames as f64 / elapsed.as_secs_f64();
    eprintln!(
        "4k decode: {frames} frames in {:.2}s ({:.1} fps); real-time budget {}s at {} fps",
        elapsed.as_secs_f64(),
        decoded_fps,
        UHD_SECS,
        UHD_FPS
    );
    assert!(
        elapsed <= Duration::from_secs(UHD_SECS as u64),
        "4K decode took {elapsed:.2?} for a {}s clip ({decoded_fps:.1} fps); a player would have to drop frames to stay in sync",
        UHD_SECS
    );
}

struct SlowState {
    speed: f64,
    bitrates: Vec<(Duration, u32)>,
}

struct SlowOutput {
    state: Arc<Mutex<SlowState>>,
    clock: Arc<ManualClock>,
}

impl StreamOutput for SlowOutput {
    fn platform(&self) -> Platform {
        Platform::Youtube
    }
    fn start(&mut self, _plan: &PlannedOutput) -> Result<()> {
        Ok(())
    }
    fn stop(&mut self) {}
    fn poll(&mut self) -> OutputHealth {
        OutputHealth::running(self.state.lock().unwrap().speed)
    }
    fn set_bitrate(&mut self, kbps: u32) -> Result<()> {
        self.state
            .lock()
            .unwrap()
            .bitrates
            .push((self.clock.now(), kbps));
        Ok(())
    }
}

#[test]
fn bitrate_drops_within_5s_on_slow_network() {
    let _guard = serial();
    let clock = Arc::new(ManualClock::new());
    let mut sup = Supervisor::new(clock.clone());
    let planned = plan(40.0, &[Platform::Youtube]);
    assert_eq!(planned[0].video_kbps, 6000);
    let state = Arc::new(Mutex::new(SlowState {
        speed: 1.0,
        bitrates: Vec::new(),
    }));
    sup.add(
        Box::new(SlowOutput {
            state: state.clone(),
            clock: clock.clone(),
        }),
        planned[0].clone(),
    );
    sup.start_all();

    // Steady upload first: the planned bitrate holds and nothing is lowered.
    for _ in 0..5 {
        clock.advance(Duration::from_secs(1));
        sup.tick();
    }
    assert!(
        state.lock().unwrap().bitrates.is_empty(),
        "lowered on a healthy network"
    );

    // The network turns slow (encoder speed 0.5x, Red); the drop must land within 5 s.
    let degraded_at = clock.now();
    state.lock().unwrap().speed = 0.5;
    for _ in 0..10 {
        clock.advance(Duration::from_secs(1));
        sup.tick();
    }
    let state = state.lock().unwrap();
    let (at, kbps) = *state
        .bitrates
        .first()
        .expect("bitrate never lowered on a slow network");
    let delay = at - degraded_at;
    eprintln!("bitrate dropped to {kbps} kbps after {delay:.2?} of slow network (budget {BITRATE_BUDGET:.2?})");
    assert!(kbps < 6000, "bitrate did not drop: {kbps}");
    assert!(
        delay <= BITRATE_BUDGET,
        "bitrate dropped after {delay:?}, over the {BITRATE_BUDGET:?} budget"
    );
}
