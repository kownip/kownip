//! Version strings: the identity of a file's content for vod's cache.
//!
//! [`version`] is the identity the scan stamps a file with, through
//! `storage::local::version_of`.

/// size, mtime, device and inode: any of them changing means the content may
/// have changed (Go's `version` on unix).
#[cfg(unix)]
pub(crate) fn version(meta: &std::fs::Metadata) -> String {
    use std::os::unix::fs::MetadataExt as _;
    format!(
        "{}-{}-{}-{}",
        meta.len(),
        mtime_nanos(meta),
        meta.dev(),
        meta.ino()
    )
}

/// The fallback where inode numbers are unavailable (Go's `versionNoInode`).
#[cfg(not(unix))]
pub(super) fn version(meta: &std::fs::Metadata) -> String {
    format!("{}-{}", meta.len(), mtime_nanos(meta))
}

/// `info.ModTime().UnixNano()`.
#[cfg(not(unix))]
fn mtime_nanos(meta: &std::fs::Metadata) -> i64 {
    let Ok(modified) = meta.modified() else {
        return 0;
    };
    match modified.duration_since(std::time::UNIX_EPOCH) {
        Ok(d) => d.as_nanos() as i64,
        Err(e) => -(e.duration().as_nanos() as i64),
    }
}

/// `st.Mtim` in nanoseconds.
#[cfg(unix)]
fn mtime_nanos(meta: &std::fs::Metadata) -> i64 {
    use std::os::unix::fs::MetadataExt as _;
    meta.mtime() * 1_000_000_000 + meta.mtime_nsec()
}
