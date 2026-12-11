//! Values that must not leak into logs, JSON or error messages: API keys,
//! signing keys. Port of `internal/platform/secrets`.

use std::fmt;

use serde::Serialize;

/// What every secret prints as. The log scrubber uses the same text.
pub const REDACTED: &str = "[redacted]";

/// A sensitive string. Every way of printing or encoding it — `Debug`,
/// `Display`, JSON — shows `[redacted]`; the real value is only reachable
/// through [`Secret::reveal`], so a stray log line or a debug dump cannot leak
/// it.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Secret {
    value: String,
}

impl Secret {
    /// Wraps `value`.
    pub fn new(value: impl Into<String>) -> Self {
        Secret {
            value: value.into(),
        }
    }

    /// The real value. Use it only where the secret is actually needed, such as
    /// building a request header.
    pub fn reveal(&self) -> &str {
        &self.value
    }

    /// Whether the secret holds a value.
    pub fn is_set(&self) -> bool {
        !self.value.is_empty()
    }

    /// Whether a value is present, without showing it.
    pub fn redacted(&self) -> &'static str {
        if self.value.is_empty() {
            ""
        } else {
            REDACTED
        }
    }
}

impl fmt::Display for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.redacted())
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.redacted())
    }
}

impl Serialize for Secret {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(self.redacted())
    }
}

impl From<&str> for Secret {
    fn from(value: &str) -> Self {
        Secret::new(value)
    }
}

impl From<String> for Secret {
    fn from(value: String) -> Self {
        Secret::new(value)
    }
}
