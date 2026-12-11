//! CT1: a library holds one movie and one series per metadata title. A
//! link or a move that meets the title merges the rows into the oldest one.

use super::*;

/// A cached series title of provider `tmdb` id `provider_id`.
async fn series_title(store: &Store, provider_id: &str) -> TitleMetadata {
    title_of(store, TITLE_SERIES, provider_id).await
}

async fn title_of(store: &Store, kind: &str, provider_id: &str) -> TitleMetadata {
    let mut title = TitleMetadata {
        kind: kind.to_string(),
        provider: "tmdb".to_string(),
        provider_id: provider_id.to_string(),
        title: format!("Title {provider_id}"),
        detailed: true,
        ..TitleMetadata::default()
    };
    store
        .upsert_title_metadata(&mut title)
        .await
        .expect("title");
    title
}

/// An import made for a row that has since merged (its grab named that row)
/// lands on the kept row: the scan finds the title by its TMDB id.
#[tokio::test]
async fn an_import_for_a_merged_row_lands_on_the_kept_row() {
    let (store, _db) = clock_store().await;
    let lib = show_library(&store).await;
    let first = series(&store, &lib, "Jujutsu Kaisen", 2020).await;
    let second = series(&store, &lib, "Jujutsu Kaisen", 2023).await;
    let title = series_title(&store, "95479").await;
    for id in [&first.id, &second.id] {
        store
            .link_metadata(OWNER_SERIES, id, &title.id, &[("tmdb", "95479")])
            .await
            .expect("link");
    }
    let rel = "Jujutsu Kaisen (2023)/Season 01/Jujutsu Kaisen - S01E03.mkv";
    let target = serde_json::json!({
        "kind": "episode",
        "library_id": lib.id,
        "title": "Jujutsu Kaisen",
        "tmdb_id": 95479,
        "season": 1,
        "episodes": [{"number": 3}],
        "title_id": second.id,
    });
    store
        .db()
        .query(
            "INSERT INTO import_marks (library_id, rel_path, release_title, created_at, target) \
             VALUES (?, ?, 'Jujutsu.Kaisen.S01E03.1080p', 0, ?)",
        )
        .bind(lib.id.clone())
        .bind(rel.to_string())
        .bind(target.to_string())
        .execute(store.db())
        .await
        .expect("mark");
    assert_eq!(
        store.marked_title(&lib.id, rel).await.expect("marked"),
        Some(first.id.clone())
    );
}

#[tokio::test]
async fn moving_a_title_into_a_library_that_holds_it_merges_the_rows() {
    let (store, _db) = clock_store().await;
    let old_lib = library_named(&store, "Anime", KIND_SHOWS).await;
    let new_lib = show_library(&store).await;
    let held = series(&store, &new_lib, "Mushishi", 2005).await;
    let moved = series(&store, &old_lib, "Mushishi", 2005).await;
    let title = series_title(&store, "1520").await;
    for id in [&held.id, &moved.id] {
        store
            .link_metadata(OWNER_SERIES, id, &title.id, &[])
            .await
            .expect("link");
    }
    let s = season(&store, &moved, 1).await;
    let e = episode(&store, &s, 1, "The Green Seat").await;
    let holder = store
        .set_title_library(true, &moved.id, &new_lib.id)
        .await
        .expect("move");
    assert_eq!(holder, held.id);
    assert!(matches!(
        store.get_series(&moved.id).await,
        Err(Error::NotFound)
    ));
    assert_eq!(
        store.get_episode(&e.id).await.expect("episode").series_id,
        held.id
    );
}
