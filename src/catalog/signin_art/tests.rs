use std::sync::Mutex as StdMutex;

use super::*;
use crate::catalog::tests::{insert_image, library, movie, series, show_library, store};
use crate::catalog::{IMAGE_BACKDROP, IMAGE_POSTER, OWNER_MOVIE, OWNER_SERIES};

/// A clock the test moves by hand.
fn clock() -> (Clock, Arc<StdMutex<Instant>>) {
    let at = Arc::new(StdMutex::new(Instant::now()));
    let read = Arc::clone(&at);
    (Arc::new(move || *read.lock().expect("clock")), at)
}

#[tokio::test]
async fn picks_at_most_five_titles_with_a_backdrop() {
    let (store, db) = store().await;
    let films = library(&store).await;
    let shows = show_library(&store).await;
    for n in 0..5 {
        let m = movie(&store, &films, &format!("Film {n}"), 2000 + n).await;
        insert_image(&db, OWNER_MOVIE, &m.id, IMAGE_BACKDROP, "images/b.jpg").await;
    }
    for n in 0..2 {
        let s = series(&store, &shows, &format!("Show {n}"), 2010 + n).await;
        insert_image(&db, OWNER_SERIES, &s.id, IMAGE_BACKDROP, "images/b.jpg").await;
    }
    // A poster alone is not a backdrop.
    let poster_only = movie(&store, &films, "Poster only", 1999).await;
    insert_image(
        &db,
        OWNER_MOVIE,
        &poster_only.id,
        IMAGE_POSTER,
        "images/p.jpg",
    )
    .await;

    let pick = SigninArt::new(Arc::clone(&store)).pick().await;
    assert_eq!(pick.owners.len(), MAX);
    assert!(pick.usable());
    assert!(pick.owners.iter().all(|(_, id)| *id != poster_only.id));
    assert_eq!(
        pick.paths()[0],
        format!("/images/signin/0?v={}", pick.version)
    );
}

#[tokio::test]
async fn fewer_than_three_backdrops_is_not_usable() {
    let (store, db) = store().await;
    let films = library(&store).await;
    for n in 0..2 {
        let m = movie(&store, &films, &format!("Film {n}"), 2000 + n).await;
        insert_image(&db, OWNER_MOVIE, &m.id, IMAGE_BACKDROP, "images/b.jpg").await;
    }
    let pick = SigninArt::new(Arc::clone(&store)).pick().await;
    assert_eq!(pick.owners.len(), 2);
    assert!(!pick.usable());
}

#[tokio::test]
async fn a_pick_lasts_an_hour() {
    let (store, db) = store().await;
    let films = library(&store).await;
    for n in 0..3 {
        let m = movie(&store, &films, &format!("Film {n}"), 2000 + n).await;
        insert_image(&db, OWNER_MOVIE, &m.id, IMAGE_BACKDROP, "images/b.jpg").await;
    }
    let (now, at) = clock();
    let art = SigninArt::with_clock(Arc::clone(&store), now);
    let first = art.pick().await;

    // A new title inside the hour does not change the pick.
    let m = movie(&store, &films, "Late", 2020).await;
    insert_image(&db, OWNER_MOVIE, &m.id, IMAGE_BACKDROP, "images/b.jpg").await;
    *at.lock().expect("clock") += KEEP - Duration::from_secs(1);
    assert_eq!(art.pick().await, first);

    *at.lock().expect("clock") += Duration::from_secs(1);
    let second = art.pick().await;
    assert_eq!(second.owners.len(), 4);
    assert_ne!(second.version, first.version);
}
