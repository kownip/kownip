//! Frame images: which titles want one, how they are stored, and that
//! provider art always comes first.

use crate::frame_art::FrameImage;
use crate::*;
use moss_platform::db::dbtest;

use super::{episode, file_of, insert_image, library, movie, season, series, show_library, store};

async fn set_duration(db: &dbtest::TestDb, file_id: &str, ms: i64) {
    db.query("UPDATE video_files SET duration_ms = ? WHERE id = ?")
        .bind(ms)
        .bind(file_id)
        .execute(db.db())
        .await
        .expect("duration");
}

fn frame(kind: &str, path: &str) -> FrameImage {
    FrameImage {
        kind: kind.to_string(),
        file_path: path.to_string(),
        size_bytes: Some(10),
    }
}

/// A movies library with one movie and its file of 90 minutes.
async fn movie_with_file(store: &Store, db: &dbtest::TestDb, lib: &Library, title: &str) -> Movie {
    let m = movie(store, lib, title, 2001).await;
    let f = file_of(
        store,
        OWNER_MOVIE,
        &m.id,
        lib,
        &format!("{title}.mkv"),
        true,
    )
    .await;
    set_duration(db, &f.id, 5_400_000).await;
    m
}

#[tokio::test]
async fn a_movie_without_a_poster_wants_one_from_its_file() {
    let (store, db) = store().await;
    let lib = library(&store).await;
    let bare = movie_with_file(&store, &db, &lib, "Bare").await;
    let art = movie_with_file(&store, &db, &lib, "Art").await;
    insert_image(
        &db,
        OWNER_MOVIE,
        &art.id,
        IMAGE_POSTER,
        "images/a/poster.jpg",
    )
    .await;
    // No duration yet (not probed): nothing to read.
    let unprobed = movie(&store, &lib, "Unprobed", 0).await;
    file_of(
        &store,
        OWNER_MOVIE,
        &unprobed.id,
        &lib,
        "Unprobed.mkv",
        false,
    )
    .await;

    let wants = store.frame_wants(&lib.id).await.expect("wants");
    assert_eq!(wants.len(), 1, "{wants:?}");
    let w = &wants[0];
    assert_eq!(
        (w.owner_kind.as_str(), w.owner_id.as_str()),
        (OWNER_MOVIE, bare.id.as_str())
    );
    assert_eq!(w.duration_ms, 5_400_000);
    assert!(w.path.ends_with("Bare.mkv"), "{}", w.path);
    assert_eq!(
        store.frame_want(OWNER_MOVIE, &bare.id).await.unwrap(),
        Some(w.clone())
    );
    assert_eq!(store.frame_want(OWNER_MOVIE, &art.id).await.unwrap(), None);
    assert_eq!(
        store.frame_want(OWNER_SERIES, &bare.id).await.unwrap(),
        None
    );

    // A frame poster counts: the title is done.
    store
        .replace_frame_images(
            OWNER_MOVIE,
            &bare.id,
            &[frame(IMAGE_POSTER, "images/b/frame-poster.jpg")],
        )
        .await
        .expect("frame");
    assert!(store.frame_wants(&lib.id).await.unwrap().is_empty());
}

#[tokio::test]
async fn a_series_reads_its_first_episode_with_specials_last() {
    let (store, db) = store().await;
    let lib = show_library(&store).await;
    let show = series(&store, &lib, "Show", 2020).await;
    let specials = season(&store, &show, 0).await;
    let s2 = season(&store, &show, 2).await;
    let s1 = season(&store, &show, 1).await;
    for (sn, n, name) in [
        (&specials, 1, "special"),
        (&s2, 1, "s2e1"),
        (&s1, 2, "s1e2"),
        (&s1, 1, "s1e1"),
    ] {
        let e = episode(&store, sn, n, name).await;
        let f = file_of(
            &store,
            OWNER_EPISODE,
            &e.id,
            &lib,
            &format!("{name}.mkv"),
            true,
        )
        .await;
        set_duration(&db, &f.id, 1_500_000).await;
    }
    let wants = store.frame_wants(&lib.id).await.expect("wants");
    assert_eq!(wants.len(), 1);
    assert_eq!(wants[0].owner_kind, OWNER_SERIES);
    assert!(wants[0].path.ends_with("s1e1.mkv"), "{}", wants[0].path);
}

#[tokio::test]
async fn provider_art_comes_before_a_frame_and_neither_writer_touches_the_other() {
    let (store, db) = store().await;
    let lib = library(&store).await;
    let m = movie_with_file(&store, &db, &lib, "Film").await;
    let old = store
        .replace_frame_images(
            OWNER_MOVIE,
            &m.id,
            &[
                frame(IMAGE_POSTER, "images/f/frame-poster-1.jpg"),
                frame(IMAGE_BACKDROP, "images/f/frame-backdrop.jpg"),
            ],
        )
        .await
        .expect("frames");
    assert!(old.is_empty());
    let art = store.list_art(OWNER_MOVIE, &m.id).await.expect("art");
    assert!(art.iter().all(Image::is_frame), "{art:?}");

    // A new frame replaces the old one and hands back its path.
    let old = store
        .replace_frame_images(
            OWNER_MOVIE,
            &m.id,
            &[frame(IMAGE_POSTER, "images/f/frame-poster-2.jpg")],
        )
        .await
        .expect("frames");
    assert_eq!(old, ["images/f/frame-poster-1.jpg"]);

    // Provider art on the same row: served first, and the frame stays.
    let provider = Image {
        owner_kind: OWNER_MOVIE.to_string(),
        owner_id: m.id.clone(),
        kind: IMAGE_POSTER.to_string(),
        file_path: "images/f/poster.jpg".to_string(),
        source_url: "https://example.test/p.jpg".to_string(),
        ..Image::default()
    };
    store
        .replace_images(OWNER_MOVIE, &m.id, IMAGE_POSTER, &[provider])
        .await
        .expect("provider");
    let art = store.list_art(OWNER_MOVIE, &m.id).await.expect("art");
    let posters: Vec<&Image> = art.iter().filter(|i| i.kind == IMAGE_POSTER).collect();
    assert_eq!(posters.len(), 2);
    assert_eq!(posters[0].file_path, "images/f/poster.jpg");
    assert!(posters[1].is_frame());
    let listed = store
        .list_titles(&TitleQuery {
            scope: TitleScope {
                all: true,
                libraries: Vec::new(),
            },
            sort: "title".to_string(),
            ..TitleQuery::default()
        })
        .await
        .expect("titles");
    assert_eq!(
        listed[0].movie.poster.as_deref(),
        Some(posters[0].id.as_str())
    );

    // Clearing provider art leaves the frame.
    store
        .replace_images(OWNER_MOVIE, &m.id, IMAGE_POSTER, &[])
        .await
        .expect("clear");
    let art = store.list_art(OWNER_MOVIE, &m.id).await.expect("art");
    assert!(art.iter().any(|i| i.kind == IMAGE_POSTER && i.is_frame()));
}

#[tokio::test]
async fn frames_are_dropped_once_provider_art_of_their_kind_is_there() {
    let (store, db) = store().await;
    let lib = library(&store).await;
    let matched = movie_with_file(&store, &db, &lib, "Matched").await;
    let alone = movie_with_file(&store, &db, &lib, "Alone").await;
    for m in [&matched, &alone] {
        store
            .replace_frame_images(
                OWNER_MOVIE,
                &m.id,
                &[
                    frame(IMAGE_POSTER, &format!("images/{}/frame-poster.jpg", m.id)),
                    frame(
                        IMAGE_BACKDROP,
                        &format!("images/{}/frame-backdrop.jpg", m.id),
                    ),
                ],
            )
            .await
            .expect("frames");
    }
    // The matched movie's metadata row has a poster, not a backdrop.
    db.execute(
        "INSERT INTO titles_metadata (id, kind, provider, provider_id, title, fetched_at) \
         VALUES ('meta', 'movie', 'tmdb', '1', 'Matched', 1)",
    )
    .await
    .expect("metadata row");
    db.query("UPDATE movies SET metadata_id = 'meta' WHERE id = ?")
        .bind(matched.id.clone())
        .execute(db.db())
        .await
        .expect("link");
    insert_image(
        &db,
        OWNER_METADATA,
        "meta",
        IMAGE_POSTER,
        "images/meta/poster.jpg",
    )
    .await;

    let dropped = store.drop_superseded_frames(&lib.id).await.expect("drop");
    assert_eq!(dropped, [format!("images/{}/frame-poster.jpg", matched.id)]);
    let kinds = |art: Vec<Image>| -> Vec<(String, bool)> {
        art.into_iter()
            .map(|i| (i.kind.clone(), i.is_frame()))
            .collect()
    };
    assert_eq!(
        kinds(store.list_art(OWNER_MOVIE, &matched.id).await.unwrap()),
        [
            (IMAGE_BACKDROP.to_string(), true),
            (IMAGE_POSTER.to_string(), false)
        ]
    );
    assert_eq!(
        store.list_art(OWNER_MOVIE, &alone.id).await.unwrap().len(),
        2
    );
    assert!(store
        .drop_superseded_frames(&lib.id)
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn the_sign_in_wall_shows_artwork_not_frames() {
    let (store, db) = store().await;
    let lib = library(&store).await;
    let framed = movie_with_file(&store, &db, &lib, "Framed").await;
    let art = movie_with_file(&store, &db, &lib, "Art").await;
    store
        .replace_frame_images(
            OWNER_MOVIE,
            &framed.id,
            &[frame(IMAGE_POSTER, "images/x/frame-poster.jpg")],
        )
        .await
        .expect("frame");
    insert_image(
        &db,
        OWNER_MOVIE,
        &art.id,
        IMAGE_POSTER,
        "images/y/poster.jpg",
    )
    .await;
    let owners = store.random_poster_owners(10).await.expect("owners");
    assert_eq!(owners, [(OWNER_MOVIE.to_string(), art.id.clone())]);
}
