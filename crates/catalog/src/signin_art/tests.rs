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

async fn user(db: &moss_platform::db::dbtest::TestDb, id: &str, admin: bool, disabled: bool) {
    db.query(
        "INSERT INTO users (id, username, display_name, is_admin, disabled, created_at, updated_at) \
         VALUES (?, ?, ?, ?, ?, 0, 0)",
    )
    .bind(id)
    .bind(id)
    .bind(id)
    .bind(admin)
    .bind(disabled)
    .execute(db.db())
    .await
    .expect("user");
}

async fn grant(db: &moss_platform::db::dbtest::TestDb, user: &str, library: &str, on: bool) {
    let sql = if on {
        "INSERT INTO access_grants (principal_type, principal_id, scope_type, scope_id, created_at) \
         VALUES ('user', ?, 'library', ?, 0)"
    } else {
        "DELETE FROM access_grants WHERE principal_id = ? AND scope_id = ?"
    };
    db.query(sql)
        .bind(user)
        .bind(library)
        .execute(db.db())
        .await
        .expect("grant");
}

/// The sign-in page is open to anyone: it shows no poster from a library
/// that some user may not see, and a library leaves the page as soon as it
/// becomes restricted, not when the kept pick runs out.
#[tokio::test]
async fn a_library_not_every_user_may_see_gives_no_poster() {
    let (store, db) = store().await;
    let films = library(&store).await;
    let shows = show_library(&store).await;
    let film = movie(&store, &films, "Film", 2000).await;
    insert_image(&db, OWNER_MOVIE, &film.id, IMAGE_POSTER, "images/p.jpg").await;
    let show = series(&store, &shows, "Show", 2010).await;
    insert_image(&db, OWNER_SERIES, &show.id, IMAGE_POSTER, "images/p.jpg").await;
    // An administrator and a disabled user restrict nothing.
    user(&db, "admin", true, false).await;
    user(&db, "gone", false, true).await;
    user(&db, "carol", false, false).await;
    grant(&db, "carol", &films.id, true).await;
    grant(&db, "carol", &shows.id, true).await;

    let art = SigninArt::new(Arc::clone(&store));
    let all = art.pick().await;
    assert_eq!(all.owners.len(), 2);
    assert_eq!(art.pick().await.version, all.version, "the kept pick");

    grant(&db, "carol", &shows.id, false).await;
    assert_eq!(
        store.restricted_libraries().await.unwrap(),
        vec![shows.id.clone()]
    );
    let fewer = art.pick().await;
    assert_eq!(
        fewer.owners,
        vec![(OWNER_MOVIE.to_string(), film.id.clone())]
    );
    assert_ne!(fewer.version, all.version);

    grant(&db, "carol", &films.id, false).await;
    assert!(!art.pick().await.usable());
}
