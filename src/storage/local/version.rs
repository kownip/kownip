//! Version strings: the identity of a file's content for vod's cache.
//!
//! [`version`] is the identity the scan stamps a file with, through
//! `storage::local::version_of`.
//!
//! A version is size and mtime only. Device and inode numbers are not stable
//! on network and FUSE mounts (NFS, rclone, nzbDAV): a remount or container
//! restart renumbers them, and a version built from them would make every
//! file look changed, so the scan would probe each one again (a download on a
//! Usenet mount). A replacement with the same size and the same nanosecond
//! mtime is the case this gives up; tools that copy mtime (`rsync -t`, `cp -p`)
//! keep the size of the source, so a different file almost always differs in
//! one of the two.

/// `{size}-{mtime ns}`.
pub(crate) fn version(meta: &std::fs::Metadata) -> String {
    format!("{}-{}", meta.len(), mtime_nanos(meta))
}

/// Whether `stored` is the old form of `current`: `{size}-{mtime ns}-{dev}-{ino}`
/// with the same size and mtime. The scan rewrites such rows in place instead
/// of treating the file as changed.
pub(crate) fn is_legacy_of(stored: &str, current: &str) -> bool {
    let Some(rest) = stored
        .strip_prefix(current)
        .and_then(|r| r.strip_prefix('-'))
    else {
        return false;
    };
    let mut parts = rest.split('-');
    let digits =
        |p: Option<&str>| p.is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
    digits(parts.next()) && digits(parts.next()) && parts.next().is_none()
}

/// `st.Mtim` in nanoseconds; negative before the epoch.
fn mtime_nanos(meta: &std::fs::Metadata) -> i64 {
    let Ok(modified) = meta.modified() else {
        return 0;
    };
    match modified.duration_since(std::time::UNIX_EPOCH) {
        Ok(d) => d.as_nanos() as i64,
        Err(e) => -(e.duration().as_nanos() as i64),
    }
}
