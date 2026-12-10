//! CT1: a library holds one movie and one series per metadata title. A
//! link or a move that meets the title merges the rows into the oldest one.

use super::*;

/// A cached series title of provider `tmdb` id `provider_id`.
async fn series_title(store: &Store, provider_id: &str) -> TitleMetadata {
    title_of(store, TITLE_SERIES, provider_id).await
}

async fn title_of(store: &Store, kind: &str, provider_id: &str) -> TitleMetadata {
    let mut title = TitleMetadata {
        kind: kind.to_string(),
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

async fn exec(store: &Store, sql: &str, values: &[&str]) {
    let mut q = store.db().query(sql);
    for v in values {
        q = q.bind(v.to_string());
    }
    q.execute(store.db()).await.expect(sql);
}

async fn strings(store: &Store, sql: &str, values: &[&str]) -> Vec<String> {
    let mut q = store.db().query(sql);
    for v in values {
        q = q.bind(v.to_string());
    }
    q.fetch_all(store.db())
        .await
        .expect(sql)
        .iter()
        .map(|row| row.get::<String>("v").expect("v"))
        .collect()
}

async fn progress(store: &Store, user: &str, kind: &str, owner: &str, position: i64, at: i64) {
    store
        .db()
        .query(
            "INSERT INTO watch_progress (user_id, owner_kind, owner_id, position_ms, duration_ms, updated_at) \
             VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(user.to_string())
        .bind(kind.to_string())
        .bind(owner.to_string())
        .bind(position)
        .bind(10_000i64)
        .bind(at)
        .execute(store.db())
        .await
        .expect("progress");
}

/// `user`'s progress rows as `owner:position`, sorted.
async fn progress_rows(store: &Store, user: &str) -> Vec<String> {
    let rows = store
        .db()
        .query(
            "SELECT owner_id, position_ms FROM watch_progress WHERE user_id = ? ORDER BY owner_id",
        )
        .bind(user.to_string())
        .fetch_all(store.db())
        .await
        .expect("progress rows");
    rows.iter()
        .map(|r| {
            format!(
                "{}:{}",
                r.get::<String>("owner_id").expect("owner"),
                r.get::<i64>("position_ms").expect("position")
            )
        })
        .collect()
}

async fn tag(store: &Store, kind: &str, id: &str, tag: &str) {
    exec(
        store,
        "INSERT INTO title_tags (title_kind, title_id, tag, added_at) VALUES (?, ?, ?, 0)",
        &[kind, id, tag],
    )
    .await;
}

async fn history(store: &Store, id: &str, kind: &str, title: &str, episode: Option<&str>) {
    store
        .db()
        .query(
            "INSERT INTO title_history (id, title_kind, title_id, episode_id, event, created_at) \
             VALUES (?, ?, ?, ?, 'grabbed', 0)",
        )
        .bind(id.to_string())
        .bind(kind.to_string())
        .bind(title.to_string())
        .bind(episode.map(str::to_string))
        .execute(store.db())
        .await
        .expect("history");
}

/// The episodes of a series as `S<season>E<number>`, sorted, with the ids.
async fn episode_places(store: &Store, series_id: &str) -> Vec<(String, String)> {
    let rows = store
        .db()
        .query(
            "SELECT e.id, s.number AS season, e.number FROM episodes e \
             JOIN seasons s ON s.id = e.season_id WHERE e.series_id = ? AND s.series_id = ? \
             ORDER BY s.number, e.number",
        )
        .bind(series_id.to_string())
        .bind(series_id.to_string())
        .fetch_all(store.db())
        .await
        .expect("episodes");
    rows.iter()
        .map(|r| {
            (
                format!(
                    "S{}E{}",
                    r.get::<i64>("season").expect("season"),
                    r.get::<i64>("number").expect("number")
                ),
                r.get::<String>("id").expect("id"),
            )
        })
        .collect()
}

#[tokio::test]
async fn linking_a_second_series_of_a_title_merges_it_into_the_first() {
    let (store, _db) = clock_store().await;
    let lib = show_library(&store).await;
    let first = series(&store, &lib, "Jujutsu Kaisen", 2020).await;
    let second = series(&store, &lib, "Jujutsu Kaisen", 2023).await;
    let title = series_title(&store, "95479").await;
    let linked = store
        .link_metadata(OWNER_SERIES, &first.id, &title.id, &[("tmdb", "95479")])
        .await
        .expect("link first");
    assert_eq!(linked, first.id);

    // The first row: S1E1 with a file and progress. The second: S1E1 again
    // (a newer save), S1E2 with a file, and S2E1.
    let s1 = season(&store, &first, 1).await;
    let e1 = episode(&store, &s1, 1, "Ryomen Sukuna").await;
    let f1 = episode_file(&store, &lib, &e1, "Jujutsu Kaisen (2020)/S01E01.mkv").await;
    let t1 = season(&store, &second, 1).await;
    let d1 = episode(&store, &t1, 1, "Ryomen Sukuna").await;
    let d2 = episode(&store, &t1, 2, "For Myself").await;
    let t2 = season(&store, &second, 2).await;
    let d3 = episode(&store, &t2, 1, "Hidden Inventory").await;
    let f2 = episode_file(&store, &lib, &d2, "Jujutsu Kaisen (2023)/S01E02.mkv").await;
    progress(&store, "u", OWNER_EPISODE, &e1.id, 100, 5).await;
    progress(&store, "u", OWNER_EPISODE, &d1.id, 200, 9).await;
    progress(&store, "u", OWNER_EPISODE, &d3.id, 300, 1).await;
    progress(&store, "v", OWNER_EPISODE, &e1.id, 400, 9).await;
    progress(&store, "v", OWNER_EPISODE, &d1.id, 500, 5).await;
    exec(
        &store,
        "INSERT INTO progress_revisions (user_id, revision) VALUES ('u', 7)",
        &[],
    )
    .await;
    tag(&store, TITLE_SERIES, &first.id, "anime").await;
    tag(&store, TITLE_SERIES, &second.id, "anime").await;
    tag(&store, TITLE_SERIES, &second.id, "simulcast").await;
    history(&store, "h1", TITLE_SERIES, &second.id, Some(&d2.id)).await;
    history(&store, "h2", TITLE_SERIES, &second.id, Some(&d1.id)).await;
    exec(
        &store,
        "UPDATE series SET monitored = TRUE WHERE id = ?",
        &[&second.id],
    )
    .await;

    // The second folder's row meets the title: it merges into the first.
    let linked = store
        .link_metadata(OWNER_SERIES, &second.id, &title.id, &[("tmdb", "95479")])
        .await
        .expect("link second");
    assert_eq!(linked, first.id, "the oldest row holds the title");
    assert!(matches!(
        store.get_series(&second.id).await,
        Err(Error::NotFound)
    ));
    let kept = store.get_series(&first.id).await.expect("kept");
    assert_eq!(kept.metadata_id, title.id);
    assert_eq!(
        strings(
            &store,
            "SELECT CASE WHEN monitored THEN 'yes' ELSE 'no' END AS v FROM series WHERE id = ?",
            &[&first.id]
        )
        .await,
        ["yes"],
        "monitored on either row stays monitored"
    );

    let places = episode_places(&store, &first.id).await;
    let names: Vec<&str> = places.iter().map(|(p, _)| p.as_str()).collect();
    assert_eq!(names, ["S1E1", "S1E2", "S2E1"]);
    assert_eq!(places[0].1, e1.id, "the kept episode keeps its id");
    assert_eq!(
        places[1].1, d2.id,
        "an episode only the second row had moves"
    );
    assert_eq!(
        store.get_video_file(&f1.id).await.expect("f1").owner_id,
        e1.id
    );
    assert_eq!(
        store.get_video_file(&f2.id).await.expect("f2").owner_id,
        d2.id
    );
    assert_eq!(
        store.list_seasons(&first.id).await.expect("seasons").len(),
        2
    );

    // The newest save of each user wins.
    assert_eq!(progress_rows(&store, "u").await, {
        let mut want = vec![format!("{}:200", e1.id), format!("{}:300", d3.id)];
        want.sort();
        want
    });
    assert_eq!(progress_rows(&store, "v").await, [format!("{}:400", e1.id)]);
    assert_eq!(
        strings(
            &store,
            "SELECT CAST(revision AS TEXT) AS v FROM progress_revisions WHERE user_id = 'u'",
            &[]
        )
        .await,
        ["8"]
    );
    assert_eq!(
        strings(
            &store,
            "SELECT tag AS v FROM title_tags WHERE title_kind = 'series' AND title_id = ? ORDER BY tag",
            &[&first.id]
        )
        .await,
        ["anime", "simulcast"]
    );
    assert_eq!(
        strings(
            &store,
            "SELECT episode_id AS v FROM title_history WHERE title_id = ? ORDER BY id",
            &[&first.id]
        )
        .await,
        [d2.id.clone(), e1.id.clone()]
    );
    let ids = store
        .external_ids(OWNER_SERIES, &first.id)
        .await
        .expect("ids");
    assert_eq!(ids.get("tmdb").map(String::as_str), Some("95479"));
    for (table, id) in [("seasons", &t1.id), ("episodes", &d1.id)] {
        let left = strings(
            &store,
            &format!("SELECT id AS v FROM {table} WHERE id = ?"),
            &[id],
        )
        .await;
        assert!(left.is_empty(), "{table} keeps the merged row {id}");
    }
}

#[tokio::test]
async fn linking_an_older_row_keeps_that_row() {
    let (store, _db) = clock_store().await;
    let lib = show_library(&store).await;
    let older = series(&store, &lib, "Frieren", 2023).await;
    let newer = series(&store, &lib, "Frieren", 2023).await;
    let title = series_title(&store, "209867").await;
    store
        .link_metadata(OWNER_SERIES, &newer.id, &title.id, &[])
        .await
        .expect("link newer");
    let linked = store
        .link_metadata(OWNER_SERIES, &older.id, &title.id, &[])
        .await
        .expect("link older");
    assert_eq!(linked, older.id);
    assert_eq!(
        store
            .get_series(&older.id)
            .await
            .expect("older")
            .metadata_id,
        title.id
    );
    assert!(matches!(
        store.get_series(&newer.id).await,
        Err(Error::NotFound)
    ));
}

#[tokio::test]
async fn linking_a_second_movie_of_a_title_merges_it_into_the_first() {
    let (store, _db) = clock_store().await;
    let lib = library(&store).await;
    let first = movie(&store, &lib, "Arrival", 2016).await;
    let second = movie(&store, &lib, "Arrival", 2016).await;
    let title = title_of(&store, TITLE_MOVIE, "329865").await;
    store
        .link_metadata(OWNER_MOVIE, &first.id, &title.id, &[])
        .await
        .expect("link first");
    let f1 = file(&store, &lib, &first, "Arrival (2016)/Arrival.mkv").await;
    let f2 = file(
        &store,
        &lib,
        &second,
        "Arrival (2016) {edition-IMAX}/Arrival.mkv",
    )
    .await;
    progress(&store, "u", OWNER_MOVIE, &second.id, 700, 3).await;
    tag(&store, TITLE_MOVIE, &second.id, "scifi").await;
    history(&store, "h", TITLE_MOVIE, &second.id, None).await;

    let linked = store
        .link_metadata(OWNER_MOVIE, &second.id, &title.id, &[])
        .await
        .expect("link second");
    assert_eq!(linked, first.id);
    assert!(matches!(
        store.get_movie(&second.id).await,
        Err(Error::NotFound)
    ));
    let files = store.list_movie_files(&first.id).await.expect("files");
    let mut ids: Vec<&str> = files.iter().map(|f| f.id.as_str()).collect();
    ids.sort_unstable();
    let mut want = [f1.id.as_str(), f2.id.as_str()];
    want.sort_unstable();
    assert_eq!(ids, want, "both files are the kept film's");
    assert_eq!(
        progress_rows(&store, "u").await,
        [format!("{}:700", first.id)]
    );
    assert_eq!(
        strings(
            &store,
            "SELECT title_id AS v FROM title_tags WHERE tag = 'scifi'",
            &[]
        )
        .await,
        std::slice::from_ref(&first.id)
    );
    assert_eq!(
        strings(
            &store,
            "SELECT title_id AS v FROM title_history WHERE id = 'h'",
            &[]
        )
        .await,
        std::slice::from_ref(&first.id)
    );
}

/// An import made for a row that has since merged (its grab named that row)
/// lands on the kept row: the scan finds the title by its TMDB id.
#[tokio::test]
async fn an_import_for_a_merged_row_lands_on_the_kept_row() {
    let (store, _db) = clock_store().await;
    let lib = show_library(&store).await;
    let first = series(&store, &lib, "Jujutsu Kaisen", 2020).await;
    let second = series(&store, &lib, "Jujutsu Kaisen", 2023).await;
    let title = series_title(&store, "95479").await;
    for id in [&first.id, &second.id] {
        store
            .link_metadata(OWNER_SERIES, id, &title.id, &[("tmdb", "95479")])
            .await
            .expect("link");
    }
    let rel = "Jujutsu Kaisen (2023)/Season 01/Jujutsu Kaisen - S01E03.mkv";
    let target = serde_json::json!({
        "kind": "episode",
        "library_id": lib.id,
        "title": "Jujutsu Kaisen",
        "tmdb_id": 95479,
        "season": 1,
        "episodes": [{"number": 3}],
        "title_id": second.id,
    });
    store
        .db()
        .query(
            "INSERT INTO import_marks (library_id, rel_path, release_title, created_at, target) \
             VALUES (?, ?, 'Jujutsu.Kaisen.S01E03.1080p', 0, ?)",
        )
        .bind(lib.id.clone())
        .bind(rel.to_string())
        .bind(target.to_string())
        .execute(store.db())
        .await
        .expect("mark");
    assert_eq!(
        store.marked_title(&lib.id, rel).await.expect("marked"),
        Some(first.id.clone())
    );
}

/// A folder's series is the one of the file's show name that holds files
/// there; a folder of several shows keeps them apart.
#[tokio::test]
async fn a_folder_belongs_to_the_series_of_its_name_that_holds_its_files() {
    let (store, _db) = clock_store().await;
    let lib = show_library(&store).await;
    let a = series(&store, &lib, "Show A", 2020).await;
    let s = season(&store, &a, 1).await;
    let e = episode(&store, &s, 1, "One").await;
    episode_file(&store, &lib, &e, "TV/Show A - S01E01.mkv").await;
    episode_file(&store, &lib, &e, "TVX/Show A - S01E01.mkv").await;
    assert_eq!(
        store
            .series_holding_folder(&lib.id, "TV", "show a")
            .await
            .expect("lookup"),
        Some(a.id.clone())
    );
    assert_eq!(
        store
            .series_holding_folder(&lib.id, "TV", "Show B")
            .await
            .expect("lookup"),
        None,
        "another show in the same folder"
    );
    assert_eq!(
        store
            .series_holding_folder(&lib.id, "T", "Show A")
            .await
            .expect("lookup"),
        None,
        "folders match whole path components"
    );
}

#[tokio::test]
async fn moving_a_title_into_a_library_that_holds_it_merges_the_rows() {
    let (store, _db) = clock_store().await;
    let old_lib = library_named(&store, "Anime", KIND_SHOWS).await;
    let new_lib = show_library(&store).await;
    let held = series(&store, &new_lib, "Mushishi", 2005).await;
    let moved = series(&store, &old_lib, "Mushishi", 2005).await;
    let title = series_title(&store, "1520").await;
    for id in [&held.id, &moved.id] {
        store
            .link_metadata(OWNER_SERIES, id, &title.id, &[])
            .await
            .expect("link");
    }
    let s = season(&store, &moved, 1).await;
    let e = episode(&store, &s, 1, "The Green Seat").await;
    let holder = store
        .set_title_library(true, &moved.id, &new_lib.id)
        .await
        .expect("move");
    assert_eq!(holder, held.id);
    assert!(matches!(
        store.get_series(&moved.id).await,
        Err(Error::NotFound)
    ));
    assert_eq!(
        store.get_episode(&e.id).await.expect("episode").series_id,
        held.id
    );
}

#[tokio::test]
async fn the_schema_refuses_a_second_linked_row() {
    let (store, _db) = clock_store().await;
    let lib = show_library(&store).await;
    let a = series(&store, &lib, "Monster", 2004).await;
    let b = series(&store, &lib, "Monster", 2004).await;
    let title = series_title(&store, "30981").await;
    store
        .link_metadata(OWNER_SERIES, &a.id, &title.id, &[])
        .await
        .expect("link");
    let raw = store
        .db()
        .query("UPDATE series SET metadata_id = ? WHERE id = ?")
        .bind(title.id.clone())
        .bind(b.id.clone())
        .execute(store.db())
        .await;
    assert!(raw.is_err(), "a second row of the title in one library");
    // Unlinked rows are not bound by it, and other libraries hold their own.
    let other = library_named(&store, "More Shows", KIND_SHOWS).await;
    let c = series(&store, &other, "Monster", 2004).await;
    assert_eq!(
        store
            .link_metadata(OWNER_SERIES, &c.id, &title.id, &[])
            .await
            .expect("other library"),
        c.id
    );
}
