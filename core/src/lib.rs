//! Kshan core: GoPro control, media library, backup, publishing and live streaming.
//! Exported to the SwiftUI app through UniFFI (proc-macro mode).

uniffi::setup_scaffolding!();

pub mod applog;
pub mod common;
pub mod error;
pub mod keychain;

pub mod camera;
pub mod gpmf;
pub mod media;
pub mod backup;
pub mod autobackup;

pub mod edit;
pub mod publish;

pub mod live;

// Camera screen and practice coach
pub mod coach;
pub mod viewfinder;

// AI features
pub mod claude;
pub mod director;
pub mod forecast;
pub mod ladder;
pub mod shotlist;

// Hidden Agent Link
pub mod agentlink;
// Kshan as an agent harness: rules, recipes and the timeline
pub mod harness;

// Camera sources, folder import and highlights
pub mod djisrt;
pub mod highlights;
pub mod import;
pub mod sources;

// Agent editing studio (edit plans an agent proposes, rendered after approval)
pub mod studio;

// Agent crew: a shared video-job board for several agents working on one video
pub mod crew;
// The app side of the board: jobs started, followed, adjusted and rendered from the app
pub mod crew_app;

pub use error::{CamError, Result};

/// Library version, shown in the app's About box.
#[uniffi::export]
pub fn core_version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}
