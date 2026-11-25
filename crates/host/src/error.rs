use std::time::{SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};
use tonic::Status;

#[derive(Debug)]
pub enum HostError {
    InvalidArgument(String),
    CommandConflict(String),
    NotFound(String),
    FailedPrecondition(String),
    Unimplemented(String),
    Internal(anyhow::Error),
}

impl std::fmt::Display for HostError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidArgument(msg)
            | Self::CommandConflict(msg)
            | Self::NotFound(msg)
            | Self::FailedPrecondition(msg)
            | Self::Unimplemented(msg) => write!(f, "{msg}"),
            Self::Internal(err) => write!(f, "{err:#}"),
        }
    }
}

impl std::error::Error for HostError {}

impl From<anyhow::Error> for HostError {
    fn from(value: anyhow::Error) -> Self {
        Self::Internal(value)
    }
}

impl From<rusqlite::Error> for HostError {
    fn from(value: rusqlite::Error) -> Self {
        Self::Internal(value.into())
    }
}

impl From<std::io::Error> for HostError {
    fn from(value: std::io::Error) -> Self {
        Self::Internal(value.into())
    }
}

impl From<serde_json::Error> for HostError {
    fn from(value: serde_json::Error) -> Self {
        Self::Internal(value.into())
    }
}

impl From<HostError> for Status {
    fn from(error: HostError) -> Self {
        match error {
            HostError::InvalidArgument(msg) | HostError::CommandConflict(msg) => {
                Status::invalid_argument(msg)
            }
            HostError::NotFound(msg) => Status::not_found(msg),
            HostError::FailedPrecondition(msg) => Status::failed_precondition(msg),
            HostError::Unimplemented(msg) => Status::unimplemented(msg),
            HostError::Internal(err) => Status::internal(format!("{err:#}")),
        }
    }
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

pub fn hash_payload(value: &serde_json::Value) -> String {
    let encoded = serde_json::to_vec(value).unwrap_or_default();
    let digest = Sha256::digest(&encoded);
    format!("{digest:x}")
}

pub fn require_text<'a>(value: &'a str, message: &str) -> Result<&'a str, HostError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(HostError::InvalidArgument(message.to_owned()));
    }
    Ok(trimmed)
}

pub fn event_ring_size() -> i64 {
    std::env::var("DEVCROFT_NEXT_EVENT_RING_SIZE")
        .ok()
        .and_then(|v| v.parse::<i64>().ok())
        .filter(|v| *v > 0)
        .unwrap_or(2000)
}
