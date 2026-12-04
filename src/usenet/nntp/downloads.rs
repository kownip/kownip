// Derived from InfiniDysk (MIT), https://github.com/infinidysk/infinidysk crates/nntp/src/downloads.rs at aef7af05. See LICENSES/infinidysk-MIT.txt.
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tokio::sync::oneshot;

use super::metrics::Workload;

/// Request slots shared by every provider pool of a [`Client`](super::Client). A freed
/// slot goes to the oldest waiter of the most urgent [`Workload`] (playback, then probes,
/// then the download queue, then health checks), so background work never makes a
/// stream wait behind it; requests already admitted run to completion.
#[derive(Debug)]
pub(crate) struct Downloads {
    lanes: Mutex<Lanes>,
}

type Waiter = (usize, oneshot::Sender<Permit>);

#[derive(Debug)]
struct Lanes {
    total: usize,
    free: usize,
    /// Indexed by [`Workload::lane`].
    waiting: [VecDeque<Waiter>; Workload::ALL.len()],
}

impl Lanes {
    /// Whether a request of `workload` must queue behind waiters as urgent or more.
    fn queued(&self, workload: Workload) -> bool {
        self.waiting[..=workload.lane()]
            .iter()
            .any(|lane| !lane.is_empty())
    }
}

/// One admitted request holding `.1` slots; dropping it hands them to the next waiters.
#[derive(Debug)]
pub(crate) struct Permit(Option<Arc<Downloads>>, usize);

impl Drop for Permit {
    fn drop(&mut self) {
        if let Some(owner) = self.0.take() {
            owner.release(self.1);
        }
    }
}

impl Downloads {
    pub(crate) fn new(permits: usize) -> Arc<Self> {
        Arc::new(Self {
            lanes: Mutex::new(Lanes {
                total: permits,
                free: permits,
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
        let weight = weight.clamp(1, lanes.total.max(1));
        !lanes.queued(workload) && lanes.free >= weight
    }

    /// Waits for `weight` slots (capped at the total). Waiters of a more urgent workload
    /// are served first, each lane strictly in order.
    /// Cancel-safe: slots granted to a waiter that left are handed on.
    pub(crate) async fn acquire(
        self: &Arc<Self>,
        workload: Workload,
        weight: usize,
    ) -> Option<Permit> {
        let rx = {
            let mut lanes = self.lock();
            let weight = weight.clamp(1, lanes.total.max(1));
            if !lanes.queued(workload) && lanes.free >= weight {
                lanes.free -= weight;
                return Some(Permit(Some(Arc::clone(self)), weight));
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

    fn release(self: Arc<Self>, weight: usize) {
        let mut returned = weight;
        loop {
            let mut guard = self.lock();
            let Lanes { free, waiting, .. } = &mut *guard;
            *free += returned;
            for lane in waiting.iter_mut() {
                while lane.front().is_some_and(|(_, w)| w.is_closed()) {
                    lane.pop_front();
                }
            }
            let Some(lane) = waiting.iter_mut().find(|lane| !lane.is_empty()) else {
                return;
            };
            match lane.front() {
                Some(&(next, _)) if next <= *free => *free -= next,
                _ => return,
            }
            let (next, waiter) = lane.pop_front().expect("front was just checked");
            drop(guard);
            returned = match waiter.send(Permit(Some(Arc::clone(&self)), next)) {
                Ok(()) => 0,
                // That waiter left; disarm so its slots are handed on here, not recursively.
                Err(mut permit) => {
                    permit.0 = None;
                    next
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
        let downloads = Downloads::new(1);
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
        let downloads = Downloads::new(4);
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
        let downloads = Downloads::new(1);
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
}
