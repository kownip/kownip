use tokio::sync::broadcast::error::TryRecvError;

use super::*;
use crate::db::dbtest::open_test_db;

fn ids(batch: &Batch) -> Vec<(Kind, &str)> {
    batch.iter().map(|c| (c.kind, c.id.as_str())).collect()
}

#[test]
fn an_admin_hears_everything_and_a_user_only_their_own() {
    let admins = Audience::Admins;
    let owner = Audience::Owner("u1".to_string());
    assert!(admins.reaches("a", true, |_| false));
    assert!(owner.reaches("a", true, |_| false));
    assert!(!admins.reaches("u1", false, |_| false));
    assert!(owner.reaches("u1", false, |_| false));
    assert!(!owner.reaches("u2", false, |_| false));
}

#[test]
fn a_preference_reaches_its_user_and_nobody_else() {
    let change = Change::preference("u1", "appearance");
    assert_eq!(
        (change.kind, change.id.as_str()),
        (Kind::Preference, "appearance")
    );
    assert!(change.audience.reaches("u1", false, |_| false));
    assert!(change.audience.reaches("u1", true, |_| false));
    // Not another user, and not an administrator who is another user.
    assert!(!change.audience.reaches("u2", false, |_| false));
    assert!(!change.audience.reaches("a", true, |_| false));
}

#[test]
fn a_library_reaches_who_may_see_it_and_every_administrator() {
    let change = Change::library("films");
    assert_eq!(change.kind.name(), "library");
    assert!(change.audience.reaches("u1", false, |id| id == "films"));
    assert!(!change.audience.reaches("u1", false, |id| id == "shows"));
    assert!(change.audience.reaches("root", true, |_| false));
}

#[test]
fn a_batch_names_each_change_once() {
    let bus = Bus::new();
    let mut rx = bus.subscribe();
    bus.publish(vec![
        Change::job("j1"),
        Change::grab("g1"),
        Change::job("j1"),
        Change::request("r1", "u1"),
    ]);
    let batch = rx.try_recv().expect("a batch");
    assert_eq!(
        ids(&batch),
        vec![(Kind::Job, "j1"), (Kind::Grab, "g1"), (Kind::Request, "r1")]
    );
    bus.publish(Vec::new());
    assert_eq!(rx.try_recv().unwrap_err(), TryRecvError::Empty);
}

#[test]
fn a_listener_that_falls_behind_is_told() {
    let bus = Bus::with_backlog(2);
    let mut rx = bus.subscribe();
    for n in 0..3 {
        bus.publish(vec![Change::job(format!("j{n}"))]);
    }
    assert!(matches!(rx.try_recv(), Err(TryRecvError::Lagged(1))));
    assert_eq!(ids(&rx.try_recv().expect("j1")), vec![(Kind::Job, "j1")]);
}

#[tokio::test]
async fn only_a_commit_publishes() {
    let t = open_test_db().await;
    let db = t.db();
    let mut rx = db.changes().subscribe();

    let mut tx = db.begin().await.expect("begin");
    tx.announce(Change::job("rolled-back"));
    tx.rollback().await.expect("rollback");

    let mut tx = db.begin().await.expect("begin");
    tx.announce(Change::job("dropped"));
    drop(tx);

    let mut tx = db.begin().await.expect("begin");
    tx.announce(Change::job("j1"));
    tx.announce(Change::request("r1", "u1"));
    tx.commit().await.expect("commit");

    let batch = rx.try_recv().expect("the commit's batch");
    assert_eq!(ids(&batch), vec![(Kind::Job, "j1"), (Kind::Request, "r1")]);
    assert_eq!(rx.try_recv().unwrap_err(), TryRecvError::Empty);
}

#[tokio::test]
async fn a_clone_of_the_database_publishes_on_the_same_bus() {
    let t = open_test_db().await;
    let mut rx = t.db().changes().subscribe();
    let clone = t.db().clone();
    clone.announce(vec![Change::grab("g1")]);
    assert_eq!(
        ids(&rx.try_recv().expect("a batch")),
        vec![(Kind::Grab, "g1")]
    );
}

#[test]
fn server_kinds_reach_no_client() {
    for change in [
        Change::tree(),
        Change::access(),
        Change::key_revoked("k1"),
        Change::scanned("lib1"),
    ] {
        assert!(
            !change.audience.reaches("root", true, |_| false),
            "{change:?}"
        );
        assert!(
            !change.audience.reaches("u1", false, |_| false),
            "{change:?}"
        );
    }
}

/// A listener on `kinds` that counts its runs and wakes `ran` on each.
fn counting(
    bus: &Bus,
    kinds: &'static [Kind],
    background: &crate::background::Background,
) -> (
    Arc<std::sync::atomic::AtomicUsize>,
    Arc<tokio::sync::Notify>,
) {
    let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let ran = Arc::new(tokio::sync::Notify::new());
    let (c, r) = (Arc::clone(&count), Arc::clone(&ran));
    listen(
        bus,
        kinds,
        background,
        "test.listener",
        Arc::new(move || {
            c.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            r.notify_one();
        }),
    );
    (count, ran)
}

#[tokio::test]
async fn a_listener_runs_on_its_kinds_only() {
    let bus = Bus::new();
    let background = crate::background::Background::new();
    let (count, ran) = counting(&bus, &[Kind::Tree, Kind::Scanned], &background);
    bus.publish(vec![Change::job("j1"), Change::access()]);
    bus.publish(vec![Change::scanned("lib1"), Change::tree()]);
    ran.notified().await;
    // The batches are read in order: the first ran nothing, the second once.
    bus.publish(vec![Change::tree()]);
    ran.notified().await;
    assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 2);
    background.close(std::time::Duration::from_secs(1)).await;
}

#[tokio::test]
async fn a_listener_that_fell_behind_runs_anyway() {
    let bus = Bus::with_backlog(1);
    let background = crate::background::Background::new();
    let (count, ran) = counting(&bus, &[Kind::Tree], &background);
    // The listener has not run yet (one thread): two batches it does not
    // listen for overflow its ring of one, so it may have missed a tree.
    bus.publish(vec![Change::job("j1")]);
    bus.publish(vec![Change::job("j2")]);
    ran.notified().await;
    assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 1);
    background.close(std::time::Duration::from_secs(1)).await;
}

#[tokio::test]
async fn a_listener_stops_with_its_background() {
    let bus = Bus::new();
    let background = crate::background::Background::new();
    counting(&bus, &[Kind::Tree], &background);
    let left = background.close(std::time::Duration::from_secs(5)).await;
    assert!(left.is_empty(), "still running: {left:?}");
}
