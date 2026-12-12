//! Shared error type exported to Swift.

#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum CamError {
    #[error("camera not connected: {msg}")]
    NotConnected { msg: String },
    #[error("camera returned HTTP {status}: {msg}")]
    Camera { status: u16, msg: String },
    #[error("network error: {msg}")]
    Network { msg: String },
    #[error("file error: {msg}")]
    Io { msg: String },
    #[error("invalid data: {msg}")]
    Parse { msg: String },
    #[error("keychain error: {msg}")]
    Keychain { msg: String },
    #[error("destination error: {msg}")]
    Destination { msg: String },
    #[error("ffmpeg error: {msg}")]
    Ffmpeg { msg: String },
    #[error("upload error ({platform}): {msg}")]
    Upload { platform: String, msg: String },
    #[error("auth error ({platform}): {msg}")]
    Auth { platform: String, msg: String },
    #[error("live error: {msg}")]
    Live { msg: String },
    #[error("{msg}")]
    Other { msg: String },
}

impl From<std::io::Error> for CamError {
    fn from(e: std::io::Error) -> Self {
        CamError::Io { msg: e.to_string() }
    }
}

impl From<serde_json::Error> for CamError {
    fn from(e: serde_json::Error) -> Self {
        CamError::Parse { msg: e.to_string() }
    }
}

impl From<rusqlite::Error> for CamError {
    fn from(e: rusqlite::Error) -> Self {
        CamError::Other { msg: format!("database: {e}") }
    }
}

pub type Result<T> = std::result::Result<T, CamError>;
