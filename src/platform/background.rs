//! The long-lived background work of one app: every task it spawns is
//! tracked, every loop stops on one cancellation, and shutdown waits for them
//! before the database closes (optimizations M-P1-4, the first step of M-X1).

use std::future::Future;
use std::time::Duration;

use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

/// Spawns and tracks an app's background tasks. Clones share the same
/// tracker and cancellation.
#[derive(Clone, Default)]
pub struct Background {
    tracker: TaskTracker,
    cancel: CancellationToken,
}

impl Background {
    /// An empty set of background tasks.
    pub fn new() -> Background {
        Background::default()
    }

    /// Runs `future` as a tracked task.
    pub fn spawn<F>(&self, future: F) -> JoinHandle<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        self.tracker.spawn(future)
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

    /// Cancels, stops taking new tasks into the wait and waits up to `grace`
    /// for the running ones to end. Returns how many were still running when
    /// the wait ended (0: all of them ended).
    pub async fn close(&self, grace: Duration) -> usize {
        self.cancel.cancel();
        self.tracker.close();
        if tokio::time::timeout(grace, self.tracker.wait())
            .await
            .is_ok()
        {
            return 0;
        }
        self.tracker.len()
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
        background.spawn(async move {
            token.cancelled().await;
            tokio::time::sleep(Duration::from_secs(1)).await;
            flag.store(true, std::sync::atomic::Ordering::SeqCst);
        });
        assert_eq!(background.close(Duration::from_secs(5)).await, 0);
        assert!(done.load(std::sync::atomic::Ordering::SeqCst));
    }

    #[tokio::test(start_paused = true)]
    async fn close_gives_up_after_the_grace() {
        let background = Background::new();
        background.spawn(std::future::pending::<()>());
        assert_eq!(background.close(Duration::from_secs(5)).await, 1);
    }
}
