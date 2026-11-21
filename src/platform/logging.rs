//! The process log level: one vocabulary for `KOWNIP_SERVER_LOG_LEVEL`, the settings
//! API and the binary's tracing subscriber. Port of Go's `slog.Level` mapping
//! in `internal/admin/settings/service.go` and `cmd/moss/main.go`.
//!
//! The settings service calls a [`Handle`] after a patch; the binary's handle
//! wraps `tracing_subscriber::reload::Handle`, and tests use a fake.

use std::fmt;

/// The four levels moss uses.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    /// Everything.
    Debug,
    /// The default.
    #[default]
    Info,
    /// Warnings and errors.
    Warn,
    /// Errors only.
    Error,
}

impl Level {
    /// Reads a level as Go's `slogLevel` does: anything unrecognised is info.
    pub fn parse(value: &str) -> Level {
        match value.to_lowercase().as_str() {
            "debug" => Level::Debug,
            "warn" => Level::Warn,
            "error" => Level::Error,
            _ => Level::Info,
        }
    }

    /// The string the settings registry stores.
    pub fn as_str(self) -> &'static str {
        match self {
            Level::Debug => "debug",
            Level::Info => "info",
            Level::Warn => "warn",
            Level::Error => "error",
        }
    }

    /// The `tracing` level.
    pub fn tracing(self) -> tracing::Level {
        match self {
            Level::Debug => tracing::Level::DEBUG,
            Level::Info => tracing::Level::INFO,
            Level::Warn => tracing::Level::WARN,
            Level::Error => tracing::Level::ERROR,
        }
    }
}

impl fmt::Display for Level {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Something that can change the process log level at run time. The settings
/// service holds one through the applier.
pub trait Handle: Send + Sync {
    /// Switches the filter to `level`.
    fn set_level(&self, level: Level);
    /// Applies one `KOWNIP_LOGS_*` setting: retention, stderr, the debug
    /// window. The default ignores it.
    fn set_logs_setting(&self, key: &str, value: &crate::platform::config::SettingValue) {
        let _ = (key, value);
    }
    /// Runs the stored log's retention purge now and waits for it. `None`
    /// when there is no stored log. It blocks: call it off the runtime.
    fn purge(&self) -> Option<crate::platform::logs::PurgeReport> {
        None
    }
    /// The end of the debug logging window, if one is set (also after it
    /// passed, until the setting is cleared).
    fn debug_until(&self) -> Option<crate::timestamp::Timestamp> {
        None
    }
    /// The stored log's paths, counters and retention. `None` when the
    /// process has no log pipeline (tests, the library).
    fn status(&self) -> Option<crate::platform::logs::Status> {
        None
    }
}

/// A handle for callers that have no subscriber, such as tests and the
/// library. It remembers the last level so a caller can read it back.
#[derive(Debug, Default)]
pub struct Memory {
    level: std::sync::Mutex<Option<Level>>,
}

impl Memory {
    /// A handle with no level set yet.
    pub fn new() -> Memory {
        Memory::default()
    }

    /// The last level passed to [`Handle::set_level`].
    pub fn level(&self) -> Option<Level> {
        *self.level.lock().expect("logging: lock")
    }
}

impl Handle for Memory {
    fn set_level(&self, level: Level) {
        *self.level.lock().expect("logging: lock") = Some(level);
    }
}
