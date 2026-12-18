// Derived from InfiniDysk (MIT), https://github.com/infinidysk/infinidysk crates/nntp/src/downloads.rs at aef7af05. See LICENSES/infinidysk-MIT.txt.
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tokio::sync::oneshot;

use super::metrics::Workload;
use super::Need;

/// Request slots shared by every provider pool of a [`Client`](super::Client). A freed
/// slot goes to the most urgent [`Workload`] that waits (playback, then probes, then the
/// download queue, then health checks), so background work never makes a stream wait
/// behind it; requests already admitted run to completion. Within playback and within
/// probes the oldest request a read waits for ([`Need`]) goes first, then the oldest: a
/// read at a new place does not wait behind what was asked for ahead of an old one. Nobody
/// waits for the download queue and health checks, so each of these goes in the order asked.
///
/// Playback's read-ahead holds only part of a pool's slots ([`Self::set_ahead`]): enough
/// to keep its connections busy, so what is sent and cannot be taken back stays small.
/// While that alone keeps a stream waiting, its lane still blocks less urgent ones.
///
/// One exception keeps health checks from starving behind a long download queue: the
/// queue never holds the last `health_reserve` slots. A queue waiter held back only by
/// that limit does not block health checks, which may then take the slots it leaves.
/// The reserve is part of the total, never added to it.
#[derive(Debug)]
pub(crate) struct Downloads {
    lanes: Mutex<Lanes>,
}

/// What a request asks for.
#[derive(Clone, Debug)]
pub(crate) struct Ask {
    /// The pool it is for, from [`Downloads::join`].
    pub(crate) pool: usize,
    pub(crate) workload: Workload,
    pub(crate) weight: usize,
    pub(crate) need: Need,
}

impl Ask {
    /// Whether it counts as playback's read-ahead.
    fn ahead(&self) -> bool {
        self.workload == Workload::Stream && !self.need.is_now()
    }

    /// Whether older requests of its workload may be passed over for it: somebody waits.
    fn goes_first(&self) -> bool {
        matches!(self.workload, Workload::Stream | Workload::Probe) && self.need.is_now()
    }
}

#[derive(Debug)]
struct Waiter {
    ask: Ask,
    tx: oneshot::Sender<Permit>,
}

/// The slots playback's read-ahead may hold in one pool, and holds.
#[derive(Clone, Copy, Debug)]
struct Ahead {
    cap: usize,
    held: usize,
}

#[derive(Debug)]
struct Lanes {
    total: usize,
    free: usize,
    /// Most slots the download queue may hold: the total less the health reserve.
    queue_cap: usize,
    /// Slots the download queue holds.
    queue_held: usize,
    /// By pool.
    ahead: Vec<Ahead>,
    /// Indexed by [`Workload::lane`].
    waiting: [VecDeque<Waiter>; Workload::ALL.len()],
}

impl Lanes {
    /// `weight` capped at what one request of `workload` can ever get.
    fn weight(&self, workload: Workload, weight: usize) -> usize {
        let most = if workload == Workload::Queue {
            self.queue_cap
        } else {
            self.total
        };
        weight.clamp(1, most.max(1))
    }

    /// Whether `weight` slots for `workload` are free now.
    fn fits(&self, workload: Workload, weight: usize) -> bool {
        self.free >= weight
            && (workload != Workload::Queue || self.queue_held + weight <= self.queue_cap)
    }

    /// Whether `ask` is not held back by the read-ahead limit of its pool, which always
    /// lets one through.
    fn ahead_fits(&self, ask: &Ask) -> bool {
        let Ahead { cap, held } = self.ahead[ask.pool];
        !ask.ahead() || held == 0 || held + ask.weight <= cap
    }

    /// The waiter of `lane` to serve next: the oldest that [goes first](Ask::goes_first),
    /// else the oldest with room in its pool's read-ahead.
    fn next(&self, lane: Workload) -> Option<usize> {
        let waiting = &self.waiting[lane.lane()];
        waiting
            .iter()
            .position(|waiter| waiter.ask.goes_first())
            .or_else(|| {
                waiting
                    .iter()
                    .position(|waiter| self.ahead_fits(&waiter.ask))
            })
    }

    /// Whether the waiters of `lane` hold back less urgent lanes. The download queue's
    /// do not while only the health reserve keeps its oldest waiter out.
    fn blocks(&self, lane: Workload) -> bool {
        self.waiting[lane.lane()].front().is_some_and(|waiter| {
            lane != Workload::Queue || self.queue_held + waiter.ask.weight <= self.queue_cap
        })
    }

    fn take(&mut self, held: Held) {
        self.free -= held.weight;
        if held.workload == Workload::Queue {
            self.queue_held += held.weight;
        }
        if let Some(pool) = held.ahead {
            self.ahead[pool].held += held.weight;
        }
    }

    /// Takes back what [`take`](Self::take) gave.
    fn give(&mut self, held: Held) {
        self.free += held.weight;
        if held.workload == Workload::Queue {
            self.queue_held -= held.weight;
        }
        if let Some(pool) = held.ahead {
            self.ahead[pool].held -= held.weight;
        }
    }
}

/// The slots of one admitted request.
#[derive(Clone, Copy, Debug)]
struct Held {
    workload: Workload,
    weight: usize,
    /// The pool whose read-ahead they count in.
    ahead: Option<usize>,
}

/// One admitted request; dropping it hands its slots to the next waiters.
#[derive(Debug)]
pub(crate) struct Permit(Option<Arc<Downloads>>, Held);

impl Drop for Permit {
    fn drop(&mut self) {
        if let Some(owner) = self.0.take() {
            owner.lock().give(self.1);
            owner.hand_out();
        }
    }
}

/// Hands out the free slots when a waiter leaves.
struct HandOn<'a>(&'a Arc<Downloads>);

impl Drop for HandOn<'_> {
    fn drop(&mut self) {
        self.0.hand_out();
    }
}

impl Downloads {
    /// `permits` slots, of which the download queue never holds the last
    /// `health_reserve` (capped so the queue keeps at least one).
    pub(crate) fn new(permits: usize, health_reserve: usize) -> Arc<Self> {
        let reserve = health_reserve.min(permits.saturating_sub(1));
        Arc::new(Self {
            lanes: Mutex::new(Lanes {
                total: permits,
                free: permits,
                queue_cap: permits - reserve,
                queue_held: 0,
                ahead: Vec::new(),
                waiting: Default::default(),
            }),
        })
    }

    /// Adds a pool whose read-ahead may hold `ahead` slots; its [`Ask::pool`].
    pub(crate) fn join(&self, ahead: usize) -> usize {
        let mut lanes = self.lock();
        lanes.ahead.push(Ahead {
            cap: ahead,
            held: 0,
        });
        lanes.ahead.len() - 1
    }

    /// Changes how many slots the read-ahead in `pool` may hold.
    pub(crate) fn set_ahead(self: &Arc<Self>, pool: usize, ahead: usize) {
        self.lock().ahead[pool].cap = ahead;
        self.hand_out();
    }

    /// Slots nobody holds.
    #[cfg(test)]
    pub(crate) fn available_permits(&self) -> usize {
        self.lock().free
    }

    /// Whether [`Self::acquire`] would admit a request a read waits for right now. A
    /// snapshot, not a reservation.
    pub(crate) fn can_acquire(&self, workload: Workload, weight: usize) -> bool {
        let lanes = self.lock();
        let weight = lanes.weight(workload, weight);
        let needed = |waiter: &Waiter| waiter.ask.need.is_now();
        lanes.fits(workload, weight)
            && !lanes.waiting[workload.lane()].iter().any(needed)
            && !Workload::ALL[..workload.lane()]
                .iter()
                .any(|&lane| lanes.blocks(lane))
    }

    /// Waits for `ask.weight` slots (capped at the total, or for the download queue at
    /// the total less the health reserve), in the order the type describes.
    /// Cancel-safe: slots granted to a waiter that left are handed on, and so are free
    /// ones it kept from a less urgent workload.
    pub(crate) async fn acquire(self: &Arc<Self>, mut ask: Ask) -> Option<Permit> {
        let need = ask.need.clone();
        // Declared before `rx`, so it runs after it is gone.
        let _leaves = HandOn(self);
        let (tx, mut rx) = oneshot::channel();
        {
            let mut lanes = self.lock();
            ask.weight = lanes.weight(ask.workload, ask.weight);
            lanes.waiting[ask.workload.lane()].push_back(Waiter { ask, tx });
        }
        self.hand_out();
        if !need.is_now() {
            tokio::select! {
                biased;
                permit = &mut rx => return permit.ok(),
                // It goes first now, also past the read-ahead limit.
                () = need.raised() => self.hand_out(),
            }
        }
        rx.await.ok()
    }

    /// Gives the free slots to the waiters they fit.
    fn hand_out(self: &Arc<Self>) {
        loop {
            let mut lanes = self.lock();
            for lane in &mut lanes.waiting {
                lane.retain(|w| !w.tx.is_closed());
            }
            // The most urgent lane with a waiter that is not held back by the reserve
            // alone.
            let Some(lane) = Workload::ALL.into_iter().find(|&lane| lanes.blocks(lane)) else {
                return;
            };
            let Some(at) = lanes.next(lane) else {
                return;
            };
            let ask = &lanes.waiting[lane.lane()][at].ask;
            let held = Held {
                workload: lane,
                weight: ask.weight,
                ahead: ask.ahead().then_some(ask.pool),
            };
            if !lanes.fits(lane, held.weight) {
                return;
            }
            lanes.take(held);
            let waiter = lanes.waiting[lane.lane()]
                .remove(at)
                .expect("the waiter was just found");
            drop(lanes);
            if let Err(mut permit) = waiter.tx.send(Permit(Some(Arc::clone(self)), held)) {
                // That waiter left; disarm so its slots are handed on here, not recursively.
                permit.0 = None;
                self.lock().give(held);
            }
        }
    }

    fn lock(&self) -> MutexGuard<'_, Lanes> {
        self.lanes.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
