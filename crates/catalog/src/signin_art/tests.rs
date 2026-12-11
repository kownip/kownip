use super::*;
use crate::testing::{insert_image, library, movie, series, show_library, store};
use crate::{IMAGE_BACKDROP, IMAGE_POSTER, OWNER_MOVIE, OWNER_SERIES};

#[tokio::test]
async fn picks_at_most_five_titles_with_a_poster() {
    let (store, db) = store().await;
    let films = library(&store).await;
    let shows = show_library(&store).await;
    for n in 0..5 {
        let m = movie(&store, &films, &format!("Film {n}"), 2000 + n).await;
        insert_image(&db, OWNER_MOVIE, &m.id, IMAGE_POSTER, "images/p.jpg").await;
    }
    for n in 0..2 {
        let s = series(&store, &shows, &format!("Show {n}"), 2010 + n).await;
        insert_image(&db, OWNER_SERIES, &s.id, IMAGE_POSTER, "images/p.jpg").await;
    }
    // A backdrop alone is not a poster.
    let backdrop_only = movie(&store, &films, "Backdrop only", 1999).await;
    insert_image(
        &db,
        OWNER_MOVIE,
        &backdrop_only.id,
        IMAGE_BACKDROP,
        "images/b.jpg",
    )
    .await;

    let pick = SigninArt::new(Arc::clone(&store)).pick().await;
    assert_eq!(pick.owners.len(), MAX);
    assert!(pick.usable());
    assert!(pick.owners.iter().all(|(_, id)| *id != backdrop_only.id));
    assert_eq!(
        pick.paths()[0],
        format!("/images/signin/0?v={}", pick.version)
    );
}
