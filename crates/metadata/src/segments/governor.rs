//! The lane governor: closes the `segments` lane when detection should not
//! read files. Outside the quiet hours, and while any stream transcodes,
//! its capacity is 0; tasks already running finish (a read takes 10 to 60 s).
//! The `segments_now` lane (new files, "detect now") ignores the quiet hours
//! and closes only while streams transcode. Other lanes pass through
//! unchanged.

use std::sync::Arc;

use chrono::{Days, TimeZone, Timelike, Utc};

use moss_platform::schedule::{QuietHours, ServerZone};
use moss_platform::tasks::{self, LANE_SEGMENTS, LANE_SEGMENTS_NOW};
use moss_platform::timestamp::Timestamp;

/// Until when playback needs the machine (streams transcoding), at the
/// latest: `None` when it does not need it now. An earlier end wakes the
/// scheduler (`tasks::Options::wake`).
pub type Busy = Arc<dyn Fn() -> Option<Timestamp> + Send + Sync>;

/// The scheduler's governor with detection's rules on top.
pub struct Governor {
    quiet: std::sync::RwLock<Option<QuietHours>>,
    zone: Arc<ServerZone>,
    busy: Busy,
    now: Arc<dyn Fn() -> Timestamp + Send + Sync>,
}

impl std::fmt::Debug for Governor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("segments::Governor")
            .field("quiet", &self.quiet)
            .finish_non_exhaustive()
    }
}

impl Governor {
    /// A governor with quiet hours `quiet` (`None` = any time) in `zone`.
    pub fn new(quiet: Option<QuietHours>, zone: Arc<ServerZone>, busy: Busy) -> Governor {
        Governor {
            quiet: std::sync::RwLock::new(quiet),
            zone,
            busy,
            now: Arc::new(Timestamp::now),
        }
    }

    /// Replaces the clock (tests).
    pub fn with_clock(mut self, now: Arc<dyn Fn() -> Timestamp + Send + Sync>) -> Governor {
        self.now = now;
        self
    }

    /// Changes the quiet hours. The caller wakes the scheduler.
    pub fn set_quiet(&self, quiet: Option<QuietHours>) {
        if let Ok(mut q) = self.quiet.write() {
            *q = quiet;
        }
    }

    /// Whether detection may start a read now.
    pub fn open(&self) -> bool {
        if (self.busy)().is_some() {
            return false;
        }
        let Some(quiet) = self.quiet.read().ok().and_then(|q| *q) else {
            return true;
        };
        let Some(local) = Utc
            .timestamp_millis_opt((self.now)().0)
            .single()
            .map(|t| t.with_timezone(&self.zone.get()))
        else {
            return true;
        };
        quiet.contains(local.hour() * 60 + local.minute())
    }

    /// The next start or end of the quiet hours after `now`. `None`: no
    /// quiet hours, or all day.
    fn next_quiet_edge(&self, now: Timestamp) -> Option<Timestamp> {
        let quiet = self.quiet.read().ok().and_then(|q| *q)?;
        if quiet.start_min == quiet.end_min {
            return None;
        }
        let zone = self.zone.get();
        let today = Utc
            .timestamp_millis_opt(now.0)
            .single()?
            .with_timezone(&zone)
            .date_naive();
        (0..=1)
            .filter_map(|days| today.checked_add_days(Days::new(days)))
            .flat_map(|day| [quiet.start_min, quiet.end_min].map(|minute| (day, minute)))
            .filter_map(|(day, minute)| {
                let local = day.and_hms_opt(minute / 60, minute % 60, 0)?;
                zone.from_local_datetime(&local).earliest()
            })
            .map(|at| Timestamp(at.timestamp_millis()))
            .filter(|at| at.0 > now.0)
            .min_by_key(|at| at.0)
    }
}

impl tasks::Governor for Governor {
    fn capacity(&self, lane: &str, configured: i64) -> i64 {
        let closed = match lane {
            LANE_SEGMENTS => !self.open(),
            LANE_SEGMENTS_NOW => (self.busy)().is_some(),
            _ => false,
        };
        if closed {
            0
        } else {
            configured
        }
    }

    fn next_change(&self, now: Timestamp) -> Option<Timestamp> {
        [(self.busy)(), self.next_quiet_edge(now)]
            .into_iter()
            .flatten()
            .filter(|at| at.0 > now.0)
            .min_by_key(|at| at.0)
    }
}
