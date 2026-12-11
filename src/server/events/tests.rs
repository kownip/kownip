//! The feed: who hears what, merging, and a feed that falls behind. The
//! socket itself is tested over a real listener in `app_tests_events.rs`.

use super::*;
use moss_platform::changes::Change;

fn change(kind: Kind, ids: &[&str]) -> Frame {
    Frame::Change {
        kind,
        ids: ids.iter().map(|s| s.to_string()).collect(),
    }
}

/// A feed for a user that sees every library.
fn feed(bus: &Bus, user_id: &str, is_admin: bool) -> Feed {
    Feed::new(bus, user(user_id, is_admin), None)
}

fn user(id: &str, is_admin: bool) -> User {
    User {
        id: id.into(),
        is_admin,
        ..User::default()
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
    let mut alice = feed(&bus, "alice", false);
    let mut bob = feed(&bus, "bob", false);
    let mut admin = feed(&bus, "root", true);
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
    let mut alice = feed(&bus, "alice", false);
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
    let mut admin = feed(&bus, "root", true);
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
    let mut admin = feed(&bus, "root", true);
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
    let mut admin = feed(&bus, "root", true);
    // Only batches alice may not hear fill the ring; the feed still loses
    // them and must say so, even for a user.
    let mut alice = feed(&bus, "alice", false);
    for n in 0..3 {
        bus.publish(vec![Change::job(format!("j{n}"))]);
    }
    assert_eq!(ready(&mut admin), Some(Next::Overflow));
    assert_eq!(ready(&mut alice), Some(Next::Overflow));
}

#[test]
fn a_feed_ends_with_its_bus() {
    let bus = Bus::new();
    let mut feed = feed(&bus, "root", true);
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

/// Who sees what, answered only while `open`.
struct Grants {
    libraries: std::sync::Mutex<Vec<String>>,
    open: std::sync::atomic::AtomicBool,
    fail: std::sync::atomic::AtomicBool,
}

impl Grants {
    fn of(libraries: &[&str]) -> Arc<Grants> {
        let grants = Grants {
            libraries: Default::default(),
            open: true.into(),
            fail: false.into(),
        };
        grants.set(libraries);
        Arc::new(grants)
    }

    fn set(&self, libraries: &[&str]) {
        *self.libraries.lock().unwrap() = libraries.iter().map(|s| s.to_string()).collect();
    }
}

#[async_trait::async_trait]
impl identity::Access for Grants {
    async fn libraries(&self, _user_id: &str) -> Result<Vec<String>, identity::Error> {
        use std::sync::atomic::Ordering::SeqCst;
        if !self.open.load(SeqCst) {
            std::future::pending::<()>().await;
        }
        if self.fail.load(SeqCst) {
            return Err("no database".into());
        }
        Ok(self.libraries.lock().unwrap().clone())
    }
}

#[test]
fn a_library_reaches_only_who_may_see_it() {
    let bus = Bus::new();
    let grants = Grants::of(&["films"]);
    let mut alice = Feed::new(&bus, user("alice", false), Some(grants.clone()));
    let mut admin = Feed::new(&bus, user("root", true), Some(Grants::of(&[])));
    let both = || vec![Change::library("films"), Change::library("shows")];
    bus.publish(both());
    assert_eq!(
        ready(&mut alice),
        Some(Next::Frames(vec![change(Kind::Library, &["films"])]))
    );
    assert_eq!(
        ready(&mut admin),
        Some(Next::Frames(vec![change(
            Kind::Library,
            &["films", "shows"]
        )]))
    );

    // A changed grant counts from its own batch on, and is not sent itself.
    grants.set(&["shows"]);
    bus.publish([vec![Change::access()], both()].concat());
    assert_eq!(
        ready(&mut alice),
        Some(Next::Frames(vec![change(Kind::Library, &["shows"])]))
    );
    grants.set(&[]);
    bus.publish(vec![Change::access()]);
    bus.publish(both());
    assert_eq!(ready(&mut alice), None, "nothing alice may hear");
}

#[test]
fn a_change_of_access_lost_to_a_full_ring_still_counts() {
    let bus = Bus::with_backlog(2);
    let grants = Grants::of(&["films"]);
    let mut alice = Feed::new(&bus, user("alice", false), Some(grants.clone()));
    bus.publish(vec![Change::library("films")]);
    assert!(matches!(ready(&mut alice), Some(Next::Frames(_))));
    grants.set(&[]);
    bus.publish(vec![Change::access()]);
    for _ in 0..2 {
        bus.publish(vec![Change::library("films")]);
    }
    assert_eq!(ready(&mut alice), Some(Next::Overflow));
    assert_eq!(ready(&mut alice), None, "nothing alice may hear");
}

#[test]
fn a_wait_dropped_while_it_reads_the_grants_loses_nothing() {
    use std::sync::atomic::Ordering::SeqCst;
    let bus = Bus::new();
    let grants = Grants::of(&["films"]);
    grants.open.store(false, SeqCst);
    let mut alice = Feed::new(&bus, user("alice", false), Some(grants.clone()));
    bus.publish(vec![
        Change::library("films"),
        Change::request("r1", "alice"),
    ]);
    assert_eq!(ready(&mut alice), None, "the read hangs");
    bus.publish(vec![Change::request("r2", "alice")]);
    grants.open.store(true, SeqCst);
    assert_eq!(
        ready(&mut alice),
        Some(Next::Frames(vec![
            change(Kind::Request, &["r1", "r2"]),
            change(Kind::Library, &["films"]),
        ]))
    );
}

#[test]
fn a_failed_read_of_the_grants_resets() {
    use std::sync::atomic::Ordering::SeqCst;
    let bus = Bus::new();
    let grants = Grants::of(&["films"]);
    grants.fail.store(true, SeqCst);
    let mut alice = Feed::new(&bus, user("alice", false), Some(grants.clone()));
    bus.publish(vec![Change::library("films")]);
    assert_eq!(ready(&mut alice), Some(Next::Overflow));
    grants.fail.store(false, SeqCst);
    bus.publish(vec![Change::library("films")]);
    assert!(matches!(ready(&mut alice), Some(Next::Frames(_))));
}
