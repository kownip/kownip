//! The history recorder: writes a row when a session opens, then follows the
//! session registry on a timer. The media requests only touch the registry in
//! memory; the database sees one write per session per pass at most, and only
//! when something changed.
//!
//! The decisions are [`super::logic`]'s; this file holds the reads and writes
//! around them.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use moss_platform::timestamp::{Duration, Timestamp, SECOND};

use super::logic::{self, Reading, Row, Seen, Step};
use super::store::Store;
use crate::progress;
use crate::sessions::Registry;

/// How often the recorder follows the registry. Well under the drop gap, so
/// a row closes within this long of its session going quiet.
pub const INTERVAL: Duration = Duration(30 * SECOND.0);

/// One session the recorder follows.
struct Tracked {
    /// The row as it should be stored.
    row: Row,
    /// The progress row read when the session opened.
    start: Option<Reading>,
    /// Whether `row` differs from the stored row (a write is due).
    dirty: bool,
    /// Moves on every change of `row`, so a write that raced a change does
    /// not clear `dirty`.
    version: u64,
}

/// Writes the playback history. Safe for concurrent use.
pub struct Recorder {
    store: Store,
    registry: Arc<Registry>,
    progress: Arc<progress::Store>,
    tracked: Mutex<HashMap<String, Tracked>>,
    now: Arc<dyn Fn() -> Timestamp + Send + Sync>,
}

impl Recorder {
    /// A recorder over the registry, the history table and the saved
    /// positions.
    pub fn new(store: Store, registry: Arc<Registry>, progress: Arc<progress::Store>) -> Recorder {
        Recorder {
            store,
            registry,
            progress,
            tracked: Mutex::new(HashMap::new()),
            now: Arc::new(Timestamp::now),
        }
    }

    /// Replaces the clock; the tests pin it.
    pub fn with_now(mut self, now: Arc<dyn Fn() -> Timestamp + Send + Sync>) -> Recorder {
        self.now = now;
        self
    }

    /// Records a session that just opened. `row` has every field but the
    /// positions; the start position is the user's saved position now (see
    /// [`logic::start_position`]). A failed write is logged and made good by
    /// the next pass; it never fails the playback start.
    pub async fn opened(&self, mut row: Row) {
        let start = self
            .reading(&row.user_id, &row.owner_kind, &row.owner_id)
            .await;
        row.start_position_ms = logic::start_position(start.as_ref());
        row.end_position_ms = row.start_position_ms;
        row.ended_at = None;
        let dirty = match self.store.save(&row).await {
            Ok(()) => false,
            Err(error) => {
                tracing::warn!(%error, session_id = %row.session_id, "history: record the opened session");
                true
            }
        };
        self.lock().insert(
            row.session_id.clone(),
            Tracked {
                row,
                start,
                dirty,
                version: 0,
            },
        );
    }

    /// One pass: every followed session takes the registry's news (see
    /// [`logic::step`]), the rows that update or close get their end values from the
    /// saved positions, and the changed rows are written.
    pub async fn tick(&self) {
        let now = (self.now)();
        let seen: HashMap<String, Seen> = self
            .registry
            .states(now)
            .into_iter()
            .map(|state| {
                (
                    state.id,
                    Seen {
                        last_seen_at: state.last_seen_at,
                        bytes: i64::try_from(state.bytes).unwrap_or(i64::MAX),
                        liveness: state.liveness,
                    },
                )
            })
            .collect();

        // The decisions, in memory.
        let mut closing: Vec<Closing> = Vec::new();
        {
            let mut tracked = self.lock();
            let mut forget = Vec::new();
            for (id, entry) in tracked.iter_mut() {
                let seen = seen.get(id);
                let step = logic::step(&entry.row, seen);
                match step {
                    Step::Keep => {}
                    Step::Forget => {
                        if !entry.dirty {
                            forget.push(id.clone());
                        }
                    }
                    Step::Reopen => {
                        entry.row = logic::advance(&entry.row, seen, step);
                        entry.dirty = true;
                        entry.version += 1;
                    }
                    Step::Update | Step::Close => {
                        entry.row = logic::advance(&entry.row, seen, step);
                        entry.dirty = true;
                        entry.version += 1;
                        closing.push(Closing {
                            close: step == Step::Close,
                            id: id.clone(),
                            user_id: entry.row.user_id.clone(),
                            owner_kind: entry.row.owner_kind.clone(),
                            owner_id: entry.row.owner_id.clone(),
                            started_at: entry.row.started_at,
                            later_start: None,
                        });
                    }
                }
            }
            for id in forget {
                tracked.remove(&id);
            }
            for close in &mut closing {
                close.later_start = later_start(&tracked, close);
            }
        }

        // The end readings, off the lock.
        let mut ends = Vec::with_capacity(closing.len());
        for close in &closing {
            let current = match close.later_start {
                Some(_) => None,
                None => {
                    self.reading(&close.user_id, &close.owner_kind, &close.owner_id)
                        .await
                }
            };
            ends.push(logic::end_reading(
                close.started_at,
                close.later_start,
                current,
            ));
        }

        // The close values, then the writes.
        let writes: Vec<(String, u64, Row)> = {
            let mut tracked = self.lock();
            for (close, end) in closing.iter().zip(&ends) {
                // Only a pass changes a followed row, so the row is still
                // the one the decision saw.
                if let Some(entry) = tracked.get_mut(&close.id) {
                    entry.row = if close.close {
                        logic::close(&entry.row, end.as_ref())
                    } else {
                        logic::measure(&entry.row, end.as_ref())
                    };
                    entry.version += 1;
                    entry.dirty = true;
                }
            }
            tracked
                .iter()
                .filter(|(_, entry)| entry.dirty)
                .map(|(id, entry)| (id.clone(), entry.version, entry.row.clone()))
                .collect()
        };
        for (id, version, row) in writes {
            match self.store.save(&row).await {
                Ok(()) => {
                    if let Some(entry) = self.lock().get_mut(&id) {
                        if entry.version == version {
                            entry.dirty = false;
                        }
                    }
                }
                Err(error) => {
                    tracing::warn!(%error, session_id = %id, "history: write a session row");
                }
            }
        }
    }

    /// Closes the rows a crash left open: `ended_at` is their last request,
    /// the end values come from the saved positions now. Run once at start,
    /// before any session opens. Returns how many rows it closed.
    pub async fn close_left_open(&self) -> Result<usize, moss_platform::db::Error> {
        let rows = self.store.open_rows().await?;
        for row in &rows {
            let current = self
                .reading(&row.user_id, &row.owner_kind, &row.owner_id)
                .await;
            let end = logic::end_reading(row.started_at, None, current);
            self.store.save(&logic::close(row, end.as_ref())).await?;
        }
        Ok(rows.len())
    }

    /// Runs a pass every [`INTERVAL`] on `background` until it is cancelled,
    /// then one last pass, so a clean shutdown stores the newest request
    /// times and bytes (the open rows are closed at the next start).
    pub fn start(
        self: &Arc<Self>,
        background: &moss_platform::background::Background,
    ) -> tokio::task::JoinHandle<()> {
        let this = Arc::clone(self);
        let token = background.token();
        background.spawn("playback.history", async move {
            let mut timer = tokio::time::interval(INTERVAL.std());
            timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            timer.tick().await;
            loop {
                tokio::select! {
                    _ = token.cancelled() => break,
                    _ = timer.tick() => this.tick().await,
                }
            }
            this.tick().await;
        })
    }

    /// How many sessions the recorder follows; for the tests.
    pub fn tracked(&self) -> usize {
        self.lock().len()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Tracked>> {
        self.tracked.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The user's saved position for a title, `None` when there is none or
    /// it cannot be read (logged).
    async fn reading(&self, user_id: &str, owner_kind: &str, owner_id: &str) -> Option<Reading> {
        match self.progress.get(user_id, owner_kind, owner_id).await {
            Ok(entry) => Some(Reading {
                position_ms: entry.position_ms,
                duration_ms: entry.duration_ms,
                watched: entry.watched,
                updated_at: entry.updated_at,
            }),
            Err(progress::Error::NotFound) => None,
            Err(error) => {
                tracing::warn!(%error, owner_kind, owner_id, "history: read the saved position");
                None
            }
        }
    }
}

/// A row that closes on this pass, and what its end reading needs.
/// A row whose end values are read on this pass: it closes, or (an
/// [`Step::Update`]) it stays open and takes its end values so far.
struct Closing {
    /// Whether the row closes.
    close: bool,
    id: String,
    user_id: String,
    owner_kind: String,
    owner_id: String,
    started_at: Timestamp,
    /// See [`logic::end_reading`].
    later_start: Option<Option<Reading>>,
}

/// The start reading of the earliest followed session of the same user and
/// title that opened after `close`'s.
fn later_start(tracked: &HashMap<String, Tracked>, close: &Closing) -> Option<Option<Reading>> {
    tracked
        .values()
        .filter(|entry| {
            entry.row.user_id == close.user_id
                && entry.row.owner_kind == close.owner_kind
                && entry.row.owner_id == close.owner_id
                && entry.row.started_at > close.started_at
        })
        .min_by_key(|entry| (entry.row.started_at, entry.row.session_id.clone()))
        .map(|entry| entry.start)
}

#[cfg(test)]
mod tests;
