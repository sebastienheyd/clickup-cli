//! Error type shared by every command, mapped to the process exit code.

use thiserror::Error;

#[derive(Debug, Error)]
pub enum CliError {
    /// Invalid arguments or input (exit code 2).
    #[error("{0}")]
    Usage(String),
    /// Missing, invalid or revoked credentials (exit code 3).
    #[error("{0}")]
    Auth(String),
    /// Object not found (exit code 4).
    #[error("{0}")]
    NotFound(String),
    /// Rate limit reached even after waiting (exit code 5).
    #[error("{0}")]
    RateLimited(String),
    /// The object changed since the caller read it (exit code 6).
    #[error("{0}")]
    Conflict(String),
    /// Error returned by the ClickUp API (exit code 1).
    #[error("ClickUp API error (HTTP {status}{}): {message}", ecode.as_ref().map(|e| format!(", {e}")).unwrap_or_default())]
    Api { status: u16, ecode: Option<String>, message: String },
    /// Any other error (exit code 1).
    #[error("{0}")]
    Other(String),
}

impl CliError {
    pub fn exit_code(&self) -> i32 {
        match self {
            CliError::Usage(_) => 2,
            CliError::Auth(_) => 3,
            CliError::NotFound(_) => 4,
            CliError::RateLimited(_) => 5,
            CliError::Conflict(_) => 6,
            CliError::Api { .. } | CliError::Other(_) => 1,
        }
    }
}

impl From<std::io::Error> for CliError {
    fn from(e: std::io::Error) -> Self {
        CliError::Other(e.to_string())
    }
}

pub type Result<T> = std::result::Result<T, CliError>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exit_codes() {
        assert_eq!(CliError::Usage("x".into()).exit_code(), 2);
        assert_eq!(CliError::Auth("x".into()).exit_code(), 3);
        assert_eq!(CliError::NotFound("x".into()).exit_code(), 4);
        assert_eq!(CliError::RateLimited("x".into()).exit_code(), 5);
        let api = CliError::Api { status: 400, ecode: Some("ITEM_222".into()), message: "bad".into() };
        assert_eq!(api.exit_code(), 1);
        assert_eq!(api.to_string(), "ClickUp API error (HTTP 400, ITEM_222): bad");
    }
}
