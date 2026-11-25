//! The shared playback tests, ported from `internal/playback/user_test.go` and
//! `episodes_test.go`.

use std::collections::BTreeMap;

use super::*;
use crate::catalog::{Episode, Library, Season, Series, KIND_SHOWS};
use crate::platform::db::dbtest;

fn season_number_name(season: i64, number: i64) -> String {
    format!("{season}x{number}")
}

/// The show fixture's catalog, kept alive with its database guard.
struct ShowStore {
    store: Store,
    episodes: BTreeMap<String, Episode>,
    _db: dbtest::TestDb,
}

/// Opens an in-memory catalog with one show: season 0 has two specials, season
/// 1 has three episodes, season 2 is empty and season 3 has one episode.
async fn new_show_store() -> ShowStore {
    let database = dbtest::open_test_db().await;
    let store = Store::new((*database).clone());
    let mut library = Library {
        name: "Shows".to_string(),
        kind: KIND_SHOWS.to_string(),
        storage_type: "local".to_string(),
        root_path: "/media/shows".to_string(),
        ..Library::default()
    };
    store.create_library(&mut library).await.expect("library");
    let mut series = Series {
        library_id: library.id.clone(),
        title: "Show".to_string(),
        sort_title: "Show".to_string(),
        ..Series::default()
    };
    store.create_series(&mut series).await.expect("series");

    let mut episodes = BTreeMap::new();
    for season_number in [0, 1, 2, 3] {
        let mut season = Season {
            series_id: series.id.clone(),
            number: season_number,
            ..Season::default()
        };
        store.create_season(&mut season).await.expect("season");
        let count = match season_number {
            0 => 2,
            1 => 3,
            3 => 1,
            _ => 0,
        };
        for number in 1..=count {
            let mut episode = Episode {
                season_id: season.id.clone(),
                series_id: series.id.clone(),
                number,
                title: "Episode".to_string(),
                ..Episode::default()
            };
            store.save_episode(&mut episode).await.expect("episode");
            crate::catalog::tests::episode_file(
                &store,
                &library,
                &episode,
                &format!("s{season_number}e{number}.mkv"),
            )
            .await;
            let episode = store.get_episode(&episode.id).await.expect("episode");
            episodes.insert(season_number_name(season_number, number), episode);
        }
    }
    ShowStore {
        store,
        episodes,
        _db: database,
    }
}

#[test]
fn user_id_without_identity_is_empty() {
    assert_eq!(user_id(&http::Extensions::new()), "");
}

#[test]
fn user_id_reads_identity() {
    let mut extensions = http::Extensions::new();
    identity::with_user(
        &mut extensions,
        identity::User {
            id: "u1".to_string(),
            ..identity::User::default()
        },
    );
    assert_eq!(user_id(&extensions), "u1");
}

#[tokio::test]
async fn find_next_episode() {
    let fixture = new_show_store().await;
    let store = &fixture.store;
    let episode = |key: &str| {
        fixture
            .episodes
            .get(key)
            .unwrap_or_else(|| panic!("no {key}"))
            .clone()
    };

    // (name, from, want or None, want season, want number)
    let cases: [(&str, &str, Option<&str>, i64, i64); 5] = [
        ("same season", "0x1", Some("0x2"), 0, 2),
        ("after specials", "0x2", Some("1x1"), 1, 1),
        ("mid season", "1x1", Some("1x2"), 1, 2),
        ("end of season rolls over", "1x3", Some("3x1"), 3, 1),
        ("last episode", "3x1", None, 0, 0),
    ];
    for (name, from, want, want_season, want_number) in cases {
        let next = super::find_next_episode(store, &episode(from).id)
            .await
            .expect("next episode");
        let Some(want) = want else {
            assert!(next.next.is_none(), "{name}: next = {next:?}, want none");
            continue;
        };
        assert!(next.skipped.is_empty(), "{name}");
        let next = next
            .next
            .unwrap_or_else(|| panic!("{name}: next = none, want {want}"));
        let want = episode(want);
        assert_eq!(next.id, want.id, "{name}");
        assert_eq!(next.season_id, want.season_id, "{name}");
        assert_eq!(next.series_id, want.series_id, "{name}");
        assert_eq!(
            (next.season_number, next.number),
            (want_season, want_number),
            "{name}"
        );
    }
}

#[tokio::test]
async fn find_next_episode_unknown() {
    let fixture = new_show_store().await;
    let next = super::find_next_episode(&fixture.store, "missing")
        .await
        .expect("next");
    assert!(next.next.is_none());
    assert!(next.skipped.is_empty());
}

async fn remove_file_of(fixture: &ShowStore, key: &str) {
    let id = &fixture.episodes[key].id;
    for file in fixture.store.list_episode_files(id).await.expect("files") {
        fixture
            .store
            .mark_file_removed(&file.id, crate::timestamp::Timestamp(1_000))
            .await
            .expect("remove");
    }
}

#[tokio::test]
async fn find_next_episode_skips_episodes_without_a_file() {
    let fixture = new_show_store().await;
    remove_file_of(&fixture, "1x2").await;
    remove_file_of(&fixture, "1x3").await;
    let lookup = super::find_next_episode(&fixture.store, &fixture.episodes["1x1"].id)
        .await
        .expect("next");
    let next = lookup.next.clone().expect("next with a file");
    assert_eq!((next.season_number, next.number), (3, 1));
    let skipped: Vec<_> = next
        .skipped
        .iter()
        .map(|s| (s.season_number, s.number, s.id.clone()))
        .collect();
    assert_eq!(
        skipped,
        vec![
            (1, 2, fixture.episodes["1x2"].id.clone()),
            (1, 3, fixture.episodes["1x3"].id.clone()),
        ]
    );
    assert_eq!(lookup.skipped, next.skipped);
    assert!(lookup.missing().is_none());
}

#[tokio::test]
async fn find_next_episode_names_the_first_missing_when_no_later_file() {
    let fixture = new_show_store().await;
    remove_file_of(&fixture, "1x3").await;
    remove_file_of(&fixture, "3x1").await;
    let lookup = super::find_next_episode(&fixture.store, &fixture.episodes["1x2"].id)
        .await
        .expect("next");
    assert!(lookup.next.is_none());
    let missing = lookup.missing().expect("first missing");
    assert_eq!(
        (missing.season_number, missing.number, missing.id),
        (1, 3, fixture.episodes["1x3"].id.clone())
    );
    assert_eq!(lookup.skipped.len(), 1);
}
