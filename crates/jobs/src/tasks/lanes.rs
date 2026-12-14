//! Lanes: what bounds how much runs at once. Port of
//! `internal/platform/tasks/lanes.go`.

/// Total running tasks; every task holds it.
pub const LANE_WORKERS: &str = "workers";
/// File I/O: walk and probe.
pub const LANE_DISK: &str = "disk";
/// CPU-heavy kinds.
pub const LANE_CPU: &str = "cpu";
/// Metadata tasks.
pub const LANE_TMDB: &str = "tmdb";
/// The lane of a title's details (cast, seasons, episodes), which take long:
/// apart from [`LANE_TMDB`], so a new title's poster never waits for another
/// title's details. The size of [`LANE_TMDB`].
pub const LANE_TMDB_DETAILS: &str = "tmdb_details";
/// Intro and credits detection reads (`segments.extract`). Its size is fixed;
/// the governor closes it outside quiet hours and while streams transcode.
pub const LANE_SEGMENTS: &str = "segments";
/// The size of [`LANE_SEGMENTS`]: one file read at a time.
pub const SEGMENTS_LANE_SIZE: i64 = 1;
/// Detection reads that do not wait for quiet hours (`segments.extract_now`:
/// new files and "detect now"). Fixed size [`SEGMENTS_LANE_SIZE`]; the
/// governor closes it only while streams transcode.
pub const LANE_SEGMENTS_NOW: &str = "segments_now";
/// Usenet download ahead (`fast_start.prefetch`): one file at a time, so it
/// stays inside its connection share. Fixed size 1.
pub const LANE_PREFETCH: &str = "prefetch";
/// Download ahead a user asked for by pointing at a title
/// (`fast_start.warm`): does not wait for idle streams. Fixed size 1.
pub const LANE_PREFETCH_NOW: &str = "prefetch_now";
/// The first health check of a new Usenet file (`usenet-health.check`), queued
/// when the file is imported: a STAT of every article, which runs while a
/// stream is open (the connection pool serves playback first). Fixed size
/// [`HEALTH_NOW_LANE_SIZE`], so a season grab does not sweep every file at once.
pub const LANE_HEALTH_NOW: &str = "health_now";
/// The size of [`LANE_HEALTH_NOW`].
pub const HEALTH_NOW_LANE_SIZE: i64 = 2;

/// The configured lane sizes; 0 means auto.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LaneSizes {
    /// Total running tasks.
    pub workers: i64,
    /// File I/O slots.
    pub disk: i64,
    /// CPU-heavy slots.
    pub cpu: i64,
    /// Metadata slots.
    pub tmdb: i64,
}

impl LaneSizes {
    /// Applies the defaults for `procs` (`runtime.GOMAXPROCS`): workers
    /// `max(4, procs)`, disk 4, cpu `max(1, procs/2)`, tmdb and
    /// tmdb_details 1, segments and
    /// segments_now [`SEGMENTS_LANE_SIZE`], prefetch and prefetch_now 1, health_now
    /// [`HEALTH_NOW_LANE_SIZE`] (not configurable).
    /// A lane absent
    /// from the result (a kind's private lane) is unlimited.
    pub fn resolve(&self, procs: i64) -> std::collections::BTreeMap<String, i64> {
        let or = |v: i64, auto: i64| if v > 0 { v } else { auto };
        let mut out = std::collections::BTreeMap::new();
        out.insert(LANE_WORKERS.to_string(), or(self.workers, procs.max(4)));
        out.insert(LANE_DISK.to_string(), or(self.disk, 4));
        out.insert(LANE_CPU.to_string(), or(self.cpu, (procs / 2).max(1)));
        out.insert(LANE_TMDB.to_string(), or(self.tmdb, 1));
        out.insert(LANE_TMDB_DETAILS.to_string(), or(self.tmdb, 1));
        out.insert(LANE_SEGMENTS.to_string(), SEGMENTS_LANE_SIZE);
        out.insert(LANE_SEGMENTS_NOW.to_string(), SEGMENTS_LANE_SIZE);
        out.insert(LANE_PREFETCH.to_string(), 1);
        out.insert(LANE_PREFETCH_NOW.to_string(), 1);
        out.insert(LANE_HEALTH_NOW.to_string(), HEALTH_NOW_LANE_SIZE);
        out
    }
}

/// Reports the capacity a lane has right now. `configured` is the lane's
/// configured size. It is called with the scheduler's lock held, so it must be
/// quick and must not call the scheduler.
pub trait Governor: Send + Sync {
    /// The slots `lane` may use now.
    fn capacity(&self, lane: &str, configured: i64) -> i64;

    /// The next time after `now` an answer may change without an event (a
    /// window that opens on the clock); the dispatcher runs a round then. A
    /// change that comes from an event wakes the scheduler instead
    /// ([`Options::wake`](super::Options::wake)). `None`: no such time.
    fn next_change(
        &self,
        now: moss_platform::timestamp::Timestamp,
    ) -> Option<moss_platform::timestamp::Timestamp> {
        let _ = now;
        None
    }
}

/// The stub governor: it returns the configured size.
#[derive(Debug, Default)]
pub struct StaticGovernor;

impl Governor for StaticGovernor {
    fn capacity(&self, _lane: &str, configured: i64) -> i64 {
        configured
    }
}
