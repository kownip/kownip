//! Step 5's deferred `internal/catalog` tests: the store writes the metadata
//! and scan packages drive (image replacement, provider data, collections,
//! the metadata link) and the removed-file purge.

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

// --- episodes.has_file -------------------------------------------------------

/// Asserts that `has_file` of every episode equals "has a live file".
async fn assert_has_file_in_step(db: &db::Db, step: &str) {
    let bad = count(
        db,
        "SELECT COUNT(*) AS n FROM episodes e WHERE e.has_file <> EXISTS ( \
         SELECT 1 FROM video_files f WHERE f.owner_kind = 'episode' AND f.owner_id = e.id \
         AND f.removed_at IS NULL)",
        &[],
    )
    .await;
    assert_eq!(bad, 0, "has_file differs from the live files after {step}");
}

async fn has_file(store: &Store, id: &str) -> bool {
    store.get_episode(id).await.expect("episode").has_file
}

#[tokio::test]
async fn has_file_follows_every_file_writer() {
    let (store, db) = store().await;
    let lib = show_library(&store).await;
    let ser = series(&store, &lib, "Files", 2020).await;
    let season = season(&store, &ser, 1).await;
    let mut one = episode(&store, &season, 1, "One").await;
    one.match_status = MATCH_MATCHED.to_string();
    store.save_episode(&mut one).await.expect("matched");
    let two = episode(&store, &season, 2, "Two").await;
    assert_has_file_in_step(db.db(), "creating episodes").await;
    assert!(!has_file(&store, &one.id).await);

    let mut file = episode_file(&store, &lib, &one, "files-1.mkv").await;
    assert_has_file_in_step(db.db(), "insert").await;
    assert!(has_file(&store, &one.id).await);

    // A second file, then a move of the first to another episode.
    let extra = episode_file(&store, &lib, &one, "files-1b.mkv").await;
    file.owner_id = two.id.clone();
    store
        .save_video_file(&mut file, &mut [])
        .await
        .expect("move");
    assert_has_file_in_step(db.db(), "move").await;
    assert!(has_file(&store, &one.id).await, "one keeps its other file");
    assert!(has_file(&store, &two.id).await);

    store
        .mark_file_removed(&extra.id, Timestamp(1_000))
        .await
        .expect("remove");
    assert_has_file_in_step(db.db(), "mark removed").await;
    assert!(!has_file(&store, &one.id).await);

    store.mark_file_restored(&extra.id).await.expect("restore");
    assert_has_file_in_step(db.db(), "restore").await;
    assert!(has_file(&store, &one.id).await);

    store
        .mark_file_removed(&extra.id, Timestamp(1_000))
        .await
        .expect("remove again");
    store
        .purge_removed(&lib.id, Timestamp(9_000))
        .await
        .expect("purge");
    assert_has_file_in_step(db.db(), "purge").await;
    assert!(!has_file(&store, &one.id).await);

    // A rename drops a removed duplicate of the target path.
    let stale = episode_file(&store, &lib, &two, "files-2-old.mkv").await;
    store
        .mark_file_removed(&stale.id, Timestamp(1_000))
        .await
        .expect("remove stale");
    assert!(store
        .rename_video_file(&file.id, "files-1.mkv", "files-2-old.mkv")
        .await
        .expect("rename"));
    assert_has_file_in_step(db.db(), "rename over a removed duplicate").await;
    assert!(has_file(&store, &two.id).await);
}

#[tokio::test]
async fn purge_keeps_matched_episode_without_files() {
    let (store, db) = store().await;
    let lib = show_library(&store).await;
    let ser = series(&store, &lib, "Matched", 2020).await;
    let season = season(&store, &ser, 1).await;
    let mut ep = episode(&store, &season, 1, "One").await;
    ep.match_status = MATCH_MATCHED.to_string();
    store.save_episode(&mut ep).await.expect("matched");
    let file = episode_file(&store, &lib, &ep, "matched-1.mkv").await;
    store
        .replace_images(
            OWNER_EPISODE,
            &ep.id,
            IMAGE_POSTER,
            &[Image {
                file_path: "still.jpg".to_string(),
                ..Image::default()
            }],
        )
        .await
        .expect("images");
    db.db()
        .query(
            "INSERT INTO watch_progress (user_id, owner_kind, owner_id, position_ms, duration_ms, watched, updated_at) \
             VALUES ('local', 'episode', ?, 1000, 5000, FALSE, 1)",
        )
        .bind(&ep.id)
        .execute(db.db())
        .await
        .expect("progress");
    store
        .mark_file_removed(&file.id, Timestamp(1_000))
        .await
        .expect("mark");

    let n = store
        .purge_removed(&lib.id, Timestamp(9_000))
        .await
        .expect("purge");
    assert_eq!(n, 1, "purged files");
    assert!(!has_file(&store, &ep.id).await);
    for (table, want) in [
        ("episodes", 1),
        ("seasons", 1),
        ("series", 1),
        ("images", 1),
        ("watch_progress", 1),
        ("video_files", 0),
    ] {
        let got = count(db.db(), &format!("SELECT COUNT(*) AS n FROM {table}"), &[]).await;
        assert_eq!(got, want, "{table} left");
    }
}

// --- delete a title ---------------------------------------------------------

async fn cached_title(store: &Store, provider_id: &str) -> TitleMetadata {
    let mut title = TitleMetadata {
        kind: TITLE_SERIES.to_string(),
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

#[tokio::test]
async fn delete_series_removes_everything_under_it() {
    let (store, db) = store().await;
    let lib = show_library(&store).await;
    let ser = series(&store, &lib, "Doomed", 2020).await;
    let season = season(&store, &ser, 1).await;
    let ep = episode(&store, &season, 1, "One").await;
    let other = series(&store, &lib, "Other", 2021).await;
    let other_season = self::season(&store, &other, 1).await;
    let other_ep = episode(&store, &other_season, 1, "Kept").await;
    let title = cached_title(&store, "1").await;
    store
        .link_metadata(OWNER_SERIES, &ser.id, &title.id, &[])
        .await
        .expect("link");
    let gone_file = episode_file(&store, &lib, &ep, "doomed-1.mkv").await;
    store
        .mark_file_removed(&gone_file.id, Timestamp(1_000))
        .await
        .expect("mark");
    for (kind, id) in [
        (OWNER_SERIES, &ser.id),
        (OWNER_SEASON, &season.id),
        (OWNER_EPISODE, &ep.id),
        (OWNER_EPISODE, &other_ep.id),
    ] {
        insert_image(&db, kind, id, IMAGE_POSTER, &format!("{id}.jpg")).await;
        insert_external_id(&db, kind, id, "tmdb", id).await;
    }
    insert_watch_progress(&db, OWNER_EPISODE, &ep.id).await;
    insert_watch_progress(&db, OWNER_EPISODE, &other_ep.id).await;
    db.query(
        "INSERT INTO title_tags (title_kind, title_id, tag, added_at) VALUES ('series', ?, 'x', 1)",
    )
    .bind(&ser.id)
    .execute(db.db())
    .await
    .expect("tag");
    let guide_image = {
        let mut guide = cached_title(&store, "1-g").await;
        guide.parent_id = title.id.clone();
        guide.provider = "tmdb:guide".to_string();
        guide.kind = TITLE_EPISODE.to_string();
        guide.id = String::new();
        store
            .upsert_title_metadata(&mut guide)
            .await
            .expect("guide");
        insert_image(&db, OWNER_METADATA, &guide.id, IMAGE_THUMB, "guide.jpg").await;
        "guide.jpg".to_string()
    };

    let deleted = store.delete_series(&ser.id, &[]).await.expect("delete");
    assert_eq!(deleted.file_ids, vec![gone_file.id.clone()]);
    let mut paths = deleted.image_paths.clone();
    paths.sort();
    let mut want = vec![
        format!("{}.jpg", ser.id),
        format!("{}.jpg", season.id),
        format!("{}.jpg", ep.id),
        guide_image,
    ];
    want.sort();
    assert_eq!(paths, want);
    assert!(matches!(
        store.get_series(&ser.id).await,
        Err(Error::NotFound)
    ));
    assert!(store.get_title_metadata(&title.id).await.is_err());
    for (table, want) in [
        ("series", 1),
        ("seasons", 1),
        ("episodes", 1),
        ("video_files", 0),
        ("external_ids", 1),
        ("images", 1),
        ("watch_progress", 1),
        ("title_tags", 0),
    ] {
        let got = count(db.db(), &format!("SELECT COUNT(*) AS n FROM {table}"), &[]).await;
        assert_eq!(got, want, "{table} left");
    }
    store
        .get_episode(&other_ep.id)
        .await
        .expect("other episode");
    assert!(matches!(
        store.delete_series(&ser.id, &[]).await,
        Err(Error::NotFound)
    ));
}

#[tokio::test]
async fn delete_series_takes_live_files_and_keeps_shared_title_rows() {
    let (store, db) = store().await;
    let lib = show_library(&store).await;
    let ser = series(&store, &lib, "Live", 2020).await;
    let season = season(&store, &ser, 1).await;
    let ep = episode(&store, &season, 1, "One").await;
    let file = episode_file(&store, &lib, &ep, "Live/Season 1/live-1.mkv").await;
    insert_image(&db, OWNER_EPISODE, &ep.id, IMAGE_POSTER, "still.jpg").await;
    // A live file no longer refuses the delete; its row goes and the
    // exclusion is written in the same transaction.
    let deleted = store
        .delete_series(&ser.id, &["Live".to_string(), String::new()])
        .await
        .expect("delete");
    assert_eq!(deleted.file_ids, vec![file.id.clone()]);
    for table in ["series", "episodes", "images", "video_files"] {
        let got = count(db.db(), &format!("SELECT COUNT(*) AS n FROM {table}"), &[]).await;
        assert_eq!(got, 0, "{table} left");
    }
    // The root ("") is never excluded.
    assert_eq!(
        store.scan_exclusions(&lib.id).await.expect("exclusions"),
        vec!["Live".to_string()]
    );
    let ser = series(&store, &lib, "Live", 2020).await;
    let season = self::season(&store, &ser, 1).await;
    let ep = episode(&store, &season, 1, "One").await;
    let file = episode_file(&store, &lib, &ep, "live-1.mkv").await;

    // A series in another library that links the same title row keeps it
    // (one library holds one row per title).
    let other = library_named(&store, "More shows", KIND_SHOWS).await;
    let sibling = series(&store, &other, "Sibling", 2020).await;
    let title = cached_title(&store, "2").await;
    for id in [&ser.id, &sibling.id] {
        store
            .link_metadata(OWNER_SERIES, id, &title.id, &[])
            .await
            .expect("link");
    }
    store
        .mark_file_removed(&file.id, Timestamp(1_000))
        .await
        .expect("mark");
    store.delete_series(&ser.id, &[]).await.expect("delete");
    store.get_title_metadata(&title.id).await.expect("kept");

    // A request that wants the title keeps it too.
    let wanted = cached_title(&store, "3").await;
    let lone = series(&store, &lib, "Lone", 2020).await;
    store
        .link_metadata(OWNER_SERIES, &lone.id, &wanted.id, &[])
        .await
        .expect("link");
    store
        .set_title_wanted(&wanted.id, true)
        .await
        .expect("wanted");
    store.delete_series(&lone.id, &[]).await.expect("delete");
    store
        .get_title_metadata(&wanted.id)
        .await
        .expect("wanted kept");
}

#[tokio::test]
async fn delete_movie_removes_it_with_its_live_file() {
    let (store, db) = store().await;
    let lib = library(&store).await;
    let doomed = movie(&store, &lib, "Doomed", 2000).await;
    let kept = movie(&store, &lib, "Kept", 2001).await;
    let doomed_file = file(&store, &lib, &doomed, "doomed.mkv").await;
    file(&store, &lib, &kept, "kept.mkv").await;
    for id in [&doomed.id, &kept.id] {
        insert_image(&db, OWNER_MOVIE, id, IMAGE_POSTER, &format!("{id}.jpg")).await;
        insert_external_id(&db, OWNER_MOVIE, id, "tmdb", id).await;
        insert_watch_progress(&db, OWNER_MOVIE, id).await;
    }
    let deleted = store.delete_movie(&doomed.id, &[]).await.expect("delete");
    assert_eq!(deleted.image_paths, vec![format!("{}.jpg", doomed.id)]);
    assert_eq!(deleted.file_ids, vec![doomed_file.id.clone()]);
    for (table, want) in [
        ("movies", 1),
        ("images", 1),
        ("external_ids", 1),
        ("watch_progress", 1),
        ("video_files", 1),
    ] {
        let got = count(db.db(), &format!("SELECT COUNT(*) AS n FROM {table}"), &[]).await;
        assert_eq!(got, want, "{table} left");
    }
    assert!(matches!(
        store.delete_movie(&doomed.id, &[]).await,
        Err(Error::NotFound)
    ));
}

#[tokio::test]
async fn link_metadata_stores_the_provider_ids_with_the_link() {
    let (store, _db) = store().await;
    let lib = show_library(&store).await;
    let ser = series(&store, &lib, "Linked", 2020).await;
    let title = cached_title(&store, "77").await;
    store
        .link_metadata(
            OWNER_SERIES,
            &ser.id,
            &title.id,
            &[("tmdb", "77"), ("imdb", "tt7")],
        )
        .await
        .expect("link");
    let got = store.get_series(&ser.id).await.expect("series");
    assert_eq!(got.metadata_id, title.id);
    let ids = store
        .external_ids(OWNER_SERIES, &ser.id)
        .await
        .expect("ids");
    assert_eq!(ids.get("tmdb").map(String::as_str), Some("77"));
    assert_eq!(ids.get("imdb").map(String::as_str), Some("tt7"));

    assert!(matches!(
        store
            .link_metadata(OWNER_SERIES, "missing", &title.id, &[("tmdb", "77")])
            .await,
        Err(Error::NotFound)
    ));
    let none = store
        .external_ids(OWNER_SERIES, "missing")
        .await
        .expect("ids");
    assert!(none.is_empty(), "no provider id without the link: {none:?}");
}
