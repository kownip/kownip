//! A list of callbacks one event runs: "after a scan", "the export tree
//! changed", "a key was revoked". Several parts of the app listen to the
//! same event (the Usenet health check and the `.strm` export both run after
//! a scan), so an event holds a list, not one slot.
//!
//! A hook must be cheap and must not block: it runs on the caller's task,
//! inside the code that fired it. A hook that needs work wakes a task
//! (`Notify::notify_one`) and returns.

use std::sync::{Arc, Mutex};

/// One callback.
pub type Hook = Arc<dyn Fn() + Send + Sync>;

/// The callbacks of one event, run in the order they were added.
#[derive(Default)]
pub struct Hooks {
    list: Mutex<Vec<Hook>>,
}

impl Hooks {
    /// No callbacks.
    pub fn new() -> Hooks {
        Hooks::default()
    }

    /// Adds `hook`; it runs on every later [`Hooks::fire`].
    pub fn add(&self, hook: Hook) {
        self.list
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(hook);
    }

    /// Runs every callback. The list is copied first, so a callback may add
    /// another without a deadlock.
    pub fn fire(&self) {
        let list = self
            .list
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        for hook in list {
            hook();
        }
    }
}

impl std::fmt::Debug for Hooks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let n = self
            .list
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .len();
        f.debug_struct("Hooks").field("len", &n).finish()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    #[test]
    fn fire_runs_every_hook() {
        let hooks = Hooks::new();
        let count = Arc::new(AtomicUsize::new(0));
        for _ in 0..2 {
            let count = Arc::clone(&count);
            hooks.add(Arc::new(move || {
                count.fetch_add(1, Ordering::SeqCst);
            }));
        }
        hooks.fire();
        hooks.fire();
        assert_eq!(count.load(Ordering::SeqCst), 4);
    }
}
