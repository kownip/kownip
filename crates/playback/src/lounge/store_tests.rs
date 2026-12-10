//! The saved-room store tests.

use super::*;
use crate::lounge::room::{Access, Control, SavedMember, StallPolicy};
use moss_platform::db::dbtest;
use moss_platform::timestamp::{Duration, SECOND};

async fn fixture() -> (Store, dbtest::TestDb) {
    let database = dbtest::open_test_db().await;
    for id in ["u1", "u2", "u3", "u4"] {
        database
            .query(
                "INSERT INTO users (id, username, display_name, created_at, updated_at) VALUES (?, ?, ?, 1, 1)",
            )
            .bind(id)
            .bind(id)
            .bind(id)
            .execute(database.db())
            .await
            .expect("user");
    }
    (Store::new((*database).clone()), database)
}

fn saved(id: &str, code: &str, users: &[&str]) -> SavedRoom {
    SavedRoom {
        id: id.into(),
        code: code.into(),
        host: users.first().copied().unwrap_or("u1").into(),
        item_id: Some("item".into()),
        file_id: Some("file".into()),
        duration_ms: 600_000,
        settings: Settings {
            name: "Movie night".into(),
            control: Control::Host,
            stall_policy: StallPolicy::Always,
            auto_next: false,
            access: Access::Hidden,
            max_members: 5,
            gate_timeout: Duration(7 * SECOND.0),
        },
        phase: SavedPhase::Playing,
        position_ms: 1234,
        anchor: Timestamp(5000),
        rev: 9,
        created_at: Timestamp(100),
        last_active_at: Timestamp(6000),
        members: users
            .iter()
            .enumerate()
            .map(|(i, u)| SavedMember {
                user_id: (*u).into(),
                name: format!("name-{u}"),
                joined_at: Timestamp(200 + i as i64),
            })
            .collect(),
        invited: vec!["u3".into()],
        passes: vec!["u4".into()],
    }
}

#[tokio::test]
async fn save_then_load_all_round_trips_every_field() {
    let (store, _db) = fixture().await;
    let room = saved("r1", "AAA", &["u1", "u2"]);
    store.save(&room).await.expect("save");
    assert_eq!(store.load_all().await.expect("load"), vec![room]);
}

#[tokio::test]
async fn saving_again_replaces_members_invites_and_passes() {
    let (store, _db) = fixture().await;
    let mut room = saved("r1", "AAA", &["u1", "u2"]);
    store.save(&room).await.expect("save");
    room.members.remove(1);
    room.invited = vec![];
    room.passes = vec!["u2".into(), "u3".into()];
    room.rev = 10;
    store.save(&room).await.expect("save again");
    let loaded = store.load_all().await.expect("load");
    assert_eq!(loaded, vec![room]);
    assert_eq!(store.room_of_user("u2").await.expect("room"), None);
}

#[tokio::test]
async fn delete_cascades() {
    let (store, db) = fixture().await;
    store
        .save(&saved("r1", "AAA", &["u1", "u2"]))
        .await
        .expect("save");
    store.delete("r1").await.expect("delete");
    assert!(store.load_all().await.expect("load").is_empty());
    for table in ["lounge_members", "lounge_invites", "lounge_passes"] {
        let row = db
            .query(&format!("SELECT COUNT(*) FROM {table}"))
            .fetch_one(db.db())
            .await
            .expect("count");
        assert_eq!(row.get_index::<i64>(0).expect("n"), 0, "{table}");
    }
}

#[tokio::test]
async fn idle_since_lists_rooms_before_the_cutoff() {
    let (store, _db) = fixture().await;
    let mut old = saved("old", "AAA", &["u1"]);
    old.last_active_at = Timestamp(1000);
    let mut fresh = saved("fresh", "BBB", &["u2"]);
    fresh.last_active_at = Timestamp(9000);
    store.save(&old).await.expect("save");
    store.save(&fresh).await.expect("save");
    assert_eq!(
        store.idle_since(Timestamp(5000)).await.expect("idle"),
        vec!["old".to_string()]
    );
    store.touch("old", Timestamp(7000)).await.expect("touch");
    assert!(store
        .idle_since(Timestamp(5000))
        .await
        .expect("idle")
        .is_empty());
}

#[tokio::test]
async fn room_of_user_finds_the_room() {
    let (store, _db) = fixture().await;
    store
        .save(&saved("r1", "AAA", &["u1", "u2"]))
        .await
        .expect("save");
    assert_eq!(
        store.room_of_user("u2").await.expect("room"),
        Some("r1".to_string())
    );
    assert_eq!(store.room_of_user("u3").await.expect("room"), None);
}

#[tokio::test]
async fn a_user_in_two_rooms_is_refused() {
    let (store, _db) = fixture().await;
    store
        .save(&saved("r1", "AAA", &["u1", "u2"]))
        .await
        .expect("save");
    let err = store
        .save(&saved("r2", "BBB", &["u3", "u2"]))
        .await
        .expect_err("second room");
    assert!(
        matches!(&err, StoreError::UserInAnotherRoom(u) if u == "u2"),
        "{err:?}"
    );
    // The failed save left nothing behind.
    assert_eq!(store.load_all().await.expect("load").len(), 1);
}

#[tokio::test]
async fn a_room_with_no_title_is_stored_with_null_item_and_file() {
    let (store, _db) = fixture().await;
    let mut room = saved("idle", "IDLE", &["u1"]);
    room.item_id = None;
    room.file_id = None;
    room.phase = SavedPhase::Idle;
    room.duration_ms = 0;
    store.save(&room).await.expect("save");
    let loaded = store.load_all().await.expect("load");
    assert_eq!(loaded, vec![room]);
}
