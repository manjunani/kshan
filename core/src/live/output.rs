//! The one trait every stream output implements (R-025).
//!
//! Today each ticked platform gets an [`crate::live::rtmp::RtmpOutput`] that pushes RTMP
//! straight from the Mac ("Direct from Mac"). The YouTube, X and Instagram outputs are all
//! built through [`crate::live::rtmp::RtmpOutput::for_platform`] and used only as
//! `Box<dyn StreamOutput>` by the supervisor.
//!
//! Where a future cloud relay plugs in (not implemented, "coming later"):
//!
//! ```text
//! // core/src/live/relay.rs
//! pub struct RelayOutput { platform: Platform, relay_url: String, /* ... */ }
//! impl StreamOutput for RelayOutput {
//!     // start(): ask the relay to open the platform's RTMP session, then send ONE
//!     //          upstream from the Mac (shared by all RelayOutputs) to the relay;
//!     // poll():  read the relay's per-platform health;
//!     // set_bitrate(): ask the relay to re-encode at the new rate.
//! }
//! ```
//! `LiveSession::start` would pick `RelayOutput` instead of `RtmpOutput` when the settings
//! route is `"relay"` (today `settings::validate_route` rejects that route).

use super::planner::PlannedOutput;
use super::Platform;
use crate::error::Result;

/// Health reading from one output, taken about once a second.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct OutputHealth {
    /// Encoder speed relative to real time (1.0 = keeping up). None until first progress.
    pub speed: Option<f64>,
    /// Output bitrate ffmpeg reports, kbit/s.
    pub measured_kbps: Option<f64>,
    /// Starting up or briefly without progress; not yet a failure.
    pub reconnecting: bool,
    /// Set when the output has failed (process exited, connection refused, stalled).
    pub error: Option<String>,
}

impl OutputHealth {
    pub fn running(speed: f64) -> Self {
        Self { speed: Some(speed), ..Default::default() }
    }
    pub fn reconnecting() -> Self {
        Self { reconnecting: true, ..Default::default() }
    }
    pub fn failed(reason: impl Into<String>) -> Self {
        Self { error: Some(reason.into()), ..Default::default() }
    }
}

pub trait StreamOutput: Send {
    fn platform(&self) -> Platform;
    /// Starts (or restarts) streaming with this plan.
    fn start(&mut self, plan: &PlannedOutput) -> Result<()>;
    fn stop(&mut self);
    fn poll(&mut self) -> OutputHealth;
    /// Changes the video bitrate while live (may briefly restart the stream).
    fn set_bitrate(&mut self, kbps: u32) -> Result<()>;
}
