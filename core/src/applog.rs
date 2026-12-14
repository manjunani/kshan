//! App log file: errors shown to the user and Rust panics are appended to
//! ~/Library/Logs/Kshan/kshan.log (folder overridable with CAMHUB_LOG_DIR) as
//! "<RFC3339 time> [context] message". Past 5 MB the file is renamed to kshan.log.1 (replacing
//! the previous one) and a new one is started.

use std::io::Write;
use std::path::PathBuf;
use std::sync::{Mutex, Once};

static WRITE_LOCK: Mutex<()> = Mutex::new(());
static PANIC_HOOK: Once = Once::new();

/// Size at which kshan.log is rotated to kshan.log.1.
pub const MAX_LOG_BYTES: u64 = 5 * 1024 * 1024;

fn log_dir() -> PathBuf {
    if let Ok(d) = std::env::var("CAMHUB_LOG_DIR") {
        return PathBuf::from(d);
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join("Library/Logs/Kshan")
}

fn log_file() -> PathBuf {
    log_dir().join("kshan.log")
}

/// Appends one line; never fails (a logger must not create new errors).
fn append(context: &str, msg: &str) {
    let line = format!(
        "{} [{}] {}\n",
        chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, false),
        context,
        msg.replace('\n', " | ")
    );
    let _guard = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let path = log_file();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > MAX_LOG_BYTES) {
        let _ = std::fs::rename(&path, log_dir().join("kshan.log.1"));
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = f.write_all(line.as_bytes());
    }
}

/// Appends "<time> [context] msg" to the log file.
pub fn log_error(context: &str, msg: &str) {
    append(context, msg);
}

/// For Swift: appends "<time> [context] LEVEL: message" (level "error" writes the message alone).
#[uniffi::export]
pub fn app_log(level: String, context: String, message: String) {
    let level = level.trim().to_lowercase();
    if level.is_empty() || level == "error" {
        append(&context, &message);
    } else {
        append(&context, &format!("{}: {message}", level.to_uppercase()));
    }
}

/// Absolute path of the log file.
#[uniffi::export]
pub fn log_path() -> String {
    log_file().to_string_lossy().into_owned()
}

/// Installs a panic hook that also writes panics to the log file. Safe to call more than once.
#[uniffi::export]
pub fn install_panic_logging() {
    PANIC_HOOK.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let payload = info
                .payload()
                .downcast_ref::<&str>()
                .map(|s| s.to_string())
                .or_else(|| info.payload().downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "panic".into());
            let at = info.location().map(|l| format!(" at {}:{}", l.file(), l.line())).unwrap_or_default();
            let thread = std::thread::current().name().unwrap_or("unnamed").to_string();
            append("panic", &format!("thread '{thread}' panicked{at}: {payload}"));
            previous(info);
        }));
    });
}
