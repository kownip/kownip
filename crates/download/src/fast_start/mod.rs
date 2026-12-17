//! Usenet fast start: the head and tail of each Usenet-backed file, kept on
//! local disk so a player's start sequence (header, track info, cues, the
//! end of the file) does not wait on the provider.
//!
//! [`Store`] keeps the bytes, one entry per file ([`crate::engine_usenet::layouts::layout_key`]);
//! [`FastStart`] wraps the engine's reader for on-demand playback: it
//! serves what the store has and copies what the engine returns in scope.
//! The settings ([`Settings`]) are the built-in downloader's, except the
//! kept-open connections, which are each server's own.

mod prefetch;
mod store;
mod stream;

#[cfg(test)]
mod store_tests;

use std::path::{Path, PathBuf};

pub use prefetch::{Filled, Gate};
pub use store::{clear_dir, disk_stats, Stats, Store, Wanted};
pub use stream::FastStart;

/// One gigabyte (decimal, as the size settings are shown).
pub const GB: u64 = 1_000_000_000;
/// One mebibyte.
pub const MIB: u64 = 1 << 20;

/// Default store budget.
pub const DEFAULT_BYTES: u64 = 20 * GB;
/// Smallest store budget.
pub const MIN_BYTES: u64 = GB;
/// Space the store budget leaves free on the data volume.
pub const KEEP_FREE_BYTES: u64 = GB;
/// Default head kept per file.
pub const DEFAULT_HEAD_BYTES: u64 = 32 * MIB;
/// Head size range.
pub const MIN_HEAD_BYTES: u64 = 4 * MIB;
/// Largest head.
pub const MAX_HEAD_BYTES: u64 = 256 * MIB;
/// Default tail kept per file.
pub const DEFAULT_TAIL_BYTES: u64 = 2 * MIB;
/// Largest tail (also where a file's tail region starts: see [`Store`]).
pub const MAX_TAIL_BYTES: u64 = 32 * MIB;
/// Largest max age, in days.
pub const MAX_AGE_DAYS: u32 = 365;
/// Default connections for download ahead.
pub const DEFAULT_PREFETCH_CONNECTIONS: u32 = 2;
/// Most connections for download ahead, and most kept open when idle.
pub const MAX_PREFETCH_CONNECTIONS: u32 = 8;
/// Default hover wait before download ahead, in ms.
pub const DEFAULT_HOVER_DWELL_MS: u32 = 500;
/// Longest hover wait, in ms.
pub const MAX_HOVER_DWELL_MS: u32 = 3000;
/// Default warm requests per user per minute.
pub const DEFAULT_PER_MINUTE: u32 = 30;
/// Most warm requests per user per minute.
pub const MAX_PER_MINUTE: u32 = 300;
/// Default connections kept open when idle.
pub const DEFAULT_IDLE_CONNECTIONS: u32 = 2;

/// What a built-in Usenet server's fast start store runs on: the downloader's
/// settings and the server's own `idle_connections`. Field names are the API
/// names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Settings {
    /// Store reads and writes; off leaves the store as it is.
    pub fast_start: bool,
    /// Store budget in bytes.
    pub fast_start_bytes: u64,
    /// Bytes kept from the start of each file.
    pub fast_start_head_bytes: u64,
    /// Bytes kept from the end of each file.
    pub fast_start_tail_bytes: u64,
    /// Entries not used for this many days are dropped; 0 is off.
    pub fast_start_max_age_days: u32,
    /// Download ahead: Continue Watching items.
    pub prefetch_continue: bool,
    /// Download ahead: the next episode of shows in Continue Watching.
    pub prefetch_next_episode: bool,
    /// Download ahead: hover on desktop.
    pub prefetch_hover: bool,
    /// Download ahead: opening a title page.
    pub prefetch_title_open: bool,
    /// Connections download ahead may use (inside the server's).
    pub prefetch_connections: u32,
    /// Hover wait before download ahead, in ms.
    pub prefetch_hover_dwell_ms: u32,
    /// Warm requests per user per minute.
    pub prefetch_per_minute: u32,
    /// Connections kept open when idle (inside the client's).
    pub idle_connections: u32,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            fast_start: true,
            fast_start_bytes: DEFAULT_BYTES,
            fast_start_head_bytes: DEFAULT_HEAD_BYTES,
            fast_start_tail_bytes: DEFAULT_TAIL_BYTES,
            fast_start_max_age_days: 0,
            prefetch_continue: true,
            prefetch_next_episode: true,
            prefetch_hover: true,
            prefetch_title_open: true,
            prefetch_connections: DEFAULT_PREFETCH_CONNECTIONS,
            prefetch_hover_dwell_ms: DEFAULT_HOVER_DWELL_MS,
            prefetch_per_minute: DEFAULT_PER_MINUTE,
            idle_connections: DEFAULT_IDLE_CONNECTIONS,
        }
    }
}

/// The most `prefetch_connections` may be with `connections` in all: at
/// most [`MAX_PREFETCH_CONNECTIONS`], and below `connections` (1 when the
/// client has a single connection).
pub fn max_prefetch_connections(connections: u32) -> u32 {
    connections
        .saturating_sub(1)
        .clamp(1, MAX_PREFETCH_CONNECTIONS)
}

/// The most `idle_connections` may be with `connections` in all.
pub fn max_idle_connections(connections: u32) -> u32 {
    connections.min(MAX_PREFETCH_CONNECTIONS)
}

/// The store folder of the engine for provider `key` under the engines'
/// `folder`. The key is hashed: it names the provider's user.
pub fn store_dir(folder: &Path, key: &str) -> PathBuf {
    use sha2::Digest as _;
    let digest = sha2::Sha256::digest(key.as_bytes());
    folder.join("fast-start").join(hex::encode(&digest[..12]))
}

/// The largest budget the store at `dir` may have: the free space of the
/// volume plus what the store holds now, less [`KEEP_FREE_BYTES`]. `None`
/// when the volume cannot be read.
pub fn ceiling(dir: &Path) -> Option<u64> {
    let free = free_bytes(dir)?;
    Some(
        free.saturating_add(store::disk_bytes(dir))
            .saturating_sub(KEEP_FREE_BYTES),
    )
}

/// The space free for a user on the volume that holds `dir` (or, when `dir` does not
/// exist yet, its nearest folder that does). `None` when the volume cannot be read.
pub fn free_bytes(dir: &Path) -> Option<u64> {
    let mut probe = dir;
    while !probe.exists() {
        probe = probe.parent()?;
    }
    let stats = rustix::fs::statvfs(probe).ok()?;
    Some(stats.f_bavail.saturating_mul(stats.f_frsize))
}
