//! Errors surfaced by the instance manager.

#[derive(Debug)]
pub enum WaError {
    NotFound,
    AlreadyExists,
    NotConnected,
    BadRequest(String),
    Internal(String),
}

impl std::fmt::Display for WaError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotFound => f.write_str("instance not found"),
            Self::AlreadyExists => f.write_str("instance already exists"),
            Self::NotConnected => f.write_str("instance not connected"),
            Self::BadRequest(m) | Self::Internal(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for WaError {}
