//! Probing a video file on demand: the [`Prober`] trait, which the playback
//! start and the Lounge Rooms call and the scanner implements, and the
//! longest a scan's probe may run.

use async_trait::async_trait;
use moss_platform::timestamp::Duration;

use crate::VideoFile;

/// How long the scan's probe task may run.
pub const PROBE_TIMEOUT: Duration = Duration(5 * moss_platform::timestamp::MINUTE.0);

/// Probes a file right away and returns the saved row. The start uses it for a
/// file the scan has not probed yet. A returned file with no probe result means
/// the file changed or went away meanwhile.
#[async_trait]
pub trait Prober: Send + Sync {
    /// Probes one file.
    async fn probe_now(&self, file_id: &str) -> crate::Result<VideoFile>;

    /// Keeps the probe of `file_id` going for at most `max` after the
    /// caller stops waiting for it, and starts it if none runs (the caller
    /// gave up before its `probe_now` joined one). Called while the caller's
    /// `probe_now` is still waiting, so a probe it joined is never left
    /// without a waiter.
    async fn probe_in_background(&self, file_id: &str, max: Duration);
}
