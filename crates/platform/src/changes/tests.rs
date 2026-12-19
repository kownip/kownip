use super::*;

#[test]
fn a_library_reaches_who_may_see_it_and_every_administrator() {
    let change = Change::library("films");
    assert_eq!(change.kind.name(), "library");
    assert!(change.audience.reaches("u1", false, |id| id == "films"));
    assert!(!change.audience.reaches("u1", false, |id| id == "shows"));
    assert!(change.audience.reaches("root", true, |_| false));
}

#[test]
fn a_calendar_change_reaches_its_user_only() {
    let change = Change::calendar("u1", "s1");
    assert_eq!((change.kind.name(), change.id.as_str()), ("calendar", "s1"));
    assert!(change.audience.reaches("u1", false, |_| false));
    assert!(!change.audience.reaches("root", true, |_| true));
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
