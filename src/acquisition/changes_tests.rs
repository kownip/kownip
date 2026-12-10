//! What the grab and request stores announce: each write names its row,
//! grabs to administrators only, requests to administrators and the owner.

use serde_json::json;
use tokio::sync::broadcast::Receiver;

use super::grab::{state, GrabStore};
use super::http_tests::{grab, request};
use super::requests::RequestStore;
use moss_platform::changes::{Batch, Change};
use moss_platform::db::dbtest;
use moss_platform::timestamp::Timestamp;

/// Every change published since the last call, in order.
fn announced(rx: &mut Receiver<Batch>) -> Vec<Change> {
    let mut out = Vec::new();
    while let Ok(batch) = rx.try_recv() {
        out.extend(batch.iter().cloned());
    }
    out
}

#[tokio::test]
async fn every_grab_write_announces_the_grab_to_admins() {
    let t = dbtest::open_test_db().await;
    let store = GrabStore::new(t.db().clone());
    let mut rx = t.db().changes().subscribe();
    let now = Timestamp(1_700_000_200_000);

    // No client or indexer rows: the grab names neither.
    let mut g = grab("g1", "c1", "item-1", json!({"kind": "movie"}));
    (g.client_id, g.indexer_id) = (None, None);
    store.insert(&g).await.expect("insert");
    assert_eq!(announced(&mut rx), vec![Change::grab("g1")], "made");
    store.mark_missing("g1", now).await.expect("missing");
    assert_eq!(
        announced(&mut rx),
        vec![Change::grab("g1")],
        "missed a poll"
    );
    store
        .set_state("g1", state::IMPORTING, None, now)
        .await
        .expect("state");
    assert_eq!(announced(&mut rx), vec![Change::grab("g1")], "a new state");
    assert_eq!(store.reset_importing(now).await.expect("reset"), 1);
    assert_eq!(announced(&mut rx), vec![Change::grab("g1")], "reset");
    assert_eq!(store.reset_importing(now).await.expect("reset"), 0);
    assert_eq!(announced(&mut rx), Vec::new(), "nothing to reset");
}

#[tokio::test]
async fn every_request_write_announces_the_request_to_its_owner() {
    let t = dbtest::open_test_db().await;
    let store = RequestStore::new(t.db().clone());
    let mut rx = t.db().changes().subscribe();
    let mine = || vec![Change::request("r1", "alice")];

    let mut r = request("r1", "alice", "m1", None);
    store.insert(&r).await.expect("insert");
    assert_eq!(announced(&mut rx), mine(), "made");
    r.state = "grabbed".into();
    store.save(&r).await.expect("save");
    assert_eq!(announced(&mut rx), mine(), "a new state");
    store.save_options(&r).await.expect("options");
    assert_eq!(announced(&mut rx), mine(), "options");
    store.save_scope(&r).await.expect("scope");
    assert_eq!(announced(&mut rx), mine(), "scope");
    store.set_job("r1", "j1").await.expect("job");
    assert_eq!(announced(&mut rx), mine(), "its search job");
    store
        .set_retry("r1", Some(Timestamp(1)), 1)
        .await
        .expect("retry");
    assert_eq!(announced(&mut rx), mine(), "a retry");
    let now = Timestamp(1_700_000_300_000);
    assert!(store
        .widen_episodes("r1", &[], &[1, 2], now)
        .await
        .expect("widen"));
    assert_eq!(announced(&mut rx), mine(), "wider");
    assert!(!store
        .widen_episodes("r1", &[], &[3], now)
        .await
        .expect("widen"));
    assert_eq!(announced(&mut rx), Vec::new(), "a lost compare and swap");
    store.set_job("unknown", "j1").await.expect("job");
    assert_eq!(announced(&mut rx), Vec::new(), "no such request");
}
