//! Requests against the metadata service: the details and art of a title
//! only seen in a search, as the request flow reads them through [`Titles`]
//! (moved from the metadata tests, which cannot reach acquisition from their
//! crate).
//!
//! [`Titles`]: crate::requests::Titles

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use moss_catalog::Store as CatalogStore;
use moss_metadata::testing::{movie_info, FakeProvider, Fixture};
use moss_metadata::SeriesInfo;

// --- details of a title only seen in a search (D14) ----------------------

/// A search hit as `GET /search/online` stores it: no details, no ids.
async fn search_hit(store: &CatalogStore, kind: &str, provider_id: &str, title: &str) -> String {
    let mut t = moss_catalog::TitleMetadata {
        kind: kind.into(),
        provider: "tmdb".into(),
        provider_id: provider_id.into(),
        title: title.into(),
        year: 2021,
        ..moss_catalog::TitleMetadata::default()
    };
    store.upsert_title_metadata(&mut t).await.expect("hit");
    t.id
}

#[tokio::test]
async fn fetch_title_details_fills_a_search_hit_film() {
    use crate::requests::Titles;
    let fixture = Fixture::new(moss_catalog::KIND_MOVIES).await;
    let id = search_hit(&fixture.store, moss_catalog::TITLE_MOVIE, "438631", "Dune").await;
    let before = fixture.store.title(&id).await.unwrap().unwrap();
    assert!(before.needs_details());
    assert_eq!(before.imdb_id, None);

    let mut info = movie_info("438631");
    info.provider = "tmdb".into();
    info.other_ids = BTreeMap::from([("imdb".to_string(), "tt1160419".to_string())]);
    let fetches = Arc::new(Mutex::new(Vec::new()));
    let service = fixture.service(FakeProvider {
        name: "tmdb".into(),
        movies: BTreeMap::from([("438631".to_string(), info)]),
        fetches: Arc::clone(&fetches),
        ..FakeProvider::default()
    });
    service.fetch_title_details(&id).await.expect("details");
    assert_eq!(*fetches.lock().unwrap(), ["438631"]);

    let after = fixture.store.title(&id).await.unwrap().unwrap();
    assert!(after.detailed);
    assert!(!after.needs_details());
    assert_eq!(after.imdb_id.as_deref(), Some("tt1160419"));
    assert_eq!(after.tmdb_id, Some(438631));
    assert_eq!(after.runtime_minutes, Some(160.0));
    let row = fixture.store.get_title_metadata(&id).await.unwrap();
    assert_eq!(
        row.overview,
        "Paul Atreides travels to the most dangerous planet."
    );
}

#[tokio::test]
async fn fetch_title_details_fills_a_search_hit_series() {
    use crate::requests::Titles;
    let fixture = Fixture::new(moss_catalog::KIND_SHOWS).await;
    let id = search_hit(
        &fixture.store,
        moss_catalog::TITLE_SERIES,
        "1396",
        "Breaking Bad",
    )
    .await;
    let info = SeriesInfo {
        provider: "tmdb".into(),
        external_id: "1396".into(),
        title: "Breaking Bad".into(),
        year: 2008,
        other_ids: BTreeMap::from([
            ("imdb".to_string(), "tt0903747".to_string()),
            ("tvdb".to_string(), "81189".to_string()),
        ]),
        ..SeriesInfo::default()
    };
    let service = fixture.service(FakeProvider {
        name: "tmdb".into(),
        series: BTreeMap::from([("1396".to_string(), info)]),
        ..FakeProvider::default()
    });
    service.fetch_title_details(&id).await.expect("details");
    let after = fixture.store.title(&id).await.unwrap().unwrap();
    assert!(after.detailed);
    assert_eq!(after.tvdb_id, Some(81189));
    assert_eq!(after.imdb_id.as_deref(), Some("tt0903747"));
    assert_eq!(after.tmdb_id, Some(1396));
    assert_eq!(after.year, Some(2008));
}

#[tokio::test]
async fn fetch_title_details_failure_keeps_the_row() {
    use crate::requests::Titles;
    let fixture = Fixture::new(moss_catalog::KIND_MOVIES).await;
    let id = search_hit(&fixture.store, moss_catalog::TITLE_MOVIE, "438631", "Dune").await;
    let service = fixture.service(FakeProvider {
        name: "tmdb".into(),
        unavailable: true,
        ..FakeProvider::default()
    });
    assert!(service.fetch_title_details(&id).await.is_err());
    let after = fixture.store.title(&id).await.unwrap().unwrap();
    assert!(!after.detailed);
    assert_eq!(after.title, "Dune");
    // A provider the row does not name is an error, not a panic.
    let other = fixture.service(FakeProvider {
        name: "tvdb".into(),
        ..FakeProvider::default()
    });
    assert!(other.fetch_title_details(&id).await.is_err());
}
