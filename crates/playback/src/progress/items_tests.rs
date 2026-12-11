//! The catalog summaries and card art carry what a Continue Watching card and
//! the hero draw.

use super::*;
use moss_catalog::testing::{episode, library, movie, season, series, show_library, store};
use moss_catalog::Image;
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
