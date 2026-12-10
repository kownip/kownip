//! The long-lived background work of one app: every task it spawns is
//! tracked under a name, every loop stops on one cancellation, and shutdown
//! waits for them before the database closes, then names what still runs
//! (optimizations M-P1-4 and M-X1). Timed work an admin follows is a job
//! (`moss_jobs::schedules`); this holds the rest: internal upkeep, debouncers and
//! services.

use std::collections::BTreeMap;
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

/// Spawns and tracks an app's background tasks. Clones share the same
/// tracker, cancellation and registry.
#[derive(Clone, Default)]
pub struct Background {
    tracker: TaskTracker,
    cancel: CancellationToken,
    running: Arc<Mutex<BTreeMap<&'static str, usize>>>,
}

/// Takes a task's name out of the registry when the task ends, also when it
/// panics or is aborted.
struct Entry {
    name: &'static str,
    running: Arc<Mutex<BTreeMap<&'static str, usize>>>,
}

impl Drop for Entry {
    fn drop(&mut self) {
        let mut running = self.running.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(n) = running.get_mut(self.name) {
            *n -= 1;
            if *n == 0 {
                running.remove(self.name);
            }
        }
    }
}

impl Background {
    /// An empty set of background tasks.
    pub fn new() -> Background {
        Background::default()
    }

    /// Runs `future` as a tracked task named `name` (what shutdown reports
    /// when it is still running).
    pub fn spawn<F>(&self, name: &'static str, future: F) -> JoinHandle<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        *self
            .running
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(name)
            .or_default() += 1;
        let entry = Entry {
            name,
            running: Arc::clone(&self.running),
        };
        self.tracker.spawn(async move {
            let _entry = entry;
            future.await
        })
    }

    /// A token that is cancelled when [`Background::cancel`] or
    /// [`Background::close`] runs. Each loop takes its own, so a loop can be
    /// stopped alone by cancelling it.
    pub fn token(&self) -> CancellationToken {
        self.cancel.child_token()
    }

    /// Tells every loop to stop. Tasks keep running until they notice.
    pub fn cancel(&self) {
        self.cancel.cancel();
    }

    /// The tasks running now, by name, with a count after a name that runs
    /// more than once (`still.download x3`).
    pub fn running(&self) -> Vec<String> {
        self.running
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|(name, n)| match n {
                1 => name.to_string(),
                n => format!("{name} x{n}"),
            })
            .collect()
    }

    /// Cancels, stops taking new tasks into the wait and waits up to `grace`
    /// for the running ones to end. Returns the tasks still running when the
    /// wait ended (empty: all of them ended).
    pub async fn close(&self, grace: Duration) -> Vec<String> {
        self.cancel.cancel();
        self.tracker.close();
        if tokio::time::timeout(grace, self.tracker.wait())
            .await
            .is_ok()
        {
            return Vec::new();
        }
        self.running()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn close_waits_for_tasks_that_stop_on_the_token() {
        let background = Background::new();
        let token = background.token();
        let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = std::sync::Arc::clone(&done);
        background.spawn("stops", async move {
            token.cancelled().await;
            tokio::time::sleep(Duration::from_secs(1)).await;
            flag.store(true, std::sync::atomic::Ordering::SeqCst);
        });
        assert!(background.close(Duration::from_secs(5)).await.is_empty());
        assert!(done.load(std::sync::atomic::Ordering::SeqCst));
    }

    #[tokio::test(start_paused = true)]
    async fn close_names_what_still_runs_after_the_grace() {
        let background = Background::new();
        background.spawn("stuck", std::future::pending::<()>());
        background.spawn("room", std::future::pending::<()>());
        background.spawn("room", std::future::pending::<()>());
        background.spawn("ends", async {});
        assert_eq!(
            background.close(Duration::from_secs(5)).await,
            ["room x2", "stuck"]
        );
    }

    #[tokio::test]
    async fn a_task_leaves_the_registry_when_it_panics_or_is_aborted() {
        let background = Background::new();
        let panics = background.spawn("panics", async { panic!("boom") });
        let aborted = background.spawn("aborted", std::future::pending::<()>());
        assert!(panics.await.is_err());
        aborted.abort();
        assert!(aborted.await.is_err());
        assert!(background.running().is_empty());
    }
}
