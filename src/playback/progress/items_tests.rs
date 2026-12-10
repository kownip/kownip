//! The catalog summaries and card art carry what a Continue Watching card and
//! the hero draw.

use super::*;
use crate::catalog::tests::{
    episode, library, movie, season, series, set_movie_fields, set_series_fields, show_library,
    store,
};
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
async fn summaries_carry_library_and_genres() {
    let (store, db) = store().await;
    let films = library(&store).await;
    let m = movie(&store, &films, "Heat", 1995).await;
    set_movie_fields(&db, &m.id, "", None, &["Crime", "Drama"], true).await;
    let shows = show_library(&store).await;
    let show = series(&store, &shows, "Dark", 2017).await;
    set_series_fields(&db, &show.id, "", None, &["Mystery"], true).await;
    let s1 = season(&store, &show, 1).await;
    let e1 = episode(&store, &s1, 2, "Lies").await;

    let items = CatalogItems::new(Arc::clone(&store));
    let got = items.summary(KIND_MOVIE, &m.id).await.expect("movie");
    assert_eq!(got.library_id, films.id);
    assert_eq!(got.genres, ["Crime", "Drama"]);
    let got = items.summary(KIND_EPISODE, &e1.id).await.expect("episode");
    assert_eq!(got.library_id, shows.id, "the series' library");
    assert_eq!(got.genres, ["Mystery"], "the series' genres");
    assert_eq!((got.season_number, got.episode_number), (1, 2));
}

async fn set_text(
    db: &crate::platform::db::dbtest::TestDb,
    table: &str,
    id: &str,
    tagline: &str,
    overview: &str,
) {
    db.query(&format!(
        "UPDATE {table} SET tagline = ?, overview = ? WHERE id = ?"
    ))
    .bind(tagline)
    .bind(overview)
    .bind(id)
    .execute(db.db())
    .await
    .expect("text");
}

#[tokio::test]
async fn summaries_carry_the_hero_text() {
    let (store, db) = store().await;
    let films = library(&store).await;
    let m = movie(&store, &films, "Heat", 1995).await;
    set_text(
        &db,
        "movies",
        &m.id,
        "A Los Angeles crime saga.",
        "A thief and a detective.",
    )
    .await;
    let shows = show_library(&store).await;
    let show = series(&store, &shows, "Dark", 2017).await;
    set_text(
        &db,
        "series",
        &show.id,
        "Everything is connected.",
        "A town with a secret.",
    )
    .await;
    let s1 = season(&store, &show, 1).await;
    let e1 = episode(&store, &s1, 1, "Secrets").await;
    db.query("UPDATE episodes SET overview = ? WHERE id = ?")
        .bind("A boy goes missing.")
        .bind(&e1.id)
        .execute(db.db())
        .await
        .expect("episode overview");
    let bare = movie(&store, &films, "Ronin", 1998).await;

    let items = CatalogItems::new(Arc::clone(&store));
    let got = items.summary(KIND_MOVIE, &m.id).await.expect("movie");
    assert_eq!(got.tagline, "A Los Angeles crime saga.");
    assert_eq!(got.overview, "A thief and a detective.");
    let got = items.summary(KIND_EPISODE, &e1.id).await.expect("episode");
    assert_eq!(
        got.tagline, "Everything is connected.",
        "the series' tagline"
    );
    assert_eq!(
        got.overview, "A town with a secret.",
        "the series' overview, not the episode's"
    );
    let got = items
        .summary(KIND_MOVIE, &bare.id)
        .await
        .expect("bare movie");
    assert_eq!((got.tagline.as_str(), got.overview.as_str()), ("", ""));
}

#[tokio::test]
async fn card_art_has_urls_only_for_stored_images() {
    let (store, _db) = store().await;
    let films = library(&store).await;
    let m = movie(&store, &films, "Heat", 1995).await;
    image(&store, OWNER_MOVIE, &m.id, IMAGE_POSTER).await;
    image(&store, OWNER_MOVIE, &m.id, IMAGE_BACKDROP).await;
    let shows = show_library(&store).await;
    let show = series(&store, &shows, "Dark", 2017).await;
    let s1 = season(&store, &show, 1).await;
    let e1 = episode(&store, &s1, 1, "Secrets").await;
    let e2 = episode(&store, &s1, 2, "Lies").await;
    image(&store, OWNER_SERIES, &show.id, IMAGE_POSTER).await;
    image(&store, OWNER_SERIES, &show.id, IMAGE_LOGO).await;
    image(&store, OWNER_EPISODE, &e1.id, IMAGE_THUMB).await;
    image(&store, OWNER_EPISODE, &e2.id, IMAGE_THUMB).await;
    image(&store, OWNER_EPISODE, &e2.id, IMAGE_STILL).await;

    let items = CatalogItems::new(Arc::clone(&store));
    let mut cards = Vec::new();
    for (kind, id) in [
        (KIND_MOVIE, &m.id),
        (KIND_EPISODE, &e1.id),
        (KIND_EPISODE, &e2.id),
    ] {
        cards.push(items.summary(kind, id).await.expect("summary"));
    }
    let art = items
        .card_art(&cards.iter().collect::<Vec<_>>())
        .await
        .expect("art");
    assert_eq!(
        art[0],
        CardArt {
            poster_url: poster_url(&m.id),
            backdrop_url: backdrop_url(&m.id),
            ..CardArt::default()
        },
        "no logo stored; a movie has no still"
    );
    let show_art = CardArt {
        poster_url: series_poster_url(&show.id),
        logo_url: series_logo_url(&show.id),
        ..CardArt::default()
    };
    assert_eq!(
        art[1],
        CardArt {
            still_url: episode_thumb_url(&e1.id),
            ..show_art.clone()
        },
        "the thumb stands in for a missing still"
    );
    assert_eq!(
        art[2],
        CardArt {
            still_url: episode_still_url(&e2.id),
            ..show_art
        },
        "as getEpisode: the still wins over the thumbnail"
    );
    assert!(items.card_art(&[]).await.expect("none").is_empty());
}

#[tokio::test]
async fn card_art_reads_the_linked_metadata_row() {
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

    let items = CatalogItems::new(Arc::clone(&store));
    let card = items.summary(KIND_EPISODE, &e1.id).await.expect("summary");
    let art = items.card_art(&[&card]).await.expect("art");
    assert_eq!(
        art,
        [CardArt {
            backdrop_url: series_backdrop_url(&show.id),
            ..CardArt::default()
        }]
    );
}
