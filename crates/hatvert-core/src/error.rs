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

    #[error("not implemented yet: {0}")]
    NotImplemented(&'static str),

    #[error("service error: {0}")]
    Service(String),
}
