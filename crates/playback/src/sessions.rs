//! The in-memory registry of open playback sessions: who is watching what, and
//! whether the stream is still being fetched. A session has no stop call. It is
//! idle after a gap with no request, not listed after a longer gap (dropped),
//! and removed when its signed link expires. The delivered bitrate is the bytes
//! served over the last rate window.
//!
//! Every method takes the current time, so the rules can be tested without a
//! clock. The registry is lost on restart, like the activity ring. Port of
//! `internal/playback/sessions`.

use std::collections::HashMap;
use std::sync::Mutex;

use moss_platform::timestamp::{Duration, Timestamp, MILLISECOND};

/// How far back the delivered bitrate looks.
const RATE_WINDOW_MS: i64 = 10_000;

/// How often the registry drops expired sessions. Every reader treats an
/// expired session as absent itself, so the pass is only housekeeping: doing it
/// on every start cost O(open sessions) per playback (profile P5).
const SWEEP_INTERVAL_MS: i64 = 1_000;

/// The media a session plays. Season, episode and year are 0 when they do not
/// apply or are unknown.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Item {
    /// The item id.
    pub id: String,
    /// "movie" or "episode".
    pub kind: String,
    /// The item's title.
    pub title: String,
    /// The series title, for episodes.
    pub series_title: String,
    /// The season number.
    pub season: i64,
    /// The episode number.
    pub episode: i64,
    /// The year.
    pub year: i64,
}

/// The account a session belongs to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct User {
    /// The user id.
    pub id: String,
    /// The display name.
    pub name: String,
}

/// One open playback session.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Session {
    /// The session id, 16 random bytes as hex. [`Registry::start`] makes it the
    /// registry's key, and a listed copy carries it; it is empty on a session a
    /// caller is still filling in.
    pub id: String,
    /// The account.
    pub user: User,
    /// The item being played.
    pub item: Item,
    /// The file being served.
    pub file_id: String,
    /// "remux" or "transcode".
    pub mode: String,
    /// Why the stream transcodes; set for transcodes.
    pub transcode_reason: String,
    /// "hls" or "dash".
    pub protocol: String,
    /// "mpegts", "fmp4" or "webm".
    pub packager: String,
    /// The item's duration, 0 when unknown.
    pub duration_ms: i64,
    /// The source video stream; `None` when unknown.
    pub video: Option<Video>,
    /// The chosen audio stream; `None` when unknown.
    pub audio: Option<Audio>,
    /// What a transcode produces; `None` when unknown or a remux.
    pub output: Option<Output>,
    /// The client's name; empty when it sent none.
    pub client_name: String,
    /// When the session opened.
    pub started_at: Timestamp,
    /// The expiry of the signed link the session was issued with.
    pub expires_at: Timestamp,
    /// The last request that touched the session.
    pub last_seen_at: Timestamp,
    /// The media bytes served to the session so far.
    pub bytes: u64,
    /// The bytes served per second, newest last, for the bitrate.
    window: Vec<ByteSample>,
}

/// The source video stream. Zero fields are unknown.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Video {
    /// The codec name.
    pub codec: String,
    /// The picture width.
    pub width: i64,
    /// The picture height.
    pub height: i64,
}

/// The chosen audio stream. Zero fields are unknown.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Audio {
    /// The codec name.
    pub codec: String,
    /// The channel count.
    pub channels: i64,
    /// The language.
    pub language: String,
}

/// What a transcode produces. Zero fields are unknown.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Output {
    /// The output video codec.
    pub video_codec: String,
    /// The height cap in effect.
    pub max_height: i64,
    /// The bitrate cap in effect.
    pub bitrate_bps: i64,
}

/// The bytes served during one second, which starts at `at`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct ByteSample {
    at: Timestamp,
    bytes: u64,
}

/// A listed session at one instant. `idle` is true once no request has arrived
/// for the idle gap. `bitrate_bps` is the delivered rate over the last rate
/// window; it is `None` while the session is idle.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct View {
    /// The session's fields at that instant.
    pub session: Session,
    /// Whether no request arrived for the idle gap.
    pub idle: bool,
    /// The delivered bits per second, or `None` while idle.
    pub bitrate_bps: Option<i64>,
}

/// Where a session stands at one instant, as [`Registry::states`] reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Liveness {
    /// Listed: a request arrived within the drop gap and the link is valid.
    Live,
    /// Not listed for lack of requests; the next request lists it again.
    Dropped,
    /// The link expired: no request can reach the session again.
    Expired,
}

/// One session's progress for the playback history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct State {
    /// The session id.
    pub id: String,
    /// The last request that touched the session.
    pub last_seen_at: Timestamp,
    /// The media bytes served so far.
    pub bytes: u64,
    /// Whether it is listed, dropped or expired.
    pub liveness: Liveness,
}

/// Holds the sessions. It is safe for concurrent use.
pub struct Registry {
    idle: i64,
    drop: i64,
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    sessions: HashMap<String, Session>,
    /// When the sessions whose link has expired were last dropped.
    last_sweep: Option<Timestamp>,
}

impl Registry {
    /// Builds a registry. A session is idle after `idle` without a request and
    /// is not listed after `drop` without one. Both must be positive.
    pub fn new(idle: Duration, drop: Duration) -> Registry {
        Registry {
            idle: idle.nanos() / MILLISECOND.nanos(),
            drop: drop.nanos() / MILLISECOND.nanos(),
            inner: Mutex::new(Inner::default()),
        }
    }

    /// Opens a session at `now` and returns its id. The caller sets every field
    /// but the id and the times; `last_seen_at` and `started_at` are set here.
    pub fn start(&self, mut session: Session, now: Timestamp) -> String {
        // The registry's key is the id: it is built once, and `snapshot` fills
        // the listed copy from it (profile P5).
        let id = moss_platform::random::hex(16);
        session.started_at = now;
        session.last_seen_at = now;

        let mut inner = self.inner.lock().expect("sessions: lock");
        sweep(&mut inner, now);
        inner.sessions.insert(id.clone(), session);
        id
    }

    /// Records a request for the session at `now`. It reports false when the
    /// session is unknown or its link has expired. A session that was dropped
    /// for lack of requests is listed again by its next request, as long as the
    /// link is still valid.
    pub fn touch(&self, id: &str, now: Timestamp) -> bool {
        let mut inner = self.inner.lock().expect("sessions: lock");
        let Some(session) = inner.sessions.get_mut(id) else {
            return false;
        };
        if now.0 >= session.expires_at.0 {
            return false;
        }
        session.last_seen_at = now;
        true
    }

    /// Adds `n` bytes served at `now` to the session. An unknown id is ignored.
    /// Bytes are kept per second and the samples outside the rate window are
    /// dropped, so the memory per session stays bounded.
    pub fn add_bytes(&self, id: &str, n: u64, now: Timestamp) {
        let mut inner = self.inner.lock().expect("sessions: lock");
        let Some(session) = inner.sessions.get_mut(id) else {
            return;
        };
        session.bytes += n;
        let second = Timestamp(now.0.div_euclid(1000) * 1000);
        match session.window.last_mut() {
            Some(last) if last.at == second => last.bytes += n,
            _ => session.window.push(ByteSample {
                at: second,
                bytes: n,
            }),
        }
        while let Some(first) = session.window.first() {
            if now.0 - first.at.0 >= RATE_WINDOW_MS {
                session.window.remove(0);
            } else {
                break;
            }
        }
    }

    /// Returns the listed sessions at `now`, newest first.
    pub fn snapshot(&self, now: Timestamp) -> Vec<View> {
        let mut inner = self.inner.lock().expect("sessions: lock");
        sweep(&mut inner, now);
        let mut out = Vec::new();
        for (id, session) in &inner.sessions {
            if gone(session, now, self.drop) {
                continue;
            }
            let idle = now.0 - session.last_seen_at.0 >= self.idle;
            // The window is internal; a listed copy must not share it.
            let bitrate_bps = if idle {
                None
            } else {
                Some(rate(&session.window, now))
            };
            let mut listed = session.clone();
            listed.id = id.clone();
            listed.window = Vec::new();
            out.push(View {
                session: listed,
                idle,
                bitrate_bps,
            });
        }
        out.sort_by(|a, b| {
            b.session
                .started_at
                .0
                .cmp(&a.session.started_at.0)
                .then_with(|| a.session.id.cmp(&b.session.id))
        });
        out
    }

    /// Returns every session the registry still holds at `now`, listed or not,
    /// with how far along it is: what the playback history recorder reads. An
    /// expired session may already be gone from the map; a caller treats a
    /// missing id the same as [`Liveness::Expired`].
    pub fn states(&self, now: Timestamp) -> Vec<State> {
        let inner = self.inner.lock().expect("sessions: lock");
        inner
            .sessions
            .iter()
            .map(|(id, session)| State {
                id: id.clone(),
                last_seen_at: session.last_seen_at,
                bytes: session.bytes,
                liveness: if expired(session, now) {
                    Liveness::Expired
                } else if dropped(session, now, self.drop) {
                    Liveness::Dropped
                } else {
                    Liveness::Live
                },
            })
            .collect()
    }

    /// Returns how many sessions are listed at `now` and how many of them
    /// transcode.
    pub fn counts(&self, now: Timestamp) -> (usize, usize) {
        let mut inner = self.inner.lock().expect("sessions: lock");
        sweep(&mut inner, now);
        let mut active = 0;
        let mut transcodes = 0;
        for session in inner.sessions.values() {
            if gone(session, now, self.drop) {
                continue;
            }
            active += 1;
            if session.mode == "transcode" {
                transcodes += 1;
            }
        }
        (active, transcodes)
    }
}

/// The bits per second delivered over the rate window ending at `now`.
fn rate(window: &[ByteSample], now: Timestamp) -> i64 {
    let mut bytes: u64 = 0;
    for sample in window {
        if now.0 - sample.at.0 < RATE_WINDOW_MS {
            bytes += sample.bytes;
        }
    }
    (bytes as f64 * 8.0 / 10.0) as i64
}

/// Whether the session has gone quiet for the drop gap, or its link has
/// expired. Both are answered from the session's own times, so every reader
/// hides a session that [`sweep`] has not dropped yet (profile P5).
fn gone(session: &Session, now: Timestamp, drop: i64) -> bool {
    expired(session, now) || dropped(session, now, drop)
}

/// Whether the session's signed link has expired.
fn expired(session: &Session, now: Timestamp) -> bool {
    now.0 >= session.expires_at.0
}

/// Whether the session has gone quiet for the drop gap.
fn dropped(session: &Session, now: Timestamp, drop: i64) -> bool {
    now.0 - session.last_seen_at.0 >= drop
}

/// Removes the sessions whose link has expired, at most once per
/// [`SWEEP_INTERVAL_MS`].
///
/// Go swept on every start, snapshot and count, which is O(open sessions) on
/// every playback. Every reader hides an expired session itself
/// ([`expired`]), so when the pass runs changes no answer, only the map's size
/// between passes.
fn sweep(inner: &mut Inner, now: Timestamp) {
    let due = match inner.last_sweep {
        None => true,
        Some(last) => now.0 - last.0 >= SWEEP_INTERVAL_MS,
    };
    if !due {
        return;
    }
    inner.last_sweep = Some(now);
    inner.sessions.retain(|_, session| !expired(session, now));
}

#[cfg(test)]
mod tests;
