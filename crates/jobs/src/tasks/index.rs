//! The dispatcher's index: an entry per pending task, in one of three states
//! (eligible now, waiting for its `run_after`, held by a paused job). Port of
//! `internal/platform/tasks/index.go`, with the ordering preserved and the
//! three cross-referenced heaps replaced by a scan.
//!
//! Go keeps each lane-set bucket as a heap pair plus a wait heap so a pick is
//! O(log n); this port compares the ready entries directly, which is O(n) per
//! pick and the same order (priority, boost, age, id). moss's queues are tens
//! of tasks, so the scan is not worth a second index. Aging is computed at each
//! pick instead of being baked into a heap: a comparison never reads the clock
//! either way, because the caller passes `now`.

use std::sync::Arc;

use moss_platform::timestamp::{Duration, Timestamp};

use super::{PendingTask, Priority};

/// Where an entry is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Loc {
    /// Not in the index.
    #[default]
    None,
    /// Eligible to run now.
    Ready,
    /// Waiting for its `run_after`.
    Waiting,
    /// Held by a paused job.
    Held,
}

/// One pending task as the index holds it.
#[derive(Debug, Clone)]
pub struct Entry {
    /// The task.
    pub pending: PendingTask,
    /// The kind's lanes, `workers` first.
    pub lanes: Vec<String>,
    /// Where it is.
    pub loc: Loc,
    /// When the task became eligible: created, `run_after`, or the last resume
    /// of its job. Aging counts from it.
    pub since: Timestamp,
    /// Set when a background entry has waited past the threshold; it then
    /// orders as normal.
    pub aged: bool,
}

/// The index. Not safe for concurrent use: the scheduler's lock guards it.
pub struct Index {
    by_id: std::collections::BTreeMap<String, Entry>,
    paused: std::collections::BTreeSet<String>,
    age_after: Arc<dyn Fn() -> Duration + Send + Sync>,
}

impl Index {
    /// An empty index whose aging threshold comes from `age_after`.
    pub fn new(age_after: Arc<dyn Fn() -> Duration + Send + Sync>) -> Index {
        Index {
            by_id: std::collections::BTreeMap::new(),
            paused: std::collections::BTreeSet::new(),
            age_after,
        }
    }

    /// How many entries the index holds.
    pub fn len(&self) -> usize {
        self.by_id.len()
    }

    /// Whether the index is empty.
    pub fn is_empty(&self) -> bool {
        self.by_id.is_empty()
    }

    /// The entry for a task.
    pub fn get(&self, id: &str) -> Option<&Entry> {
        self.by_id.get(id)
    }

    /// Every entry.
    pub fn entries(&self) -> impl Iterator<Item = &Entry> {
        self.by_id.values()
    }

    /// Whether a job is paused.
    pub fn is_paused(&self, job_id: &str) -> bool {
        !job_id.is_empty() && self.paused.contains(job_id)
    }

    /// The priority an entry is ordered by now: an aged background entry
    /// counts as normal.
    pub fn effective(&self, e: &Entry) -> Priority {
        let aged = e.aged || self.aged_by(e.since, self.now_for(e));
        if e.pending.priority == Priority::Background && aged {
            Priority::Normal
        } else {
            e.pending.priority
        }
    }

    /// The priority an entry is ordered by at `now`.
    pub fn effective_at(&self, e: &Entry, now: Timestamp) -> Priority {
        let aged = e.aged
            || (e.pending.priority == Priority::Background
                && now.0 - e.since.0 > (self.age_after)().0 / 1_000_000);
        if e.pending.priority == Priority::Background && aged {
            Priority::Normal
        } else {
            e.pending.priority
        }
    }

    fn now_for(&self, e: &Entry) -> Timestamp {
        // Only used by `effective`, which cannot read the clock: an entry's own
        // aging flag is authoritative there.
        if e.aged {
            Timestamp::now()
        } else {
            Timestamp::ZERO
        }
    }

    /// Whether an entry eligible since `since` has waited longer than the
    /// threshold at `now`.
    pub fn aged_by(&self, since: Timestamp, now: Timestamp) -> bool {
        now.0 - since.0 > (self.age_after)().0 / 1_000_000
    }

    /// Inserts a pending task or updates the entry of one already indexed
    /// (dedup moves and promotions).
    pub fn add(&mut self, p: PendingTask, lanes: Vec<String>, now: Timestamp) {
        let mut since = p.created_at;
        if p.run_after.0 > since.0 {
            since = p.run_after;
        }
        let entry = Entry {
            pending: p.clone(),
            lanes,
            loc: Loc::None,
            since,
            aged: false,
        };
        self.place(entry, now);
    }

    fn place(&mut self, mut e: Entry, now: Timestamp) {
        if self.is_paused(&e.pending.job_id) {
            e.loc = Loc::Held;
        } else if e.pending.run_after.0 > now.0 {
            e.loc = Loc::Waiting;
        } else {
            e.loc = Loc::Ready;
            e.aged = e.pending.priority == Priority::Background && self.aged_by(e.since, now);
        }
        self.by_id.insert(e.pending.id.clone(), e);
    }

    /// Drops an entry.
    pub fn remove(&mut self, id: &str) {
        self.by_id.remove(id);
    }

    /// Moves waiting entries whose `run_after` has passed to ready.
    pub fn promote_due(&mut self, now: Timestamp) {
        let due: Vec<String> = self
            .by_id
            .iter()
            .filter(|(_, e)| e.loc == Loc::Waiting && e.pending.run_after.0 <= now.0)
            .map(|(id, _)| id.clone())
            .collect();
        for id in due {
            if let Some(mut e) = self.by_id.remove(&id) {
                e.loc = Loc::None;
                self.place(e, now);
            }
        }
    }

    /// The earliest `run_after` among waiting entries.
    pub fn next_due(&self) -> Option<Timestamp> {
        self.by_id
            .values()
            .filter(|e| e.loc == Loc::Waiting)
            .map(|e| e.pending.run_after)
            .min()
    }

    /// The highest priority among the ready entries of `kinds`.
    pub fn ready_priority(&self, kinds: &[String], now: Timestamp) -> Option<Priority> {
        self.by_id
            .values()
            .filter(|e| e.loc == Loc::Ready && kinds.contains(&e.pending.kind))
            .map(|e| self.effective_at(e, now))
            .max()
    }

    /// Removes and returns the best ready entry whose lanes have room, or
    /// `None`. `held` gives the highest priority at which a kind may not
    /// start now (see [`super::Kind::after`]). An entry named in `first` that is ready and has room goes before
    /// any other: it is the preemptor a freed slot was made for.
    pub fn pick<F>(
        &mut self,
        now: Timestamp,
        first: &[String],
        held: &std::collections::BTreeMap<String, Priority>,
        room: F,
    ) -> Option<PendingTask>
    where
        F: Fn(&[String]) -> bool,
    {
        self.age(now);
        let can_start = |e: &Entry| {
            e.loc == Loc::Ready
                && room(&e.lanes)
                && held
                    .get(&e.pending.kind)
                    .is_none_or(|held| self.effective_at(e, now) > *held)
        };
        for id in first {
            let Some(e) = self.by_id.get(id) else {
                continue;
            };
            if can_start(e) {
                return self.by_id.remove(id).map(|e| e.pending);
            }
        }
        let mut best: Option<String> = None;
        for (id, e) in &self.by_id {
            if !can_start(e) {
                continue;
            }
            match best.as_ref().and_then(|b| self.by_id.get(b)) {
                Some(current) if !better_at(self, e, Some(current), now) => {}
                _ => best = Some(id.clone()),
            }
        }
        best.and_then(|id| self.by_id.remove(&id))
            .map(|e| e.pending)
    }

    /// Marks background entries past the threshold as aged.
    pub fn age(&mut self, now: Timestamp) {
        let limit = (self.age_after)().0 / 1_000_000;
        for e in self.by_id.values_mut() {
            if e.loc == Loc::Ready
                && !e.aged
                && e.pending.priority == Priority::Background
                && now.0 - e.since.0 > limit
            {
                e.aged = true;
            }
        }
    }

    /// Takes a job's entries out of dispatch until release.
    pub fn hold(&mut self, job_id: &str, now: Timestamp) {
        if job_id.is_empty() {
            return;
        }
        self.paused.insert(job_id.to_string());
        let ids: Vec<String> = self
            .by_id
            .values()
            .filter(|e| e.pending.job_id == job_id && e.loc != Loc::Held)
            .map(|e| e.pending.id.clone())
            .collect();
        for id in ids {
            if let Some(mut e) = self.by_id.remove(&id) {
                e.loc = Loc::None;
                self.place(e, now);
            }
        }
    }

    /// Makes a paused job's entries eligible again.
    pub fn release(&mut self, job_id: &str, now: Timestamp) {
        self.paused.remove(job_id);
        let ids: Vec<String> = self
            .by_id
            .values()
            .filter(|e| e.pending.job_id == job_id && e.loc == Loc::Held)
            .map(|e| e.pending.id.clone())
            .collect();
        for id in ids {
            if let Some(mut e) = self.by_id.remove(&id) {
                e.since = now;
                e.loc = Loc::None;
                self.place(e, now);
            }
        }
    }

    /// Drops every entry of a canceled or failed job.
    pub fn remove_job(&mut self, job_id: &str) {
        if job_id.is_empty() {
            return;
        }
        self.by_id.retain(|_, e| e.pending.job_id != job_id);
        self.paused.remove(job_id);
    }

    /// Raises a job's entries to `p`, clearing their boost like the store, and
    /// returns the entries it raised.
    pub fn raise_job(&mut self, job_id: &str, p: Priority, now: Timestamp) -> Vec<PendingTask> {
        let ids: Vec<String> = self
            .by_id
            .values()
            .filter(|e| e.pending.job_id == job_id && e.pending.priority < p)
            .map(|e| e.pending.id.clone())
            .collect();
        let mut raised = Vec::new();
        for id in ids {
            if let Some(mut e) = self.by_id.remove(&id) {
                e.pending.priority = p;
                e.pending.boost = false;
                e.loc = Loc::None;
                raised.push(e.pending.clone());
                self.place(e, now);
            }
        }
        raised
    }
}

/// Orders entries: effective priority desc, boost desc, created asc, id.
fn better_at(ix: &Index, a: &Entry, b: Option<&Entry>, now: Timestamp) -> bool {
    let Some(b) = b else {
        return true;
    };
    let (pa, pb) = (ix.effective_at(a, now), ix.effective_at(b, now));
    if pa != pb {
        return pa > pb;
    }
    if a.pending.boost != b.pending.boost {
        return a.pending.boost;
    }
    if a.pending.created_at != b.pending.created_at {
        return a.pending.created_at.0 < b.pending.created_at.0;
    }
    a.pending.id < b.pending.id
}
