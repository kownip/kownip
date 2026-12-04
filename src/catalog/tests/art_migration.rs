//! The one-time move of title art onto the metadata rows
//! (`catalog::art_migration`).

use super::*;
use crate::catalog::art_migration::{ArtMigrated, ART_MIGRATION_KEY};

/// Inserts a `titles_metadata` row and returns its id.
#[allow(clippy::too_many_arguments)]
async fn title_row(
    db: &dbtest::TestDb,
    id: &str,
    kind: &str,
    provider: &str,
    provider_id: &str,
    parent_id: Option<&str>,
    season: Option<i64>,
    episode: Option<i64>,
) -> String {
    db.query(
        "INSERT INTO titles_metadata (id, kind, provider, provider_id, parent_id, title, \
         season_number, episode_number, fetched_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(id)
    .bind(kind)
    .bind(provider)
    .bind(provider_id)
    .bind(parent_id.map(str::to_string))
    .bind(id)
    .bind(season)
    .bind(episode)
    .bind(Timestamp::now().0)
    .execute(db.db())
    .await
    .expect("title row");
    id.to_string()
}

async fn link(db: &dbtest::TestDb, table: &str, row_id: &str, metadata_id: &str) {
    db.query(&format!("UPDATE {table} SET metadata_id = ? WHERE id = ?"))
        .bind(metadata_id)
        .bind(row_id)
        .execute(db.db())
        .await
        .expect("link");
}

/// Writes the file and records the image of `kind` for the owner.
async fn art(env: &Env, owner_kind: &str, owner_id: &str, kind: &str, body: &[u8]) -> String {
    let rel = format!("images/{owner_id}/{kind}.jpg");
    env.write_file(&rel, body);
    insert_image(&env.db, owner_kind, owner_id, kind, &rel).await;
    rel
}

async fn episode_link(env: &Env, episode_id: &str) -> Option<String> {
    env.db
        .query("SELECT metadata_id FROM episodes WHERE id = ?")
        .bind(episode_id)
        .fetch_one(env.db.db())
        .await
        .expect("episode")
        .get("metadata_id")
        .expect("metadata_id")
}

fn files_under(dir: &std::path::Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(path) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&path) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else {
                out.push(path.to_string_lossy().into_owned());
            }
        }
    }
    out.sort();
    out
}

#[tokio::test]
async fn library_art_moves_onto_the_metadata_rows_once() {
    let env = env().await;
    let data_dir = env.data_dir.to_string_lossy().into_owned();

    // One film in two libraries, each copy with its own poster.
    let films_a = library_named(&env.store, "Films A", KIND_MOVIES).await;
    let films_b = library_named(&env.store, "Films B", KIND_MOVIES).await;
    let movie_a = movie(&env.store, &films_a, "Heat", 1995).await;
    let movie_b = movie(&env.store, &films_b, "Heat", 1995).await;
    let film = title_row(
        &env.db,
        "t-film",
        TITLE_MOVIE,
        "tmdb",
        "949",
        None,
        None,
        None,
    )
    .await;
    link(&env.db, "movies", &movie_a.id, &film).await;
    link(&env.db, "movies", &movie_b.id, &film).await;
    art(&env, OWNER_MOVIE, &movie_a.id, IMAGE_POSTER, b"FILM").await;
    art(&env, OWNER_MOVIE, &movie_b.id, IMAGE_POSTER, b"FILM").await;
    // Cached sizes of both posters, which go with them.
    for m in [&movie_a, &movie_b] {
        env.write_file(
            &format!(
                "{}/images/{}/poster.jpg/320.jpg",
                image_sizes::CACHE_DIR,
                m.id
            ),
            b"small",
        );
    }

    // One show in two libraries: series and season art on both copies, and
    // the episodes linking the old per-episode row, which holds the thumb.
    let shows_a = library_named(&env.store, "Shows A", KIND_SHOWS).await;
    let shows_b = library_named(&env.store, "Shows B", KIND_SHOWS).await;
    let show = title_row(
        &env.db,
        "t-show",
        TITLE_SERIES,
        "tmdb",
        "55",
        None,
        None,
        None,
    )
    .await;
    let show_season = title_row(
        &env.db,
        "t-season",
        TITLE_SEASON,
        "tmdb",
        "55/s1",
        Some(&show),
        Some(1),
        None,
    )
    .await;
    let guide = title_row(
        &env.db,
        "t-guide-e1",
        TITLE_EPISODE,
        "tmdb:guide",
        "55/s1e1",
        Some(&show),
        Some(1),
        Some(1),
    )
    .await;
    let old_row = title_row(
        &env.db,
        "t-old-e1",
        TITLE_EPISODE,
        "tmdb",
        "55/s1e1",
        Some(&show_season),
        Some(1),
        Some(1),
    )
    .await;
    let stale_row = title_row(
        &env.db,
        "t-old-e2",
        TITLE_EPISODE,
        "tmdb",
        "55/s1e2",
        Some(&show_season),
        Some(1),
        Some(2),
    )
    .await;
    let mut episodes = Vec::new();
    let mut seasons = Vec::new();
    for library in [&shows_a, &shows_b] {
        let s = series(&env.store, library, "Shared", 2020).await;
        link(&env.db, "series", &s.id, &show).await;
        art(&env, OWNER_SERIES, &s.id, IMAGE_POSTER, b"SHOW").await;
        let se = season(&env.store, &s, 1).await;
        link(&env.db, "seasons", &se.id, &show_season).await;
        let e = episode(&env.store, &se, 1, "One").await;
        link(&env.db, "episodes", &e.id, &old_row).await;
        seasons.push(se);
        episodes.push(e);
    }
    art(&env, OWNER_SEASON, &seasons[0].id, IMAGE_POSTER, b"SEASON").await;
    // The second season's poster file is gone: its row is dropped.
    insert_image(
        &env.db,
        OWNER_SEASON,
        &seasons[1].id,
        IMAGE_POSTER,
        &format!("images/{}/poster.jpg", seasons[1].id),
    )
    .await;
    art(&env, OWNER_METADATA, &old_row, IMAGE_THUMB, b"THUMB").await;
    // An episode that kept a thumb of its own from before it was linked.
    art(&env, OWNER_EPISODE, &episodes[1].id, IMAGE_THUMB, b"OWN").await;
    // An old episode row nothing links, with a still.
    art(&env, OWNER_METADATA, &stale_row, IMAGE_STILL, b"STALE").await;

    let moved = env
        .store
        .move_title_art_to_metadata(&data_dir)
        .await
        .expect("migrate")
        .expect("first run does the work");
    assert_eq!(
        moved,
        ArtMigrated {
            relinked: 2,
            episode_rows_deleted: 2,
            // the thumb, a film, a series and a season poster
            moved: 4,
            // the second film and series posters and the episode's own thumb
            deduplicated: 3,
            // the missing season poster and the stale still
            dropped: 2,
        }
    );

    for e in &episodes {
        assert_eq!(
            episode_link(&env, &e.id).await.as_deref(),
            Some(guide.as_str())
        );
    }
    for gone in [&old_row, &stale_row] {
        assert!(
            env.store.get_title_metadata(gone).await.is_err(),
            "old episode row {gone} is deleted"
        );
    }
    let rows = count(&env.db, "SELECT COUNT(*) AS n FROM images", &[]).await;
    let on_metadata = count(
        &env.db,
        "SELECT COUNT(*) AS n FROM images WHERE owner_kind = ?",
        &[OWNER_METADATA.into()],
    )
    .await;
    assert_eq!((rows, on_metadata), (4, 4), "one image row per title");
    let images = env.data_dir.join("images");
    let want: Vec<String> = {
        let mut want: Vec<String> = [
            format!("{film}/poster.jpg"),
            format!("{show}/poster.jpg"),
            format!("{show_season}/poster.jpg"),
            format!("{guide}/thumb.jpg"),
        ]
        .iter()
        .map(|rel| images.join(rel).to_string_lossy().into_owned())
        .collect();
        want.sort();
        want
    };
    assert_eq!(files_under(&images), want, "one file per title");
    assert!(
        files_under(&env.data_dir.join(image_sizes::CACHE_DIR)).is_empty(),
        "no cached size is left"
    );

    for (url, body) in [
        (format!("/images/movies/{}/poster", movie_a.id), "FILM"),
        (format!("/images/movies/{}/poster", movie_b.id), "FILM"),
        (
            format!("/images/seasons/{}/poster", seasons[0].id),
            "SEASON",
        ),
        (
            format!("/images/seasons/{}/poster", seasons[1].id),
            "SEASON",
        ),
        (
            format!("/images/episodes/{}/thumb", episodes[0].id),
            "THUMB",
        ),
        (
            format!("/images/episodes/{}/thumb", episodes[1].id),
            "THUMB",
        ),
    ] {
        let reply = env.get(&url).await;
        assert_eq!(reply.status, 200, "{url}");
        assert_eq!(reply.body, body.as_bytes(), "{url}");
    }
    for e in &episodes {
        let s = env.store.get_episode(&e.id).await.expect("episode");
        let reply = env
            .get(&format!("/images/series/{}/poster", s.series_id))
            .await;
        assert_eq!(reply.status, 200);
        assert_eq!(reply.body, b"SHOW");
    }

    // The step runs once.
    assert_eq!(
        env.store
            .move_title_art_to_metadata(&data_dir)
            .await
            .expect("second run"),
        None
    );
    // And run again from scratch it finds nothing left to change.
    env.db
        .query("DELETE FROM settings WHERE key = ?")
        .bind(ART_MIGRATION_KEY)
        .execute(env.db.db())
        .await
        .expect("forget the step");
    assert_eq!(
        env.store
            .move_title_art_to_metadata(&data_dir)
            .await
            .expect("rerun"),
        Some(ArtMigrated::default())
    );
    assert_eq!(files_under(&images), want);
}
