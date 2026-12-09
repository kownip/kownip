//! The feed: who hears what, merging, and a feed that falls behind. The
//! socket itself is tested over a real listener in `app_tests_events.rs`.

use super::*;
use crate::platform::changes::Change;

fn change(kind: Kind, ids: &[&str]) -> Frame {
    Frame::Change {
        kind,
        ids: ids.iter().map(|s| s.to_string()).collect(),
    }
}

/// What `feed` has waiting now; `None` when nothing is.
fn ready(feed: &mut Feed) -> Option<Next> {
    use futures_util::FutureExt as _;
    feed.next().now_or_never()
}

#[test]
fn a_user_hears_only_their_own_requests() {
    let bus = Bus::new();
    let mut alice = Feed::new(&bus, "alice".into(), false);
    let mut bob = Feed::new(&bus, "bob".into(), false);
    let mut admin = Feed::new(&bus, "root".into(), true);
    bus.publish(vec![
        Change::job("j1"),
        Change::grab("g1"),
        Change::request("r-alice", "alice"),
        Change::request("r-bob", "bob"),
    ]);
    assert_eq!(
        ready(&mut alice),
        Some(Next::Frames(vec![change(Kind::Request, &["r-alice"])]))
    );
    assert_eq!(
        ready(&mut bob),
        Some(Next::Frames(vec![change(Kind::Request, &["r-bob"])]))
    );
    assert_eq!(
        ready(&mut admin),
        Some(Next::Frames(vec![
            change(Kind::Job, &["j1"]),
            change(Kind::Grab, &["g1"]),
            change(Kind::Request, &["r-alice", "r-bob"]),
        ]))
    );
}

#[test]
fn a_user_never_hears_admin_only_kinds() {
    let bus = Bus::new();
    let mut alice = Feed::new(&bus, "alice".into(), false);
    bus.publish(vec![Change::job("j1")]);
    bus.publish(vec![Change::grab("g1")]);
    bus.publish(vec![Change::request("r-bob", "bob")]);
    assert_eq!(ready(&mut alice), None, "nothing alice may hear");
    bus.publish(vec![Change::request("r-alice", "alice")]);
    assert_eq!(
        ready(&mut alice),
        Some(Next::Frames(vec![change(Kind::Request, &["r-alice"])]))
    );
}

#[test]
fn waiting_batches_merge_into_one_frame_per_kind() {
    let bus = Bus::new();
    let mut admin = Feed::new(&bus, "root".into(), true);
    for _ in 0..3 {
        bus.publish(vec![Change::job("j1")]);
    }
    bus.publish(vec![Change::job("j2"), Change::grab("g1")]);
    assert_eq!(
        ready(&mut admin),
        Some(Next::Frames(vec![
            change(Kind::Job, &["j1", "j2"]),
            change(Kind::Grab, &["g1"]),
        ]))
    );
    assert_eq!(ready(&mut admin), None);
}

#[test]
fn a_feed_that_falls_behind_resets_then_goes_on() {
    let bus = Bus::with_backlog(4);
    let mut admin = Feed::new(&bus, "root".into(), true);
    for n in 0..5 {
        bus.publish(vec![Change::job(format!("j{n}"))]);
    }
    assert_eq!(ready(&mut admin), Some(Next::Overflow));
    // What the ring still holds comes next; later changes after it.
    assert_eq!(
        ready(&mut admin),
        Some(Next::Frames(vec![change(
            Kind::Job,
            &["j1", "j2", "j3", "j4"]
        )]))
    );
    bus.publish(vec![Change::job("j5")]);
    assert_eq!(
        ready(&mut admin),
        Some(Next::Frames(vec![change(Kind::Job, &["j5"])]))
    );
}

#[test]
fn a_feed_that_falls_behind_while_merging_resets() {
    let bus = Bus::with_backlog(2);
    let mut admin = Feed::new(&bus, "root".into(), true);
    // Only batches alice may not hear fill the ring; the feed still loses
    // them and must say so, even for a user.
    let mut alice = Feed::new(&bus, "alice".into(), false);
    for n in 0..3 {
        bus.publish(vec![Change::job(format!("j{n}"))]);
    }
    assert_eq!(ready(&mut admin), Some(Next::Overflow));
    assert_eq!(ready(&mut alice), Some(Next::Overflow));
}

#[test]
fn a_feed_ends_with_its_bus() {
    let bus = Bus::new();
    let mut feed = Feed::new(&bus, "root".into(), true);
    drop(bus);
    assert_eq!(ready(&mut feed), Some(Next::Closed));
}

#[test]
fn frames_have_the_lounge_envelope() {
    assert_eq!(
        Frame::Reset {
            reason: "connected"
        }
        .to_json(),
        r#"{"t":"reset","reason":"connected"}"#
    );
    assert_eq!(
        change(Kind::Request, &["r1"]).to_json(),
        r#"{"t":"change","kind":"request","ids":["r1"]}"#
    );
    assert_eq!(
        Frame::Error {
            code: "unauthenticated"
        }
        .to_json(),
        r#"{"t":"error","code":"unauthenticated"}"#
    );
}
