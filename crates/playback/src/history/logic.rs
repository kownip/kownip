//! The playback history rules, with no I/O: what the recorder does with a
//! session on each pass, the values a closed row gets, and how the insights
//! group sessions into viewings and plays. The terms are the ones the
//! `InsightsRange` schema of `api/openapi.yaml` defines.
//!
//! Everything here is a function of its arguments, so each rule can be checked
//! on its own. The invariants each function keeps are in its doc comment.

use moss_platform::timestamp::Timestamp;

use crate::sessions::Liveness;

/// A session that starts more than this long after the previous session of
/// the same user and title was last seen starts a new viewing.
pub const VIEWING_GAP_MS: i64 = 24 * 60 * 60 * 1000;
/// A viewing with at least this much watch time is a play, completed or not.
pub const PLAY_MIN_WATCH_MS: i64 = 30_000;
/// A session whose end position is at or past this share of the duration
/// completed.
pub const COMPLETE_PERCENT: i64 = 90;
/// The mode of a session that sends the file as it is (direct play).
pub const MODE_DIRECT: &str = "direct";
/// The mode of a session that copies the streams into a new container
/// (direct stream).
pub const MODE_REMUX: &str = "remux";
/// The mode of a session that re-encodes.
pub const MODE_TRANSCODE: &str = "transcode";

/// The player said stop.
pub const REASON_STOPPED: &str = "stopped";
/// No request for the drop gap.
pub const REASON_IDLE: &str = "idle";
/// The signed link expired.
pub const REASON_EXPIRED: &str = "expired";
/// The same user opened the same title on the same client again.
pub const REASON_REPLACED: &str = "replaced";
/// The next start closed the row after a crash.
pub const REASON_CRASHED: &str = "crashed";

/// One playback history row: one playback session.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Row {
    /// The playback session id.
    pub session_id: String,
    /// Who played.
    pub user_id: String,
    /// `movie` or `episode`.
    pub owner_kind: String,
    /// The movie or episode id.
    pub owner_id: String,
    /// The series of an episode; empty for a movie.
    pub series_id: String,
    /// The library the file belongs to.
    pub library_id: String,
    /// The file played.
    pub file_id: String,
    /// The client's name; empty when it sent none.
    pub client_name: String,
    /// [`MODE_DIRECT`], [`MODE_REMUX`] or [`MODE_TRANSCODE`].
    pub mode: String,
    /// Why it transcodes; empty for a remux.
    pub transcode_reason: String,
    /// The source video codec; empty when unknown.
    pub video_codec: String,
    /// The source picture width; 0 when unknown.
    pub video_width: i64,
    /// The source picture height; 0 when unknown.
    pub video_height: i64,
    /// The title's duration; 0 when unknown.
    pub duration_ms: i64,
    /// When the session opened.
    pub started_at: Timestamp,
    /// The last request of the session.
    pub last_seen_at: Timestamp,
    /// Set while the row is closed: equal to `last_seen_at`.
    pub ended_at: Option<Timestamp>,
    /// The saved position when the session opened (see [`start_position`]).
    pub start_position_ms: i64,
    /// The position at the close (see [`close`]); the start position while
    /// the row was never closed.
    pub end_position_ms: i64,
    /// See [`watch_ms`]; 0 until the first close.
    pub watch_ms: i64,
    /// See [`completed`]; false until the first close.
    pub completed: bool,
    /// The media bytes sent to the session.
    pub bytes: i64,
    /// Why the row closed (see [`end_reason`]); empty while it is open.
    pub end_reason: String,
    /// `direct_play`, `direct_stream` or `transcode`.
    pub play_method: String,
    /// The client's version; empty when it sent none.
    pub client_version: String,
    /// The client's address; empty when unknown.
    pub client_ip: String,
    /// Whether the address is outside the server's local networks.
    pub remote: bool,
    /// `hardware` or `software` for a video transcode; empty otherwise.
    pub encoder_kind: String,
    /// The video encoder; empty when the video is not re-encoded.
    pub encoder: String,
    /// Whether an HDR source is mapped down to SDR.
    pub tone_mapped: bool,
    /// `none`, `burned`, `stream` or `file`.
    pub subtitle_delivery: String,
    /// The format of the burned subtitle track; empty unless burned.
    pub burned_subtitle_format: String,
    /// The video codec the player receives.
    pub out_video_codec: String,
    /// The delivered picture width; 0 when unknown.
    pub out_width: i64,
    /// The delivered picture height; 0 when unknown.
    pub out_height: i64,
    /// The language of the audio track played.
    pub audio_language: String,
    /// `copy` or `convert`; empty without an audio track.
    pub audio_action: String,
    /// The delivered channel count; 0 when unknown.
    pub audio_channels: i64,
    /// The saved position the session opened over, which ends an earlier
    /// session of the same title (see [`end_reading`]); `None` when there was
    /// none.
    pub start_reading: Option<Reading>,
}

/// One read of a user's `watch_progress` row for a title.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Reading {
    /// The saved position.
    pub position_ms: i64,
    /// The duration the player saved with it.
    pub duration_ms: i64,
    /// Whether the title counts as watched.
    pub watched: bool,
    /// When the row was last written.
    pub updated_at: Timestamp,
}

// --- one session's row ---------------------------------------------------

/// The start position of a session from the progress row read when it
/// opened: the saved position, or 0 when there is none or the title is
/// watched (a watched title starts over).
///
/// Invariant: the result is ≥ 0.
pub fn start_position(reading: Option<&Reading>) -> i64 {
    match reading {
        Some(reading) if !reading.watched => reading.position_ms.max(0),
        _ => 0,
    }
}

/// How far the position moved forward, capped at the session's wall-clock
/// time (`last_seen_at - started_at`); 0 when it did not move forward.
///
/// Invariants: `0 ≤ watch_ms ≤ max(0, last_seen_at - started_at)` and
/// `watch_ms ≤ max(0, end - start)`.
pub fn watch_ms(
    start_position_ms: i64,
    end_position_ms: i64,
    started_at: Timestamp,
    last_seen_at: Timestamp,
) -> i64 {
    let moved = end_position_ms.saturating_sub(start_position_ms).max(0);
    let wall = last_seen_at.0.saturating_sub(started_at.0).max(0);
    moved.min(wall)
}

/// Whether a session completed, from the progress row at its end (`end`, as
/// [`end_reading`] chose it): the title was marked watched while the session
/// was open, or the end position is at or past [`COMPLETE_PERCENT`] of the
/// duration. The session's own duration is used, the saved one when the
/// session's is unknown.
///
/// Invariants: no end reading → false. A duration of 0 on both sides never
/// completes by position.
pub fn completed(duration_ms: i64, end: Option<&Reading>) -> bool {
    let Some(end) = end else {
        return false;
    };
    if end.watched {
        return true;
    }
    let duration = if duration_ms > 0 {
        duration_ms
    } else {
        end.duration_ms
    };
    duration > 0 && end.position_ms.saturating_mul(100) >= duration.saturating_mul(COMPLETE_PERCENT)
}

/// The progress row that tells where a session ended.
///
/// `later_start` is the reading taken when the next session of the same user
/// and title opened, if one opened after this one: from then on the row
/// follows that session, so its start reading is this session's end (`None`
/// inside means there was no row then). Without one, `current` (the row read
/// now) is used.
///
/// A reading written before the session opened is not the session's: the
/// session saved nothing, and the result is `None`.
///
/// Invariant: a returned reading has `updated_at ≥ started_at`.
pub fn end_reading(
    started_at: Timestamp,
    later_start: Option<Option<Reading>>,
    current: Option<Reading>,
) -> Option<Reading> {
    let reading = match later_start {
        Some(start) => start,
        None => current,
    }?;
    (reading.updated_at >= started_at).then_some(reading)
}

/// The row closed with the end reading `end` (from [`end_reading`]) for
/// `reason` (from [`end_reason`]): `ended_at` is the last request or progress
/// save (see [`measure`]), the end position is the reading's (the start
/// position when there is none), and watch time and completion follow.
///
/// Invariants: `ended_at == Some(last_seen_at)`; `ended_at ≥ started_at` when
/// `last_seen_at ≥ started_at`; `0 ≤ watch_ms ≤ last_seen_at - started_at`;
/// `end_reason == reason`; every other field but `end_position_ms` is
/// unchanged.
pub fn close(row: &Row, end: Option<&Reading>, reason: &str) -> Row {
    let mut closed = measure(row, end);
    closed.ended_at = Some(closed.last_seen_at);
    closed.end_reason = reason.to_string();
    closed
}

/// Why a row closes on this pass. `seen` is what the registry said (`None`:
/// it no longer holds the session), `left_open` whether a crash left the row
/// open, and `replaced` whether a later session of the same user, title and
/// client opened.
///
/// In this order: the player stopped it; a crash left it; a later session
/// replaced it; no request for the drop gap (idle); otherwise its link
/// expired.
///
/// Invariant: the result is one of the five `REASON_*` values.
pub fn end_reason(seen: Option<&Seen>, left_open: bool, replaced: bool) -> &'static str {
    if seen.is_some_and(|seen| seen.stopped) {
        return REASON_STOPPED;
    }
    if left_open {
        return REASON_CRASHED;
    }
    if replaced {
        return REASON_REPLACED;
    }
    match seen.map(|seen| seen.liveness) {
        Some(Liveness::Dropped) => REASON_IDLE,
        _ => REASON_EXPIRED,
    }
}

/// The row with its end values so far, from the reading `end` (as
/// [`end_reading`] chose it): the end position (the start position when there
/// is none), the watch time and completion. An open row stays open, so a
/// session that is still playing already counts its watch time.
///
/// A player reads media ahead (all of a short film in its first second), so
/// the last media request can come long before the last moment played. The
/// player's progress save is activity too: `last_seen_at` moves up to the
/// reading's time when that is later.
///
/// Invariants: `ended_at` is unchanged; `last_seen_at` never decreases;
/// `0 ≤ watch_ms ≤ last_seen_at - started_at`; every other field but
/// `end_position_ms` is unchanged.
pub fn measure(row: &Row, end: Option<&Reading>) -> Row {
    let mut next = row.clone();
    if let Some(end) = end {
        next.last_seen_at = next.last_seen_at.max(end.updated_at);
    }
    next.end_position_ms = end.map_or(row.start_position_ms, |end| end.position_ms);
    next.watch_ms = watch_ms(
        next.start_position_ms,
        next.end_position_ms,
        next.started_at,
        next.last_seen_at,
    );
    next.completed = completed(row.duration_ms, end);
    next
}

/// A closed row that takes a progress save made after it closed: when the
/// end reading is not older than the row's last request or save, the row
/// closes again with it (same reason), and otherwise the row is unchanged.
/// A reading of the same time can still hold a later position (times are
/// milliseconds), so it counts. The player
/// plays from its buffer for minutes with no media request, so its last saves
/// come after the row closed.
///
/// Invariants: an unchanged or changed row stays closed with
/// `ended_at == Some(last_seen_at)`; `last_seen_at` and `ended_at` never
/// decrease; `0 ≤ watch_ms ≤ last_seen_at - started_at`; the reason is kept.
pub fn refresh(row: &Row, end: Option<&Reading>) -> Row {
    match end {
        Some(end) if row.ended_at.is_some() && end.updated_at >= row.last_seen_at => {
            close(row, Some(end), &row.end_reason)
        }
        _ => row.clone(),
    }
}

/// What the session registry said about a session on one pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Seen {
    /// The last request.
    pub last_seen_at: Timestamp,
    /// The media bytes sent so far.
    pub bytes: i64,
    /// Listed, dropped, expired or over.
    pub liveness: Liveness,
    /// Whether the player stopped the session.
    pub stopped: bool,
}

/// What the recorder does with a tracked row on one pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Nothing changed.
    Keep,
    /// The open row takes the newer request time and bytes, and its end
    /// values so far (see [`measure`]).
    Update,
    /// The row closes (again, when requests came after an earlier close and
    /// the session went quiet before the pass saw it live).
    Close,
    /// The closed row opens again: a request came after the close.
    Reopen,
    /// The closed row is read again: a progress save after the close moves
    /// its end values (the player plays from its buffer with no request).
    Refresh,
    /// The row is closed and final; the recorder stops tracking it.
    Forget,
}

/// The step for `row` given what the registry reports (`None`: the registry
/// no longer holds the session, which happens only after the pass that read it
/// as [`Liveness::Over`]).
///
/// | row    | registry                        | step    |
/// |--------|---------------------------------|---------|
/// | open   | live, newer request or bytes    | Update  |
/// | open   | live, nothing new               | Keep    |
/// | open   | dropped, expired, over or gone  | Close   |
/// | closed | live                            | Reopen  |
/// | closed | dropped, expired or over, newer | Close   |
/// | closed | dropped, expired or over        | Refresh |
/// | closed | gone                            | Forget  |
///
/// Invariants: an open row is never forgotten (it closes first); a closed
/// row is forgotten only when the registry no longer holds its session (no
/// request can reach it, and a pass read its final counts and progress after
/// the grace ended) and nothing changed since its close, so the stored row is
/// final.
pub fn step(row: &Row, seen: Option<&Seen>) -> Step {
    let open = row.ended_at.is_none();
    let newer =
        seen.is_some_and(|seen| seen.last_seen_at > row.last_seen_at || seen.bytes > row.bytes);
    let liveness = seen.map_or(Liveness::Over, |seen| seen.liveness);
    match (open, liveness) {
        (true, Liveness::Live) if newer => Step::Update,
        (true, Liveness::Live) => Step::Keep,
        (true, _) => Step::Close,
        (false, Liveness::Live) => Step::Reopen,
        (false, _) if seen.is_none() => Step::Forget,
        (false, _) if newer => Step::Close,
        (false, _) => Step::Refresh,
    }
}

/// The row with what the registry reported taken in: the later request time
/// and the larger byte count, and for [`Step::Reopen`] no `ended_at` and no
/// `end_reason`. The close values of [`Step::Close`] come from [`close`]
/// afterwards.
///
/// Invariants: `last_seen_at` and `bytes` never decrease; `started_at` is
/// unchanged, so `last_seen_at ≥ started_at` holds when it held before; an
/// open row has no `end_reason`.
pub fn advance(row: &Row, seen: Option<&Seen>, step: Step) -> Row {
    let mut next = row.clone();
    if let Some(seen) = seen {
        next.last_seen_at = next.last_seen_at.max(seen.last_seen_at);
        next.bytes = next.bytes.max(seen.bytes);
    }
    if step == Step::Reopen {
        next.ended_at = None;
        next.end_reason = String::new();
    }
    next
}

// --- viewings and plays ----------------------------------------------------

/// Sessions of one user on one title that follow each other, as indices into
/// the rows [`viewings`] was given, oldest first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Viewing {
    /// The sessions, by start time; never empty.
    pub sessions: Vec<usize>,
    /// The sum of the sessions' watch time.
    pub watch_ms: i64,
    /// Whether one of the sessions completed.
    pub completed: bool,
    /// Whether the viewing is a play (see [`is_play`]).
    pub play: bool,
    /// The session whose mode is the play method: the one with the most
    /// watch time, the earliest on a tie.
    pub method: usize,
}

impl Viewing {
    /// The first session: a play counts in its bucket and its library.
    pub fn first(&self) -> usize {
        self.sessions[0]
    }
}

/// Whether `next` starts a new viewing after `previous`, the session of the
/// same user and title that started just before it: it starts more than
/// [`VIEWING_GAP_MS`] after `previous` was last seen, or `previous` completed.
pub fn starts_new_viewing(previous: &Row, next: &Row) -> bool {
    previous.completed || next.started_at.0 - previous.last_seen_at.0 > VIEWING_GAP_MS
}

/// Whether a viewing is a play: it completed or has at least
/// [`PLAY_MIN_WATCH_MS`] of watch time.
pub fn is_play(watch_ms: i64, completed: bool) -> bool {
    completed || watch_ms >= PLAY_MIN_WATCH_MS
}

/// Groups `rows` into viewings, ordered by the start of their first session
/// (then its session id).
///
/// Invariants: every index of `rows` is in exactly one viewing; the sessions
/// of a viewing share user, owner kind and owner id and are ordered by
/// `(started_at, session_id)`; a session is the first of its viewing exactly
/// when no session of the same user and title started before it, or
/// [`starts_new_viewing`] holds against the one just before it; `watch_ms`
/// is the sum and `completed` the any of its sessions'.
pub fn viewings(rows: &[Row]) -> Vec<Viewing> {
    let mut order: Vec<usize> = (0..rows.len()).collect();
    let key = |i: &usize| {
        let row = &rows[*i];
        (
            row.user_id.as_str(),
            row.owner_kind.as_str(),
            row.owner_id.as_str(),
            row.started_at,
            row.session_id.as_str(),
        )
    };
    order.sort_by(|a, b| key(a).cmp(&key(b)));

    let mut out: Vec<Viewing> = Vec::new();
    let mut previous: Option<usize> = None;
    for index in order {
        let row = &rows[index];
        let joins = previous.is_some_and(|p| {
            let prev = &rows[p];
            prev.user_id == row.user_id
                && prev.owner_kind == row.owner_kind
                && prev.owner_id == row.owner_id
                && !starts_new_viewing(prev, row)
        });
        match out.last_mut() {
            Some(viewing) if joins => viewing.sessions.push(index),
            _ => out.push(Viewing {
                sessions: vec![index],
                watch_ms: 0,
                completed: false,
                play: false,
                method: index,
            }),
        }
        previous = Some(index);
    }
    for viewing in &mut out {
        viewing.watch_ms = viewing.sessions.iter().map(|i| rows[*i].watch_ms).sum();
        viewing.completed = viewing.sessions.iter().any(|i| rows[*i].completed);
        viewing.play = is_play(viewing.watch_ms, viewing.completed);
        let mut method = viewing.sessions[0];
        for i in &viewing.sessions {
            if rows[*i].watch_ms > rows[method].watch_ms {
                method = *i;
            }
        }
        viewing.method = method;
    }
    out.sort_by(|a, b| {
        let (a, b) = (&rows[a.first()], &rows[b.first()]);
        (a.started_at, a.session_id.as_str()).cmp(&(b.started_at, b.session_id.as_str()))
    });
    out
}

#[cfg(test)]
mod tests;
