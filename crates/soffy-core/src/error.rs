use std::fmt;

use serde::Serialize;

/// Error whose `code` is meant to reach the UI intact.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AppError {
    pub code: &'static str,
    pub message: String,
}

pub type Result<T> = std::result::Result<T, AppError>;

impl AppError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for AppError {}

pub fn locked() -> AppError {
    AppError::new("LOCKED", "The vault is locked.")
}

pub fn wrong_passphrase() -> AppError {
    AppError::new("WRONG_PASSPHRASE", "Wrong master passphrase.")
}

pub fn not_found(what: &str) -> AppError {
    AppError::new("NOT_FOUND", format!("{what} not found."))
}

pub fn invalid(message: impl Into<String>) -> AppError {
    AppError::new("INVALID", message)
}

pub fn cancelled() -> AppError {
    AppError::new("CANCELLED", "Connection cancelled.")
}
