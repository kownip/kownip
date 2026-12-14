//! The insights' arithmetic over history rows, with no I/O: which viewings are
//! plays of the range, and the counts and rankings the endpoints answer with.
//! Names and titles are looked up by the caller.

use std::collections::{BTreeMap, HashMap, HashSet};

use chrono_tz::Tz;

use moss_platform::timestamp::Timestamp;
use moss_playback::history::logic::{self, Row, MODE_REMUX, MODE_TRANSCODE};

use super::buckets::{self, WEEK_HOURS};

/// What a request narrows the history to.
#[derive(Debug, Clone, Default)]
pub struct Filter {
    /// The start of the range, inclusive.
    pub from: Timestamp,
    /// The end of the range, exclusive.
    pub to: Timestamp,
    /// Only plays and sessions in this library.
    pub library_id: Option<String>,
    /// Only this user's plays and sessions.
    pub user_id: Option<String>,
}

impl Filter {
    /// Whether `row` (a session, or a play's first session) is in the range
    /// and passes the filters.
    pub fn admits(&self, row: &Row) -> bool {
        row.started_at >= self.from
            && row.started_at < self.to
            && self
                .library_id
                .as_ref()
                .is_none_or(|id| *id == row.library_id)
            && self.user_id.as_ref().is_none_or(|id| *id == row.user_id)
    }
}

/// A movie or a show, the unit the title lists count in.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TitleKey {
    /// `movie` or `series`.
    pub kind: &'static str,
    /// The movie or series id.
    pub id: String,
}

/// One play: a viewing that is a play, taken at its first session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Play {
    /// Who played.
    pub user_id: String,
    /// `movie` or `episode`.
    pub owner_kind: String,
    /// The movie or episode id.
    pub owner_id: String,
    /// The series of an episode; empty for a movie.
    pub series_id: String,
    /// The library of the first session.
    pub library_id: String,
    /// The start of the first session.
    pub started_at: Timestamp,
    /// The viewing's watch time.
    pub watch_ms: i64,
    /// Whether the viewing completed.
    pub completed: bool,
    /// Whether the play method (the session with the most watch time) is a
    /// remux.
    pub direct: bool,
}

impl Play {
    /// The movie or show the play counts for; `None` for an episode whose
    /// series is unknown.
    pub fn title(&self) -> Option<TitleKey> {
        if self.owner_kind == "movie" {
            return Some(TitleKey {
                kind: "movie",
                id: self.owner_id.clone(),
            });
        }
        (!self.series_id.is_empty()).then(|| TitleKey {
            kind: "series",
            id: self.series_id.clone(),
        })
    }
}

/// The plays of the range: one per viewing of `rows` that is a play and
/// whose first session `filter` admits, ordered by start.
///
/// Invariants: each viewing gives at most one play; a play's `started_at`
/// is in `[from, to)`; `watch_ms` and `completed` are its viewing's.
pub fn plays(rows: &[Row], filter: &Filter) -> Vec<Play> {
    logic::viewings(rows)
        .into_iter()
        .filter(|viewing| viewing.play && filter.admits(&rows[viewing.first()]))
        .map(|viewing| {
            let first = &rows[viewing.first()];
            Play {
                user_id: first.user_id.clone(),
                owner_kind: first.owner_kind.clone(),
                owner_id: first.owner_id.clone(),
                series_id: first.series_id.clone(),
                library_id: first.library_id.clone(),
                started_at: first.started_at,
                watch_ms: viewing.watch_ms,
                completed: viewing.completed,
                direct: rows[viewing.method].mode == MODE_REMUX,
            }
        })
        .collect()
}

/// The sessions `filter` admits: started in the range, in the library, of
/// the user.
pub fn sessions<'a>(rows: &'a [Row], filter: &Filter) -> Vec<&'a Row> {
    rows.iter().filter(|row| filter.admits(row)).collect()
}

// --- playback ----------------------------------------------------------------

/// One bucket of the playback series.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlaybackPoint {
    /// Plays of movies.
    pub movie_plays: i64,
    /// Plays of episodes.
    pub episode_plays: i64,
    /// Watch time of movie plays.
    pub movie_watch_ms: i64,
    /// Watch time of episode plays.
    pub episode_watch_ms: i64,
    /// Plays whose method is a remux.
    pub direct_plays: i64,
    /// Plays whose method is a transcode.
    pub transcode_plays: i64,
    /// Watch time of direct plays.
    pub direct_watch_ms: i64,
    /// Watch time of transcoded plays.
    pub transcode_watch_ms: i64,
    /// Distinct users with a play in the bucket.
    pub people: i64,
}

/// The plays per bucket of `starts`.
///
/// Invariants: one point per start; each play of `[from, to)` counts in
/// exactly one point; the sum of `movie_plays + episode_plays` over the
/// points is the number of plays, as is the sum of
/// `direct_plays + transcode_plays`.
pub fn playback_series(
    plays: &[Play],
    starts: &[Timestamp],
    from: Timestamp,
    to: Timestamp,
) -> Vec<PlaybackPoint> {
    let mut points = vec![PlaybackPoint::default(); starts.len()];
    let mut people: Vec<HashSet<&str>> = vec![HashSet::new(); starts.len()];
    for play in plays {
        let Some(i) = buckets::index(starts, from, to, play.started_at) else {
            continue;
        };
        let point = &mut points[i];
        if play.owner_kind == "movie" {
            point.movie_plays += 1;
            point.movie_watch_ms += play.watch_ms;
        } else {
            point.episode_plays += 1;
            point.episode_watch_ms += play.watch_ms;
        }
        if play.direct {
            point.direct_plays += 1;
            point.direct_watch_ms += play.watch_ms;
        } else {
            point.transcode_plays += 1;
            point.transcode_watch_ms += play.watch_ms;
        }
        people[i].insert(play.user_id.as_str());
    }
    for (point, people) in points.iter_mut().zip(people) {
        point.people = people.len() as i64;
    }
    points
}

/// Plays by the hour of the week their first session started in `tz`.
///
/// Invariant: [`WEEK_HOURS`] entries summing to the number of plays.
pub fn hours(plays: &[Play], tz: Tz) -> Vec<i64> {
    let mut out = vec![0; WEEK_HOURS];
    for play in plays {
        out[buckets::hour_of_week(play.started_at, tz)] += 1;
    }
    out
}

// --- titles --------------------------------------------------------------------

/// What the title lists count for one movie, show or library.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Stat {
    /// Plays.
    pub plays: i64,
    /// Watch time of the plays.
    pub watch_ms: i64,
    /// Distinct users with a play.
    pub viewers: i64,
    /// Plays that completed.
    pub completed: i64,
}

/// How the top lists are ranked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sort {
    /// Most plays first.
    Plays,
    /// Most watch time first.
    Watch,
    /// Most viewers first.
    Viewers,
}

impl Sort {
    /// Reads the wire name.
    pub fn parse(text: &str) -> Option<Sort> {
        match text {
            "plays" => Some(Sort::Plays),
            "watch" => Some(Sort::Watch),
            "viewers" => Some(Sort::Viewers),
            _ => None,
        }
    }

    /// The wire name.
    pub fn as_str(self) -> &'static str {
        match self {
            Sort::Plays => "plays",
            Sort::Watch => "watch",
            Sort::Viewers => "viewers",
        }
    }

    /// The ranking key of `stat`, largest first: the chosen count, then the
    /// others.
    fn key(self, stat: &Stat) -> (i64, i64, i64) {
        match self {
            Sort::Plays => (stat.plays, stat.watch_ms, stat.viewers),
            Sort::Watch => (stat.watch_ms, stat.plays, stat.viewers),
            Sort::Viewers => (stat.viewers, stat.plays, stat.watch_ms),
        }
    }
}

/// Adds the plays up per key; `key` returning `None` leaves a play out.
///
/// Invariant: each counted play adds 1 to `plays` of exactly one key.
pub fn stats<K: Ord + Clone>(
    plays: &[Play],
    key: impl Fn(&Play) -> Option<K>,
) -> BTreeMap<K, Stat> {
    let mut out: BTreeMap<K, Stat> = BTreeMap::new();
    let mut viewers: BTreeMap<K, HashSet<&str>> = BTreeMap::new();
    for play in plays {
        let Some(k) = key(play) else {
            continue;
        };
        let stat = out.entry(k.clone()).or_default();
        stat.plays += 1;
        stat.watch_ms += play.watch_ms;
        stat.completed += i64::from(play.completed);
        viewers.entry(k).or_default().insert(play.user_id.as_str());
    }
    for (k, users) in viewers {
        if let Some(stat) = out.get_mut(&k) {
            stat.viewers = users.len() as i64;
        }
    }
    out
}

/// The entries ranked by `sort`, largest first, ties by key.
pub fn ranked<K: Ord + Clone>(stats: &BTreeMap<K, Stat>, sort: Sort) -> Vec<(K, Stat)> {
    let mut out: Vec<(K, Stat)> = stats.iter().map(|(k, s)| (k.clone(), s.clone())).collect();
    out.sort_by(|(ka, a), (kb, b)| sort.key(b).cmp(&sort.key(a)).then_with(|| ka.cmp(kb)));
    out
}

/// The titles with at least `min_plays` plays, the largest share of plays
/// that did not complete first, then the most plays, ties by key.
pub fn unfinished<K: Ord + Clone>(stats: &BTreeMap<K, Stat>, min_plays: i64) -> Vec<(K, Stat)> {
    let mut out: Vec<(K, Stat)> = stats
        .iter()
        .filter(|(_, s)| s.plays >= min_plays)
        .map(|(k, s)| (k.clone(), s.clone()))
        .collect();
    // a's share is larger than b's when (a.plays - a.completed) * b.plays >
    // (b.plays - b.completed) * a.plays: compared without division.
    out.sort_by(|(ka, a), (kb, b)| {
        let left = (b.plays - b.completed) * a.plays;
        let right = (a.plays - a.completed) * b.plays;
        left.cmp(&right)
            .then_with(|| b.plays.cmp(&a.plays))
            .then_with(|| ka.cmp(kb))
    });
    out
}

// --- library -------------------------------------------------------------------

/// How many `at` fall in each bucket of `starts`, and the sum of `weight`.
///
/// Invariant: one entry per start.
pub fn per_bucket(
    items: impl IntoIterator<Item = (Timestamp, i64)>,
    starts: &[Timestamp],
    from: Timestamp,
    to: Timestamp,
) -> Vec<(i64, i64)> {
    let mut out = vec![(0, 0); starts.len()];
    for (at, weight) in items {
        if let Some(i) = buckets::index(starts, from, to, at) {
            out[i].0 += 1;
            out[i].1 += weight;
        }
    }
    out
}

/// For the titles added in the range (key and added time): how many have a
/// play that started at or after they were added, and the median time from
/// added to that first play (`None` when none has).
///
/// Invariant: the count is at most `added.len()`; every delay is ≥ 0.
pub fn first_plays(added: &[(TitleKey, Timestamp)], plays: &[Play]) -> (i64, Option<i64>) {
    let mut starts: HashMap<TitleKey, Vec<Timestamp>> = HashMap::new();
    for play in plays {
        if let Some(key) = play.title() {
            starts.entry(key).or_default().push(play.started_at);
        }
    }
    let mut delays: Vec<i64> = Vec::new();
    for (key, added_at) in added {
        let first = starts
            .get(key)
            .and_then(|starts| starts.iter().filter(|at| *at >= added_at).min());
        if let Some(at) = first {
            delays.push(at.0 - added_at.0);
        }
    }
    (delays.len() as i64, median(&mut delays))
}

/// The median, the lower-middle mean for an even count; `None` when empty.
pub fn median(values: &mut [i64]) -> Option<i64> {
    if values.is_empty() {
        return None;
    }
    values.sort_unstable();
    let n = values.len();
    Some(if n % 2 == 1 {
        values[n / 2]
    } else {
        (values[n / 2 - 1] + values[n / 2]) / 2
    })
}

/// Counts per label, most first, ties by label, at most `limit`.
pub fn counted(counts: HashMap<String, i64>, limit: usize) -> Vec<(String, i64)> {
    let mut out: Vec<(String, i64)> = counts.into_iter().collect();
    out.sort_by(|(na, a), (nb, b)| b.cmp(a).then_with(|| na.cmp(nb)));
    out.truncate(limit);
    out
}

// --- devices -------------------------------------------------------------------

/// The label of a session with no client name.
pub const UNKNOWN_CLIENT: &str = "Unknown client";
/// The label of an unknown codec or transcode reason.
pub const UNKNOWN: &str = "Unknown";

/// The resolution labels, in the order the answer lists them.
pub const RESOLUTIONS: [&str; 5] = ["2160p", "1080p", "720p", "SD", "Unknown"];

/// The class of a source picture. A side about the class's own size counts
/// (a 3840×1600 scope picture is 2160p, a 1440×1080 one is 1080p); 0 on both
/// sides is `Unknown`.
pub fn resolution(width: i64, height: i64) -> &'static str {
    if width <= 0 && height <= 0 {
        "Unknown"
    } else if width >= 3200 || height >= 1800 {
        "2160p"
    } else if width >= 1600 || height >= 900 {
        "1080p"
    } else if width >= 1000 || height >= 600 {
        "720p"
    } else {
        "SD"
    }
}

/// Sessions and transcodes per label.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Split {
    /// Sessions.
    pub sessions: i64,
    /// Of those, transcodes.
    pub transcode: i64,
    /// The latest last request.
    pub last_seen_at: Timestamp,
}

/// Sessions per label of `label`.
pub fn split<'a>(
    sessions: &[&'a Row],
    label: impl Fn(&'a Row) -> String,
) -> HashMap<String, Split> {
    let mut out: HashMap<String, Split> = HashMap::new();
    for row in sessions {
        let entry = out.entry(label(row)).or_default();
        entry.sessions += 1;
        entry.transcode += i64::from(row.mode == MODE_TRANSCODE);
        entry.last_seen_at = entry.last_seen_at.max(row.last_seen_at);
    }
    out
}

/// The entries of `split`, most sessions first, ties by label, at most
/// `limit`.
pub fn by_sessions(split: HashMap<String, Split>, limit: usize) -> Vec<(String, Split)> {
    let mut out: Vec<(String, Split)> = split.into_iter().collect();
    out.sort_by(|(na, a), (nb, b)| b.sessions.cmp(&a.sessions).then_with(|| na.cmp(nb)));
    out.truncate(limit);
    out
}

/// Whether a session ended without media bytes: closed, and no byte sent.
pub fn failed_start(row: &Row) -> bool {
    row.ended_at.is_some() && row.bytes == 0
}

#[cfg(test)]
mod tests;
