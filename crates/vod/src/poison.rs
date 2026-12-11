//! What a lock does after a panic (V-R1).
//!
//! A panic while a `std::sync::Mutex` is held poisons it, and every later
//! `lock().unwrap()` panics too. moss turns each panic into an error answer,
//! but a poisoned lock that lives as long as an asset made every later request
//! on that asset fail. vod handles that in three ways, chosen per lock:
//!
//! - Nothing that can panic runs while the lock is held (map and counter
//!   updates of a few lines, no parse, no foreign code): the lock cannot be
//!   poisoned and `unwrap` stays.
//! - The guarded data is a cache or a set of in-progress marks that can be
//!   rebuilt: [`lock_or_reset`] drops it and starts empty.
//! - A mark that a piece of work is running is cleared by a drop guard when
//!   that work panics, so waiters do not wait for work that ended.
use std::sync::{LockResult, Mutex, MutexGuard};

/// Lock `m`; when a panic poisoned it, drop what it guards (set it to
/// `T::default()`) and clear the poison. For data that is only a cache or
/// marks of running work: a panic can leave it half changed, and an empty
/// value is always correct, only slower.
pub(crate) fn lock_or_reset<T: Default>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    reset_poisoned(m, m.lock())
}

/// The guard of `result` (from `m.lock()` or a condvar wait on `m`); when it
/// is poisoned, reset as [`lock_or_reset`] does.
pub(crate) fn reset_poisoned<'a, T: Default>(
    m: &Mutex<T>,
    result: LockResult<MutexGuard<'a, T>>,
) -> MutexGuard<'a, T> {
    match result {
        Ok(guard) => guard,
        Err(poisoned) => {
            let mut guard = poisoned.into_inner();
            *guard = T::default();
            m.clear_poison();
            guard
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_poisoned_lock_starts_empty() {
        let m = Mutex::new(vec![1, 2, 3]);
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut v = m.lock().unwrap();
            v.push(4);
            panic!("half changed");
        }));
        assert!(m.is_poisoned());
        assert!(lock_or_reset(&m).is_empty());
        assert!(!m.is_poisoned());
        m.lock().unwrap().push(5);
        assert_eq!(*lock_or_reset(&m), vec![5]);
    }
}

/// Test-only panics at named places, for the tests of what a panic leaves
/// behind. A hook is armed for the calling thread only and fires once.
#[cfg(test)]
pub(crate) mod hooks {
    use std::cell::Cell;

    thread_local! {
        static ARMED: Cell<Option<&'static str>> = const { Cell::new(None) };
    }

    /// Panic the next time this thread passes `site`.
    pub(crate) fn arm(site: &'static str) {
        ARMED.with(|a| a.set(Some(site)));
    }

    /// Panic when this thread armed `site`.
    pub(crate) fn fire(site: &'static str) {
        if ARMED.with(|a| a.get()) == Some(site) {
            ARMED.with(|a| a.set(None));
            panic!("test hook: panic at {site}");
        }
    }
}
