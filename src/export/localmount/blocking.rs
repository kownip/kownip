//! A bounded way to look at a mount folder on a blocking thread: a hung
//! mount can keep a `stat` or a folder read blocked for minutes, so the
//! backends run those calls here and stop starting new ones once a few are
//! stuck.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

/// How many looks at the folder may run at once: the supervisor's and a
/// settings check's, with room for ones a hung mount still holds.
pub const MAX_BLOCKED: usize = 4;

/// The looks running on blocking threads.
#[derive(Clone, Default)]
pub struct Blocking {
    /// The calls that have not returned. Past [`MAX_BLOCKED`] a look
    /// answers "not answering" at once instead of blocking another thread.
    busy: Arc<AtomicUsize>,
}

impl Blocking {
    /// Runs `f` on a blocking thread. `Err` when [`MAX_BLOCKED`] earlier
    /// calls have not returned, or the thread failed.
    pub async fn run<T: Send + 'static>(
        &self,
        f: impl FnOnce() -> T + Send + 'static,
    ) -> Result<T, String> {
        if self.busy.fetch_add(1, Ordering::AcqRel) >= MAX_BLOCKED {
            self.busy.fetch_sub(1, Ordering::AcqRel);
            return Err("earlier looks at the folder have not returned".to_string());
        }
        let busy = Arc::clone(&self.busy);
        // The count drops when the thread returns, so a dropped caller (a
        // timeout) still counts until the blocked call returns.
        let task = tokio::task::spawn_blocking(move || {
            let out = f();
            busy.fetch_sub(1, Ordering::AcqRel);
            out
        });
        task.await
            .map_err(|e| format!("the look at the folder failed: {e}"))
    }
}
