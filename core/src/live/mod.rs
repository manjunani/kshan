//! Phase 3: multistream live (R-018 to R-025).
//!
//! The camera runs in webcam mode and sends MPEG-TS over UDP to the Mac (port 8554).
//! [`ingest::Ingest`] copies every packet to one local UDP port per output, and each
//! output ([`rtmp::RtmpOutput`]) runs its own ffmpeg that encodes and pushes RTMP to
//! one platform. The Mac sends one stream per platform; a cloud relay may be added
//! later behind the same [`output::StreamOutput`] trait.
//!
//! # Exported UniFFI API
//!
//! Functions:
//! - `live_settings_get() -> LiveSettings` / `live_settings_set(settings)`: last ticked
//!   platforms, server URLs for YouTube and X, route (`"direct"`; `"relay"` is rejected as
//!   "coming later"). Stored in `data_dir()/live.json`. Keys are never in this file.
//! - `set_stream_key(platform, key, persist)`: `persist = true` saves to the Keychain under
//!   `live:<platform>:key`; `false` keeps the key in memory for this session only.
//! - `has_saved_stream_key(platform) -> bool`: for the "saved key" labels on the Go Live sheet.
//! - `measure_upload_mbps() -> f64`: uploads 8 MB to Cloudflare's speed test and times it.
//! - `plan_preview(upload_mbps, platforms) -> [PlannedOutput]`: the automatic bitrate plan.
//!
//! Object `LiveSession`:
//! - `LiveSession(platforms, instagram_url?, instagram_key?)`: Instagram URL and key are
//!   for this session only and stay in memory.
//! - `start(camera, upload_mbps)`: webcam mode 1080p, ingest, one output per platform and a
//!   supervisor thread that polls health every second and adapts bitrates.
//! - `stop()`: stops outputs, ingest and webcam mode.
//! - `snapshot() -> [OutputStatus]`: per platform green/yellow/red, bitrate and message.

pub mod ingest;
pub mod output;
pub mod planner;
pub mod rtmp;
pub mod settings;
pub mod speedtest;
pub mod supervisor;

use crate::camera::Camera;
use crate::error::{CamError, Result};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

pub use output::{OutputHealth, StreamOutput};
pub use planner::PlannedOutput;
pub use settings::LiveSettings;
pub use supervisor::{OutputStatus, Supervisor};

/// A live platform the user can tick before going live.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    Youtube,
    Instagram,
    X,
}

impl Platform {
    pub const ALL: [Platform; 3] = [Platform::Youtube, Platform::Instagram, Platform::X];

    pub fn id(&self) -> &'static str {
        match self {
            Platform::Youtube => "youtube",
            Platform::Instagram => "instagram",
            Platform::X => "x",
        }
    }

    /// Instagram is 9:16; YouTube and X are 16:9.
    pub fn is_vertical(&self) -> bool {
        matches!(self, Platform::Instagram)
    }
}

/// Dashboard state of one output (R-024).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum Health {
    Green,
    Yellow,
    Red,
}

/// Fixed ingest port the camera sends to in webcam mode.
pub const CAMERA_UDP_PORT: u16 = 8554;
/// First local UDP port handed to an output's ffmpeg (8560, 8561, ...).
pub const OUTPUT_UDP_BASE: u16 = 8560;
/// Webcam resolution code for 1080p.
const WEBCAM_1080P: u32 = 12;
/// Webcam field of view: 4 = linear (no fisheye), better for a stream.
const WEBCAM_FOV_LINEAR: u32 = 4;

#[uniffi::export]
pub fn live_settings_get() -> Result<LiveSettings> {
    settings::load(&settings::settings_path())
}

#[uniffi::export]
pub fn live_settings_set(settings: LiveSettings) -> Result<()> {
    settings::save(&settings::settings_path(), &settings)
}

#[uniffi::export]
pub fn set_stream_key(platform: Platform, key: String, persist: bool) -> Result<()> {
    settings::global_keys().set(platform, &key, persist)
}

#[uniffi::export]
pub fn has_saved_stream_key(platform: Platform) -> Result<bool> {
    settings::global_keys().has_saved(platform)
}

#[uniffi::export]
pub fn measure_upload_mbps() -> Result<f64> {
    speedtest::measure_upload_mbps_at(speedtest::DEFAULT_URL, speedtest::UPLOAD_BYTES)
}

#[uniffi::export]
pub fn plan_preview(upload_mbps: f64, platforms: Vec<Platform>) -> Vec<PlannedOutput> {
    planner::plan(upload_mbps, &platforms)
}

struct Running {
    camera: Arc<Camera>,
    ingest: ingest::Ingest,
    supervisor: Arc<Mutex<Supervisor>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

/// One live session: from Go Live to Stop.
#[derive(uniffi::Object)]
pub struct LiveSession {
    platforms: Vec<Platform>,
    instagram_url: Option<String>,
    instagram_key: Option<String>,
    running: Mutex<Option<Running>>,
}

#[uniffi::export]
impl LiveSession {
    #[uniffi::constructor]
    pub fn new(
        platforms: Vec<Platform>,
        instagram_url: Option<String>,
        instagram_key: Option<String>,
    ) -> Result<Arc<Self>> {
        let mut uniq: Vec<Platform> = Vec::new();
        for p in platforms {
            if !uniq.contains(&p) {
                uniq.push(p);
            }
        }
        if uniq.is_empty() {
            return Err(CamError::Live { msg: "tick at least one platform".into() });
        }
        let instagram_url = instagram_url.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        let instagram_key = instagram_key.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        if let Some(u) = &instagram_url {
            settings::validate_server_url(u)?;
        }
        Ok(Arc::new(Self { platforms: uniq, instagram_url, instagram_key, running: Mutex::new(None) }))
    }

    /// Starts webcam mode at 1080p, the UDP fan-out, one RTMP output per ticked platform and
    /// the supervisor thread. `upload_mbps` comes from `measure_upload_mbps()`.
    pub fn start(&self, camera: Arc<Camera>, upload_mbps: f64) -> Result<()> {
        let mut guard = self.running.lock().unwrap();
        if guard.is_some() {
            return Err(CamError::Live { msg: "already live".into() });
        }
        let mut cfg = settings::load(&settings::settings_path())?;
        settings::validate_route(&cfg.route)?;

        let plans = planner::plan(upload_mbps, &self.platforms);
        if plans.iter().all(|p| p.is_paused()) {
            return Err(CamError::Live {
                msg: format!("upload too slow ({upload_mbps:.1} Mbps) for any stream"),
            });
        }

        // Resolve every destination before touching the camera.
        let keys = settings::global_keys();
        let mut outputs: Vec<(Box<dyn StreamOutput>, PlannedOutput)> = Vec::new();
        let mut ports = Vec::new();
        for (i, plan) in plans.into_iter().enumerate() {
            let port = OUTPUT_UDP_BASE + i as u16;
            let (server, key) = match plan.platform {
                Platform::Youtube => (cfg.youtube_server.clone(), keys.get(Platform::Youtube)?),
                Platform::X => (cfg.x_server.clone(), keys.get(Platform::X)?),
                Platform::Instagram => (
                    self.instagram_url.clone().unwrap_or_default(),
                    match &self.instagram_key {
                        Some(k) => Some(k.clone()),
                        None => keys.get(Platform::Instagram)?,
                    },
                ),
            };
            if server.is_empty() {
                return Err(CamError::Live { msg: format!("no stream URL for {}", plan.platform.id()) });
            }
            let key = key.ok_or_else(|| CamError::Live {
                msg: format!("no stream key for {}", plan.platform.id()),
            })?;
            ports.push(port);
            outputs.push((rtmp::RtmpOutput::for_platform(plan.platform, &server, &key, port), plan));
        }

        camera.webcam_start(WEBCAM_1080P, WEBCAM_FOV_LINEAR)?;
        let ingest = match ingest::Ingest::start(CAMERA_UDP_PORT, &ports) {
            Ok(i) => i,
            Err(e) => {
                let _ = camera.webcam_stop();
                return Err(e);
            }
        };

        let mut sup = Supervisor::new(Arc::new(supervisor::SystemClock::new()));
        for (out, plan) in outputs {
            sup.add(out, plan);
        }
        sup.start_all();
        let supervisor = Arc::new(Mutex::new(sup));
        let stop = Arc::new(AtomicBool::new(false));
        let thread = {
            let supervisor = supervisor.clone();
            let stop = stop.clone();
            std::thread::Builder::new()
                .name("camhub-live-supervisor".into())
                .spawn(move || {
                    while !stop.load(Ordering::SeqCst) {
                        // Sleep in small steps so stop() returns quickly.
                        for _ in 0..10 {
                            if stop.load(Ordering::SeqCst) {
                                return;
                            }
                            std::thread::sleep(Duration::from_millis(100));
                        }
                        supervisor.lock().unwrap().tick();
                    }
                })
                .map_err(|e| CamError::Live { msg: format!("supervisor thread: {e}") })?
        };

        // R-018: remember the last ticked platforms.
        cfg.platforms = self.platforms.clone();
        let _ = settings::save(&settings::settings_path(), &cfg);

        *guard = Some(Running { camera, ingest, supervisor, stop, thread: Some(thread) });
        Ok(())
    }

    /// Stops every output, the fan-out and webcam mode. Session-only keys are forgotten.
    pub fn stop(&self) -> Result<()> {
        let running = self.running.lock().unwrap().take();
        settings::global_keys().clear_session();
        let Some(mut r) = running else { return Ok(()) };
        r.stop.store(true, Ordering::SeqCst);
        if let Some(t) = r.thread.take() {
            let _ = t.join();
        }
        r.supervisor.lock().unwrap().stop_all();
        r.ingest.stop();
        r.camera.webcam_stop()
    }

    pub fn is_live(&self) -> bool {
        self.running.lock().unwrap().is_some()
    }

    /// Per platform state for the dashboard (R-024). Empty when not live.
    pub fn snapshot(&self) -> Vec<OutputStatus> {
        match &*self.running.lock().unwrap() {
            Some(r) => r.supervisor.lock().unwrap().snapshot(),
            None => Vec::new(),
        }
    }
}

impl Drop for LiveSession {
    fn drop(&mut self) {
        if let Ok(mut g) = self.running.lock() {
            if let Some(mut r) = g.take() {
                r.stop.store(true, Ordering::SeqCst);
                if let Some(t) = r.thread.take() {
                    let _ = t.join();
                }
                if let Ok(mut s) = r.supervisor.lock() {
                    s.stop_all();
                }
                r.ingest.stop();
            }
        }
    }
}
