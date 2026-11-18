//! Step 5's deferred `internal/catalog` tests: the store writes the metadata
//! and scan packages drive (image replacement, provider data, collections, the
//! rating backfill) and the removed-file purge.

use super::*;

async fn count(db: &db::Db, sql: &str, args: &[&str]) -> i64 {
    let mut query = db.query(sql);
    for arg in args {
        query = query.bind(*arg);
    }
    let row = query.fetch_one(db).await.expect("count");
    row.get("n").expect("count")
}

// --- images ---------------------------------------------------------------

#[tokio::test]
async fn replace_images_atomic() {
    let (store, db) = store().await;
    store
        .replace_images(
            OWNER_MOVIE,
            "m1",
            IMAGE_POSTER,
            &[
                Image {
                    file_path: "old1.jpg".to_string(),
                    ..Image::default()
                },
                Image {
                    file_path: "old2.jpg".to_string(),
                    ..Image::default()
                },
            ],
        )
        .await
        .expect("old images");

    // Make the second insert fail after the delete and the first insert ran.
    let boom: &[&str] = if db.db().is_postgres() {
        &[
            "CREATE FUNCTION images_boom_fn() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'boom'; END $$",
            "CREATE TRIGGER images_boom BEFORE INSERT ON images FOR EACH ROW WHEN (NEW.source_url = 'boom') EXECUTE FUNCTION images_boom_fn()",
        ]
    } else {
        &[
            "CREATE TRIGGER images_boom BEFORE INSERT ON images WHEN NEW.source_url = 'boom' BEGIN SELECT RAISE(ABORT, 'boom'); END",
        ]
    };
    for statement in boom {
        db.db().execute(statement).await.expect("trigger");
    }

    let error = store
        .replace_images(
            OWNER_MOVIE,
            "m1",
            IMAGE_POSTER,
            &[
                Image {
                    file_path: "new1.jpg".to_string(),
                    ..Image::default()
                },
                Image {
                    file_path: "new2.jpg".to_string(),
                    source_url: "boom".to_string(),
                    ..Image::default()
                },
            ],
        )
        .await;
    assert!(error.is_err(), "expected failure");
    let images = store.list_images(OWNER_MOVIE, "m1").await.expect("images");
    assert_eq!(images.len(), 2, "not rolled back: {images:?}");
    for image in &images {
        assert!(
            image.file_path == "old1.jpg" || image.file_path == "old2.jpg",
            "unexpected image {image:?}"
        );
    }
}

// --- series provider data -------------------------------------------------

#[tokio::test]
async fn series_provider_data() {
    let (store, _db) = store().await;
    let lib = show_library(&store).await;
    let ser = series(&store, &lib, "The Wire", 2002).await;

    assert!(matches!(
        store.series_provider_data(&ser.id, "tmdb").await,
        Err(Error::NotFound)
    ));
    let at = Timestamp(1_000);
    store
        .save_series_provider_data(&ser.id, "tmdb", at, br#"{"id":1}"#)
        .await
        .expect("save");
    let (payload, fetched) = store
        .series_provider_data(&ser.id, "tmdb")
        .await
        .expect("data");
    assert_eq!(payload, br#"{"id":1}"#);
    assert_eq!(fetched, at);

    let at = Timestamp(2_000);
    store
        .save_series_provider_data(&ser.id, "tmdb", at, br#"{"id":2}"#)
        .await
        .expect("save");
    let (payload, fetched) = store
        .series_provider_data(&ser.id, "tmdb")
        .await
        .expect("data");
    assert_eq!(payload, br#"{"id":2}"#);
    assert_eq!(fetched, at);
}

// --- collections ----------------------------------------------------------

fn collection_ref(id: &str, name: &str) -> CollectionRef {
    CollectionRef {
        provider: "tmdb".to_string(),
        provider_id: id.to_string(),
        name: name.to_string(),
        ..CollectionRef::default()
    }
}

/// Gives the movie the provider's collection ref with an otherwise empty
/// update, so only the collection changes.
async fn apply_collection(store: &Store, m: &Movie, collection: Option<CollectionRef>) {
    let mut update = MovieUpdate {
        title: m.title.clone(),
        sort_title: m.sort_title.clone(),
        year: m.year,
        match_status: MATCH_MATCHED.to_string(),
        collection: collection.clone(),
        ..MovieUpdate::default()
    };
    if let Some(collection) = &collection {
        update.collection_name = collection.name.clone();
    }
    store
        .apply_movie_metadata(&m.id, &update)
        .await
        .expect("apply");
}

#[tokio::test]
async fn collection_cleared_and_locked_name() {
    let (store, _db) = store().await;
    let lib = library(&store).await;
    let m = movie(&store, &lib, "Heat", 1995).await;
    apply_collection(&store, &m, Some(collection_ref("9", "Crime"))).await;

    // A refresh without a collection clears the link.
    apply_collection(&store, &m, None).await;
    let got = store.get_movie(&m.id).await.expect("movie");
    assert_eq!(got.collection_id, "", "collection after clear");

    // A locked collection_name keeps the collection the user chose.
    apply_collection(&store, &m, Some(collection_ref("9", "Crime"))).await;
    store
        .set_locked_fields(&m.id, &["collection_name".to_string()])
        .await
        .expect("lock");
    apply_collection(&store, &m, None).await;
    let got = store.get_movie(&m.id).await.expect("movie");
    assert_ne!(
        got.collection_id, "",
        "a locked collection_name lost its collection"
    );
}

#[tokio::test]
async fn collection_overview_is_stored_and_kept() {
    let (store, _db) = store().await;
    let lib = library(&store).await;
    let m = movie(&store, &lib, "Batman Begins", 2005).await;

    let mut with_overview = collection_ref("263", "Batman Collection");
    with_overview.overview = "Gotham's knight.".to_string();
    apply_collection(&store, &m, Some(with_overview)).await;
    let got = store.get_movie(&m.id).await.expect("movie");
    let collection = store
        .collection_by_id(&got.collection_id)
        .await
        .expect("collection");
    assert_eq!(collection.overview, "Gotham's knight.");

    apply_collection(&store, &m, Some(collection_ref("263", "Batman Collection"))).await;
    let collection = store
        .collection_by_id(&got.collection_id)
        .await
        .expect("collection");
    assert_eq!(
        collection.overview, "Gotham's knight.",
        "an update without an overview dropped it"
    );
}

// --- the rating backfill --------------------------------------------------

#[tokio::test]
async fn backfill_ratings_sets_missing_scores() {
    let (store, db) = clock_store().await;
    super::store::title_world(&store, &db).await;
    // A catalog from before migration 0010: ratings stored, rating not set.
    for table in ["movies", "series"] {
        db.db()
            .execute(&format!("UPDATE {table} SET rating = NULL"))
            .await
            .expect("clear rating");
    }

    let n = store.backfill_ratings().await.expect("backfill");
    // Alpha, Bravo and Delta have a rating; Charlie has none.
    assert_eq!(n, 3, "backfilled rows");

    let rows = store
        .list_titles(&TitleQuery {
            scope: super::store::all_scope(),
            sort: "rating_desc".to_string(),
            limit: 10,
            ..TitleQuery::default()
        })
        .await
        .expect("titles");
    let names = super::store::title_names(&rows);
    assert_eq!(names, vec!["Delta", "Bravo", "Alpha", "Charlie"]);

    assert_eq!(store.backfill_ratings().await.expect("again"), 0);
}

// --- purge ----------------------------------------------------------------

#[tokio::test]
async fn purge_removed() {
    let (store, db) = store().await;
    let lib = library(&store).await;

    let gone = movie(&store, &lib, "Gone", 2000); // only file removed long ago
    let shared = movie(&store, &lib, "Shared", 2001); // one version removed, one live
    let recent = movie(&store, &lib, "Recent", 2002); // removed after the cutoff
    let gone = gone.await;
    let shared = shared.await;
    let recent = recent.await;
    for id in [&gone.id, &shared.id, &recent.id] {
        store
            .set_external_id(OWNER_MOVIE, id, "tmdb", id)
            .await
            .expect("external id");
    }
    store
        .replace_images(
            OWNER_MOVIE,
            &gone.id,
            IMAGE_POSTER,
            &[Image {
                file_path: "p.jpg".to_string(),
                ..Image::default()
            }],
        )
        .await
        .expect("images");
    store
        .save_provider_data(&gone.id, "tmdb", Timestamp(1), b"{}")
        .await
        .expect("provider data");
    for id in [&gone.id, &shared.id] {
        db.db()
            .query(
                "INSERT INTO watch_progress (user_id, owner_kind, owner_id, position_ms, duration_ms, updated_at) \
                 VALUES ('u', 'movie', ?, 1, 2, 3)",
            )
            .bind(id)
            .execute(db.db())
            .await
            .expect("progress");
    }
    let gone_file = file(&store, &lib, &gone, "gone.mkv").await;
    let shared_old = file(&store, &lib, &shared, "shared-1080p.mkv").await;
    let _shared_4k = file(&store, &lib, &shared, "shared-4k.mkv").await;
    let recent_file = file(&store, &lib, &recent, "recent.mkv").await;

    let old = Timestamp(1_000);
    let newer = Timestamp(9_000);
    for (id, at) in [
        (&gone_file.id, old),
        (&shared_old.id, old),
        (&recent_file.id, newer),
    ] {
        store.mark_file_removed(id, at).await.expect("mark");
    }

    let n = store
        .purge_removed(&lib.id, Timestamp(5_000))
        .await
        .expect("purge");
    assert_eq!(n, 2, "purged files");

    assert!(matches!(
        store.get_movie(&gone.id).await,
        Err(Error::NotFound)
    ));
    let check = |table: &str, column: &str, id: &str| {
        let table = table.to_string();
        let column = column.to_string();
        let id = id.to_string();
        let db = db.db().clone();
        async move {
            let sql = format!("SELECT COUNT(*) AS n FROM {table} WHERE {column} = ?");
            let row = db
                .query(&sql)
                .bind(&id)
                .fetch_one(&db)
                .await
                .expect("count");
            row.get::<i64>("n").expect("n")
        }
    };
    assert_eq!(check("external_ids", "owner_id", &gone.id).await, 0);
    assert_eq!(check("images", "owner_id", &gone.id).await, 0);
    assert_eq!(check("movie_provider_data", "movie_id", &gone.id).await, 0);
    assert_eq!(check("watch_progress", "owner_id", &gone.id).await, 0);
    assert_eq!(check("watch_progress", "owner_id", &shared.id).await, 1);
    assert_eq!(
        count(db.db(), "SELECT COUNT(*) AS n FROM tracks", &[]).await,
        0
    );
    for m in [&shared, &recent] {
        store.get_movie(&m.id).await.expect("movie survived");
    }
    assert_eq!(
        check("video_files", "owner_id", &shared.id).await,
        1,
        "files of the shared movie"
    );
}

#[tokio::test]
async fn purge_removed_shows() {
    let (store, db) = store().await;
    let lib = show_library(&store).await;

    // A gone series: one episode whose file is removed long ago, one later part
    // of a multi-episode file with no video_files row of its own.
    let gone = series(&store, &lib, "Gone", 2000).await;
    let gone_season = season(&store, &gone, 1).await;
    let gone_ep = episode(&store, &gone_season, 1, "Pilot").await;
    let _second = episode(&store, &gone_season, 2, "Second part").await;
    let alive = series(&store, &lib, "Staying", 2001).await;
    let alive_season = season(&store, &alive, 1).await;
    let alive_ep = episode(&store, &alive_season, 1, "One").await;
    episode_file(&store, &lib, &alive_ep, "staying-1.mkv").await;

    for (kind, id) in [
        (OWNER_EPISODE, gone_ep.id.clone()),
        (OWNER_SERIES, gone.id.clone()),
    ] {
        db.db()
            .query(
                "INSERT INTO external_ids (owner_kind, owner_id, provider, external_id) VALUES (?, ?, 'tmdb', ?)",
            )
            .bind(kind)
            .bind(&id)
            .bind(&id)
            .execute(db.db())
            .await
            .expect("external id");
        store
            .replace_images(
                kind,
                &id,
                IMAGE_POSTER,
                &[Image {
                    file_path: format!("{id}.jpg"),
                    ..Image::default()
                }],
            )
            .await
            .expect("images");
    }
    let gone_file = episode_file(&store, &lib, &gone_ep, "gone-1.mkv").await;
    store
        .mark_file_removed(&gone_file.id, Timestamp(1_000))
        .await
        .expect("mark");

    let n = store
        .purge_removed(&lib.id, Timestamp(9_000))
        .await
        .expect("purge");
    assert_eq!(n, 1, "purged files");
    for (table, want) in [
        ("episodes", 1),
        ("seasons", 1),
        ("series", 1),
        ("external_ids", 0),
        ("images", 0),
    ] {
        let got = count(db.db(), &format!("SELECT COUNT(*) AS n FROM {table}"), &[]).await;
        assert_eq!(got, want, "{table} left");
    }
    store.get_episode(&alive_ep.id).await.expect("live episode");
}

#[tokio::test]
async fn purge_removed_episode_watch_progress() {
    let (store, db) = store().await;
    let lib = show_library(&store).await;
    let ser = series(&store, &lib, "Progress", 2020).await;
    let season = season(&store, &ser, 1).await;
    let purged_ep = episode(&store, &season, 1, "One").await;
    let live_ep = episode(&store, &season, 2, "Two").await;
    let purged_file = episode_file(&store, &lib, &purged_ep, "progress-1.mkv").await;
    episode_file(&store, &lib, &live_ep, "progress-2.mkv").await;

    for ep in [&purged_ep, &live_ep] {
        db.db()
            .query(
                "INSERT INTO watch_progress (user_id, owner_kind, owner_id, position_ms, duration_ms, watched, updated_at) \
                 VALUES ('local', 'episode', ?, 1000, 5000, FALSE, 1)",
            )
            .bind(&ep.id)
            .execute(db.db())
            .await
            .expect("progress");
    }
    store
        .mark_file_removed(&purged_file.id, Timestamp(1_000))
        .await
        .expect("mark");

    let n = store
        .purge_removed(&lib.id, Timestamp(9_000))
        .await
        .expect("purge");
    assert_eq!(n, 1, "purged files");
    let progress = |id: &str| {
        let id = id.to_string();
        let db = db.db().clone();
        async move {
            let row = db
                .query(
                    "SELECT COUNT(*) AS n FROM watch_progress WHERE owner_kind = ? AND owner_id = ?",
                )
                .bind(OWNER_EPISODE)
                .bind(&id)
                .fetch_one(&db)
                .await
                .expect("count");
            row.get::<i64>("n").expect("n")
        }
    };
    assert_eq!(progress(&purged_ep.id).await, 0);
    assert_eq!(progress(&live_ep.id).await, 1);
}

#[tokio::test]
async fn purge_removed_keeps_live_series_refs() {
    let (store, _db) = store().await;
    let lib = show_library(&store).await;
    let ser = series(&store, &lib, "Kept", 2020).await;
    let season = season(&store, &ser, 1).await;
    let purged_ep = episode(&store, &season, 1, "One").await;
    let live_ep = episode(&store, &season, 2, "Two").await;
    let purged_file = episode_file(&store, &lib, &purged_ep, "kept-1.mkv").await;
    episode_file(&store, &lib, &live_ep, "kept-2.mkv").await;

    // The whole chain carries metadata; only the purged episode loses its own.
    for (kind, id) in [
        (OWNER_SERIES, ser.id.clone()),
        (OWNER_SEASON, season.id.clone()),
        (OWNER_EPISODE, purged_ep.id.clone()),
    ] {
        store
            .set_external_id(kind, &id, "tmdb", &id)
            .await
            .expect("external id");
        store
            .replace_images(
                kind,
                &id,
                IMAGE_POSTER,
                &[Image {
                    file_path: format!("{id}.jpg"),
                    ..Image::default()
                }],
            )
            .await
            .expect("images");
    }
    store
        .mark_file_removed(&purged_file.id, Timestamp(1_000))
        .await
        .expect("mark");

    let n = store
        .purge_removed(&lib.id, Timestamp(9_000))
        .await
        .expect("purge");
    assert_eq!(n, 1, "purged files");
    store.get_series(&ser.id).await.expect("live series");
    store.get_season(&season.id).await.expect("live season");
    store.get_episode(&live_ep.id).await.expect("live episode");

    for (kind, id) in [(OWNER_SERIES, &ser.id), (OWNER_SEASON, &season.id)] {
        let ids = store.external_ids(kind, id).await.expect("ids");
        assert_eq!(ids.get("tmdb"), Some(id), "{kind} external id kept");
    }
}
