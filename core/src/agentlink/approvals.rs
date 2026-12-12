//! Approval wait (R-058): a request row is inserted as pending, the app shows Approve/Deny, and the
//! asking side polls the row every 250 ms until it is decided or the timeout passes (then expired).

use super::store;
use crate::error::Result;
use std::time::{Duration, Instant};

/// Default wait, overridable with `CAMHUB_APPROVAL_TIMEOUT_S` (tests use a short one).
pub const DEFAULT_TIMEOUT_S: u64 = 60;
const POLL: Duration = Duration::from_millis(250);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalOutcome {
    Approved,
    Denied,
    Expired,
}

impl ApprovalOutcome {
    /// Word used in audit rows.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Approved => "approved",
            Self::Denied => "denied",
            Self::Expired => "expired",
        }
    }
}

/// `CAMHUB_APPROVAL_TIMEOUT_S` when set to a positive number, else 60.
pub fn default_timeout_s() -> u64 {
    std::env::var("CAMHUB_APPROVAL_TIMEOUT_S")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|n| *n > 0)
        .unwrap_or(DEFAULT_TIMEOUT_S)
}

/// Asks the user and waits. Errors with "Agent Link is off" when the switch is off.
pub fn request_approval_status(caller: &str, tool: &str, summary: &str, timeout_s: u64) -> Result<ApprovalOutcome> {
    super::ensure_enabled()?;
    let id = store::insert_approval(caller, tool, summary)?;
    let deadline = Instant::now() + Duration::from_secs(timeout_s);
    loop {
        match store::approval_status(id)?.as_str() {
            "approved" => return Ok(ApprovalOutcome::Approved),
            "denied" => return Ok(ApprovalOutcome::Denied),
            "expired" => return Ok(ApprovalOutcome::Expired),
            _ => {}
        }
        if Instant::now() >= deadline {
            return Ok(match store::expire_approval(id)?.as_str() {
                "approved" => ApprovalOutcome::Approved,
                "denied" => ApprovalOutcome::Denied,
                _ => ApprovalOutcome::Expired,
            });
        }
        std::thread::sleep(POLL);
    }
}

/// True only when the user approved within `timeout_s`.
pub fn request_approval(caller: &str, tool: &str, summary: &str, timeout_s: u64) -> Result<bool> {
    Ok(request_approval_status(caller, tool, summary, timeout_s)? == ApprovalOutcome::Approved)
}
