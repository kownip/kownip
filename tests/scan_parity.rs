//! The scan parity check: the same corpus files, scanned by the Go oracle and
//! by the Rust code through the real vod adapter, must write the same catalog
//! rows.
//!
//! The Go dump lives in `tests/fixtures/scan_rows_go.json`, produced by
//! `go-final:parity/dump_scan.py` from the Go server's `moss.db` after it scanned a
//! library of four corpus files (an MP4, an MKV, an MKV with subtitles and an
//! MP4 with two audio tracks). Random ids, timestamps and the file version
//! (which mixes the copy's inode and mtime) are left out of both dumps.
//!
//! Run with `KOWNIP_TEST_CORPUS` pointing at the vod corpus's `files` directory;
//! without it the test says so and passes.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::{json, Map, Value};

use moss::catalog::Store;
use moss::platform::db;
use moss::platform::tasks::{self, Options, Scheduler};
use moss::scan::{job_result, register, Scanner};
use moss::storage::local;
use moss::vodengine;

const CORPUS_ENV: &str = "KOWNIP_TEST_CORPUS";

/// The four files the Go dump was made from, and the names they were copied to.
const FILES: [(&str, &str); 4] = [
    ("avc_aac.mp4", "Example Movie (2020).mp4"),
    ("avc_aac.mkv", "Another Movie (2019).mkv"),
    ("avc_aac_subs.mkv", "Subtitled Movie (2021).mkv"),
    ("avc_aac_2audio.mp4", "Two Audio (2018).mp4"),
];

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn scan_rows_match_go() {
    let corpus = match std::env::var(CORPUS_ENV) {
        Ok(value) if !value.is_empty() => std::path::PathBuf::from(value),
        _ => {
            eprintln!("{CORPUS_ENV} is not set: skipping the Go-vs-Rust scan row comparison");
            return;
        }
    };

    let work = tempfile::tempdir().expect("temp dir");
    let library_dir = work.path().join("lib");
    let data_dir = work.path().join("data");
    std::fs::create_dir_all(&library_dir).expect("library dir");
    std::fs::create_dir_all(&data_dir).expect("data dir");
    for (from, to) in FILES {
        let source = corpus.join(from);
        std::fs::copy(&source, library_dir.join(to))
            .unwrap_or_else(|e| panic!("copy {}: {e}", source.display()));
    }

    let dsn = data_dir.join("moss.db").to_string_lossy().into_owned();
    let database = db::open_sqlite(&dsn).await.expect("open database");
    database.migrate().await.expect("migrate");
    let store = Arc::new(Store::new(database.clone()));

    let mut library = moss::catalog::Library {
        name: "Films".to_string(),
        kind: moss::catalog::KIND_MOVIES.to_string(),
        storage_type: "local".to_string(),
        root_path: library_dir.to_string_lossy().into_owned(),
        ..moss::catalog::Library::default()
    };
    store.create_library(&mut library).await.expect("library");

    // The real vod engine, with the catalog-backed locator vod opens through
    // (handoff O13), wrapped by the async adapter.
    let locator: Arc<dyn local::Locator> =
        Arc::new(local::DbLocator::new("sqlite", &dsn).expect("locator"));
    let source: Arc<dyn vodengine::Source> = Arc::new(local::new(locator));
    let engine = vodengine::adapter::engine_over_source(source).expect("vod engine");
    let adapter: Arc<dyn vodengine::Engine> = Arc::new(vodengine::adapter::VodAdapter::new(engine));

    let scanner = Arc::new(Scanner::new(
        Arc::clone(&store),
        adapter,
        moss::platform::background::Background::new(),
    ));
    let scheduler = Arc::new(Scheduler::new(
        Arc::new(tasks::Store::new(database.clone())),
        Options::default(),
    ));
    register(&scheduler, &scanner).expect("register");
    let starter = moss::scan::Starter::new(Arc::clone(&scheduler), Arc::clone(&store));
    let cancel = tokio_util::sync::CancellationToken::new();
    {
        let scheduler = Arc::clone(&scheduler);
        let cancel = cancel.clone();
        tokio::spawn(async move {
            let _ = scheduler.run(cancel).await;
        });
    }

    let (job, _) = starter.start(&library.id, "").await.expect("start scan");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    let finished = loop {
        let job = scheduler.store().get_job(&job.id).await.expect("job");
        if !job.state.active() {
            break job;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "scan job still {:?}",
            job.state
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    };
    assert_eq!(
        finished.state,
        tasks::JobState::Completed,
        "scan job: {}",
        finished.error
    );
    let result = job_result(scheduler.store(), &finished)
        .await
        .expect("result");
    assert_eq!(result.found, 4, "{result:?}");
    assert_eq!(result.added, 4, "{result:?}");
    assert_eq!(result.failed_total, 0, "{result:?}");

    let got = dump(&database).await;
    if let Ok(path) = std::env::var("KOWNIP_SCAN_DUMP") {
        std::fs::write(&path, serde_json::to_string_pretty(&got).expect("dump"))
            .expect("write dump");
    }
    let want: Value =
        serde_json::from_str(include_str!("fixtures/scan_rows_go.json")).expect("Go fixture");
    if got != want {
        panic!(
            "scan rows differ from Go:\nRust: {}\nGo:   {}",
            serde_json::to_string_pretty(&got).unwrap_or_default(),
            serde_json::to_string_pretty(&want).unwrap_or_default()
        );
    }

    cancel.cancel();
    let _ = scheduler.close().await;
}

// --- the dump ------------------------------------------------------------

/// Runs one query and renders each row as a JSON object with the columns and
/// types Go's dump has: integers, floats, text, and null.
async fn rows(
    database: &db::Db,
    sql: &str,
    text: &[&str],
    ints: &[&str],
    floats: &[&str],
) -> Vec<Value> {
    let rows = database.fetch_all(sql).await.expect("query");
    let mut out = Vec::with_capacity(rows.len());
    for row in &rows {
        let mut object = Map::new();
        for column in text {
            let value: Option<String> = row.get(column).expect("text column");
            object.insert(
                (*column).to_string(),
                value.map(Value::String).unwrap_or(Value::Null),
            );
        }
        for column in ints {
            let value: Option<i64> = row.get(column).expect("integer column");
            object.insert(
                (*column).to_string(),
                value.map(|v| json!(v)).unwrap_or(Value::Null),
            );
        }
        for column in floats {
            let value: Option<f64> = row.get(column).expect("float column");
            object.insert(
                (*column).to_string(),
                value.map(|v| json!(v)).unwrap_or(Value::Null),
            );
        }
        out.push(Value::Object(object));
    }
    out
}

async fn dump(database: &db::Db) -> Value {
    let mut out: BTreeMap<String, Value> = BTreeMap::new();

    out.insert(
        "libraries".to_string(),
        Value::Array(
            rows(
                database,
                "SELECT name, kind, storage_type, scan_interval_s, auto_metadata FROM libraries ORDER BY name",
                &["name", "kind", "storage_type"],
                &["scan_interval_s", "auto_metadata"],
                &[],
            )
            .await,
        ),
    );

    const MOVIE_COLUMNS: [&str; 22] = [
        "title",
        "sort_title",
        "match_status",
        "original_title",
        "original_language",
        "release_date",
        "status",
        "overview",
        "tagline",
        "homepage",
        "content_rating",
        "ratings",
        "genres",
        "keywords",
        "production_companies",
        "production_countries",
        "spoken_languages",
        "collection_name",
        "locked_fields",
        "year",
        "runtime_s",
        "adult",
    ];
    let movie_text = [
        "title",
        "sort_title",
        "match_status",
        "original_title",
        "original_language",
        "release_date",
        "status",
        "overview",
        "tagline",
        "homepage",
        "content_rating",
        "ratings",
        "genres",
        "keywords",
        "production_companies",
        "production_countries",
        "spoken_languages",
        "collection_name",
        "locked_fields",
    ];
    let movie_ints = ["year", "runtime_s", "adult"];
    let select = format!(
        "SELECT {} FROM movies ORDER BY title, year",
        MOVIE_COLUMNS.join(", ")
    );
    out.insert(
        "movies".to_string(),
        Value::Array(rows(database, &select, &movie_text, &movie_ints, &[]).await),
    );

    out.insert(
        "series".to_string(),
        Value::Array(
            rows(
                database,
                "SELECT title, sort_title, year, match_status FROM series ORDER BY title",
                &["title", "sort_title", "match_status"],
                &["year"],
                &[],
            )
            .await,
        ),
    );

    out.insert(
        "seasons".to_string(),
        Value::Array(
            rows(
                database,
                "SELECT series.title AS series, seasons.number AS number FROM seasons \
                 JOIN series ON series.id = seasons.series_id ORDER BY series, number",
                &["series"],
                &["number"],
                &[],
            )
            .await,
        ),
    );

    out.insert(
        "episodes".to_string(),
        Value::Array(
            rows(
                database,
                "SELECT series.title AS series, seasons.number AS season, episodes.number AS number, \
                 episodes.title AS title, episodes.match_status AS match_status, \
                 episodes.runtime_s AS runtime_s FROM episodes \
                 JOIN seasons ON seasons.id = episodes.season_id \
                 JOIN series ON series.id = episodes.series_id ORDER BY series, season, number",
                &["series", "title", "match_status"],
                &["season", "number", "runtime_s"],
                &[],
            )
            .await,
        ),
    );

    let mut files = rows(
                database,
                "SELECT video_files.rel_path AS rel_path, video_files.size AS size, \
                 video_files.owner_kind AS owner_kind, \
                 CASE video_files.owner_kind \
                   WHEN 'movie' THEN (SELECT title FROM movies WHERE id = video_files.owner_id) \
                   WHEN 'episode' THEN (SELECT series.title || ' S' || seasons.number || 'E' || episodes.number \
                     FROM episodes JOIN seasons ON seasons.id = episodes.season_id \
                     JOIN series ON series.id = episodes.series_id WHERE episodes.id = video_files.owner_id) \
                   WHEN 'series' THEN (SELECT title FROM series WHERE id = video_files.owner_id) \
                   ELSE video_files.owner_id END AS owner, \
                 video_files.edition AS edition, video_files.container AS container, \
                 video_files.duration_ms AS duration_ms, \
                 (video_files.media_info IS NOT NULL) AS media_info, \
                 (video_files.probed_at IS NOT NULL) AS probed, \
                 (video_files.removed_at IS NOT NULL) AS removed \
                 FROM video_files ORDER BY rel_path",
                &["rel_path", "owner_kind", "owner", "edition", "container"],
                &["size", "duration_ms", "media_info", "probed", "removed"],
                &[],
            )
            .await;
    for file in &mut files {
        if let Value::Object(object) = file {
            for flag in ["media_info", "probed", "removed"] {
                let value: i64 = object.get(flag).and_then(|v| v.as_i64()).unwrap_or(0);
                object.insert(flag.to_string(), Value::Bool(value != 0));
            }
        }
    }
    out.insert("video_files".to_string(), Value::Array(files));

    out.insert(
        "tracks".to_string(),
        Value::Array(
            rows(
                database,
                "SELECT video_files.rel_path AS file, tracks.type AS type, tracks.number AS number, \
                 tracks.codec AS codec, tracks.language AS language, tracks.title AS title, \
                 tracks.is_default AS \"default\", tracks.is_forced AS forced, \
                 tracks.channels AS channels, tracks.width AS width, tracks.height AS height, \
                 tracks.hdr_format AS hdr_format, tracks.profile AS profile \
                 FROM tracks JOIN video_files ON video_files.id = tracks.video_file_id \
                 ORDER BY file, tracks.type, tracks.number",
                &["file", "type", "codec", "language", "title", "hdr_format", "profile"],
                &[
                    "number",
                    "default",
                    "forced",
                    "channels",
                    "width",
                    "height",
                ],
                &[],
            )
            .await,
        ),
    );

    Value::Object(out.into_iter().collect())
}
