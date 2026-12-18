//! Who gets a request slot, and when.

use std::sync::Arc;

use futures_util::FutureExt;

use crate::nntp::downloads::{Ask, Downloads, Permit};
use crate::nntp::{Need, Workload};

/// Asks for one slot in pool `pool`.
fn ask(
    downloads: &Arc<Downloads>,
    pool: usize,
    workload: Workload,
    need: &Need,
) -> futures_util::future::BoxFuture<'static, Option<Permit>> {
    let downloads = Arc::clone(downloads);
    let ask = Ask {
        pool,
        workload,
        weight: 1,
        need: need.clone(),
    };
    async move { downloads.acquire(ask).await }.boxed()
}

/// Playback's read-ahead leaves slots free that only a read that waits may take: at once,
/// also when the request was read-ahead until now. The free slots stay closed to the
/// download queue meanwhile, and another pool's read-ahead is not held back.
#[tokio::test]
async fn read_ahead_leaves_slots_for_what_a_read_waits_for() {
    let downloads = Downloads::new(6, 0);
    let (near, far) = (downloads.join(2), downloads.join(1));
    let ahead = Need::default;
    let stream = |pool, need: &Need| ask(&downloads, pool, Workload::Stream, need);

    let first = stream(near, &ahead()).now_or_never().expect("one");
    let _second = stream(near, &ahead()).now_or_never().expect("two");
    let soon = Need::default();
    let (mut third, mut fourth) = (stream(near, &ahead()), stream(near, &soon));
    assert!((&mut third).now_or_never().is_none(), "the limit is 2");
    assert!((&mut fourth).now_or_never().is_none());
    let mut queue = ask(&downloads, near, Workload::Queue, &Need::now());
    assert!(
        (&mut queue).now_or_never().is_none(),
        "a stream waits, so the download queue does"
    );

    let _other = stream(far, &ahead()).now_or_never().expect("its own limit");
    let read = stream(near, &Need::now()).now_or_never().expect("a read");
    soon.raise();
    let _raised = (&mut fourth)
        .now_or_never()
        .expect("a read waits for it now");
    assert!((&mut third).now_or_never().is_none());

    assert!((&mut queue).now_or_never().is_none());

    drop(first);
    let _third = (&mut third).now_or_never().expect("a slot of the limit");
    assert!((&mut queue).now_or_never().is_some(), "no stream waits");

    let mut more = stream(far, &ahead());
    assert!((&mut more).now_or_never().is_none());
    drop(read);
    assert!((&mut more).now_or_never().is_none(), "its limit is 1");
    downloads.set_ahead(far, 2);
    assert!((&mut more).now_or_never().is_some(), "a deeper pipeline");
}

/// A read-ahead request that gives up, as at a seek, lets the download queue have the
/// free slots it kept from it.
#[tokio::test]
async fn a_read_ahead_that_leaves_lets_the_queue_go_on() {
    let downloads = Downloads::new(4, 0);
    let pool = downloads.join(1);
    let ahead = Need::default;
    let _first = ask(&downloads, pool, Workload::Stream, &ahead())
        .now_or_never()
        .expect("one");
    let mut second = ask(&downloads, pool, Workload::Stream, &ahead());
    assert!((&mut second).now_or_never().is_none(), "the limit is 1");
    let mut queue = ask(&downloads, pool, Workload::Queue, &Need::now());
    assert!((&mut queue).now_or_never().is_none());
    drop(second);
    assert!((&mut queue).now_or_never().is_some());
}

/// Nobody waits for a download, so its read-ahead keeps its turn: a job that reads its
/// files as a player would is not held back by one that asks for every article at once.
#[tokio::test]
async fn downloads_share_the_slots_in_the_order_they_asked() {
    let downloads = Downloads::new(1, 0);
    let pool = downloads.join(1);
    let queue = |need: Need| ask(&downloads, pool, Workload::Queue, &need);
    let held = queue(Need::now()).now_or_never().expect("the slot");
    let (mut ahead, mut now) = (queue(Need::default()), queue(Need::now()));
    assert!((&mut ahead).now_or_never().is_none());
    assert!((&mut now).now_or_never().is_none());
    drop(held);
    assert!((&mut now).now_or_never().is_none());
    assert!((&mut ahead).now_or_never().is_some(), "it asked first");
}
