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
    env.file(OWNER_MOVIE, "m1", "m1-1", Some(usenet_marker("1.mkv")))
        .await;
    env.file(OWNER_MOVIE, "m1", "m1-2", Some(usenet_marker("2.mkv")))
        .await;
    env.file(OWNER_EPISODE, "e1", "e1", Some(usenet_marker("3.mkv")))
        .await;
    env.file(OWNER_EPISODE, "e2", "e2", Some(usenet_marker("4.mkv")))
        .await;
    env.file(OWNER_MOVIE, "m2", "m2", Some(usenet_marker("5.mkv")))
        .await;
    GrabStore::new(env.db.db().clone())
        .insert(&grab("g1", "a", grab_state::DOWNLOADING))
        .await
        .unwrap();
    GrabStore::new(env.db.db().clone())
        .insert(&grab("g2", "a", grab_state::IMPORTED))
        .await
        .unwrap();

    // Delete A while another Usenet client B remains: Usenet source stays.
    assert_eq!(stream_sources::gone_on_delete(&clients, "a"), None);

    // Delete the sole remaining Usenet client B: the Usenet source goes.
    let only_b_and_s = clients[1..].to_vec();
    let gone = stream_sources::gone_on_delete(&only_b_and_s, "b");
    assert_eq!(gone, Some(Source::Usenet));
    let counts = stream_sources::dependents(env.db.db(), "a", gone.as_ref(), NOW)
        .await
        .unwrap();
    assert_eq!(
        counts,
        Dependents {
            files: 5,
            episodes: 2,
            movies: 2,
            open_grabs: 1
        }
    );

    // Changing the sole remaining Usenet client to another kind removes the Usenet source.
    let mut after = only_b_and_s[0].clone();
    after.settings.kind = "sabnzbd".into();
    let gone = stream_sources::gone_on_update(&only_b_and_s, "b", &after);
    assert_eq!(gone, Some(Source::Usenet));
    // A change that keeps the kind (provider/name/connections) takes nothing.
    let mut same = only_b_and_s[0].clone();
    same.settings.username = "v".into();
    same.settings.name = "B2".into();
    same.settings.connections = Some(20);
    assert_eq!(
        stream_sources::gone_on_update(&only_b_and_s, "b", &same),
        None
    );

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
