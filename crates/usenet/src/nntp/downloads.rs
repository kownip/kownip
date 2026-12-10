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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn streams_overtake_waiting_background_requests() {
        let downloads = Downloads::new(1, 0);
        let held = downloads.acquire(Workload::Queue, 1).await;
        let background = tokio::spawn({
            let d = Arc::clone(&downloads);
            async move { d.acquire(Workload::Queue, 1).await }
        });
        tokio::task::yield_now().await;
        let abandoned = {
            let d = Arc::clone(&downloads);
            tokio::spawn(async move { d.acquire(Workload::Stream, 1).await })
        };
        tokio::task::yield_now().await;
        abandoned.abort();
        let _ = abandoned.await;
        let stream = tokio::spawn({
            let d = Arc::clone(&downloads);
            async move { d.acquire(Workload::Stream, 1).await }
        });
        tokio::task::yield_now().await;

        drop(held);
        let stream = stream.await.unwrap();
        assert!(stream.is_some(), "the stream is served first");
        assert!(!background.is_finished());
        drop(stream);
        drop(background.await.unwrap());
        assert_eq!(downloads.available_permits(), 1, "no slot leaked");
    }

    #[tokio::test]
    async fn a_heavy_waiter_is_not_overtaken_by_lighter_ones() {
        let downloads = Downloads::new(4, 0);
        let held = downloads.acquire(Workload::Stream, 2).await;
        assert!(downloads.can_acquire(Workload::Stream, 1));
        assert!(!downloads.can_acquire(Workload::Stream, 4));
        let heavy = tokio::spawn({
            let d = Arc::clone(&downloads);
            async move { d.acquire(Workload::Stream, 9).await }
        });
        tokio::task::yield_now().await;
        let light = tokio::spawn({
            let d = Arc::clone(&downloads);
            async move { d.acquire(Workload::Stream, 1).await }
        });
        tokio::task::yield_now().await;
        assert!(
            !light.is_finished(),
            "free slots wait for the older heavy request"
        );
        assert!(
            !downloads.can_acquire(Workload::Stream, 1),
            "an older heavy waiter goes first"
        );

        drop(held);
        let heavy = heavy.await.unwrap();
        assert_eq!(
            downloads.available_permits(),
            0,
            "weight is capped at the total"
        );
        drop(heavy);
        drop(light.await.unwrap());
        assert_eq!(downloads.available_permits(), 4, "no slot leaked");
        assert!(downloads.can_acquire(Workload::Stream, 9));
    }

    #[tokio::test]
    async fn freed_slots_go_to_the_most_urgent_workload_first() {
        let downloads = Downloads::new(1, 0);
        let held = downloads.acquire(Workload::Queue, 1).await;
        let order = Arc::new(Mutex::new(Vec::new()));
        let mut waiters = Vec::new();
        for workload in [
            Workload::Health,
            Workload::Queue,
            Workload::Probe,
            Workload::Stream,
        ] {
            let (d, order) = (Arc::clone(&downloads), Arc::clone(&order));
            waiters.push(tokio::spawn(async move {
                let permit = d.acquire(workload, 1).await;
                order.lock().unwrap().push(workload);
                drop(permit);
            }));
            tokio::task::yield_now().await;
        }
        assert!(!downloads.can_acquire(Workload::Stream, 1));
        drop(held);
        for waiter in waiters {
            waiter.await.unwrap();
        }
        assert_eq!(
            *order.lock().unwrap(),
            [
                Workload::Stream,
                Workload::Probe,
                Workload::Queue,
                Workload::Health
            ]
        );
        assert_eq!(downloads.available_permits(), 1);
    }

    #[tokio::test]
    async fn the_queue_leaves_the_health_reserve() {
        let downloads = Downloads::new(4, 1);
        let mut queue = Vec::new();
        for _ in 0..3 {
            queue.push(downloads.acquire(Workload::Queue, 1).await);
        }
        assert!(
            !downloads.can_acquire(Workload::Queue, 1),
            "the queue is at its share"
        );
        let waiting = tokio::spawn({
            let d = Arc::clone(&downloads);
            async move { d.acquire(Workload::Queue, 1).await }
        });
        tokio::task::yield_now().await;
        // A queue waiter held back by the reserve alone does not block health checks.
        assert!(downloads.can_acquire(Workload::Health, 1));
        let health = downloads.acquire(Workload::Health, 1).await;
        assert_eq!(downloads.available_permits(), 0);

        // A freed health slot goes to the next health check, not the capped queue.
        let next_health = tokio::spawn({
            let d = Arc::clone(&downloads);
            async move { d.acquire(Workload::Health, 1).await }
        });
        tokio::task::yield_now().await;
        drop(health);
        let next_health = next_health.await.unwrap();
        assert!(next_health.is_some());
        assert!(!waiting.is_finished());

        // A freed queue slot goes back to the queue.
        drop(queue.pop());
        assert!(waiting.await.unwrap().is_some());
        drop(next_health);
        drop(queue);
        assert_eq!(downloads.available_permits(), 4, "no slot leaked");
    }

    #[tokio::test]
    async fn streams_may_use_the_health_reserve() {
        let downloads = Downloads::new(2, 1);
        let queue = downloads.acquire(Workload::Queue, 2).await;
        assert_eq!(
            downloads.available_permits(),
            1,
            "the queue's weight is capped at its share"
        );
        let stream = downloads.acquire(Workload::Stream, 1).await;
        assert_eq!(downloads.available_permits(), 0);
        drop((queue, stream));
        assert_eq!(downloads.available_permits(), 2);
    }

    #[test]
    fn the_reserve_leaves_the_queue_one_slot() {
        let downloads = Downloads::new(1, 1);
        assert!(downloads.can_acquire(Workload::Queue, 1));
    }
}
