//! The catalog summaries carry what a Continue Watching card and the hero draw.

use super::*;
use crate::catalog::tests::{episode, library, movie, season, series, show_library, store};
use crate::catalog::{Image, TitleMetadata, OWNER_METADATA, TITLE_SERIES};
use std::sync::Arc;

async fn image(store: &Store, owner_kind: &str, owner_id: &str, kind: &str) {
    let img = Image {
        file_path: format!("images/{owner_id}-{kind}.jpg"),
        ..Image::default()
    };
    store
        .replace_images(owner_kind, owner_id, kind, &[img])
        .await
        .expect("image");
}

#[tokio::test]
async fn movie_summary_has_card_fields_only_for_stored_images() {
    let (store, _db) = store().await;
    let lib = library(&store).await;
    let m = movie(&store, &lib, "Heat", 1995).await;
    image(&store, OWNER_MOVIE, &m.id, IMAGE_POSTER).await;
    image(&store, OWNER_MOVIE, &m.id, IMAGE_BACKDROP).await;

    let got = CatalogItems::new(Arc::clone(&store))
        .summary(KIND_MOVIE, &m.id)
        .await
        .expect("summary");
    assert_eq!(got.library_id, lib.id);
    assert_eq!(got.poster_url, poster_url(&m.id));
    assert_eq!(got.backdrop_url, backdrop_url(&m.id));
    assert_eq!(got.logo_url, "", "no logo stored");
    assert_eq!(got.still_url, "");
}

#[tokio::test]
async fn episode_summary_uses_series_art_and_episode_shots() {
    let (store, _db) = store().await;
    let lib = show_library(&store).await;
    let show = series(&store, &lib, "Dark", 2017).await;
    let s1 = season(&store, &show, 1).await;
    let e1 = episode(&store, &s1, 2, "Lies").await;
    image(&store, OWNER_SERIES, &show.id, IMAGE_POSTER).await;
    image(&store, OWNER_SERIES, &show.id, IMAGE_LOGO).await;
    image(&store, OWNER_EPISODE, &e1.id, IMAGE_THUMB).await;

    let items = CatalogItems::new(Arc::clone(&store));
    let got = items.summary(KIND_EPISODE, &e1.id).await.expect("summary");
    assert_eq!(got.library_id, lib.id);
    assert_eq!((got.season_number, got.episode_number), (1, 2));
    assert_eq!(got.poster_url, series_poster_url(&show.id));
    assert_eq!(got.logo_url, series_logo_url(&show.id));
    assert_eq!(got.backdrop_url, "", "no backdrop stored");
    assert_eq!(
        got.still_url,
        episode_thumb_url(&e1.id),
        "the thumb stands in"
    );

    // As `getEpisode`: a still wins over the thumbnail.
    image(&store, OWNER_EPISODE, &e1.id, IMAGE_STILL).await;
    let got = items.summary(KIND_EPISODE, &e1.id).await.expect("summary");
    assert_eq!(got.still_url, episode_still_url(&e1.id));
}

#[tokio::test]
async fn summary_reads_the_art_of_the_linked_metadata_row() {
    let (store, _db) = store().await;
    let lib = show_library(&store).await;
    let show = series(&store, &lib, "Dark", 2017).await;
    let s1 = season(&store, &show, 1).await;
    let e1 = episode(&store, &s1, 1, "Secrets").await;
    let mut title = TitleMetadata {
        kind: TITLE_SERIES.to_string(),
        provider: "tmdb".to_string(),
        provider_id: "70523".to_string(),
        title: "Dark".to_string(),
        detailed: true,
        ..TitleMetadata::default()
    };
    store
        .upsert_title_metadata(&mut title)
        .await
        .expect("title");
    store
        .link_metadata(OWNER_SERIES, &show.id, &title.id, &[])
        .await
        .expect("link");
    // The backdrop belongs to the metadata row, not to the library's series row.
    image(&store, OWNER_METADATA, &title.id, IMAGE_BACKDROP).await;

    let got = CatalogItems::new(Arc::clone(&store))
        .summary(KIND_EPISODE, &e1.id)
        .await
        .expect("summary");
    assert_eq!(got.backdrop_url, series_backdrop_url(&show.id));
    assert_eq!(got.poster_url, "");
}
