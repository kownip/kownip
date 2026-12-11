// Derived from InfiniDysk (MIT), https://github.com/infinidysk/infinidysk crates/nntp/src/downloads.rs at aef7af05. See LICENSES/infinidysk-MIT.txt.
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tokio::sync::oneshot;

use super::metrics::Workload;

/// Request slots shared by every provider pool of a [`Client`](super::Client). A freed
/// slot goes to the oldest waiter of the most urgent [`Workload`] (playback, then probes,
/// then the download queue, then health checks), so background work never makes a
/// stream wait behind it; requests already admitted run to completion.
///
/// One exception keeps health checks from starving behind a long download queue: the
/// queue never holds the last `health_reserve` slots. A queue waiter held back only by
/// that limit does not block health checks, which may then take the slots it leaves.
/// The reserve is part of the total, never added to it.
#[derive(Debug)]
pub(crate) struct Downloads {
    lanes: Mutex<Lanes>,
}

type Waiter = (usize, oneshot::Sender<Permit>);

#[derive(Debug)]
struct Lanes {
    total: usize,
    free: usize,
    /// Most slots the download queue may hold: the total less the health reserve.
    queue_cap: usize,
    /// Slots the download queue holds.
    queue_held: usize,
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

    /// Whether the waiters of `lane` hold back less urgent lanes. The download queue's
    /// do not while only the health reserve keeps its oldest waiter out.
    fn blocks(&self, lane: Workload) -> bool {
        self.waiting[lane.lane()]
            .front()
            .is_some_and(|&(weight, _)| {
                lane != Workload::Queue || self.queue_held + weight <= self.queue_cap
            })
    }

    /// Whether a request of `workload` must queue behind waiters: more urgent ones that
    /// block it, or older ones of its own lane.
    fn queued(&self, workload: Workload) -> bool {
        !self.waiting[workload.lane()].is_empty()
            || Workload::ALL[..workload.lane()]
                .iter()
                .any(|&lane| self.blocks(lane))
    }

    fn take(&mut self, workload: Workload, weight: usize) {
        self.free -= weight;
        if workload == Workload::Queue {
            self.queue_held += weight;
        }
    }
}

/// One admitted request of `.2` holding `.1` slots; dropping it hands them to the next
/// waiters.
#[derive(Debug)]
pub(crate) struct Permit(Option<Arc<Downloads>>, usize, Workload);

impl Drop for Permit {
    fn drop(&mut self) {
        if let Some(owner) = self.0.take() {
            owner.release(self.2, self.1);
        }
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
                waiting: Default::default(),
            }),
        })
    }

    /// Slots nobody holds.
    #[cfg(test)]
    pub(crate) fn available_permits(&self) -> usize {
        self.lock().free
    }

    /// Whether [`Self::acquire`] would admit this request right now. A snapshot, not a
    /// reservation.
    pub(crate) fn can_acquire(&self, workload: Workload, weight: usize) -> bool {
        let lanes = self.lock();
        let weight = lanes.weight(workload, weight);
        !lanes.queued(workload) && lanes.fits(workload, weight)
    }

    /// Waits for `weight` slots (capped at the total, or for the download queue at the
    /// total less the health reserve). Waiters of a more urgent workload are served
    /// first, each lane strictly in order.
    /// Cancel-safe: slots granted to a waiter that left are handed on.
    pub(crate) async fn acquire(
        self: &Arc<Self>,
        workload: Workload,
        weight: usize,
    ) -> Option<Permit> {
        let rx = {
            let mut lanes = self.lock();
            let weight = lanes.weight(workload, weight);
            if !lanes.queued(workload) && lanes.fits(workload, weight) {
                lanes.take(workload, weight);
                return Some(Permit(Some(Arc::clone(self)), weight, workload));
            }
            let (tx, rx) = oneshot::channel();
            let lane = &mut lanes.waiting[workload.lane()];
            if lane.len() >= 64 && lane.len().is_power_of_two() {
                lane.retain(|(_, w)| !w.is_closed());
            }
            lane.push_back((weight, tx));
            rx
        };
        rx.await.ok()
    }

    fn release(self: Arc<Self>, workload: Workload, weight: usize) {
        let (mut returned, mut returned_by) = (weight, workload);
        loop {
            let mut lanes = self.lock();
            lanes.free += returned;
            if returned_by == Workload::Queue {
                lanes.queue_held -= returned;
            }
            for lane in &mut lanes.waiting {
                while lane.front().is_some_and(|(_, w)| w.is_closed()) {
                    lane.pop_front();
                }
            }
            // The most urgent lane with a waiter that is not held back by the reserve
            // alone; it is served strictly in order.
            let Some(next_by) = Workload::ALL.into_iter().find(|&lane| lanes.blocks(lane)) else {
                return;
            };
            let lane = next_by.lane();
            match lanes.waiting[lane].front() {
                Some(&(next, _)) if lanes.fits(next_by, next) => lanes.take(next_by, next),
                _ => return,
            }
            let (next, waiter) = lanes.waiting[lane]
                .pop_front()
                .expect("front was just checked");
            drop(lanes);
            (returned, returned_by) =
                match waiter.send(Permit(Some(Arc::clone(&self)), next, next_by)) {
                    Ok(()) => (0, next_by),
                    // That waiter left; disarm so its slots are handed on here, not recursively.
                    Err(mut permit) => {
                        permit.0 = None;
                        (next, next_by)
                    }
                };
        }
    }

    fn lock(&self) -> MutexGuard<'_, Lanes> {
        self.lanes.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
