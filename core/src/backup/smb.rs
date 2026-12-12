//! SMB destinations: parse smb://host/share/sub, mount the share with macOS NetFS (or reuse an
//! existing mount), then treat mount point + sub path as a folder.

use crate::error::{CamError, Result};
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SmbUrl {
    pub host: String,
    pub port: Option<u16>,
    /// Share name, percent-decoded.
    pub share: String,
    /// Folders below the share, percent-decoded.
    pub sub: Vec<String>,
    /// "smb://host[:port]/share", as passed to NetFS.
    pub share_url: String,
}

fn decode(s: &str) -> String {
    url::form_urlencoded::parse(format!("x={}", s.replace('+', "%2B")).as_bytes())
        .next()
        .map(|(_, v)| v.into_owned())
        .unwrap_or_default()
}

impl SmbUrl {
    pub fn parse(s: &str) -> Result<Self> {
        // Never echo the input: it may contain "user:password@".
        let bad = |why: &str| CamError::Destination { msg: format!("bad SMB address: {why}") };
        let u = url::Url::parse(s.trim()).map_err(|e| bad(&e.to_string()))?;
        if u.scheme() != "smb" {
            return Err(bad("must start with smb://"));
        }
        let host = u.host_str().filter(|h| !h.is_empty()).ok_or_else(|| bad("no host"))?.to_string();
        let segs: Vec<&str> = u.path_segments().map(|p| p.filter(|x| !x.is_empty()).collect()).unwrap_or_default();
        let (share_raw, rest) = segs.split_first().ok_or_else(|| bad("no share name"))?;
        let sub: Vec<String> = rest.iter().map(|x| decode(x)).collect();
        if sub.iter().any(|x| x == "..") {
            return Err(bad("'..' is not allowed"));
        }
        let port = u.port();
        let share_url = match port {
            Some(p) => format!("smb://{host}:{p}/{share_raw}"),
            None => format!("smb://{host}/{share_raw}"),
        };
        Ok(Self { host, port, share: decode(share_raw), sub, share_url })
    }
}

/// Finds an existing smbfs mount of `host/share` in `mount` output, e.g.
/// "//user@nas.local/Backups on /Volumes/Backups (smbfs, nodev, nosuid, mounted by me)".
pub fn find_mount(mount_output: &str, host: &str, share: &str) -> Option<PathBuf> {
    for line in mount_output.lines() {
        if !line.contains("(smbfs") {
            continue;
        }
        let Some(rest) = line.strip_prefix("//") else { continue };
        let Some((src, tail)) = rest.split_once(" on ") else { continue };
        let Some((mp, _)) = tail.rsplit_once(" (") else { continue };
        let src = src.rsplit_once('@').map(|(_, s)| s).unwrap_or(src);
        let Some((h, sh)) = src.split_once('/') else { continue };
        let h = h.split(':').next().unwrap_or(h);
        if h.eq_ignore_ascii_case(host) && decode(sh).eq_ignore_ascii_case(share) {
            return Some(PathBuf::from(mp));
        }
    }
    None
}

fn existing_mount(u: &SmbUrl) -> Option<PathBuf> {
    let out = std::process::Command::new("/sbin/mount").output().ok()?;
    find_mount(&String::from_utf8_lossy(&out.stdout), &u.host, &u.share)
}

/// The folder for the URL's sub path when the share is already mounted; never mounts.
pub fn mounted_folder(url: &str) -> Option<PathBuf> {
    let u = SmbUrl::parse(url).ok()?;
    let mut p = existing_mount(&u)?;
    for s in &u.sub {
        p.push(s);
    }
    Some(p)
}

/// Mounts (or reuses) the share and returns the folder for the URL's sub path.
pub fn mount(url: &str, username: &str, password: &str) -> Result<PathBuf> {
    let u = SmbUrl::parse(url)?;
    let mount_point = match existing_mount(&u) {
        Some(p) => p,
        None => netfs::mount(&u.share_url, username, password)?,
    };
    let mut p = mount_point;
    for s in &u.sub {
        p.push(s);
    }
    Ok(p)
}

#[cfg(target_os = "macos")]
mod netfs {
    use crate::error::{CamError, Result};
    use core_foundation::array::{CFArray, CFArrayRef};
    use core_foundation::base::{kCFAllocatorDefault, TCFType};
    use core_foundation::dictionary::{CFMutableDictionary, CFMutableDictionaryRef};
    use core_foundation::string::{CFString, CFStringRef};
    use core_foundation::url::{CFURLCreateWithString, CFURLRef, CFURL};
    use std::path::PathBuf;
    use std::ptr;

    #[link(name = "NetFS", kind = "framework")]
    extern "C" {
        fn NetFSMountURLSync(
            url: CFURLRef,
            mountpath: CFURLRef,
            user: CFStringRef,
            passwd: CFStringRef,
            open_options: CFMutableDictionaryRef,
            mount_options: CFMutableDictionaryRef,
            mountpoints: *mut CFArrayRef,
        ) -> i32;
    }

    pub fn mount(share_url: &str, username: &str, password: &str) -> Result<PathBuf> {
        let s = CFString::new(share_url);
        let raw = unsafe { CFURLCreateWithString(kCFAllocatorDefault, s.as_concrete_TypeRef(), ptr::null()) };
        if raw.is_null() {
            return Err(CamError::Destination { msg: format!("bad SMB address {share_url}") });
        }
        let url = unsafe { CFURL::wrap_under_create_rule(raw) };
        let user = CFString::new(username);
        let pass = CFString::new(password);
        // Never show the system's login UI: errors come back to the app instead.
        let mut open_opts: CFMutableDictionary<CFString, CFString> = CFMutableDictionary::new();
        open_opts.set(CFString::new("UIOption"), CFString::new("NoUI"));
        let mut points: CFArrayRef = ptr::null();
        let rc = unsafe {
            NetFSMountURLSync(
                url.as_concrete_TypeRef(),
                ptr::null(),
                if username.is_empty() { ptr::null() } else { user.as_concrete_TypeRef() },
                if password.is_empty() { ptr::null() } else { pass.as_concrete_TypeRef() },
                open_opts.as_concrete_TypeRef(),
                ptr::null_mut(),
                &mut points,
            )
        };
        if rc != 0 {
            return Err(CamError::Destination {
                msg: format!("could not mount {share_url}: {} (code {rc})", std::io::Error::from_raw_os_error(rc)),
            });
        }
        if points.is_null() {
            return Err(CamError::Destination { msg: format!("mounted {share_url} but got no mount point") });
        }
        let arr: CFArray<CFString> = unsafe { CFArray::wrap_under_create_rule(points) };
        let first = arr
            .get(0)
            .map(|s| s.to_string())
            .ok_or_else(|| CamError::Destination { msg: format!("mounted {share_url} but got no mount point") })?;
        Ok(PathBuf::from(first))
    }
}

#[cfg(not(target_os = "macos"))]
mod netfs {
    use crate::error::{CamError, Result};
    pub fn mount(share_url: &str, _u: &str, _p: &str) -> Result<std::path::PathBuf> {
        Err(CamError::Destination { msg: format!("SMB mounting is only supported on macOS ({share_url})") })
    }
}
