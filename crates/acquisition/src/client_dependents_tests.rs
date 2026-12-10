//! `stream_sources` seeding and the dependents of a download client. The
//! admin routes over them (the `dependents` rules of a delete and a change,
//! the redownload job, stopping a provider's Usenet engine) are tested in
//! moss: admin/acquisition/client_dependents_tests.rs.

use std::sync::Arc;

use super::grab::{state as grab_state, GrabRecord, GrabStore};
use super::stream_sources::{self, Dependents, Source};
use crate::testing::client_dependents::*;
use moss_catalog::{OWNER_EPISODE, OWNER_MOVIE};
use moss_platform::timestamp::Timestamp;
use moss_release::Protocol;
use moss_vodengine::storage::stream;

// ---- seeding ----

#[tokio::test]
async fn seeding_reads_each_marker_once_and_drops_gone_files() {
    let env = env().await;
    let a = env
        .file(
            OWNER_MOVIE,
            "m1",
            "a",
            Some(usenet_marker("news:563:u", "a.mkv")),
        )
        .await;
    let b = env
        .file(OWNER_MOVIE, "m2", "b", Some(torrent_marker("b.mkv")))
        .await;
    // No marker on disk: no row, tried again next time.
    let c = env.file(OWNER_MOVIE, "m3", "c", None).await;

    assert_eq!(stream_sources::seed(env.db.db(), NOW).await.unwrap(), 2);
    let mut want = vec![
        (a.clone(), "usenet".to_string(), "news:563:u".to_string()),
        (b.clone(), "torrent".to_string(), HASH.to_string()),
    ];
    want.sort();
    assert_eq!(env.sources().await, want);

    // Seeded rows are not read again.
    std::fs::write(
        env.root
            .path()
            .join(format!("a{}", stream::MARKER_EXTENSION)),
        "not json",
    )
    .unwrap();
    assert_eq!(stream_sources::seed(env.db.db(), NOW).await.unwrap(), 0);
    assert_eq!(env.sources().await, want);

    // The marker shows up later: seeded then.
    std::fs::write(
        env.root
            .path()
            .join(format!("c{}", stream::MARKER_EXTENSION)),
        serde_json::to_string(&usenet_marker("news:563:u", "c.mkv")).unwrap(),
    )
    .unwrap();
    assert_eq!(stream_sources::seed(env.db.db(), NOW).await.unwrap(), 1);

    // A file that left the catalog loses its row.
    env.catalog
        .mark_file_removed(&b, Timestamp(NOW))
        .await
        .unwrap();
    stream_sources::seed(env.db.db(), NOW).await.unwrap();
    let ids: Vec<String> = env.sources().await.into_iter().map(|r| r.0).collect();
    let mut want = vec![a, c];
    want.sort();
    assert_eq!(ids, want);
}

#[tokio::test]
async fn the_health_seed_seeds_stream_sources_too() {
    let env = env().await;
    let a = env
        .file(OWNER_MOVIE, "m1", "a", Some(torrent_marker("a.mkv")))
        .await;
    super::usenet_health::UsenetHealth::new(
        env.db.db().clone(),
        Arc::new(moss_catalog::Store::new(env.db.db().clone())),
        None,
        &moss_platform::background::Background::new(),
    )
    .seed(NOW)
    .await
    .unwrap();
    assert_eq!(
        env.sources().await,
        vec![(a, "torrent".into(), HASH.into())]
    );
}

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

#[tokio::test]
async fn a_shared_provider_has_no_dependents() {
    let env = env().await;
    let a = settings("A", "usenet", "news.example", "u");
    let twin = settings("Twin", "usenet", "news.example", "u");
    let clients = vec![env.client("a", &a).await, env.client("t", &twin).await];
    env.file(
        OWNER_MOVIE,
        "m1",
        "m1",
        Some(usenet_marker(&key(&a), "1.mkv")),
    )
    .await;
    assert_eq!(stream_sources::gone_on_delete(&clients, "a"), None);
    let mut moved = clients[0].clone();
    moved.settings.host = "elsewhere.example".into();
    assert_eq!(stream_sources::gone_on_update(&clients, "a", &moved), None);
}

#[tokio::test]
async fn the_only_torrent_client_takes_every_torrent_file() {
    let env = env().await;
    let t = settings("T", "torrent", "", "");
    let clients = vec![env.client("t", &t).await];
    env.file(OWNER_MOVIE, "m1", "m1", Some(torrent_marker("1.mkv")))
        .await;
    env.file(
        OWNER_MOVIE,
        "m2",
        "m2",
        Some(usenet_marker("news:563:u", "2.mkv")),
    )
    .await;
    let gone = stream_sources::gone_on_delete(&clients, "t");
    assert_eq!(gone, Some(Source::Torrent));
    let counts = stream_sources::dependents(env.db.db(), "t", gone.as_ref(), NOW)
        .await
        .unwrap();
    assert_eq!(counts.files, 1);
    assert_eq!(counts.movies, 1);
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
