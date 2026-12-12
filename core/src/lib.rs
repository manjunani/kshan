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

// AI features (R-049 to R-055)
pub mod claude;
pub mod director;
pub mod forecast;
pub mod ladder;
pub mod shotlist;

// Hidden Agent Link (R-056 to R-062)
pub mod agentlink;

// Camera sources, folder import and highlights (R-063 to R-067)
pub mod djisrt;
pub mod highlights;
pub mod import;
pub mod sources;

pub use error::{CamError, Result};

/// Library version, shown in the app's About box.
#[uniffi::export]
pub fn core_version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}
