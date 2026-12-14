//! Live viewfinder for the Camera screen.
//!
//! The camera sends MPEG-TS over UDP to the Mac (preview stream, or webcam mode as a fallback).
//! ffmpeg decodes it to MJPEG at 12 fps on stdout; a reader thread splits the stream on the JPEG
//! start/end markers and keeps the latest frame for Swift to draw. The newest frame is also saved
//! to `data_dir()/live_frame.jpg` at most twice a second, for the MCP `snapshot` tool.

use crate::camera::Camera;
use crate::error::{CamError, Result};
use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// UDP port the camera streams to.
pub const VIEWFINDER_PORT: u16 = 8554;
/// Largest buffered JPEG data before the buffer is reset (guards against a broken stream).
const MAX_BUFFER: usize = 8 * 1024 * 1024;
/// Least time between two writes of the live frame file (at most 2 per second).
const LIVE_FRAME_EVERY: std::time::Duration = std::time::Duration::from_millis(500);

/// Where the newest viewfinder frame is saved: `data_dir()/live_frame.jpg`.
pub fn live_frame_path() -> std::path::PathBuf {
    crate::common::data_dir().join("live_frame.jpg")
}

/// Writes `jpeg` to `path` through a temp file and a rename, so readers never see half a frame.
pub fn write_live_frame(path: &std::path::Path, jpeg: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("jpg.tmp");
    std::fs::write(&tmp, jpeg)?;
    std::fs::rename(&tmp, path)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Preview,
    Webcam,
}

struct Running {
    /// Preset that was active before webcam mode, restored on stop.
    restore_preset: Option<i64>,
    child: Child,
    camera: Option<Arc<Camera>>,
    mode: Mode,
    reader: Option<std::thread::JoinHandle<()>>,
    /// Receives the camera's UDP stream, drops packets from other hosts, and relays to ffmpeg.
    _relay: crate::live::ingest::Ingest,
}

#[derive(uniffi::Object)]
pub struct Viewfinder {
    port: u16,
    latest: Arc<Mutex<Option<Vec<u8>>>>,
    frames: Arc<AtomicU64>,
    running: Mutex<Option<Running>>,
    /// When set before start, the camera stream is also saved (video only, no re-encode) to this path.
    record_to: Mutex<Option<String>>,
}

fn ffmpeg_bin() -> String {
    crate::edit::ffmpeg_path().to_string_lossy().into_owned()
}

/// Takes every complete JPEG (FFD8 .. FFD9) out of `buf`, returning the last one.
pub fn take_jpegs(buf: &mut Vec<u8>, mut on_frame: impl FnMut(Vec<u8>)) {
    loop {
        let Some(start) = buf.windows(2).position(|w| w == [0xFF, 0xD8]) else {
            // Keep a trailing 0xFF: it may be the first half of a marker.
            let keep = usize::from(buf.last() == Some(&0xFF));
            buf.drain(..buf.len() - keep);
            return;
        };
        let Some(end) = buf[start + 2..].windows(2).position(|w| w == [0xFF, 0xD9]) else {
            buf.drain(..start);
            return;
        };
        let end = start + 2 + end + 2;
        on_frame(buf[start..end].to_vec());
        buf.drain(..end);
    }
}

/// How often the reader re-reads whether Agent Link is on.
const AGENT_LINK_RECHECK: std::time::Duration = std::time::Duration::from_secs(5);

impl Viewfinder {
    /// ffmpeg listens only on loopback (`local_port`); the camera's packets reach it through the
    /// filtering relay in `start_inner`.
    fn spawn_ffmpeg(&self, local_port: u16) -> Result<Child> {
        let input = format!("udp://127.0.0.1:{local_port}?fifo_size=1000000&overrun_nonfatal=1");
        let mut cmd = Command::new(ffmpeg_bin());
        cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin"])
            // Hardware decode (falls back to software when unavailable), two threads at most.
            .args(["-hwaccel", "videotoolbox", "-threads", "2"])
            .args(["-fflags", "nobuffer", "-flags", "low_delay", "-probesize", "500000", "-analyzeduration", "1000000", "-f", "mpegts", "-i", &input])
            // 12 preview frames a second are plenty.
            .args(["-map", "0:v", "-an", "-vf", "scale=960:-2", "-r", "12", "-threads", "2", "-f", "image2pipe", "-vcodec", "mjpeg", "-q:v", "5", "pipe:1"]);
        if let Some(path) = self.record_to.lock().unwrap_or_else(|e| e.into_inner()).clone() {
            // Second output: the camera's H.264 stream copied as-is (rehearsal takes).
            cmd.args(["-map", "0:v", "-c:v", "copy", "-f", "mpegts", "-y", &path]);
        }
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| CamError::Ffmpeg { msg: format!("cannot start {}: {e}", ffmpeg_bin()) })
    }

    fn start_reader(&self, child: &mut Child) -> std::thread::JoinHandle<()> {
        let mut out = child.stdout.take().expect("piped stdout");
        let latest = self.latest.clone();
        let frames = self.frames.clone();
        std::thread::Builder::new()
            .name("camhub-viewfinder".into())
            .spawn(move || {
                let live_path = live_frame_path();
                let mut last_write: Option<std::time::Instant> = None;
                // The live frame is only for Agent Link's snapshot tool: write it only while the
                // switch is on (checked every few seconds, not per frame).
                let mut link_on = false;
                let mut link_checked: Option<std::time::Instant> = None;
                let mut buf = Vec::with_capacity(512 * 1024);
                let mut chunk = vec![0u8; 64 * 1024];
                loop {
                    match out.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => buf.extend_from_slice(&chunk[..n]),
                    }
                    let mut newest = None;
                    take_jpegs(&mut buf, |jpeg| {
                        newest = Some(jpeg.clone());
                        *latest.lock().unwrap_or_else(|e| e.into_inner()) = Some(jpeg);
                        frames.fetch_add(1, Ordering::Relaxed);
                    });
                    if link_checked.is_none_or(|t| t.elapsed() >= AGENT_LINK_RECHECK) {
                        link_on = crate::agentlink::store::load_settings().map(|s| s.enabled).unwrap_or(false);
                        link_checked = Some(std::time::Instant::now());
                    }
                    if let Some(jpeg) = newest.filter(|_| link_on) {
                        if last_write.is_none_or(|t| t.elapsed() >= LIVE_FRAME_EVERY) {
                            if let Err(e) = write_live_frame(&live_path, &jpeg) {
                                log::debug!("cannot save live frame: {e}");
                            }
                            last_write = Some(std::time::Instant::now());
                        }
                    }
                    if buf.len() > MAX_BUFFER {
                        buf.clear();
                    }
                }
            })
            .expect("viewfinder thread")
    }

    /// Starts only the local decoder on the UDP port (no camera calls); for tests and for a stream
    /// that is already running.
    pub fn start_decoder(&self) -> Result<()> {
        self.start_inner(None)
    }

    fn start_inner(&self, camera: Option<(Arc<Camera>, Mode)>) -> Result<()> {
        let mut running = self.running.lock().unwrap_or_else(|e| e.into_inner());
        if running.is_some() {
            return Ok(());
        }
        let local_port = std::net::UdpSocket::bind(("127.0.0.1", 0))?.local_addr()?.port();
        let relay = crate::live::ingest::Ingest::start(self.port, &[local_port])?;
        let mut child = self.spawn_ffmpeg(local_port)?;
        let reader = Some(self.start_reader(&mut child));
        let (camera, mode) = match camera {
            Some((c, m)) => (Some(c), m),
            None => (None, Mode::Preview),
        };
        *running = Some(Running { child, camera, mode, reader, restore_preset: None, _relay: relay });
        Ok(())
    }
}

#[uniffi::export]
impl Viewfinder {
    /// Listens on UDP 8554.
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Self::with_port(VIEWFINDER_PORT)
    }

    /// Listens on another UDP port (tests).
    #[uniffi::constructor]
    pub fn with_port(port: u16) -> Arc<Self> {
        Arc::new(Self {
            port,
            latest: Arc::new(Mutex::new(None)),
            frames: Arc::new(AtomicU64::new(0)),
            running: Mutex::new(None),
            record_to: Mutex::new(None),
        })
    }

    /// Puts the camera in 720p linear webcam mode (the only stream that reaches the Mac over USB),
    /// remembers the active preset to restore on stop, and starts decoding. Calling it while running does nothing.
    pub fn start(&self, camera: Arc<Camera>) -> Result<()> {
        if self.running.lock().unwrap_or_else(|e| e.into_inner()).is_some() {
            return Ok(());
        }
        // Remember the user's preset: webcam mode switches the camera to its own preset.
        let before = camera.status().ok().map(|s| s.active_preset);
        // Over USB only webcam mode streams to the Mac; the preview stream goes out over Wi-Fi only.
        camera.webcam_start(7, 4)?;
        let mode = Mode::Webcam;
        let r = self.start_inner(Some((camera.clone(), mode)));
        if r.is_ok() && mode == Mode::Webcam {
            if let Some(run) = self.running.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
                run.restore_preset = before;
            }
        }
        if r.is_err() {
            let _ = match mode {
                Mode::Preview => camera.preview_stream_stop(),
                Mode::Webcam => camera.webcam_stop(),
            };
        }
        r
    }

    /// Also saves the stream to `path` (MPEG-TS, video only) on the next start; None turns it off.
    pub fn set_record_path(&self, path: Option<String>) {
        *self.record_to.lock().unwrap_or_else(|e| e.into_inner()) = path;
    }

    /// The newest JPEG frame (about 960 px wide), if any arrived yet.
    pub fn latest_frame(&self) -> Option<Vec<u8>> {
        self.latest.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Frames decoded since this viewfinder was created.
    pub fn frames_received(&self) -> u64 {
        self.frames.load(Ordering::Relaxed)
    }

    pub fn is_running(&self) -> bool {
        self.running.lock().unwrap_or_else(|e| e.into_inner()).is_some()
    }

    /// Stops ffmpeg and the camera stream. Safe to call when not running.
    pub fn stop(&self) {
        let Some(mut r) = self.running.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
        let _ = r.child.kill();
        let _ = r.child.wait();
        if let Some(t) = r.reader.take() {
            let _ = t.join();
        }
        if let Some(cam) = r.camera {
            let _ = match r.mode {
                Mode::Preview => cam.preview_stream_stop(),
                Mode::Webcam => cam.webcam_stop(),
            };
            if r.mode == Mode::Webcam {
                let _ = cam.webcam_exit();
                if let Some(id) = r.restore_preset {
                    let _ = cam.load_preset(id);
                }
            }
        }
    }
}

impl Drop for Viewfinder {
    fn drop(&mut self) {
        self.stop();
    }
}
