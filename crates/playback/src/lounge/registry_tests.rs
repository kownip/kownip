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
use moss_platform::db::dbtest;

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
async fn auto_next_asks_to_share_for_pass_only_guests_from_previous_episode() {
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
    fx.deps.deny("u2", "e1");
    fx.deps.deny("u2", "e2");
    let room = fx
        .reg
        .create("u1".into(), "u1".into(), Some("e1".into()), None, None)
        .await
        .expect("create");
    let mut a = room.connect(req("a", "u1")).await.expect("a");
    a.send(Command::Here).await;
    a.send(Command::Share {
        user_ids: vec!["u2".into()],
    })
    .await;
    settle().await;
    let _b = room.connect(req("b", "u2")).await.expect("b");
    _b.send(Command::Here).await;
    settle().await;
    let rev = room.snapshot().await.rev;
    a.send(Command::Play { seen_rev: rev }).await;
    tokio::time::sleep(Duration::from_secs(4)).await;
    // u2 only had a pass for e1, so auto-next must prompt to share e2.
    let users = expect(&mut a, |e| match e {
        ServerEvent::SharePrompt {
            kind: "next",
            users,
            item_id,
            ..
        } if item_id == "e2" => Some(users.clone()),
        _ => None,
    })
    .await;
    assert_eq!(users.len(), 1);
    assert_eq!(users[0].user_id, "u2");
    a.send(Command::NextDecision {
        choice: crate::lounge::room::NextChoice::Share,
    })
    .await;
    settle().await;
    a.send(Command::NextNow).await;
    settle().await;
    assert_eq!(room.snapshot().await.item_id.as_deref(), Some("e2"));
    assert!(room.pass_info("u2").await.expect("pass").holds_pass);
}

#[tokio::test(start_paused = true)]
async fn joining_during_pending_set_item_rechecks_access_for_the_new_member() {
    let fx = fixture();
    fx.deps.set_file(
        "e1",
        ItemFile {
            item_id: "e1".into(),
            file_id: "f1".into(),
            duration_ms: 600_000,
        },
    );
    fx.deps.set_file(
        "e2",
        ItemFile {
            item_id: "e2".into(),
            file_id: "f2".into(),
            duration_ms: 600_000,
        },
    );
    fx.deps.deny("u2", "e2");
    fx.deps.deny("u3", "e1");
    fx.deps.deny("u3", "e2");
    let room = fx
        .reg
        .create("u1".into(), "u1".into(), Some("e1".into()), None, None)
        .await
        .expect("create");
    let mut a = room.connect(req("a", "u1")).await.expect("a");
    a.send(Command::Here).await;
    let _b = room.connect(req("b", "u2")).await.expect("b");
    _b.send(Command::Here).await;
    a.send(Command::Share {
        user_ids: vec!["u3".into()],
    })
    .await;
    settle().await;
    // Host picks e2 while only u1 and u2 are in the room.
    a.send(set_item("e2")).await;
    let first = expect(&mut a, |e| match e {
        ServerEvent::SharePrompt {
            kind: "item",
            users,
            ..
        } => Some(users.clone()),
        _ => None,
    })
    .await;
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].user_id, "u2");

    // u3 joins with its e1 pass before the host answers: the prompt refreshes with u3 included.
    let _c = room.connect(req("c", "u3")).await.expect("c");
    let refreshed = expect(&mut a, |e| match e {
        ServerEvent::SharePrompt {
            kind: "item",
            users,
            ..
        } => Some(users.clone()),
        _ => None,
    })
    .await;
    let ids: Vec<&str> = refreshed.iter().map(|u| u.user_id.as_str()).collect();
    assert_eq!(ids, vec!["u2", "u3"]);

    // Sharing now grants e2 passes to both u2 and u3.
    a.send(Command::NextDecision {
        choice: crate::lounge::room::NextChoice::Share,
    })
    .await;
    settle().await;
    assert_eq!(room.snapshot().await.item_id.as_deref(), Some("e2"));
    assert!(room.pass_info("u2").await.expect("u2 pass").holds_pass);
    assert!(room.pass_info("u3").await.expect("u3 pass").holds_pass);
}
