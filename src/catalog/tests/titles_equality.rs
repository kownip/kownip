//! O30: the "has a playable episode file" EXISTS of the series listings, old
//! text against new, over the edge rows.
//!
//! Go's join-shaped form (`internal/catalog/titles_list.go:279-289` and
//! `shows.go:182-193`, ported verbatim before O30) bound only `owner_kind`, so
//! the plan started at `video_files_owner (owner_kind, owner_id)` and scanned
//! every episode file once per series. The port now writes a nested EXISTS:
//! the series' episodes through `episodes_series (series_id, number)`, then
//! each episode's files with both columns bound. Both forms ask the same
//! question, and this module proves it: Go's text is kept here as a constant,
//! the production text is rewritten back into it, and the rows must be equal.
//!
//! This is the always-on half (edge rows). The seeded 110k-title run is
//! `crates/moss/tests/titles_equality.rs`.

use super::*;
use crate::catalog::tests::store::all_scope;
use moss_platform::timestamp::Timestamp;

/// Go's pre-O30 playable rule: at least one live, probed episode file.
const GO_HAS_PROBED_FILE: &str = "EXISTS (SELECT 1 FROM episodes e JOIN video_files f ON f.owner_id = e.id WHERE e.series_id = series.id AND f.owner_kind = ? AND f.removed_at IS NULL AND f.probed_at IS NOT NULL)";
/// Go's pre-O30 live-file rule: at least one live episode file.
const GO_HAS_FILE: &str = "EXISTS (SELECT 1 FROM episodes e JOIN video_files f ON f.owner_id = e.id WHERE e.series_id = series.id AND f.owner_kind = ? AND f.removed_at IS NULL)";

/// The nested playable rule production must write (O30).
const NESTED_HAS_PROBED_FILE: &str = "EXISTS (SELECT 1 FROM episodes e WHERE e.series_id = series.id AND EXISTS (SELECT 1 FROM video_files f WHERE f.owner_kind = ? AND f.owner_id = e.id AND f.removed_at IS NULL AND f.probed_at IS NOT NULL))";
/// The nested live-file rule production must write (O30).
const NESTED_HAS_FILE: &str = "EXISTS (SELECT 1 FROM episodes e WHERE e.series_id = series.id AND EXISTS (SELECT 1 FROM video_files f WHERE f.owner_kind = ? AND f.owner_id = e.id AND f.removed_at IS NULL))";

/// Rewrites O30's nested text back to Go's join-shaped text, requiring that the
/// production query still holds the nested form.
pub(crate) fn go_text(sql: &str) -> String {
    let mut out = sql.to_string();
    for (nested, joined) in [
        (NESTED_HAS_PROBED_FILE, GO_HAS_PROBED_FILE),
        (NESTED_HAS_FILE, GO_HAS_FILE),
    ] {
        let before = out.clone();
        out = out.replace(nested, joined);
        assert_ne!(out, before, "the query no longer holds {nested:?}: {sql}");
    }
    assert!(
        !out.contains("AND EXISTS (SELECT 1 FROM video_files f"),
        "the query still holds a nested video_files EXISTS: {sql}"
    );
    out
}

/// Runs `sql` and returns `(id, playable, has_poster)` per row, in order.
async fn playable_rows(db: &db::Db, sql: &str, args: &[db::Value]) -> Vec<(String, bool, bool)> {
    let mut query = db.query(sql);
    for arg in args {
        query = query.bind(arg.clone());
    }
    query
        .fetch_all(db)
        .await
        .expect("query")
        .iter()
        .map(|row| {
            (
                row.get("id").expect("id"),
                row.get("playable").expect("playable"),
                row.get("has_poster").expect("has_poster"),
            )
        })
        .collect()
}

/// A series with `count` episodes, each with one file; the files of the given
/// 1-based episode numbers are probed.
async fn series_with_episodes(
    store: &Store,
    library: &Library,
    title: &str,
    count: i64,
    probed: &[i64],
) -> Series {
    let series = series(store, library, title, 2000).await;
    let season = season(store, &series, 1).await;
    for number in 1..=count {
        let episode = episode(store, &season, number, "Episode").await;
        file_of(
            store,
            OWNER_EPISODE,
            &episode.id,
            library,
            &format!("{}/{number}.mkv", series.id),
            probed.contains(&number),
        )
        .await;
    }
    series
}

/// Plan 10.1's edge rows in one library: an ordinary probed series, one whose
/// only file is removed, one whose only file is unprobed, one with no episodes
/// and one whose only probed file is a single episode of many.
struct EdgeWorld {
    ordinary: Series,
    gone: Series,
    unprobed: Series,
    empty: Series,
    one_of_many: Series,
}

async fn edge_world(store: &Store, library: &Library) -> EdgeWorld {
    let ordinary = series_with_episodes(store, library, "Ordinary", 3, &[1, 2, 3]).await;

    let gone = series(store, library, "Gone", 2000).await;
    let gone_season = season(store, &gone, 1).await;
    let gone_episode = episode(store, &gone_season, 1, "Pilot").await;
    let gone_file = file_of(
        store,
        OWNER_EPISODE,
        &gone_episode.id,
        library,
        "gone.mkv",
        true,
    )
    .await;
    store
        .mark_file_removed(&gone_file.id, Timestamp(3_000))
        .await
        .expect("remove");

    let unprobed = series(store, library, "Unprobed", 2000).await;
    let unprobed_season = season(store, &unprobed, 1).await;
    let unprobed_episode = episode(store, &unprobed_season, 1, "Pilot").await;
    file_of(
        store,
        OWNER_EPISODE,
        &unprobed_episode.id,
        library,
        "unprobed.mkv",
        false,
    )
    .await;

    let empty = series(store, library, "Empty", 2000).await;

    let one_of_many = series_with_episodes(store, library, "One Of Many", 20, &[7]).await;

    EdgeWorld {
        ordinary,
        gone,
        unprobed,
        empty,
        one_of_many,
    }
}

fn series_query(sort: &str, library: &Library) -> TitleQuery {
    TitleQuery {
        scope: all_scope(),
        filter: TitleFilter {
            kind: TITLE_SERIES.to_string(),
            library_ids: vec![library.id.clone()],
            ..TitleFilter::default()
        },
        sort: sort.to_string(),
        limit: 100,
        ..TitleQuery::default()
    }
}

#[tokio::test]
async fn title_series_branch_agrees_with_go_on_the_edge_rows() {
    let (store, db) = store().await;
    let library = show_library(&store).await;
    let world = edge_world(&store, &library).await;

    for sort in [
        "added_desc",
        "release_desc",
        "rating_desc",
        "episode_added_desc",
        "episode_aired_desc",
        "title",
    ] {
        let (new_sql, args) = store
            .title_branch_sql_for_test(&series_query(sort, &library), TITLE_SERIES, &library.id)
            .expect("sql");
        let old_sql = go_text(&new_sql);
        let new_rows = playable_rows(db.db(), &new_sql, &args).await;
        let old_rows = playable_rows(db.db(), &old_sql, &args).await;
        assert_eq!(new_rows, old_rows, "{sort}: old and new rows differ");

        // The rewrite must also keep the listed set and the playable flag as Go
        // computed them: live files only, and probed for `playable`.
        let by_id = |id: &str| {
            new_rows
                .iter()
                .find(|(row_id, _, _)| row_id == id)
                .map(|(_, playable, poster)| (*playable, *poster))
        };
        assert_eq!(
            by_id(&world.ordinary.id),
            Some((true, false)),
            "{sort}: ordinary"
        );
        assert_eq!(
            by_id(&world.one_of_many.id),
            Some((true, false)),
            "{sort}: one probed file of many"
        );
        assert_eq!(
            by_id(&world.unprobed.id),
            Some((false, false)),
            "{sort}: an unprobed file does not make a series playable"
        );
        assert_eq!(
            by_id(&world.gone.id),
            None,
            "{sort}: a removed file is not live"
        );
        assert_eq!(
            by_id(&world.empty.id),
            None,
            "{sort}: a series with no episodes"
        );
        assert_eq!(new_rows.len(), 3, "{sort}: live series only: {new_rows:?}");
    }
}

#[tokio::test]
async fn series_page_agrees_with_go_on_the_edge_rows() {
    let (store, db) = store().await;
    let library = show_library(&store).await;
    let world = edge_world(&store, &library).await;

    // Go's shows.go query, with the two join-shaped EXISTS kept as the oracle.
    let old_sql = format!(
        "SELECT id, title, {GO_HAS_PROBED_FILE} AS playable FROM series \
         WHERE library_id = ? AND {GO_HAS_FILE} \
         ORDER BY sort_title, id LIMIT ?"
    );
    let old_rows: Vec<(String, bool)> = db
        .query(&old_sql)
        .bind(OWNER_EPISODE)
        .bind(library.id.clone())
        .bind(OWNER_EPISODE)
        .bind(100i64)
        .fetch_all(db.db())
        .await
        .expect("go query")
        .iter()
        .map(|row| {
            (
                row.get("id").expect("id"),
                row.get("playable").expect("playable"),
            )
        })
        .collect();

    let page = store
        .list_series_page(&SeriesQuery {
            library_id: library.id.clone(),
            limit: 100,
            ..SeriesQuery::default()
        })
        .await
        .expect("page");
    let new_rows: Vec<(String, bool)> = page
        .iter()
        .map(|listing| (listing.series.id.clone(), listing.playable))
        .collect();

    assert_eq!(
        new_rows, old_rows,
        "series page: ids, order and playable flags"
    );
    assert_eq!(
        new_rows,
        vec![
            (world.one_of_many.id.clone(), true),
            (world.ordinary.id.clone(), true),
            (world.unprobed.id.clone(), false),
        ]
    );
}
