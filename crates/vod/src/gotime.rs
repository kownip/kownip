//! A small stand-in for Go's `time.Time` (UTC instants only): enough for the
//! `ModTime` of a file, `Equal`, `IsZero` and the unix accessors.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Seconds between Go's zero time (0001-01-01 UTC) and the unix epoch.
const ZERO_UNIX_SEC: i64 = -62135596800;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Time {
    sec: i64,
    nsec: i32,
}

impl Default for Time {
    /// `time.Time{}`.
    fn default() -> Time {
        Time {
            sec: ZERO_UNIX_SEC,
            nsec: 0,
        }
    }
}

impl Time {
    pub fn zero() -> Time {
        Time::default()
    }

    pub fn from_unix(sec: i64, nsec: i64) -> Time {
        let sec = sec.wrapping_add(nsec.div_euclid(1_000_000_000));
        Time {
            sec,
            nsec: nsec.rem_euclid(1_000_000_000) as i32,
        }
    }

    pub fn from_unix_nano(ns: i64) -> Time {
        Time::from_unix(0, ns)
    }

    pub fn now() -> Time {
        Time::from(SystemTime::now())
    }

    pub fn is_zero(&self) -> bool {
        *self == Time::default()
    }

    pub fn unix(&self) -> i64 {
        self.sec
    }

    pub fn nanosecond(&self) -> i32 {
        self.nsec
    }

    /// `t.UnixNano()`; wraps outside 1678..2262 as Go does.
    pub fn unix_nano(&self) -> i64 {
        self.sec
            .wrapping_mul(1_000_000_000)
            .wrapping_add(self.nsec as i64)
    }

    pub fn equal(&self, o: &Time) -> bool {
        self == o
    }

    pub fn before(&self, o: &Time) -> bool {
        self < o
    }

    pub fn after(&self, o: &Time) -> bool {
        self > o
    }

    /// `t.Add(d)` with `d` in nanoseconds (Go's `time.Duration`).
    pub fn add_nanos(&self, d: i64) -> Time {
        Time::from_unix(
            self.sec.wrapping_add(d.div_euclid(1_000_000_000)),
            self.nsec as i64 + d.rem_euclid(1_000_000_000),
        )
    }

    pub fn add(&self, d: Duration) -> Time {
        self.add_nanos(d.as_nanos() as i64)
    }

    pub fn sub_duration(&self, d: Duration) -> Time {
        self.add_nanos(-(d.as_nanos() as i64))
    }

    /// `t.Truncate(d)` for a whole-second `d` (the only form vod uses).
    pub fn truncate_secs(&self, secs: i64) -> Time {
        if secs <= 0 {
            return *self;
        }
        // Go truncates relative to the zero time, which is a whole number of
        // seconds before the epoch; for day-multiple periods this equals the
        // unix-relative result. Use the zero-time origin as Go does.
        let since_zero = self.sec - ZERO_UNIX_SEC;
        let r = since_zero.rem_euclid(secs);
        Time {
            sec: self.sec - r,
            nsec: 0,
        }
    }

    pub fn to_system_time(&self) -> SystemTime {
        if self.sec >= 0 {
            UNIX_EPOCH + Duration::new(self.sec as u64, self.nsec as u32)
        } else {
            UNIX_EPOCH - Duration::new((-self.sec) as u64, 0) + Duration::new(0, self.nsec as u32)
        }
    }
}

impl From<SystemTime> for Time {
    fn from(t: SystemTime) -> Time {
        match t.duration_since(UNIX_EPOCH) {
            Ok(d) => Time {
                sec: d.as_secs() as i64,
                nsec: d.subsec_nanos() as i32,
            },
            Err(e) => {
                let d = e.duration();
                Time::from_unix(-(d.as_secs() as i64), -(d.subsec_nanos() as i64))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_and_unix() {
        assert!(Time::zero().is_zero());
        let t = Time::from_unix(1_700_000_000, 5);
        assert_eq!(t.unix(), 1_700_000_000);
        assert_eq!(t.unix_nano(), 1_700_000_000_000_000_005);
        assert!(!t.is_zero());
        assert!(t.equal(&Time::from_unix_nano(1_700_000_000_000_000_005)));
        assert_eq!(t.truncate_secs(1).nanosecond(), 0);
        assert!(t.sub_duration(Duration::from_secs(3600)).before(&t));
    }
}
