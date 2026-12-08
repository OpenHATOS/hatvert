use thiserror::Error;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Error)]
pub enum Error {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    #[error("serialization error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("command `{command}` failed with {status}: {stderr}")]
    CommandFailed {
        command: String,
        status: String,
        stderr: String,
    },

    #[error("backend `{backend}` is not available on this host: {reason}")]
    BackendUnavailable { backend: &'static str, reason: String },

    #[error("invalid input: {0}")]
    InvalidInput(String),

    #[error("download failed: {0}")]
    Download(String),

    #[error("checksum mismatch for {file}")]
    ChecksumMismatch { file: String },

    #[error("not enough free disk space: need {needed} bytes, have {available}")]
    InsufficientSpace { needed: u64, available: u64 },

    #[error("not implemented yet: {0}")]
    NotImplemented(&'static str),

    #[error("service error: {0}")]
    Service(String),
}
