//! Agent Link: lets your own agents use the camera through the local MCP server
//! (`kshan-mcp`), but only with the switch on and, for anything that captures or sends data, the
//! user's approval.
//!
//! - `store`: settings, approvals and audit rows in `data_dir()/agentlink.db`.
//! - `approvals`: the blocking approval wait used by the MCP server.

pub mod approvals;
pub mod store;

pub use approvals::{ask_owner, request_approval, request_approval_status, with_preapproval, ApprovalOutcome};
pub use store::{
    agent_link_settings, audit_log, decide_approval, pending_approvals, set_agent_link_settings,
    AgentLinkSettings, ApprovalRequest, AuditEntry,
};

use crate::camera::Camera;
use crate::error::{CamError, Result};
use std::sync::Arc;

/// Message of the error every Agent Link action returns while the switch is off.
pub const OFF_MSG: &str = "Agent Link is off";

/// Errors unless the switch is on.
pub fn ensure_enabled() -> Result<AgentLinkSettings> {
    let s = store::load_settings()?;
    if !s.enabled {
        return Err(CamError::Other { msg: OFF_MSG.into() });
    }
    Ok(s)
}

/// The camera: `CAMHUB_CAMERA_URL` when set (tests, manual override), else USB discovery.
pub fn camera() -> Result<Arc<Camera>> {
    match std::env::var("CAMHUB_CAMERA_URL") {
        Ok(u) if !u.trim().is_empty() => Ok(Camera::with_base_url(u)),
        _ => Camera::discover(),
    }
}

/// Newest clip's thumbnail as JPEG bytes, plus the clip path. The MCP process never starts webcam
/// mode, so this is the snapshot source.
pub fn newest_thumbnail(cam: &Camera) -> Result<(String, Vec<u8>)> {
    let items = cam.media_list()?;
    let newest = items
        .iter()
        .max_by_key(|m| (m.created_unix, m.path.clone()))
        .ok_or_else(|| CamError::Other { msg: "the camera has no clips to take a thumbnail from".into() })?;
    let jpeg = cam.thumbnail(newest.path.clone())?;
    Ok((newest.path.clone(), jpeg))
}

/// Camera status as short JSON text.
pub fn camera_status_text(cam: &Camera) -> Result<String> {
    let s = cam.status()?;
    Ok(serde_json::json!({
        "battery_percent": s.battery_percent,
        "sd_free_bytes": s.sd_free_bytes,
        "recording": s.encoding,
        "busy": s.busy,
        "system_hot": s.system_hot,
        "active_preset": s.active_preset,
    })
    .to_string())
}

/// Cuts `s` to at most `max` characters (not bytes).
pub fn cut(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}
