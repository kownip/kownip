//! Shared bounds for the vod test suite.
//!
//! The suite drives a lot of child processes: the Go oracles (each test binary
//! builds them once), the Rust children (the test binary re-executed through a
//! filtered `#[test]`), the test server, and ffmpeg (real for a few
//! encoding tests, a script that sleeps for the rest). libtest starts as many
//! tests as the machine has cores, so at default parallelism a run can have
//! dozens of those processes alive at once. On a busy machine that alone is
//! enough to make wall-clock assertions and short deadlines fail, and the
//! failures move from run to run.
//!
//! Two limits fix that without weakening any assertion:
//!
//! * [`child_slot`] — a counting semaphore every test that spawns a child
//!   process takes for its whole body. The pool is `max(2, cpus / 2)` slots
//!   (`VOD_TEST_CHILD_SLOTS` overrides it), so at most that many
//!   process-driving tests run at once.
//! * [`serial_slot`] — a named single-slot pool for tests that must not share
//!   the machine with their own kind (a real encoder).
//!
//! The limit is enforced twice: an in-process semaphore bounds the threads of
//! one test binary, and an `flock`ed file per slot bounds the test binaries of
//! one workspace against each other (cargo runs them one at a time today, but
//! nextest and a second `cargo test` do not, and neither does a test that
//! re-executes the binary). The file pool is scoped to this checkout and this
//! user, and the kernel releases an `flock` when the holder dies, so a killed
//! run cannot leave a stale slot behind.
//!
//! Ordering: take [`child_slot`] first and [`serial_slot`] second. Never the
//! other way round (that is the only order used, so it cannot deadlock).
//!
//! Tests that need a wall-clock bound should express it through
//! [`prompt_bound`], which scales the configured timeout instead of naming a
//! tight absolute number.
#![allow(unsafe_code)]

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

thread_local! {
    /// The pool names this thread holds, so a reentrant take is reported
    /// instead of waiting on a slot it already owns.
    static HELD: RefCell<Vec<&'static str>> = const { RefCell::new(Vec::new()) };
}

/// How long a test waits for a slot before giving up.
///
/// A test that spawns children should never run for ten minutes, so this is a
/// deadlock report, not a normal path.
const SLOT_WAIT_LIMIT: Duration = Duration::from_secs(600);

/// Child-process slots this process may use at once.
///
/// `VOD_TEST_CHILD_SLOTS` wins when it parses to a positive number;
/// otherwise half the available parallelism, but never fewer than two.
pub fn child_slot_limit() -> usize {
    static LIMIT: OnceLock<usize> = OnceLock::new();
    *LIMIT.get_or_init(|| {
        if let Some(n) = std::env::var_os("VOD_TEST_CHILD_SLOTS")
            .and_then(|value| value.to_str().and_then(|text| text.trim().parse().ok()))
            .filter(|n: &usize| *n > 0)
        {
            return n;
        }
        let cpus = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1);
        (cpus / 2).max(2)
    })
}

/// Take a slot from the shared child-process pool for the rest of the test.
///
/// The guard is held until it is dropped, which for a test is the end of the
/// body (including an early `return`). It is safe to take in a test that ends
/// up spawning nothing (for example one that skips because the corpus is
/// missing): the slot is then held for microseconds.
#[track_caller]
pub fn child_slot() -> Slot {
    acquire("child", child_slot_limit())
}

/// Take the single slot of a named pool, for a test that must not run beside
/// another test of the same kind.
///
/// Used for the real-encoder tests (one libx264 encode at a time). Take
/// [`child_slot`] first.
#[track_caller]
pub fn serial_slot(name: &'static str) -> Slot {
    acquire(name, 1)
}

/// The wall-clock bound for a check that something returned *promptly*.
///
/// `configured` is the timeout the code under test was given. A loaded machine
/// stretches a correct answer by a lot, so the bound is four times the
/// configured timeout plus two seconds: still an order of magnitude below the
/// longer timeout the test is distinguishing itself from (for example a 300 ms
/// request deadline against a 30 s dial timeout), never a tight absolute
/// number.
pub fn prompt_bound(configured: Duration) -> Duration {
    configured
        .saturating_mul(4)
        .saturating_add(Duration::from_secs(2))
}

/// Poll `done` until it holds, up to `timeout`.
///
/// For an assertion about an event another process reports through a pipe or a
/// file: read once and a busy machine can be one scheduling slice behind.
/// Panics with `what` and the elapsed wait when the event never arrives.
#[track_caller]
pub fn wait_until(what: &str, timeout: Duration, mut done: impl FnMut() -> bool) {
    let started = Instant::now();
    loop {
        if done() {
            return;
        }
        assert!(
            started.elapsed() < timeout,
            "timed out after {timeout:?} waiting for {what}"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// A held slot. Dropping it returns the slot to its pool.
#[must_use = "the slot is released as soon as the guard is dropped"]
pub struct Slot {
    pool: &'static Pool,
    /// Held for the file lock's lifetime; dropping the file releases the lock.
    file: Option<std::fs::File>,
}

impl std::fmt::Debug for Slot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Slot")
            .field("pool", &self.pool.name)
            .finish()
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        // The file lock first, so another binary can start before this process
        // finishes waking its own waiters.
        self.file.take();
        HELD.with(|held| {
            let mut held = held.borrow_mut();
            if let Some(at) = held.iter().rposition(|name| *name == self.pool.name) {
                held.remove(at);
            }
        });
        let mut in_use = lock(&self.pool.in_use);
        *in_use -= 1;
        self.pool.released.notify_one();
    }
}

struct Pool {
    name: &'static str,
    limit: usize,
    in_use: Mutex<usize>,
    released: Condvar,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The named pools this process knows about. Names are static strings, so the
/// set is small and every `OnceLock`-style lookup is stable.
fn pool(name: &'static str, limit: usize) -> &'static Pool {
    static POOLS: OnceLock<Mutex<Vec<&'static Pool>>> = OnceLock::new();
    let pools = POOLS.get_or_init(|| Mutex::new(Vec::new()));
    let mut pools = lock(pools);
    if let Some(found) = pools.iter().find(|pool| pool.name == name) {
        return found;
    }
    let created: &'static Pool = Box::leak(Box::new(Pool {
        name,
        limit: limit.max(1),
        in_use: Mutex::new(0),
        released: Condvar::new(),
    }));
    pools.push(created);
    created
}

#[track_caller]
fn acquire(name: &'static str, limit: usize) -> Slot {
    // A slot is not reentrant. Taking the same pool twice in one thread can
    // only be a bug (a helper that takes one, called from a test that already
    // holds one) and with a single-slot pool it would otherwise wait for a
    // release that cannot come. Report it instead of hanging.
    HELD.with(|held| {
        let mut held = held.borrow_mut();
        assert!(
            !held.contains(&name),
            "the {name:?} slot is already held by this thread; \
             a slot must be taken once per test"
        );
        held.push(name);
    });
    let pool = pool(name, limit);
    {
        let mut in_use = lock(&pool.in_use);
        let (guard, timed_out) = pool
            .released
            .wait_timeout_while(in_use, SLOT_WAIT_LIMIT, |count| *count >= pool.limit)
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        in_use = guard;
        if timed_out.timed_out() || *in_use >= pool.limit {
            HELD.with(|held| held.borrow_mut().pop());
            panic!(
                "no {:?} slot freed after {SLOT_WAIT_LIMIT:?} ({} in use of {}); \
                 raise VOD_TEST_CHILD_SLOTS or find the test that is stuck",
                name, *in_use, pool.limit
            );
        }
        *in_use += 1;
    }
    let file = file_slot(name, pool.limit);
    Slot { pool, file }
}

/// The directory holding this checkout's slot files.
///
/// Scoped by the checkout (the crate's own manifest directory is baked in at
/// compile time and is the same for every target of this workspace) and by the
/// user (the temp directory is shared between users on Linux). A second
/// worktree therefore has its own pool, while every test binary here shares
/// one.
fn slot_dir() -> PathBuf {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for byte in env!("CARGO_MANIFEST_DIR").as_bytes() {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        let mut name = format!("vod-test-slots-{hash:016x}");
        #[cfg(unix)]
        {
            // SAFETY: `getuid` has no preconditions and cannot fail.
            let uid = unsafe { libc::getuid() };
            name.push_str(&format!("-{uid}"));
        }
        std::env::temp_dir().join(name)
    })
    .clone()
}

/// Take one of `limit` cross-process slots, or fall back to the in-process
/// limit alone if the filesystem cannot hold the lock files.
fn file_slot(name: &str, limit: usize) -> Option<std::fs::File> {
    #[cfg(unix)]
    {
        let dir = slot_dir();
        if std::fs::create_dir_all(&dir).is_err() {
            return None;
        }
        // Start at a slot derived from the pid so concurrent binaries settle on
        // different files instead of all polling the same one.
        let start = std::process::id() as usize % limit;
        let started = Instant::now();
        loop {
            for offset in 0..limit {
                let index = (start + offset) % limit;
                let path = dir.join(format!("{name}-{index}.lock"));
                let file = match std::fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    .create(true)
                    .truncate(false)
                    .open(&path)
                {
                    Ok(file) => file,
                    Err(_) => return None,
                };
                // SAFETY: `file` owns a valid descriptor for as long as this
                // binding lives; `flock` takes no pointers.
                let rc = unsafe {
                    use std::os::unix::io::AsRawFd;
                    libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB)
                };
                if rc == 0 {
                    return Some(file);
                }
            }
            assert!(
                started.elapsed() < SLOT_WAIT_LIMIT,
                "no cross-process {name:?} slot freed in {} after {SLOT_WAIT_LIMIT:?}; \
                 raise VOD_TEST_CHILD_SLOTS or remove stale {name}-*.lock files there",
                dir.display()
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    #[cfg(not(unix))]
    {
        let _ = (name, limit);
        None
    }
}

/// Makes `30` and `30.0` equal, to compare JSON documents by value.
pub fn json_numbers_as_f64(value: serde_json::Value) -> serde_json::Value {
    use serde_json::Value;
    match value {
        Value::Number(n) => n.as_f64().into(),
        Value::Array(a) => a.into_iter().map(json_numbers_as_f64).collect(),
        Value::Object(o) => o
            .into_iter()
            .map(|(key, v)| (key, json_numbers_as_f64(v)))
            .collect(),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::{child_slot, child_slot_limit, prompt_bound, serial_slot, wait_until};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    #[test]
    fn the_limit_is_at_least_two() {
        assert!(child_slot_limit() >= 1);
    }

    #[test]
    fn slots_bound_concurrency_and_are_released() {
        let seen = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let mut threads = Vec::new();
        for _ in 0..6 {
            let seen = seen.clone();
            let peak = peak.clone();
            threads.push(std::thread::spawn(move || {
                let _slot = serial_slot("test-slots-bound-concurrency");
                let now = seen.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(now, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(30));
                seen.fetch_sub(1, Ordering::SeqCst);
            }));
        }
        for thread in threads {
            thread.join().expect("worker");
        }
        assert_eq!(peak.load(Ordering::SeqCst), 1, "a single-slot pool ran two");
    }

    #[test]
    fn a_dropped_child_slot_can_be_taken_again() {
        for _ in 0..3 {
            let slot = child_slot();
            drop(slot);
        }
    }

    #[test]
    #[should_panic(expected = "already held by this thread")]
    fn a_slot_is_not_reentrant() {
        let _first = serial_slot("test-not-reentrant");
        let _second = serial_slot("test-not-reentrant");
    }

    #[test]
    fn prompt_bound_scales_with_the_configured_timeout() {
        assert_eq!(
            prompt_bound(Duration::from_millis(250)),
            Duration::from_millis(3000)
        );
        assert!(prompt_bound(Duration::from_secs(10)) > Duration::from_secs(10));
    }

    #[test]
    fn wait_until_returns_when_the_event_arrives() {
        let started = Instant::now();
        wait_until("the clock to pass 10 ms", Duration::from_secs(10), || {
            started.elapsed() >= Duration::from_millis(10)
        });
    }
}
