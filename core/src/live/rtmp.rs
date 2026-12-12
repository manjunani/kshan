//! One ffmpeg child per output: reads its own local UDP port (fed by the ingest fan-out),
//! encodes with VideoToolbox and pushes FLV over RTMP(S) to one platform.
//! ffmpeg path: `crate::edit::ffmpeg_path()` (env `CAMHUB_FFMPEG`, else Homebrew, else PATH).

use super::output::{OutputHealth, StreamOutput};
use super::planner::PlannedOutput;
use super::Platform;
use crate::error::{CamError, Result};
use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// No progress at all this long after start: the camera feed never arrived.
const START_TIMEOUT: Duration = Duration::from_secs(20);
/// Progress older than this: show as reconnecting.
const STALE_AFTER: Duration = Duration::from_secs(3);
/// Progress older than this: treat as failed and restart.
const DEAD_AFTER: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Default)]
pub struct Progress {
    pub speed: Option<f64>,
    pub bitrate_kbps: Option<f64>,
    pub out_time_us: Option<i64>,
    pub ended: bool,
}

/// Parses "0.98x" (or "N/A").
pub fn parse_speed(v: &str) -> Option<f64> {
    v.trim().trim_end_matches('x').trim().parse().ok()
}

/// Parses "6012.3kbits/s" (or "N/A").
pub fn parse_bitrate_kbps(v: &str) -> Option<f64> {
    v.trim().trim_end_matches("kbits/s").trim().parse().ok()
}

/// Applies one `key=value` line of `-progress` output. Returns true at the end of a block.
pub fn apply_progress_line(p: &mut Progress, line: &str) -> bool {
    let Some((k, v)) = line.split_once('=') else { return false };
    match k.trim() {
        "speed" => p.speed = parse_speed(v),
        "bitrate" => p.bitrate_kbps = parse_bitrate_kbps(v),
        "out_time_us" | "out_time_ms" => p.out_time_us = v.trim().parse().ok(),
        "progress" => {
            p.ended = v.trim() == "end";
            return true;
        }
        _ => {}
    }
    false
}

#[derive(Default)]
struct Shared {
    last: Option<(Instant, Progress)>,
    last_stderr: Option<String>,
}

pub struct RtmpOutput {
    platform: Platform,
    /// Full ingest URL including the stream key. Never logged or put in messages.
    url: String,
    secret: String,
    udp_port: u16,
    ffmpeg: String,
    child: Option<Child>,
    shared: Arc<Mutex<Shared>>,
    plan: Option<PlannedOutput>,
    started_at: Instant,
}

/// Joins a server URL and a stream key: "rtmps://a.rtmps.youtube.com:443/live2" + "abc".
pub fn join_url(server: &str, key: &str) -> String {
    let server = server.trim();
    if server.ends_with('/') {
        format!("{server}{key}")
    } else {
        format!("{server}/{key}")
    }
}

impl RtmpOutput {
    pub fn new(platform: Platform, server: &str, key: &str, udp_port: u16) -> Self {
        Self {
            platform,
            url: join_url(server, key.trim()),
            secret: key.trim().to_string(),
            udp_port,
            ffmpeg: crate::edit::ffmpeg_path().to_string_lossy().into_owned(),
            child: None,
            shared: Arc::new(Mutex::new(Shared::default())),
            plan: None,
            started_at: Instant::now(),
        }
    }

    /// The output for one platform, as the trait object the supervisor uses.
    pub fn for_platform(platform: Platform, server: &str, key: &str, udp_port: u16) -> Box<dyn StreamOutput> {
        Box::new(Self::new(platform, server, key, udp_port))
    }

    /// ffmpeg arguments for a plan (public for tests; contains the stream key).
    pub fn ffmpeg_args(&self, plan: &PlannedOutput) -> Vec<String> {
        let k = plan.video_kbps;
        let vf = if self.platform.is_vertical() {
            format!("crop=ih*9/16:ih,scale={}:{}", plan.width, plan.height)
        } else {
            format!("scale={}:{}", plan.width, plan.height)
        };
        let gop = (plan.fps.max(1) * 2).to_string();
        [
            "-hide_banner", "-loglevel", "error", "-nostats",
            "-fflags", "nobuffer",
            "-i", &format!("udp://127.0.0.1:{}?fifo_size=1000000&overrun_nonfatal=1", self.udp_port),
            "-map", "0:v:0", "-map", "0:a:0?",
            "-c:v", "h264_videotoolbox", "-realtime", "1",
            "-b:v", &format!("{k}k"), "-maxrate", &format!("{k}k"), "-bufsize", &format!("{}k", k * 2),
            "-g", &gop, "-r", &plan.fps.to_string(), "-pix_fmt", "yuv420p",
            "-vf", &vf,
            "-c:a", "aac", "-b:a", &format!("{}k", plan.audio_kbps.max(64)), "-ar", "44100",
            "-f", "flv", "-flvflags", "no_duration_filesize",
            "-progress", "pipe:1",
            &self.url,
        ]
        .iter()
        .map(|s| s.to_string())
        .collect()
    }

    fn redact(&self, s: &str) -> String {
        if self.secret.is_empty() {
            s.to_string()
        } else {
            s.replace(&self.secret, "***")
        }
    }
}

impl StreamOutput for RtmpOutput {
    fn platform(&self) -> Platform {
        self.platform
    }

    fn start(&mut self, plan: &PlannedOutput) -> Result<()> {
        self.stop();
        let args = self.ffmpeg_args(plan);
        let mut child = Command::new(&self.ffmpeg)
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| CamError::Ffmpeg { msg: format!("cannot start ffmpeg ({}): {e}", self.ffmpeg) })?;

        *self.shared.lock().unwrap() = Shared::default();
        if let Some(out) = child.stdout.take() {
            let shared = self.shared.clone();
            std::thread::spawn(move || {
                let mut cur = Progress::default();
                for line in BufReader::new(out).lines().map_while(|l| l.ok()) {
                    if apply_progress_line(&mut cur, &line) {
                        shared.lock().unwrap().last = Some((Instant::now(), cur.clone()));
                    }
                }
            });
        }
        if let Some(err) = child.stderr.take() {
            let shared = self.shared.clone();
            let secret = self.secret.clone();
            std::thread::spawn(move || {
                for line in BufReader::new(err).lines().map_while(|l| l.ok()) {
                    let line = line.trim();
                    if !line.is_empty() {
                        let clean = if secret.is_empty() { line.to_string() } else { line.replace(&secret, "***") };
                        shared.lock().unwrap().last_stderr = Some(clean);
                    }
                }
            });
        }
        self.child = Some(child);
        self.plan = Some(plan.clone());
        self.started_at = Instant::now();
        Ok(())
    }

    fn stop(&mut self) {
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }

    fn poll(&mut self) -> OutputHealth {
        let Some(child) = self.child.as_mut() else {
            return OutputHealth::failed("not running");
        };
        match child.try_wait() {
            Ok(Some(status)) => {
                self.child = None;
                // Give the stderr reader a moment to record the last line.
                std::thread::sleep(Duration::from_millis(50));
                let why = self.shared.lock().unwrap().last_stderr.clone();
                let msg = match why {
                    Some(w) => format!("connection lost ({w})"),
                    None => format!("connection lost (ffmpeg exited, {status})"),
                };
                return OutputHealth::failed(self.redact(&msg));
            }
            Ok(None) => {}
            Err(e) => return OutputHealth::failed(format!("ffmpeg: {e}")),
        }
        let shared = self.shared.lock().unwrap();
        match &shared.last {
            None => {
                if self.started_at.elapsed() > START_TIMEOUT {
                    OutputHealth::failed("no video from the camera")
                } else {
                    OutputHealth::reconnecting()
                }
            }
            Some((at, p)) => {
                let age = at.elapsed();
                if p.ended || age > DEAD_AFTER {
                    OutputHealth::failed("stream stalled")
                } else if age > STALE_AFTER {
                    OutputHealth { reconnecting: true, measured_kbps: p.bitrate_kbps, ..Default::default() }
                } else {
                    OutputHealth { speed: p.speed, measured_kbps: p.bitrate_kbps, ..Default::default() }
                }
            }
        }
    }

    fn set_bitrate(&mut self, kbps: u32) -> Result<()> {
        let plan = match &self.plan {
            Some(p) => p.at_bitrate(kbps),
            None => return Err(CamError::Live { msg: "output not started".into() }),
        };
        // Accepted: a 1-2 s blip while ffmpeg restarts at the new rate.
        self.start(&plan)
    }
}

impl Drop for RtmpOutput {
    fn drop(&mut self) {
        self.stop();
    }
}
