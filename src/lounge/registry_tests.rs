//! The room actor and registry tests. Time is paused; the test clock follows
//! tokio's clock.

use std::time::Duration;

use tokio::time::Instant;

use super::*;
use crate::lounge::actor::{ConnectRequest, Connection, JoinError, JoinOutcome, ServerEvent};
use crate::lounge::deps::fake::FakeDeps;
use crate::lounge::deps::ItemFile;
use crate::lounge::mem_store::MemStore;
use crate::lounge::room::{Caps, Command, Phase};
use crate::lounge::store::Store;
use crate::platform::db::dbtest;

const T0: i64 = 1_793_275_200_000;
const DAY_MS: i64 = 24 * 60 * 60 * 1000;

struct Fx {
    reg: Registry,
    store: Arc<MemStore>,
    deps: Arc<FakeDeps>,
    clock: Clock,
}

fn test_clock() -> Clock {
    let base = Instant::now();
    Arc::new(move || Timestamp(T0 + base.elapsed().as_millis() as i64))
}

fn fixture() -> Fx {
    let store = Arc::new(MemStore::default());
    let deps = Arc::new(FakeDeps::default());
    let clock = test_clock();
    let reg = Registry::new(
        store.clone(),
        deps.clone(),
        clock.clone(),
        CancellationToken::new(),
    );
    Fx {
        reg,
        store,
        deps,
        clock,
    }
}

async fn settle() {
    tokio::time::sleep(Duration::from_millis(50)).await;
}

async fn make(fx: &Fx, user: &str) -> RoomHandle {
    fx.reg
        .create(user.into(), user.into(), Some("item".into()), None, None)
        .await
        .expect("create")
}

fn req(member: &str, user: &str) -> ConnectRequest {
    ConnectRequest {
        member_id: member.into(),
        user_id: user.into(),
        name: member.into(),
        caps: Caps { rate: true },
        has_code: false,
    }
}

/// The next event matching `pick`, skipping others.
async fn expect<T>(conn: &mut Connection, mut pick: impl FnMut(&ServerEvent) -> Option<T>) -> T {
    loop {
        let ev = tokio::time::timeout(Duration::from_secs(10), conn.events.recv())
            .await
            .expect("timed out waiting for an event")
            .expect("connection closed");
        if let Some(v) = pick(&ev) {
            return v;
        }
    }
}

#[tokio::test(start_paused = true)]
async fn create_makes_one_room_per_host() {
    let fx = fixture();
    let room = make(&fx, "u1").await;
    assert!(!room.snapshot().await.name.is_empty());
    assert_eq!(room.code().len(), 10);
    assert!(room.code().bytes().all(|b| CODE_ALPHABET.contains(&b)));
    let again = fx
        .reg
        .create("u1".into(), "u1".into(), Some("item".into()), None, None)
        .await;
    assert!(matches!(again, Err(CreateError::UserInRoom)));
    let missing = fx
        .reg
        .create("u2".into(), "u2".into(), Some("missing".into()), None, None)
        .await;
    assert!(matches!(missing, Err(CreateError::NoFile)));
    let bad = fx
        .reg
        .create(
            "u2".into(),
            "u2".into(),
            Some("item".into()),
            None,
            Some("  ".into()),
        )
        .await;
    assert!(matches!(bad, Err(CreateError::BadName("empty"))));
    let lower = room.code().to_lowercase();
    let dashed = format!("{}-{}", &lower[..5], &lower[5..]);
    assert_eq!(fx.reg.by_code(&dashed).expect("by code").id(), room.id());
    assert_eq!(fx.reg.current("u1").await.expect("current").id(), room.id());
    assert!(fx.reg.current("u2").await.is_none());
}

#[tokio::test(start_paused = true)]
async fn two_devices_share_state_and_members() {
    let fx = fixture();
    let room = make(&fx, "u1").await;
    let mut a = room.connect(req("a", "u1")).await.expect("a");
    a.send(Command::Here).await;
    let mut b = room.connect(req("b", "u2")).await.expect("b");
    b.send(Command::Here).await;
    let members = expect(&mut a, |e| match e {
        ServerEvent::Members(m) if m.len() == 2 => Some(m.clone()),
        _ => None,
    })
    .await;
    assert!(members.iter().all(|m| m.connected));
    let rev = a.snapshot.borrow().rev;
    assert_eq!(b.snapshot.borrow().rev, rev);
    b.send(Command::Play { seen_rev: rev }).await;
    a.snapshot.changed().await.expect("a changed");
    b.snapshot.changed().await.expect("b changed");
    assert!(a.snapshot.borrow().rev > rev);
    assert_ne!(a.snapshot.borrow().phase, Phase::Paused);
    assert_eq!(a.snapshot.borrow().rev, b.snapshot.borrow().rev);
    let _ = expect(&mut b, |e| {
        matches!(e, ServerEvent::Members(_)).then_some(())
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_gate_deadline_drives_a_tick() {
    let fx = fixture();
    let room = make(&fx, "u1").await;
    let a = room.connect(req("a", "u1")).await.expect("a");
    a.send(Command::Here).await;
    let b = room.connect(req("b", "u2")).await.expect("b");
    b.send(Command::Here).await;
    settle().await;
    let rev = room.snapshot().await.rev;
    a.send(Command::Ready {
        rev,
        position_ms: 0,
    })
    .await;
    b.send(Command::Ready {
        rev,
        position_ms: 0,
    })
    .await;
    settle().await;
    a.send(Command::Seek { position_ms: 1000 }).await;
    settle().await;
    let waiting = room.snapshot().await;
    assert!(
        matches!(waiting.phase, Phase::Waiting { .. }),
        "{:?}",
        waiting.phase
    );
    a.send(Command::Play {
        seen_rev: waiting.rev,
    })
    .await;
    settle().await;
    assert!(matches!(
        room.snapshot().await.phase,
        Phase::Waiting { resume: true, .. }
    ));
    tokio::time::sleep(Duration::from_secs(6)).await;
    assert_eq!(room.snapshot().await.phase, Phase::Playing);
}

#[tokio::test(start_paused = true)]
async fn a_slow_consumer_is_dropped_and_the_room_goes_on() {
    let fx = fixture();
    let room = make(&fx, "u1").await;
    let mut a = room.connect(req("a", "u1")).await.expect("a");
    a.send(Command::Here).await;
    let _b = room.connect(req("b", "u2")).await.expect("b");
    _b.send(Command::Here).await;
    let mut last = Vec::new();
    for _ in 0..40 {
        let c = room.connect(req("c", "u3")).await.expect("c");
        c.send(Command::Here).await;
        settle().await;
        drop(c);
        settle().await;
        while let Ok(ev) = a.events.try_recv() {
            if let ServerEvent::Members(m) = ev {
                last = m;
            }
        }
    }
    let connected = |id: &str| last.iter().find(|m| m.id == id).map(|m| m.connected);
    assert_eq!(connected("a"), Some(true));
    assert_eq!(connected("b"), Some(false), "b never read and was dropped");
    assert_eq!(connected("c"), Some(false));
    let rev = room.snapshot().await.rev;
    a.send(Command::Play { seen_rev: rev }).await;
    a.snapshot.changed().await.expect("room still runs");
}

#[tokio::test(start_paused = true)]
async fn the_end_of_an_item_moves_to_the_next() {
    let fx = fixture();
    fx.deps.set_file(
        "e1",
        ItemFile {
            item_id: "e1".into(),
            file_id: "f1".into(),
            duration_ms: 2000,
        },
    );
    fx.deps.set_next(
        "e1",
        ItemFile {
            item_id: "e2".into(),
            file_id: "f2".into(),
            duration_ms: 600_000,
        },
    );
    let room = fx
        .reg
        .create("u1".into(), "u1".into(), Some("e1".into()), None, None)
        .await
        .expect("create");
    let a = room.connect(req("a", "u1")).await.expect("a");
    a.send(Command::Here).await;
    settle().await;
    let rev = room.snapshot().await.rev;
    a.send(Command::Play { seen_rev: rev }).await;
    tokio::time::sleep(Duration::from_secs(4)).await;
    let snap = room.snapshot().await;
    assert_eq!(snap.phase, Phase::Ended);
    let up = snap.up_next.expect("up next");
    assert_eq!(up.item_id, "e2");
    assert!(up.at.is_some());
    tokio::time::sleep(Duration::from_secs(11)).await;
    let snap = room.snapshot().await;
    assert_eq!(snap.item_id.as_deref(), Some("e2"));
    assert_eq!(snap.file_id.as_deref(), Some("f2"));
    assert!(matches!(snap.phase, Phase::Waiting { resume: true, .. }));
}

#[tokio::test(start_paused = true)]
async fn a_join_request_is_approved_by_the_host() {
    let fx = fixture();
    fx.deps.deny("u2", "item");
    let room = make(&fx, "u1").await;
    let mut a = room.connect(req("a", "u1")).await.expect("a");
    a.send(Command::Here).await;
    assert_eq!(
        room.connect(req("b", "u2")).await.err(),
        Some(JoinError::NeedShare)
    );
    let asker = room.clone();
    let task = tokio::spawn(async move { asker.request_join("u2", "u2").await });
    let users = expect(&mut a, |e| match e {
        ServerEvent::SharePrompt { kind, users, .. } if *kind == "join" => Some(users.clone()),
        _ => None,
    })
    .await;
    assert_eq!(
        users,
        vec![crate::lounge::room::NamedUser {
            user_id: "u2".into(),
            name: "u2".into()
        }]
    );
    a.send(Command::ShareDecision {
        user_id: "u2".into(),
        allow: true,
    })
    .await;
    assert_eq!(task.await.expect("join"), JoinOutcome::Approved);
    room.connect(req("b", "u2")).await.expect("now allowed");
}

#[tokio::test(start_paused = true)]
async fn sharing_a_non_shareable_item_is_refused() {
    let fx = fixture();
    fx.deps.deny("u2", "item");
    fx.deps.forbid_sharing("item");
    let room = make(&fx, "u1").await;
    let mut a = room.connect(req("a", "u1")).await.expect("a");
    a.send(Command::Here).await;
    a.send(Command::Share {
        user_ids: vec!["u2".into()],
    })
    .await;
    expect(&mut a, |e| {
        matches!(e, ServerEvent::Error("not_shareable")).then_some(())
    })
    .await;
    assert_eq!(
        room.connect(req("b", "u2")).await.err(),
        Some(JoinError::NeedShare),
        "no pass was granted"
    );
    // A join request is denied without a prompt.
    assert_eq!(room.request_join("u2", "u2").await, JoinOutcome::Denied);
}

#[tokio::test(start_paused = true)]
async fn a_join_request_without_an_answer_is_denied() {
    let fx = fixture();
    fx.deps.deny("u2", "item");
    let room = make(&fx, "u1").await;
    let _a = room.connect(req("a", "u1")).await.expect("a");
    _a.send(Command::Here).await;
    let asker = room.clone();
    let task = tokio::spawn(async move { asker.request_join("u2", "u2").await });
    tokio::time::sleep(Duration::from_secs(61)).await;
    assert_eq!(task.await.expect("join"), JoinOutcome::Denied);
}

#[tokio::test(start_paused = true)]
async fn a_change_is_saved_and_boot_restores_the_room_paused() {
    let fx = fixture();
    let room = make(&fx, "u1").await;
    let a = room.connect(req("a", "u1")).await.expect("a");
    a.send(Command::Here).await;
    settle().await;
    let rev = room.snapshot().await.rev;
    a.send(Command::Play { seen_rev: rev }).await;
    settle().await;
    let snap = room.snapshot().await;
    assert!(snap.rev > rev);
    let saved = fx.store.load_all().await.expect("load");
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].rev, snap.rev);
    let (id, code) = (room.id().to_string(), room.code().to_string());
    drop(a);
    fx.reg.shutdown().await;
    let booted = Registry::boot(
        fx.store.clone(),
        fx.deps.clone(),
        fx.clock.clone(),
        CancellationToken::new(),
    )
    .await
    .expect("boot");
    let restored = booted.by_code(&code).expect("restored");
    assert_eq!(restored.id(), id);
    assert_eq!(restored.snapshot().await.phase, Phase::Paused);
    assert_eq!(booted.current("u1").await.expect("current").id(), id);
    booted.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn the_idle_sweep_ends_a_room_idle_for_eight_days() {
    let fx = fixture();
    let room = make(&fx, "u1").await;
    let id = room.id().to_string();
    let old = Timestamp((fx.clock)().0 - 8 * DAY_MS);
    fx.store.touch(&id, old).await.expect("touch");
    fx.reg.sweep_once().await;
    settle().await;
    assert!(fx.store.load_all().await.expect("load").is_empty());
    assert!(fx.reg.by_id(&id).is_none());
    assert!(room.is_closed());
}

#[tokio::test(start_paused = true)]
async fn boot_deletes_rooms_idle_for_over_a_week() {
    let fx = fixture();
    let room = make(&fx, "u1").await;
    fx.reg.shutdown().await;
    let old = Timestamp((fx.clock)().0 - 8 * DAY_MS);
    fx.store.touch(room.id(), old).await.expect("touch");
    let booted = Registry::boot(
        fx.store.clone(),
        fx.deps.clone(),
        fx.clock.clone(),
        CancellationToken::new(),
    )
    .await
    .expect("boot");
    assert!(booted.by_id(room.id()).is_none());
    assert!(fx.store.load_all().await.expect("load").is_empty());
    booted.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn shutdown_saves_and_stops_every_actor() {
    let fx = fixture();
    let r1 = make(&fx, "u1").await;
    let r2 = make(&fx, "u2").await;
    let a = r1.connect(req("a", "u1")).await.expect("a");
    a.send(Command::Here).await;
    settle().await;
    let rev = r1.snapshot().await.rev;
    a.send(Command::Play { seen_rev: rev }).await;
    settle().await;
    fx.reg.shutdown().await;
    assert!(r1.is_closed() && r2.is_closed());
    let saved = fx.store.load_all().await.expect("load");
    assert_eq!(saved.len(), 2);
    let s1 = saved.iter().find(|s| s.id == r1.id()).expect("r1");
    assert_eq!(s1.rev, r1.snapshot().await.rev);
}

/// Real time, real SQLite: create, connect, play, and the new rev is stored.
#[tokio::test]
async fn the_real_store_keeps_the_rev_after_a_play() {
    let db = dbtest::open_test_db().await;
    db.query(
        "INSERT INTO users (id, username, display_name, created_at, updated_at) VALUES ('u1', 'u1', 'u1', 1, 1)",
    )
    .execute(db.db())
    .await
    .expect("user");
    let store = Arc::new(Store::new((*db).clone()));
    let reg = Registry::new(
        store.clone(),
        Arc::new(FakeDeps::default()),
        Arc::new(Timestamp::now),
        CancellationToken::new(),
    );
    let room = reg
        .create("u1".into(), "u1".into(), Some("item".into()), None, None)
        .await
        .expect("create");
    let mut a = room.connect(req("a", "u1")).await.expect("a");
    a.send(Command::Here).await;
    let rev = a.snapshot.borrow().rev;
    a.send(Command::Play { seen_rev: rev }).await;
    a.snapshot.changed().await.expect("changed");
    let want = a.snapshot.borrow().rev;
    assert!(want > rev);
    let mut saved = 0;
    for _ in 0..100 {
        saved = store.load_all().await.expect("load")[0].rev;
        if saved == want {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(saved, want);
    reg.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn the_host_is_host_again_after_three_days_away() {
    let fx = fixture();
    let room = make(&fx, "u1").await;
    let a = room.connect(req("a", "u1")).await.expect("host");
    a.send(Command::Here).await;
    let _b = room.connect(req("b", "u2")).await.expect("member");
    _b.send(Command::Here).await;
    settle().await;
    drop(a);
    tokio::time::sleep(Duration::from_secs(60)).await;
    let snap = room.snapshot().await;
    assert_eq!(snap.acting_host.as_deref(), Some("b"), "b acts meanwhile");

    drop(_b);
    tokio::time::sleep(Duration::from_secs(3 * 24 * 60 * 60)).await;
    assert!(
        fx.reg.by_id(room.id()).is_some(),
        "nobody connected: the room waits"
    );
    assert_eq!(room.snapshot().await.phase, Phase::Paused);

    let _a = room.connect(req("a", "u1")).await.expect("host returns");
    _a.send(Command::Here).await;
    settle().await;
    let snap = room.snapshot().await;
    assert_eq!(snap.host, "u1");
    assert_eq!(snap.acting_host, None, "the host has everything at once");
    assert_eq!(
        fx.reg.current("u1").await.expect("auto-rejoin").id(),
        room.id()
    );
}

#[tokio::test(start_paused = true)]
async fn the_minute_sweep_catches_an_access_change_that_sent_no_notice() {
    let fx = fixture();
    let reg = Registry::boot(
        fx.store.clone(),
        fx.deps.clone(),
        fx.clock.clone(),
        CancellationToken::new(),
    )
    .await
    .expect("boot");
    let room = reg
        .create("u1".into(), "u1".into(), Some("item".into()), None, None)
        .await
        .expect("create");
    let _a = room.connect(req("a", "u1")).await.expect("host");
    _a.send(Command::Here).await;
    let mut b = room.connect(req("b", "u2")).await.expect("member");
    b.send(Command::Here).await;
    // The access store changes and nobody tells the registry.
    fx.deps.deny("u2", "item");
    tokio::time::sleep(Duration::from_secs(30)).await;
    while let Ok(ev) = b.events.try_recv() {
        assert!(
            !matches!(ev, ServerEvent::Removed(_)),
            "not before the sweep"
        );
    }
    tokio::time::sleep(Duration::from_secs(31)).await;
    expect(&mut b, |e| {
        matches!(e, ServerEvent::Removed(_)).then_some(())
    })
    .await;
    reg.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn end_tells_every_member_and_deletes_the_room() {
    let fx = fixture();
    let room = make(&fx, "u1").await;
    let host = room.connect(req("a", "u1")).await.expect("host");
    host.send(Command::Here).await;
    let mut guest = room.connect(req("b", "u2")).await.expect("guest");
    guest.send(Command::Here).await;
    settle().await;
    host.send(Command::End).await;
    let reason = expect(&mut guest, |e| match e {
        ServerEvent::Ended(reason) => Some(*reason),
        _ => None,
    })
    .await;
    assert_eq!(reason, "host_ended");
    settle().await;
    assert!(fx.store.load_all().await.expect("load").is_empty());
    assert!(fx.reg.by_id(room.id()).is_none());
}

// ---- rooms without a title and set_item (L13) ----

async fn make_idle(fx: &Fx, user: &str) -> RoomHandle {
    fx.reg
        .create(user.into(), user.into(), None, None, None)
        .await
        .expect("create idle")
}

fn set_item(item: &str) -> Command {
    Command::SetItem {
        item_id: item.into(),
        file_id: None,
    }
}

#[tokio::test(start_paused = true)]
async fn an_idle_room_survives_a_restart_idle() {
    let fx = fixture();
    let room = make_idle(&fx, "u1").await;
    let snap = room.snapshot().await;
    assert_eq!(
        (snap.phase, snap.item_id, snap.file_id),
        (Phase::Idle, None, None)
    );
    let a = room.connect(req("a", "u1")).await.expect("a");
    a.send(Command::Here).await;
    settle().await;
    let (id, code) = (room.id().to_string(), room.code().to_string());
    let saved = fx.store.load_all().await.expect("load");
    assert_eq!(saved[0].item_id, None);
    drop(a);
    fx.reg.shutdown().await;
    let booted = Registry::boot(
        fx.store.clone(),
        fx.deps.clone(),
        fx.clock.clone(),
        CancellationToken::new(),
    )
    .await
    .expect("boot");
    let restored = booted.by_code(&code).expect("restored");
    assert_eq!(restored.id(), id);
    let snap = restored.snapshot().await;
    assert_eq!((snap.phase, snap.item_id), (Phase::Idle, None));
    booted.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn set_item_gives_an_idle_room_its_title() {
    let fx = fixture();
    let room = make_idle(&fx, "u1").await;
    let a = room.connect(req("a", "u1")).await.expect("a");
    a.send(Command::Here).await;
    a.send(set_item("e1")).await;
    settle().await;
    let snap = room.snapshot().await;
    assert_eq!(snap.item_id.as_deref(), Some("e1"));
    assert_eq!(snap.file_id.as_deref(), Some("file"));
    assert!(matches!(snap.phase, Phase::Waiting { resume: false, .. }));
    assert_eq!(snap.changed_by.as_deref(), Some("a"));
    let saved = fx.store.load_all().await.expect("load");
    assert_eq!(saved[0].item_id.as_deref(), Some("e1"));
}

#[tokio::test(start_paused = true)]
async fn set_item_reports_unknown_items_non_hosts_and_missing_access() {
    let fx = fixture();
    let room = make_idle(&fx, "u1").await;
    let mut a = room.connect(req("a", "u1")).await.expect("a");
    a.send(Command::Here).await;
    let mut b = room.connect(req("b", "u2")).await.expect("b");
    b.send(Command::Here).await;
    a.send(set_item("missing-item")).await;
    expect(&mut a, |e| {
        matches!(e, ServerEvent::Error("no_file")).then_some(())
    })
    .await;
    b.send(set_item("e1")).await;
    expect(&mut b, |e| {
        matches!(e, ServerEvent::Error("not_allowed")).then_some(())
    })
    .await;
    fx.deps.deny("u1", "e2");
    a.send(set_item("e2")).await;
    expect(&mut a, |e| {
        matches!(e, ServerEvent::Error("not_allowed")).then_some(())
    })
    .await;
    assert_eq!(room.snapshot().await.item_id, None);
}

#[tokio::test(start_paused = true)]
async fn set_item_asks_the_host_about_members_without_access() {
    let fx = fixture();
    fx.deps.deny("u2", "e1");
    let room = make_idle(&fx, "u1").await;
    let mut a = room.connect(req("a", "u1")).await.expect("a");
    a.send(Command::Here).await;
    let _b = room.connect(req("b", "u2")).await.expect("b");
    _b.send(Command::Here).await;
    a.send(set_item("e1")).await;
    let (users, item, shareable) = expect(&mut a, |e| match e {
        ServerEvent::SharePrompt {
            kind: "item",
            users,
            item_id,
            shareable,
        } => Some((users.clone(), item_id.clone(), *shareable)),
        _ => None,
    })
    .await;
    assert_eq!(users.len(), 1);
    assert_eq!(users[0].user_id, "u2");
    assert_eq!((item.as_str(), shareable), ("e1", true));
    assert_eq!(room.snapshot().await.item_id, None, "nothing changes yet");
    a.send(Command::NextDecision {
        choice: crate::lounge::room::NextChoice::Share,
    })
    .await;
    settle().await;
    assert_eq!(room.snapshot().await.item_id.as_deref(), Some("e1"));
    let info = room.pass_info("u2").await.expect("info");
    assert!(info.holds_pass);
}

#[tokio::test(start_paused = true)]
async fn sharing_a_new_title_the_library_does_not_share_is_refused() {
    let fx = fixture();
    fx.deps.deny("u2", "e1");
    fx.deps.forbid_sharing("e1");
    let room = make_idle(&fx, "u1").await;
    let mut a = room.connect(req("a", "u1")).await.expect("a");
    a.send(Command::Here).await;
    let _b = room.connect(req("b", "u2")).await.expect("b");
    _b.send(Command::Here).await;
    a.send(set_item("e1")).await;
    expect(&mut a, |e| match e {
        ServerEvent::SharePrompt {
            kind: "item",
            shareable: false,
            ..
        } => Some(()),
        _ => None,
    })
    .await;
    a.send(Command::NextDecision {
        choice: crate::lounge::room::NextChoice::Share,
    })
    .await;
    expect(&mut a, |e| {
        matches!(e, ServerEvent::Error("not_shareable")).then_some(())
    })
    .await;
    assert_eq!(room.snapshot().await.item_id, None);
}

#[tokio::test(start_paused = true)]
async fn the_item_prompt_times_out_in_a_running_room() {
    let fx = fixture();
    fx.deps.deny("u2", "e1");
    let room = make(&fx, "u1").await;
    let a = room.connect(req("a", "u1")).await.expect("a");
    a.send(Command::Here).await;
    let _b = room.connect(req("b", "u2")).await.expect("b");
    _b.send(Command::Here).await;
    a.send(set_item("e1")).await;
    settle().await;
    tokio::time::sleep(Duration::from_secs(61)).await;
    a.send(Command::NextDecision {
        choice: crate::lounge::room::NextChoice::Without,
    })
    .await;
    settle().await;
    let snap = room.snapshot().await;
    assert_eq!(snap.item_id.as_deref(), Some("item"));
    assert_eq!(room.members().await.len(), 2);
}

#[tokio::test(start_paused = true)]
async fn a_playing_room_pauses_when_its_last_watcher_leaves_the_player() {
    let fx = fixture();
    let room = make(&fx, "u1").await;
    let a = room.connect(req("a", "u1")).await.expect("a");
    a.send(Command::Here).await;
    // b is connected for the widget only.
    let _b = room.connect(req("b", "u2")).await.expect("b");
    settle().await;
    let rev = room.snapshot().await.rev;
    a.send(Command::Ready {
        rev,
        position_ms: 0,
    })
    .await;
    settle().await;
    let rev = room.snapshot().await.rev;
    a.send(Command::Play { seen_rev: rev }).await;
    settle().await;
    assert_eq!(
        room.snapshot().await.phase,
        Phase::Playing,
        "b never holds the gate"
    );
    tokio::time::sleep(Duration::from_secs(2)).await;
    a.send(Command::Away).await;
    settle().await;
    let snap = room.snapshot().await;
    assert_eq!(snap.phase, Phase::Paused);
    assert!(snap.position_ms > 0);
    assert_eq!(snap.acting_host, None, "the host is still connected");
}
