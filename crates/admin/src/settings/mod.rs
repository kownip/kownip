//! The runtime settings API: it lists every KOWNIP_* setting with the value in
//! effect, and changes the writable ones without a restart. Port of
//! `internal/admin/settings`.
//!
//! Stored values live in the settings table and beat the environment, which
//! beats the default.

pub mod file;
pub mod http;
pub mod mediadir;
pub mod service;
pub mod store;
pub mod workdir;

use std::fmt;

/// A settings operation that failed inside the server, for example a database
/// error. The message is Go's wrapped text; an API error is
/// [`moss_platform::api::Error`] instead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(String);

impl Error {
    /// An error carrying `message` verbatim.
    pub fn new(message: impl Into<String>) -> Error {
        Error(message.into())
    }

    /// The message.
    pub fn message(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

#[cfg(test)]
mod sign_in_tests;
#[cfg(test)]
mod tests;
