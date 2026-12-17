//! The free-space reading of the snapshot: a slow volume does not hold the snapshot back.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

use super::FreeSpace;

/// `f`, failing the test if it takes over 10 s.
async fn within<T>(f: impl std::future::Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(10), f)
        .await
        .expect("did not happen in time")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_slow_free_space_reading_does_not_hold_the_snapshot_back() {
    // Reading n answers n; the second one blocks until the test lets it go, as a
    // statvfs queued behind a download's writes on a network filesystem does.
    let calls = Arc::new(AtomicUsize::new(0));
    let (release, released) = mpsc::channel::<()>();
    let released = Mutex::new(released);
    let (entered, mut slow) = tokio::sync::mpsc::unbounded_channel::<()>();
    let counted = Arc::clone(&calls);
    let space = FreeSpace::new(
        PathBuf::from("/downloads"),
        Box::new(move |_| {
            let n = counted.fetch_add(1, Ordering::SeqCst) + 1;
            if n == 2 {
                entered.send(()).unwrap();
                released.lock().unwrap().recv().unwrap();
            }
            Some(n as u64)
        }),
    );

    assert_eq!(
        space.get().await,
        Some(1),
        "the first reading is waited for"
    );
    assert_eq!(within(space.get()).await, Some(1), "the slow one is not");
    within(slow.recv()).await;
    assert_eq!(within(space.get()).await, Some(1));
    assert_eq!(calls.load(Ordering::SeqCst), 2, "one reading at a time");

    release.send(()).unwrap();
    within(async {
        while space.get().await == Some(1) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
}

#[tokio::test]
async fn an_unreadable_volume_has_no_free_space() {
    let space = FreeSpace::new(PathBuf::from("/gone"), Box::new(|_| None));
    assert_eq!(space.get().await, None);
    assert_eq!(space.get().await, None);
}
