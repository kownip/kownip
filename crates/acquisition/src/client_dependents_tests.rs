//! `stream_sources` seeding and the dependents of a download client. The
//! admin routes over them (the `dependents` rules of a delete and a change,
//! the redownload job, stopping a provider's Usenet engine) are tested in
//! moss: admin/acquisition/client_dependents_tests.rs.

use super::grab::{state as grab_state, GrabRecord, GrabStore};
use super::stream_sources::{self, Dependents, Source};
use crate::testing::client_dependents::*;
use moss_catalog::{OWNER_EPISODE, OWNER_MOVIE};
use moss_platform::timestamp::Timestamp;
use moss_release::Protocol;

// ---- seeding ----

// ---- dependents ----

#[tokio::test]
async fn dependents_count_the_files_of_a_gone_source() {
    let env = env().await;
    let a = settings("A", "usenet", "news.example", "u");
    let b = settings("B", "usenet", "other.example", "u");
    let sab = settings("S", "sabnzbd", "sab.lan", "");
    let clients = vec![
        env.client("a", &a).await,
        env.client("b", &b).await,
        env.client("s", &sab).await,
    ];
    env.file(
        OWNER_MOVIE,
        "m1",
        "m1-1",
        Some(usenet_marker(&key(&a), "1.mkv")),
    )
    .await;
    env.file(
        OWNER_MOVIE,
        "m1",
        "m1-2",
        Some(usenet_marker(&key(&a), "2.mkv")),
    )
    .await;
    env.file(
        OWNER_EPISODE,
        "e1",
        "e1",
        Some(usenet_marker(&key(&a), "3.mkv")),
    )
    .await;
    env.file(
        OWNER_EPISODE,
        "e2",
        "e2",
        Some(usenet_marker(&key(&a), "4.mkv")),
    )
    .await;
    env.file(
        OWNER_MOVIE,
        "m2",
        "m2",
        Some(usenet_marker(&key(&b), "5.mkv")),
    )
    .await;
    GrabStore::new(env.db.db().clone())
        .insert(&grab("g1", "a", grab_state::DOWNLOADING))
        .await
        .unwrap();
    GrabStore::new(env.db.db().clone())
        .insert(&grab("g2", "a", grab_state::IMPORTED))
        .await
        .unwrap();

    // Delete: A's provider goes.
    let gone = stream_sources::gone_on_delete(&clients, "a");
    assert_eq!(gone, Some(Source::Usenet(key(&a))));
    let counts = stream_sources::dependents(env.db.db(), "a", gone.as_ref(), NOW)
        .await
        .unwrap();
    assert_eq!(
        counts,
        Dependents {
            files: 4,
            episodes: 2,
            movies: 1,
            open_grabs: 1
        }
    );

    // Key change: A moves to another user name.
    let mut after = clients[0].clone();
    after.settings.username = "v".into();
    let gone = stream_sources::gone_on_update(&clients, "a", &after);
    assert_eq!(gone, Some(Source::Usenet(key(&a))));
    // A change that keeps the key (name, connections) takes nothing.
    let mut same = clients[0].clone();
    same.settings.name = "A2".into();
    same.settings.connections = Some(20);
    assert_eq!(stream_sources::gone_on_update(&clients, "a", &same), None);

    // A non-built-in client takes nothing, not even open grabs.
    assert_eq!(stream_sources::gone_on_delete(&clients, "s"), None);
    let none = stream_sources::dependents(env.db.db(), "s", None, NOW)
        .await
        .unwrap();
    assert_eq!(none, Dependents::default());
}

fn grab(id: &str, client: &str, state: &str) -> GrabRecord {
    GrabRecord {
        custom_formats: Vec::new(),
        languages: Vec::new(),
        id: id.into(),
        client_id: Some(client.into()),
        client_name: "A".into(),
        client_item_id: id.into(),
        protocol: Protocol::Usenet,
        indexer_id: None,
        release_title: "Release".into(),
        guid: id.into(),
        info_hash: None,
        size: None,
        quality: None,
        target: None,
        state: state.into(),
        message: None,
        created_at: Timestamp(NOW),
        updated_at: Timestamp(NOW),
        request_id: None,
    }
}
