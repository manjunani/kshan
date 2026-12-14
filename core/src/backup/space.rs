//! Free-space check before a backup.

use crate::error::{CamError, Result};
use std::path::Path;

/// Headroom every folder/NAS destination must keep free.
pub const HEADROOM_BYTES: u64 = 2 * 1024 * 1024 * 1024;

/// Free bytes of the volume holding a folder. The app uses statvfs; tests inject numbers.
pub trait FreeSpaceProbe: Send + Sync {
    fn free_bytes(&self, path: &Path) -> Result<u64>;
}

/// statvfs(2): bytes available to an unprivileged user.
pub struct StatvfsProbe;

impl FreeSpaceProbe for StatvfsProbe {
    fn free_bytes(&self, path: &Path) -> Result<u64> {
        use std::os::unix::ffi::OsStrExt;
        let c = std::ffi::CString::new(path.as_os_str().as_bytes())
            .map_err(|_| CamError::Io { msg: format!("bad path {}", path.display()) })?;
        // SAFETY: `c` is a valid NUL-terminated path and `st` is a properly sized out-parameter.
        let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
        let rc = unsafe { libc::statvfs(c.as_ptr(), &mut st) };
        if rc != 0 {
            return Err(CamError::Io {
                msg: format!("cannot read free space of {}: {}", path.display(), std::io::Error::last_os_error()),
            });
        }
        Ok((st.f_bavail as u64).saturating_mul(st.f_frsize as u64))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DestinationSpace {
    pub id: String,
    pub name: String,
    /// "Folder", "NAS" or "S3".
    pub kind_label: String,
    /// None for S3 (no limit known) and for destinations that are offline.
    pub free_bytes: Option<u64>,
    /// Bytes of the clips that lack a verified copy here.
    pub needed_bytes: u64,
    /// free_bytes >= needed_bytes + 2 GB (always true for S3, offline destinations and nothing to copy).
    pub ok: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct BackupPlan {
    /// Clips that still need a copy on at least one enabled destination.
    pub clip_count: u32,
    /// Total size of those clips.
    pub bytes_needed: u64,
    /// Always 0: clips stream straight to the destinations, nothing is staged on the Mac. Kept so
    /// existing callers still build.
    pub staging_free_bytes: u64,
    pub destinations: Vec<DestinationSpace>,
    pub ok: bool,
    /// What to tell the user; names every destination that is short of space.
    pub message: String,
}

/// "1.5 GB" style sizes for messages.
pub fn human_bytes(n: u64) -> String {
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    let f = n as f64;
    if f >= GB {
        format!("{:.1} GB", f / GB)
    } else if f >= MB {
        format!("{:.1} MB", f / MB)
    } else {
        format!("{n} bytes")
    }
}

pub(crate) fn fits(free: u64, needed: u64) -> bool {
    needed == 0 || free >= needed.saturating_add(HEADROOM_BYTES)
}

pub(crate) fn shortfall(name: &str, free: u64, needed: u64) -> String {
    format!(
        "Not enough space on {name}: needs {} plus 2 GB headroom, has {} free.",
        human_bytes(needed),
        human_bytes(free)
    )
}
