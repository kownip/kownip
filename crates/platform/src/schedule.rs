//! When a repeating job runs: every so often (`6h`) or on a cron schedule
//! (`0 3 * * *`, `@daily`), in the server time zone.
//!
//! The rules the settings and library APIs share live here, so one text means
//! one thing everywhere. Missed runs are skipped, never made up.

use std::str::FromStr;
use std::sync::OnceLock;

use chrono::{DateTime, TimeZone, Utc};
use chrono_tz::Tz;
use croner::parser::{CronParser, Seconds};
use croner::Cron;

use crate::timestamp::{Duration, Timestamp, MINUTE, SECOND};

/// The shortest interval, and the shortest gap a cron schedule may have.
pub const MIN_EVERY: Duration = Duration(60 * SECOND.0);
/// The longest interval: one year.
pub const MAX_EVERY: Duration = Duration(365 * 24 * 60 * MINUTE.0);
/// How long after a cron slot a run may still start. A slot that moss slept
/// through is missed and skipped.
pub const CRON_GRACE: Duration = Duration(2 * MINUTE.0);
/// The most a library's start is moved, so libraries on one schedule do not
/// all scan in the same second.
pub const STAGGER_MAX: Duration = Duration(10 * MINUTE.0);

/// A repeating schedule.
#[derive(Clone, Debug)]
#[allow(clippy::large_enum_variant)]
pub enum Schedule {
    /// Never on its own: only when asked. A library may have this.
    Manual,
    /// A fixed time after the last run.
    Every(Duration),
    /// The times a cron pattern names, in the server time zone.
    Cron(CronSpec),
}

/// A checked cron pattern with the text that made it.
#[derive(Clone, Debug)]
pub struct CronSpec {
    text: String,
    cron: Cron,
}

impl PartialEq for Schedule {
    fn eq(&self, other: &Schedule) -> bool {
        self.text() == other.text()
    }
}

impl Schedule {
    /// Reads `text`. `allow_manual` lets `manual` and the empty text mean
    /// [`Schedule::Manual`]. The error is a sentence for the person who typed it.
    pub fn parse(text: &str, allow_manual: bool) -> Result<Schedule, String> {
        let text = text.trim();
        if text.is_empty() || text.eq_ignore_ascii_case("manual") {
            return if allow_manual {
                Ok(Schedule::Manual)
            } else {
                Err("Enter how often it runs: a time such as 6h, or a cron schedule such as 0 3 * * *.".into())
            };
        }
        if text.starts_with('@') {
            return Schedule::cron(&nickname(text)?);
        }
        let fields = text.split_whitespace().count();
        if fields == 1 {
            let every = Duration::parse(text).map_err(|_| {
                format!("{text:?} is not a time such as 30m or 6h, and not a cron schedule such as 0 3 * * *.")
            })?;
            if every.0 < MIN_EVERY.0 {
                return Err("The shortest interval is 1m.".into());
            }
            if every.0 > MAX_EVERY.0 {
                return Err("The longest interval is 365 days.".into());
            }
            return Ok(Schedule::Every(every));
        }
        if fields != 5 {
            return Err(format!(
                "A cron schedule has 5 fields (minute hour day-of-month month day-of-week), such as 0 3 * * *. This one has {fields}."
            ));
        }
        Schedule::cron(text)
    }

    fn cron(text: &str) -> Result<Schedule, String> {
        let parser = CronParser::builder().seconds(Seconds::Disallowed).build();
        let cron = parser
            .parse(text)
            .map_err(|e| format!("Not a valid cron schedule: {}", plain(&e.to_string())))?;
        let spec = CronSpec {
            text: text.split_whitespace().collect::<Vec<_>>().join(" "),
            cron,
        };
        // A pattern such as `0 0 31 2 *` names no real day.
        if spec.next_after(Timestamp::now(), Tz::UTC).is_none() {
            return Err("This cron schedule never runs.".into());
        }
        Ok(Schedule::Cron(spec))
    }

    /// The text to store: an interval as a Go duration, cron as typed with
    /// the spaces tidied, `manual` for no schedule.
    pub fn text(&self) -> String {
        match self {
            Schedule::Manual => "manual".to_string(),
            Schedule::Every(d) => d.to_string(),
            Schedule::Cron(c) => c.text.clone(),
        }
    }

    /// The interval in seconds, or 0 when the schedule is not an interval.
    pub fn every_seconds(&self) -> i64 {
        match self {
            Schedule::Every(d) => d.seconds(),
            _ => 0,
        }
    }

    /// The first run after `after`, for a schedule with no run history. A
    /// cron slot comes first in `tz`; an interval is `after` plus the interval.
    pub fn next_after(&self, after: Timestamp, tz: Tz) -> Option<Timestamp> {
        match self {
            Schedule::Manual => None,
            Schedule::Every(d) => Some(after.add(*d)),
            Schedule::Cron(c) => c.next_after(after, tz),
        }
    }

    /// The next `count` runs after `after`.
    pub fn next_runs(&self, after: Timestamp, tz: Tz, count: usize) -> Vec<Timestamp> {
        let mut out = Vec::new();
        let mut at = after;
        while out.len() < count {
            match self.next_after(at, tz) {
                Some(next) => {
                    out.push(next);
                    at = next;
                }
                None => break,
            }
        }
        out
    }
}

impl CronSpec {
    fn next_after(&self, after: Timestamp, tz: Tz) -> Option<Timestamp> {
        let from = local(after, tz)?;
        let next = self.cron.find_next_occurrence(&from, false).ok()?;
        Some(Timestamp(next.timestamp_millis()))
    }

    /// The latest slot at or before `at`.
    fn slot_at_or_before(&self, at: Timestamp, tz: Tz) -> Option<Timestamp> {
        let from = local(at, tz)?;
        let slot = self.cron.find_previous_occurrence(&from, true).ok()?;
        Some(Timestamp(slot.timestamp_millis()))
    }
}

fn local(at: Timestamp, tz: Tz) -> Option<DateTime<Tz>> {
    Utc.timestamp_millis_opt(at.0)
        .single()
        .map(|t| t.with_timezone(&tz))
}

/// `@daily` and its kin as the cron library knows them. `@midnight` is
/// `@daily`; `@reboot` has no meaning here, because missed runs are skipped.
fn nickname(text: &str) -> Result<String, String> {
    let lower = text.to_ascii_lowercase();
    match lower.as_str() {
        "@yearly" | "@annually" | "@monthly" | "@weekly" | "@daily" | "@hourly" => Ok(lower),
        "@midnight" => Ok("@daily".to_string()),
        "@reboot" => Err("@reboot is not supported: kownip skips runs it missed.".into()),
        _ => Err(format!(
            "{text} is not a known shortcut. Use @hourly, @daily, @midnight, @weekly, @monthly or @yearly."
        )),
    }
}

/// The cron library's message without its own prefixes.
fn plain(message: &str) -> String {
    message
        .trim_start_matches("Invalid pattern: ")
        .trim_start_matches("Component error: ")
        .trim_start_matches("Pattern contains illegal characters: ")
        .to_string()
}

/// A time zone from its IANA name, such as `Europe/London`.
pub fn parse_zone(name: &str) -> Result<Tz, String> {
    Tz::from_str(name.trim()).map_err(|_| {
        format!("{:?} is not a time zone name. Use a name such as Europe/London or America/New_York, or UTC.", name.trim())
    })
}

/// The host's time zone, or UTC when it cannot be told.
pub fn host_zone() -> Tz {
    static HOST: OnceLock<Tz> = OnceLock::new();
    *HOST.get_or_init(|| {
        iana_time_zone::get_timezone()
            .ok()
            .and_then(|name| Tz::from_str(&name).ok())
            .unwrap_or(Tz::UTC)
    })
}

/// The server time zone as it is now. The settings service changes it while
/// moss runs, and every timer reads it each time it plans a run.
#[derive(Debug)]
pub struct ServerZone(std::sync::RwLock<Tz>);

impl ServerZone {
    /// A zone holder starting at `tz`.
    pub fn new(tz: Tz) -> ServerZone {
        ServerZone(std::sync::RwLock::new(tz))
    }

    /// The zone in effect.
    pub fn get(&self) -> Tz {
        *self.0.read().expect("server zone")
    }

    /// Changes the zone.
    pub fn set(&self, tz: Tz) {
        *self.0.write().expect("server zone") = tz;
    }
}

impl Default for ServerZone {
    fn default() -> ServerZone {
        ServerZone::new(Tz::UTC)
    }
}

/// The zone for a `KOWNIP_SERVER_TIMEZONE` value: the host's when empty or unknown.
pub fn zone_or_host(name: &str) -> Tz {
    if name.trim().is_empty() {
        return host_zone();
    }
    parse_zone(name).unwrap_or_else(|_| host_zone())
}

/// A fixed spread in `0..window` for `id`: the same id gets the same offset on
/// every run, so staggered libraries keep their places across restarts.
pub fn stagger(id: &str, window: Duration) -> Duration {
    if window.0 <= 0 {
        return Duration(0);
    }
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in id.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    Duration((hash % (window.0 as u64)) as i64)
}

/// Whether a library on `schedule` is due now. `last` is when it last
/// scanned, zero when it never has.
pub fn library_due(schedule: &Schedule, id: &str, last: Timestamp, now: Timestamp, tz: Tz) -> bool {
    match schedule {
        Schedule::Manual => false,
        Schedule::Every(every) => {
            if last.is_zero() {
                return true;
            }
            let window = Duration((every.0 / 10).min(STAGGER_MAX.0));
            now.0 >= last.add(*every).add(stagger(id, window)).0
        }
        Schedule::Cron(c) => {
            let offset = stagger(id, STAGGER_MAX);
            let Some(slot) = c.slot_at_or_before(now.sub(offset), tz) else {
                return false;
            };
            let start = slot.add(offset);
            start.0 > last.0 && start.0 <= now.0 && now.0 - start.0 <= CRON_GRACE.0 / 1_000_000
        }
    }
}

/// When a library's next scan starts, by the same rule as [`library_due`]. A
/// library that is due now is reported at `now`. `None` for a manual library.
pub fn library_next_run(
    schedule: &Schedule,
    id: &str,
    last: Timestamp,
    now: Timestamp,
    tz: Tz,
) -> Option<Timestamp> {
    match schedule {
        Schedule::Manual => None,
        Schedule::Every(every) => {
            if last.is_zero() {
                return Some(now);
            }
            let window = Duration((every.0 / 10).min(STAGGER_MAX.0));
            let due = last.add(*every).add(stagger(id, window));
            Some(if due.0 < now.0 { now } else { due })
        }
        Schedule::Cron(c) => {
            let offset = stagger(id, STAGGER_MAX);
            let from = Timestamp(last.0.max(now.0)).sub(offset);
            c.next_after(from, tz).map(|slot| slot.add(offset))
        }
    }
}

#[cfg(test)]
mod tests;

/// A schedule that can change while a timer waits on it. The timer asks
/// [`Live::next`] for its next run and listens on [`Live::changed`]; a new
/// schedule or time zone wakes it to plan again, without a run.
pub struct Live {
    schedule: std::sync::Mutex<Schedule>,
    zone: std::sync::Arc<ServerZone>,
    replan: tokio::sync::Notify,
}

impl Live {
    /// A live schedule on `schedule`, in the server time zone `zone`.
    pub fn new(schedule: Schedule, zone: std::sync::Arc<ServerZone>) -> std::sync::Arc<Live> {
        std::sync::Arc::new(Live {
            schedule: std::sync::Mutex::new(schedule),
            zone,
            replan: tokio::sync::Notify::new(),
        })
    }

    /// The schedule now.
    pub fn get(&self) -> Schedule {
        self.schedule.lock().expect("live schedule").clone()
    }

    /// Changes the schedule and wakes the timer to plan again.
    pub fn set(&self, schedule: Schedule) {
        *self.schedule.lock().expect("live schedule") = schedule;
        self.replan.notify_one();
    }

    /// Wakes the timer after the server time zone changed.
    pub fn zone_changed(&self) {
        self.replan.notify_one();
    }

    /// Resolves when the schedule or the time zone changed.
    pub async fn changed(&self) {
        self.replan.notified().await;
    }

    /// The next run after `after`: an interval counts from `after`, a cron
    /// schedule waits for its next time. `None` for a manual schedule.
    pub fn next(&self, after: Timestamp) -> Option<Timestamp> {
        self.get().next_after(after, self.zone.get())
    }

    /// Whether the schedule is an interval (a cron schedule has no start-up pass).
    pub fn is_interval(&self) -> bool {
        matches!(self.get(), Schedule::Every(_))
    }
}

/// A daily span of local time, in minutes after midnight; `start == end`
/// means all day. It may wrap past midnight (`22:00-06:00`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QuietHours {
    pub start_min: u32,
    pub end_min: u32,
}

impl QuietHours {
    /// Parses `HH:MM-HH:MM`. Empty text means no limit (`None`).
    pub fn parse(text: &str) -> Result<Option<QuietHours>, String> {
        let text = text.trim();
        if text.is_empty() {
            return Ok(None);
        }
        let bad = || format!("quiet hours {text:?}: want HH:MM-HH:MM");
        let (a, b) = text.split_once('-').ok_or_else(bad)?;
        let minute = |t: &str| -> Option<u32> {
            let (h, m) = t.trim().split_once(':')?;
            let (h, m): (u32, u32) = (h.parse().ok()?, m.parse().ok()?);
            (h < 24 && m < 60).then_some(h * 60 + m)
        };
        Ok(Some(QuietHours {
            start_min: minute(a).ok_or_else(bad)?,
            end_min: minute(b).ok_or_else(bad)?,
        }))
    }

    /// Whether `minute` (after local midnight) is inside the span.
    pub fn contains(&self, minute: u32) -> bool {
        let (s, e) = (self.start_min, self.end_min);
        match s.cmp(&e) {
            std::cmp::Ordering::Equal => true,
            std::cmp::Ordering::Less => (s..e).contains(&minute),
            std::cmp::Ordering::Greater => minute >= s || minute < e,
        }
    }

    /// The text form, `HH:MM-HH:MM`.
    pub fn text(&self) -> String {
        let f = |m: u32| format!("{:02}:{:02}", m / 60, m % 60);
        format!("{}-{}", f(self.start_min), f(self.end_min))
    }
}
