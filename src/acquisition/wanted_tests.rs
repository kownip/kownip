//! Wanted engine tests against a fake indexer and SABnzbd.

use std::sync::{Arc, Mutex};

use chrono::NaiveDate;
use serde_json::{json, Value};

use super::titles::TitleSearch;
use super::wanted::{
    self, available, normalize, Availability, ReleaseDates, RssResult, Wanted, WantedResult,
};
use crate::acquisition::clients::model::{ClientSettings, IndexerSettings};
use crate::acquisition::clients::store::Store as AcqStore;
use crate::admin::quality::store::Store as QualityStore;
use crate::catalog::{
    Episode, Library, Movie, Season, Series, VideoFile, KIND_MOVIES, KIND_SHOWS, OWNER_EPISODE,
    OWNER_MOVIE, TITLE_MOVIE, TITLE_SERIES,
};
use crate::mock::http::{ok, FakeHttp, Seen};
use crate::platform::db::dbtest;
use crate::platform::secrets::Secret;
use crate::platform::tasks::{JobState, Options, Scheduler, Store as TaskStore};
use crate::release::Profile;
use crate::timestamp::{Timestamp, HOUR};

const GIB: u64 = 1 << 30;

const CAPS: &str = r#"<caps><limits max="100"/><searching>
  <search available="yes" supportedParams="q"/>
  <movie-search available="yes" supportedParams="q,imdbid,tmdbid"/>
  <tv-search available="yes" supportedParams="q,tvdbid,season,ep"/>
</searching></caps>"#;

const NZB: &str = r#"<?xml version="1.0"?><nzb xmlns="http://www.newzbin.com/DTD/2003/nzb"></nzb>"#;

/// What the fake indexer lists for every request: `(title, pubDate)`.
type Feed = Arc<Mutex<Vec<(String, Option<String>)>>>;

fn responder(feed: Feed) -> impl Fn(&Seen) -> crate::mock::http::Reply {
    move |seen: &Seen| {
        if seen.path.starts_with("/get/") {
            return ok(NZB);
        }
        if seen.path == "/api" && !seen.q("mode").is_empty() {
            return match seen.q("mode") {
                "addfile" | "addurl" => ok(r#"{"status": true, "nzo_ids": ["SABnzbd_nzo_1"]}"#),
                _ => ok("{}"),
            };
        }
        if seen.q("t") == "caps" {
            return ok(CAPS);
        }
        let host = seen
            .headers
            .get("host")
            .map(|h| h.to_str().unwrap().to_string())
            .unwrap_or_default();
        let items: String = feed
            .lock()
            .unwrap()
            .iter()
            .enumerate()
            .map(|(n, (t, date))| {
                let date = date
                    .as_ref()
                    .map(|d| format!("<pubDate>{d}</pubDate>"))
                    .unwrap_or_default();
                format!(
                    r#"<item><title>{t}</title><guid>g{n}-{t}</guid>{date}
                    <link>http://{host}/get/{n}</link>
                    <newznab:attr name="size" value="{GIB}"/></item>"#
                )
            })
            .collect();
        ok(format!(
            r#"<rss version="2.0" xmlns:newznab="http://www.newznab.com/DTD/2010/feeds/attributes/"><channel>{items}</channel></rss>"#
        ))
    }
}

fn profile(name: &str, qualities: &[&str], cutoff: usize, upgrades: bool) -> Profile {
    let items: Vec<Value> = qualities
        .iter()
        .map(|q| json!({"qualities": [q], "allowed": true}))
        .collect();
    serde_json::from_value(json!({
        "name": name,
        "items": items,
        "cutoff": cutoff,
        "upgrade_allowed": upgrades,
        "formats": {"min": 0, "cutoff": 0, "min_upgrade": 1},
    }))
    .unwrap()
}

fn indexer(name: &str, url: &str, rss: bool) -> IndexerSettings {
    IndexerSettings {
        name: name.into(),
        kind: "newznab".into(),
        base_url: url.into(),
        api_path: "/api".into(),
        categories: vec![2000, 5000],
        extra_query: String::new(),
        priority: 25,
        enable_automatic_search: true,
        enable_interactive_search: true,
        minimum_seeders: 1,
        query_limit: None,
        grab_limit: None,
        limit_period: Default::default(),
        search_pages: 1,
        cache_minutes: 0,
        download_client_id: None,
        tags: Vec::new(),
        rss,
    }
}

struct Env {
    catalog: Arc<crate::catalog::Store>,
    search: Arc<TitleSearch>,
    wanted: Arc<Wanted>,
    acq: AcqStore,
    feed: Feed,
    fake: FakeHttp,
    scheduler: Arc<Scheduler>,
    tasks: Arc<TaskStore>,
    db: dbtest::TestDb,
    roots: Vec<tempfile::TempDir>,
}

async fn env() -> Env {
    let db = dbtest::open_test_db().await;
    let feed: Feed = Arc::default();
    let fake = FakeHttp::start(responder(Arc::clone(&feed))).await;
    let catalog = Arc::new(crate::catalog::Store::new(db.db().clone()));
    let quality = QualityStore::new(db.db().clone());
    // "A 720p" sorts first by name, so it is the fallback profile.
    for (id, p) in [
        ("pa", profile("A 720p", &["webdl-720p"], 0, false)),
        ("hd", profile("HD", &["webdl-720p", "webdl-1080p"], 1, true)),
        (
            "nu",
            profile("No upgrades", &["webdl-720p", "webdl-1080p"], 1, false),
        ),
    ] {
        quality
            .create_profile(id, &p, Timestamp::now())
            .await
            .unwrap();
    }
    let acq = AcqStore::new(db.db().clone());
    acq.create_indexer(
        "i1",
        &indexer("Feed", &fake.url(), true),
        &Secret::new("k1"),
        Some(true),
        Timestamp::now(),
    )
    .await
    .unwrap();
    acq.create_client(
        "c1",
        &ClientSettings {
            name: "SAB".into(),
            kind: "sabnzbd".into(),
            host: "127.0.0.1".into(),
            port: fake.port,
            use_tls: false,
            url_base: String::new(),
            username: String::new(),
            category: "kownip".into(),
            priority: 1,
            enabled: true,
            remove_completed: true,
            remove_failed: true,
            watch_folder: String::new(),
            completed_folder: String::new(),
            on_demand: false,
            seed_ratio: None,
            seed_minutes: None,
            connections: None,
            verify: None,
            on_unhealthy: None,
            on_import_failure: None,
            redownload_failed: None,
            repair: None,
            tags: Vec::new(),
            fast_start: Default::default(),
        },
        &Secret::new("k"),
        Timestamp::now(),
    )
    .await
    .unwrap();
    let tasks = Arc::new(TaskStore::new(db.db().clone()));
    let scheduler = Arc::new(Scheduler::new(
        Arc::clone(&tasks),
        Options {
            procs: 2,
            ..Options::default()
        },
    ));
    let search = Arc::new(TitleSearch::from_db(
        db.db().clone(),
        crate::acquisition::poll::PollWaker::default(),
    ));
    let wanted = Arc::new(Wanted::new(Arc::clone(&search)));
    wanted::register(&scheduler, &wanted).unwrap();
    Env {
        catalog,
        search,
        wanted,
        acq,
        feed,
        fake,
        scheduler,
        tasks,
        db,
        roots: Vec::new(),
    }
}

fn quiet<T>(_: &T) {}
fn no_warn(m: String) {
    panic!("unexpected warning: {m}");
}

impl Env {
    fn list(&self, titles: &[&str]) {
        *self.feed.lock().unwrap() = titles.iter().map(|t| (t.to_string(), None)).collect();
    }

    fn list_dated(&self, titles: &[(&str, &str)]) {
        *self.feed.lock().unwrap() = titles
            .iter()
            .map(|(t, d)| (t.to_string(), Some(d.to_string())))
            .collect();
    }

    /// The searches the indexers saw (not caps, not grabs).
    fn searches(&self) -> Vec<Seen> {
        self.fake
            .seen()
            .into_iter()
            .filter(|s| s.path == "/api" && s.q("mode").is_empty() && s.q("t") != "caps")
            .collect()
    }

    fn grabs_sent(&self) -> usize {
        self.fake
            .seen()
            .into_iter()
            .filter(|s| s.path == "/api" && matches!(s.q("mode"), "addfile" | "addurl"))
            .count()
    }

    async fn exec(&self, sql: &str, args: &[&str]) {
        let mut q = self.db.db().query(sql);
        for a in args {
            q = q.bind(*a);
        }
        q.execute(self.db.db()).await.unwrap();
    }

    async fn library(&mut self, kind: &str, profile: &str) -> Library {
        let root = tempfile::tempdir().unwrap();
        let mut library = Library {
            name: kind.to_string(),
            kind: kind.to_string(),
            root_path: root.path().to_str().unwrap().to_string(),
            ..Library::default()
        };
        self.catalog.create_library(&mut library).await.unwrap();
        self.acq
            .set_library_profile(&library.id, profile)
            .await
            .unwrap();
        self.roots.push(root);
        library
    }

    /// A monitored film "The Movie" (2021, TMDB 603), out on digital since
    /// 2020.
    async fn movie(&self, library: &Library) -> Movie {
        let mut movie = Movie {
            library_id: library.id.clone(),
            title: "The Movie".into(),
            sort_title: "The Movie".into(),
            year: 2021,
            runtime_s: 7200,
            ..Movie::default()
        };
        self.catalog.create_movie(&mut movie).await.unwrap();
        self.exec(
            "INSERT INTO external_ids (owner_kind, owner_id, provider, external_id) VALUES (?, ?, ?, ?)",
            &[TITLE_MOVIE, &movie.id, "tmdb", "603"],
        )
        .await;
        self.db
            .db()
            .query(
                "UPDATE movies SET monitored = ?, digital_release_date = '2020-01-01' WHERE id = ?",
            )
            .bind(true)
            .bind(movie.id.as_str())
            .execute(self.db.db())
            .await
            .unwrap();
        movie
    }

    /// A monitored series "Show" (TVDB 81189) whose episodes `(season,
    /// number)` all aired and are monitored, by `"s.e"`.
    async fn series(
        &self,
        library: &Library,
        episodes: &[(i64, i64)],
    ) -> (Series, std::collections::BTreeMap<String, Episode>) {
        let mut series = Series {
            library_id: library.id.clone(),
            title: "Show".into(),
            sort_title: "Show".into(),
            year: 2020,
            ..Series::default()
        };
        self.catalog.create_series(&mut series).await.unwrap();
        self.exec(
            "INSERT INTO external_ids (owner_kind, owner_id, provider, external_id) VALUES (?, ?, ?, ?)",
            &[TITLE_SERIES, &series.id, "tvdb", "81189"],
        )
        .await;
        let mut seasons: std::collections::BTreeMap<i64, Season> = Default::default();
        let mut out = std::collections::BTreeMap::new();
        for (s, e) in episodes {
            if !seasons.contains_key(s) {
                let mut season = Season {
                    series_id: series.id.clone(),
                    number: *s,
                    ..Season::default()
                };
                self.catalog.create_season(&mut season).await.unwrap();
                seasons.insert(*s, season);
            }
            let mut episode = Episode {
                season_id: seasons[s].id.clone(),
                series_id: series.id.clone(),
                number: *e,
                absolute_number: (*s - 1) * 10 + *e,
                title: format!("E{e}"),
                air_date: "2020-01-01".into(),
                runtime_s: 1500,
                ..Episode::default()
            };
            self.catalog.save_episode(&mut episode).await.unwrap();
            out.insert(format!("{s}.{e}"), episode);
        }
        for table in ["series", "seasons", "episodes"] {
            let column = if table == "series" { "id" } else { "series_id" };
            self.db
                .db()
                .query(&format!(
                    "UPDATE {table} SET monitored = ? WHERE {column} = ?"
                ))
                .bind(true)
                .bind(series.id.as_str())
                .execute(self.db.db())
                .await
                .unwrap();
        }
        (series, out)
    }

    async fn file(&self, library: &Library, owner_kind: &str, owner_id: &str, rel: &str) {
        let mut file = VideoFile {
            owner_kind: owner_kind.to_string(),
            owner_id: owner_id.to_string(),
            library_id: library.id.clone(),
            rel_path: rel.to_string(),
            size: 100,
            mtime: Timestamp(1_000),
            version: "v1".to_string(),
            ..VideoFile::default()
        };
        self.catalog
            .save_video_file(&mut file, &mut [])
            .await
            .unwrap();
    }

    /// A file an import wrote at `rel` from the release `release`: the
    /// import mark, then the scan's save (which takes the mark).
    async fn imported_file(
        &self,
        library: &Library,
        owner_kind: &str,
        owner_id: &str,
        rel: &str,
        release: &str,
    ) {
        crate::catalog::file_quality::put_import_mark(
            self.db.db(),
            &library.id,
            rel,
            release,
            None,
            None,
        )
        .await
        .unwrap();
        self.file(library, owner_kind, owner_id, rel).await;
    }

    async fn searched_at(&self, table: &str, id: &str) -> Option<i64> {
        self.db
            .db()
            .query(&format!("SELECT searched_at FROM {table} WHERE id = ?"))
            .bind(id)
            .fetch_one(self.db.db())
            .await
            .unwrap()
            .get("searched_at")
            .unwrap()
    }

    async fn missing(&self) -> WantedResult {
        self.wanted.missing(&quiet, &no_warn).await.unwrap()
    }

    async fn cutoff(&self) -> WantedResult {
        self.wanted.cutoff(&quiet, &no_warn).await.unwrap()
    }

    async fn rss(&self) -> RssResult {
        self.wanted.rss(&quiet, &no_warn).await.unwrap()
    }

    /// Starts job `kind`, runs the scheduler until it ends, and returns the
    /// job's result.
    async fn run_job(&self, kind: &'static str) -> Value {
        let (job, promoted) = wanted::job(kind)
            .start_for(&self.scheduler, String::new())
            .await
            .unwrap();
        assert!(!promoted, "no job is active");
        assert_eq!(job.kind, kind);
        assert_eq!(job.key, kind);
        let token = tokio_util::sync::CancellationToken::new();
        let run = {
            let scheduler = Arc::clone(&self.scheduler);
            let token = token.clone();
            tokio::spawn(async move { scheduler.run(token).await })
        };
        let mut job = self.tasks.get_job(&job.id).await.unwrap();
        for _ in 0..400 {
            if matches!(job.state, JobState::Completed | JobState::Failed) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            job = self.tasks.get_job(&job.id).await.unwrap();
        }
        token.cancel();
        let _ = run.await;
        assert_eq!(job.state, JobState::Completed, "{}", job.error);
        serde_json::from_str(job.result.as_ref().unwrap().get()).unwrap()
    }
}

// --- film availability --------------------------------------------------------

fn day(text: &str) -> NaiveDate {
    NaiveDate::parse_from_str(text, "%Y-%m-%d").unwrap()
}

#[test]
fn announced_is_always_available() {
    let today = day("2025-06-01");
    assert!(available(
        Availability::Announced,
        &ReleaseDates::default(),
        today
    ));
    let future = ReleaseDates {
        in_cinemas: Some(day("2030-01-01")),
        ..ReleaseDates::default()
    };
    assert!(available(Availability::Announced, &future, today));
}

#[test]
fn in_cinemas_waits_for_the_theatrical_date() {
    let today = day("2025-06-01");
    let at = |d: &str| ReleaseDates {
        in_cinemas: Some(day(d)),
        ..ReleaseDates::default()
    };
    assert!(available(Availability::InCinemas, &at("2025-06-01"), today));
    assert!(available(Availability::InCinemas, &at("2025-01-01"), today));
    assert!(!available(
        Availability::InCinemas,
        &at("2025-06-02"),
        today
    ));
    assert!(!available(
        Availability::InCinemas,
        &ReleaseDates::default(),
        today
    ));
    // A digital date alone is not a theatrical date.
    let digital = ReleaseDates {
        digital: Some(day("2020-01-01")),
        ..ReleaseDates::default()
    };
    assert!(!available(Availability::InCinemas, &digital, today));
}

#[test]
fn released_waits_for_the_digital_or_physical_date() {
    let today = day("2025-06-01");
    let digital = ReleaseDates {
        in_cinemas: Some(day("2024-01-01")),
        digital: Some(day("2025-06-01")),
        physical: None,
    };
    assert!(available(Availability::Released, &digital, today));
    let physical = ReleaseDates {
        physical: Some(day("2025-05-01")),
        ..ReleaseDates::default()
    };
    assert!(available(Availability::Released, &physical, today));
    // The earlier of the two counts.
    let both = ReleaseDates {
        in_cinemas: None,
        digital: Some(day("2026-01-01")),
        physical: Some(day("2025-05-01")),
    };
    assert!(available(Availability::Released, &both, today));
    // A future home release wins over an old theatrical date.
    let later = ReleaseDates {
        in_cinemas: Some(day("2020-01-01")),
        digital: Some(day("2025-07-01")),
        physical: None,
    };
    assert!(!available(Availability::Released, &later, today));
    assert!(!available(
        Availability::Released,
        &ReleaseDates::default(),
        today
    ));
}

#[test]
fn released_falls_back_to_ninety_days_after_cinemas() {
    let today = day("2025-06-01");
    let cinemas = |d: &str| ReleaseDates {
        in_cinemas: Some(day(d)),
        ..ReleaseDates::default()
    };
    // 2025-03-03 + 90 days = 2025-06-01.
    assert!(available(
        Availability::Released,
        &cinemas("2025-03-03"),
        today
    ));
    assert!(!available(
        Availability::Released,
        &cinemas("2025-03-04"),
        today
    ));
    assert!(!available(
        Availability::Released,
        &cinemas("2025-05-01"),
        today
    ));
}

#[test]
fn availability_keys() {
    assert_eq!(Availability::from_key("announced"), Availability::Announced);
    assert_eq!(
        Availability::from_key("in_cinemas"),
        Availability::InCinemas
    );
    assert_eq!(Availability::from_key("released"), Availability::Released);
    assert_eq!(Availability::from_key(""), Availability::Released);
}

#[test]
fn names_normalize_for_matching() {
    assert_eq!(normalize("The Movie"), "movie");
    assert_eq!(normalize("Law & Order: SVU"), "lawandordersvu");
    assert_eq!(normalize("the.office"), "office");
    assert_eq!(normalize("The"), "the");
}

#[tokio::test]
async fn the_missing_search_honours_each_availability_mode() {
    let mut env = env().await;
    let films = env.library(KIND_MOVIES, "hd").await;
    let movie = env.movie(&films).await;
    // Nothing to grab, so no open grab holds the film between the runs.
    env.list(&[]);
    let today = chrono::Utc::now().date_naive();
    let ago = |days: i64| (today - chrono::Duration::days(days)).to_string();
    let ahead = |days: i64| (today + chrono::Duration::days(days)).to_string();
    let set = |minimum: &str, cinemas: Option<String>, digital: Option<String>| {
        let db = env.db.db().clone();
        let id = movie.id.clone();
        let minimum = minimum.to_string();
        async move {
            db.query(
                "UPDATE movies SET minimum_availability = ?, in_cinemas_date = ?, \
                 digital_release_date = ?, physical_release_date = NULL, release_date = NULL, \
                 searched_at = NULL WHERE id = ?",
            )
            .bind(minimum)
            .bind(cinemas)
            .bind(digital)
            .bind(id)
            .execute(&db)
            .await
            .unwrap();
        }
    };

    // released, in cinemas 30 days ago, no home release: not yet.
    set("released", Some(ago(30)), None).await;
    assert_eq!(env.missing().await.wanted, 0);
    // released, in cinemas 120 days ago: the +90 days fallback.
    set("released", Some(ago(120)), None).await;
    assert_eq!(env.missing().await.wanted, 1);
    // released, digital tomorrow: not yet, whatever the cinemas date.
    set("released", Some(ago(120)), Some(ahead(1))).await;
    assert_eq!(env.missing().await.wanted, 0);
    // in_cinemas: from the theatrical date.
    set("in_cinemas", Some(ahead(5)), None).await;
    assert_eq!(env.missing().await.wanted, 0);
    set("in_cinemas", Some(ago(1)), None).await;
    assert_eq!(env.missing().await.wanted, 1);
    // announced: always.
    set("announced", None, None).await;
    let result = env.missing().await;
    assert_eq!(result.wanted, 1);
    assert_eq!(result.nothing_found, 1);
    // One search per run that found the film wanted.
    assert_eq!(env.searches().len(), 3);
}

// --- wanted-missing -------------------------------------------------------------

#[tokio::test]
async fn the_missing_job_searches_and_grabs_missing_items() {
    let mut env = env().await;
    let films = env.library(KIND_MOVIES, "hd").await;
    let shows = env.library(KIND_SHOWS, "hd").await;
    let movie = env.movie(&films).await;
    let (_, eps) = env.series(&shows, &[(1, 1), (1, 2)]).await;
    // 1.2 has a file: not missing.
    env.file(
        &shows,
        OWNER_EPISODE,
        &eps["1.2"].id,
        "Show/Season 01/Show.S01E02.720p.WEB-DL.H.264-OLD.mkv",
    )
    .await;
    env.list(&[
        "The.Movie.2021.1080p.WEB-DL.H.264-GRP",
        "Show.S01E01.720p.WEB-DL.H.264-GRP",
    ]);
    let result = env.run_job(wanted::JOB_MISSING).await;
    assert_eq!(result["titles"], 2, "{result}");
    assert_eq!(result["wanted"], 2, "{result}");
    assert_eq!(result["searched"], 2);
    assert_eq!(result["grabbed"], 2, "{result}");
    assert_eq!(result["nothing_found"], 0);
    assert_eq!(result["grabs"].as_array().unwrap().len(), 2);
    assert_eq!(env.searches().len(), 2);
    assert_eq!(env.grabs_sent(), 2);
    assert!(env.searched_at("movies", &movie.id).await.is_some());
    assert!(env.searched_at("episodes", &eps["1.1"].id).await.is_some());
    assert!(env.searched_at("episodes", &eps["1.2"].id).await.is_none());

    // The next run skips both: searched within 24 hours and an open grab.
    let again = env.missing().await;
    assert_eq!(again.wanted, 0);
    assert_eq!(again.skipped_recent, 2);
    assert_eq!(env.searches().len(), 2);
}

#[tokio::test]
async fn an_item_searched_within_a_day_is_skipped() {
    let mut env = env().await;
    let shows = env.library(KIND_SHOWS, "hd").await;
    let (_, eps) = env.series(&shows, &[(1, 1), (1, 2)]).await;
    let recent = Timestamp::now()
        .sub(crate::timestamp::Duration(2 * HOUR.0))
        .0;
    let old = Timestamp::now()
        .sub(crate::timestamp::Duration(25 * HOUR.0))
        .0;
    for (id, at) in [(&eps["1.1"].id, recent), (&eps["1.2"].id, old)] {
        env.db
            .db()
            .query("UPDATE episodes SET searched_at = ? WHERE id = ?")
            .bind(at)
            .bind(id.as_str())
            .execute(env.db.db())
            .await
            .unwrap();
    }
    env.list(&[]);
    let result = env.missing().await;
    assert_eq!(result.skipped_recent, 1);
    assert_eq!(result.wanted, 1);
    assert_eq!(result.nothing_found, 1);
    let searches = env.searches();
    assert_eq!(searches.len(), 1);
    assert_eq!(searches[0].q("ep"), "2");
}

#[tokio::test]
async fn an_unmonitored_season_or_series_is_not_searched() {
    let mut env = env().await;
    let shows = env.library(KIND_SHOWS, "hd").await;
    let (series, _) = env.series(&shows, &[(1, 1), (2, 1)]).await;
    env.list(&[]);
    // Season 1 off: only season 2 is searched.
    env.exec(
        "UPDATE seasons SET monitored = FALSE WHERE series_id = ? AND number = 1",
        &[&series.id],
    )
    .await;
    let result = env.missing().await;
    assert_eq!(result.wanted, 1);
    let searches = env.searches();
    assert_eq!(searches.len(), 1);
    assert_eq!(searches[0].q("season"), "2");

    // The series off: nothing, even with the episodes monitored.
    env.exec("UPDATE episodes SET searched_at = NULL", &[])
        .await;
    env.exec(
        "UPDATE series SET monitored = FALSE WHERE id = ?",
        &[&series.id],
    )
    .await;
    let result = env.missing().await;
    assert_eq!(result.titles, 0);
    assert_eq!(result.wanted, 0);
    assert_eq!(env.searches().len(), 1);
}

#[tokio::test]
async fn an_unaired_or_unmonitored_episode_is_not_searched() {
    let mut env = env().await;
    let shows = env.library(KIND_SHOWS, "hd").await;
    let (_, eps) = env.series(&shows, &[(1, 1), (1, 2)]).await;
    env.exec(
        "UPDATE episodes SET air_date = '2999-01-01' WHERE id = ?",
        &[&eps["1.1"].id],
    )
    .await;
    env.exec(
        "UPDATE episodes SET monitored = FALSE WHERE id = ?",
        &[&eps["1.2"].id],
    )
    .await;
    env.list(&[]);
    let result = env.missing().await;
    assert_eq!(result.wanted, 0);
    assert!(env.searches().is_empty());
}

#[tokio::test]
async fn a_season_with_three_missing_episodes_is_searched_as_a_pack_first() {
    let mut env = env().await;
    let shows = env.library(KIND_SHOWS, "hd").await;
    let (_, eps) = env.series(&shows, &[(1, 1), (1, 2), (1, 3), (2, 1)]).await;
    env.list(&[
        "Show.S01.1080p.WEB-DL.H.264-PACK",
        "Show.S01E01.1080p.WEB-DL.H.264-ONE",
        "Show.S02E01.1080p.WEB-DL.H.264-TWO",
    ]);
    let result = env.missing().await;
    assert_eq!(result.wanted, 4);
    assert_eq!(result.searched, 4);
    assert_eq!(result.grabbed, 4);
    // One pack search for season 1, one episode search for season 2.
    let searches = env.searches();
    assert_eq!(searches.len(), 2, "{searches:?}");
    assert_eq!(searches[0].q("season"), "1");
    assert_eq!(searches[0].q("ep"), "");
    assert_eq!(searches[1].q("season"), "2");
    assert_eq!(searches[1].q("ep"), "1");
    assert_eq!(result.grabs.len(), 2);
    assert_eq!(result.grabs[0].kind, "season");
    assert_eq!(
        result.grabs[0].release_title,
        "Show.S01.1080p.WEB-DL.H.264-PACK"
    );
    assert_eq!(result.grabs[0].episode_ids.len(), 3);
    assert_eq!(result.grabs[1].kind, "episode");
    for key in ["1.1", "1.2", "1.3", "2.1"] {
        assert!(env.searched_at("episodes", &eps[key].id).await.is_some());
    }
}

#[tokio::test]
async fn an_item_with_an_open_grab_is_skipped() {
    let mut env = env().await;
    let films = env.library(KIND_MOVIES, "hd").await;
    env.movie(&films).await;
    env.list(&["The.Movie.2021.1080p.WEB-DL.H.264-GRP"]);
    assert_eq!(env.missing().await.grabbed, 1);
    env.exec("UPDATE movies SET searched_at = NULL", &[]).await;
    let result = env.missing().await;
    assert_eq!(result.skipped_in_flight, 1);
    assert_eq!(result.wanted, 0);
    assert_eq!(env.grabs_sent(), 1);
}

#[tokio::test]
async fn an_item_whose_import_failed_is_skipped() {
    let mut env = env().await;
    let films = env.library(KIND_MOVIES, "hd").await;
    env.movie(&films).await;
    env.list(&["The.Movie.2021.1080p.WEB-DL.H.264-GRP"]);
    assert_eq!(env.missing().await.grabbed, 1);
    env.exec("UPDATE grabs SET state = 'import_failed'", &[])
        .await;
    env.exec("UPDATE movies SET searched_at = NULL", &[]).await;
    let result = env.missing().await;
    assert_eq!(result.skipped_in_flight, 1);
    assert_eq!(result.wanted, 0);
    assert_eq!(env.grabs_sent(), 1, "it waits for an administrator");
}

/// A film grabbed by the wanted job (no request), then failed: the grab id
/// and the two releases the indexer lists.
async fn failed_grab(env: &mut Env) -> String {
    let films = env.library(KIND_MOVIES, "hd").await;
    env.movie(&films).await;
    env.list(&[
        "The.Movie.2021.1080p.WEB-DL.H.264-BEST",
        "The.Movie.2021.720p.WEB-DL.H.264-NEXT",
    ]);
    assert_eq!(env.missing().await.grabbed, 1);
    let grabs = super::grab::GrabStore::new(env.db.db().clone());
    let grab = grabs.active().await.unwrap().remove(0);
    assert_eq!(grab.release_title, "The.Movie.2021.1080p.WEB-DL.H.264-BEST");
    super::blocklist::Blocklist::new(env.db.db().clone())
        .add(
            &grab.release_title,
            None,
            grab.protocol,
            grab.indexer_id.as_deref(),
            Some(&grab.id),
            "CRC failed",
            Timestamp::now(),
        )
        .await
        .unwrap();
    grabs
        .set_state(&grab.id, "failed", Some("CRC failed"), Timestamp::now())
        .await
        .unwrap();
    grab.id
}

fn redownload(env: &Env) -> super::redownload::Redownload {
    super::redownload::Redownload::new(
        env.db.db().clone(),
        super::requests::RequestStore::new(env.db.db().clone()),
        Arc::clone(&env.search),
        crate::platform::background::Background::new(),
    )
}

#[tokio::test]
async fn a_failed_grab_without_a_request_is_searched_again() {
    use super::poll::GrabEvents;
    let mut env = env().await;
    let id = failed_grab(&mut env).await;
    redownload(&env)
        .failed(&id, "CRC failed", true, false)
        .await;
    let mut waited = 0;
    while env.grabs_sent() < 2 && waited < 100 {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        waited += 1;
    }
    assert_eq!(env.grabs_sent(), 2, "the next release is grabbed");
    let grabs = super::grab::GrabStore::new(env.db.db().clone());
    let next = grabs.active().await.unwrap();
    assert_eq!(next.len(), 1);
    assert_eq!(
        next[0].release_title,
        "The.Movie.2021.720p.WEB-DL.H.264-NEXT"
    );
}

/// CT1: a search again that finds the release an active grab is already
/// downloading logs that at info, not as a failed search.
#[tokio::test]
async fn a_research_that_finds_the_release_already_coming_says_so_at_info() {
    #[derive(Clone, Default)]
    struct Log(Arc<std::sync::Mutex<Vec<u8>>>);
    impl std::io::Write for Log {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().expect("log").extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Log {
        type Writer = Log;
        fn make_writer(&'a self) -> Log {
            self.clone()
        }
    }

    let mut env = env().await;
    let shows = env.library(KIND_SHOWS, "hd").await;
    env.series(&shows, &[(1, 1)]).await;
    env.list(&["Show.S01E01.1080p.WEB-DL.H.264-BEST"]);
    assert_eq!(env.missing().await.grabbed, 1);
    let grabs = super::grab::GrabStore::new(env.db.db().clone());
    let active = grabs.active().await.unwrap().remove(0);
    // An earlier grab of the same episode, of another release, failed.
    env.exec(
        "INSERT INTO grabs (id, client_id, client_name, client_item_id, protocol, indexer_id, \
         release_title, guid, target, state, created_at, updated_at) \
         SELECT 'old', client_id, client_name, 'old-item', protocol, indexer_id, \
         'Show.S01E01.720p.WEB-DL.H.264-OLD', 'old-guid', target, 'failed', created_at, updated_at \
         FROM grabs WHERE id = ?",
        &[&active.id],
    )
    .await;

    let log = Log::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(log.clone())
        .with_ansi(false)
        .with_max_level(tracing::Level::INFO)
        .finish();
    let guard = crate::platform::testlog::capture(subscriber);
    redownload(&env).research("old").await;
    drop(guard);
    let text = String::from_utf8(log.0.lock().expect("log").clone()).expect("utf-8");
    let line = text
        .lines()
        .find(|l| l.contains("redownload: a release is already on its way"))
        .unwrap_or_else(|| panic!("no info line in {text}"));
    assert!(line.contains("INFO"), "{line}");
    assert!(line.contains(&active.id), "names the active grab: {line}");
    assert!(!text.contains("the search failed"), "{text}");
    assert_eq!(grabs.active().await.unwrap().len(), 1, "no second grab");
}

/// The search again runs on the app's background work: shutdown waits for
/// it (or stops it), and the grab's mark ends with it.
#[tokio::test]
async fn a_search_again_is_tracked_background_work() {
    use super::poll::GrabEvents;
    let mut env = env().await;
    let id = failed_grab(&mut env).await;
    let background = crate::platform::background::Background::new();
    let r = super::redownload::Redownload::new(
        env.db.db().clone(),
        super::requests::RequestStore::new(env.db.db().clone()),
        Arc::clone(&env.search),
        background.clone(),
    );
    r.failed(&id, "CRC failed", true, false).await;
    assert!(super::redownload::is_researching(&id));
    assert_eq!(
        background.close(std::time::Duration::from_secs(30)).await,
        Vec::<String>::new(),
        "shutdown waits for the search"
    );
    assert!(!super::redownload::is_researching(&id));
}

#[tokio::test]
async fn a_failed_grab_is_marked_while_it_is_searched_again() {
    use super::poll::GrabEvents;
    use super::redownload::{is_researching, researching};
    let mut env = env().await;
    let id = failed_grab(&mut env).await;
    assert!(!is_researching(&id));
    redownload(&env)
        .failed(&id, "CRC failed", true, false)
        .await;
    assert!(is_researching(&id), "marked once the failure is reported");
    assert!(researching().contains(&id));
    let mut waited = 0;
    while is_researching(&id) && waited < 100 {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        waited += 1;
    }
    assert!(!is_researching(&id), "the mark ends with the search");
    assert!(!researching().contains(&id));
    assert_eq!(env.grabs_sent(), 2, "the search ran to its grab");
}

#[tokio::test]
async fn a_failed_grab_not_searched_again_is_not_marked() {
    use super::poll::GrabEvents;
    let mut env = env().await;
    let id = failed_grab(&mut env).await;
    let r = redownload(&env);
    r.failed(&id, "CRC failed", false, false).await;
    assert!(
        !super::redownload::is_researching(&id),
        "the client says no"
    );
    r.failed(&id, "providers down", true, true).await;
    assert!(
        !super::redownload::is_researching(&id),
        "a transient failure"
    );
}

#[tokio::test]
async fn a_failed_grab_is_not_searched_when_the_client_says_no() {
    use super::poll::GrabEvents;
    let mut env = env().await;
    let id = failed_grab(&mut env).await;
    redownload(&env)
        .failed(&id, "CRC failed", false, false)
        .await;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert_eq!(env.grabs_sent(), 1);
}

#[tokio::test]
async fn a_grab_a_request_holds_is_left_to_the_request() {
    let mut env = env().await;
    let id = failed_grab(&mut env).await;
    let store = super::requests::RequestStore::new(env.db.db().clone());
    store
        .insert(&super::requests::RequestRecord {
            id: "r1".into(),
            user_id: "u1".into(),
            metadata_id: "t1".into(),
            kind: "movie".into(),
            library_id: "lm".into(),
            profile_id: "hd".into(),
            season: None,
            episodes: Vec::new(),
            state: "grabbed".into(),
            reason: None,
            grab_id: Some(id.clone()),
            approved_by: None,
            searched_at: None,
            created_at: Timestamp(1_700_000_000_000),
            updated_at: Timestamp(1_700_000_000_000),
            options: Default::default(),
            job_id: None,
            retry_at: None,
            retry_count: 0,
        })
        .await
        .unwrap();
    redownload(&env).research(&id).await;
    assert_eq!(env.grabs_sent(), 1, "Requests searches, not Redownload");
}

#[tokio::test]
async fn a_removed_and_blocked_grab_is_searched_again_but_a_plain_removal_is_not() {
    use super::poll::GrabEvents;
    let mut env = env().await;
    let id = failed_grab(&mut env).await;
    redownload(&env).removed(&id, false).await;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert_eq!(env.grabs_sent(), 1, "not blocked: nothing");
    redownload(&env).removed(&id, true).await;
    let mut waited = 0;
    while env.grabs_sent() < 2 && waited < 100 {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        waited += 1;
    }
    assert_eq!(env.grabs_sent(), 2);
}

#[tokio::test]
async fn a_failing_indexer_in_back_off_is_not_asked() {
    let mut env = env().await;
    let films = env.library(KIND_MOVIES, "hd").await;
    env.movie(&films).await;
    env.list(&["The.Movie.2021.1080p.WEB-DL.H.264-GRP"]);
    let until = Timestamp::now().add(crate::timestamp::Duration(HOUR.0)).0;
    env.db
        .db()
        .query(
            "INSERT INTO indexer_status (indexer_id, failures, paused_until, pause_reason) \
             VALUES ('i1', 3, ?, 'failing')",
        )
        .bind(until)
        .execute(env.db.db())
        .await
        .unwrap();
    let result = env.missing().await;
    assert_eq!(result.wanted, 1);
    assert_eq!(result.nothing_found, 1);
    assert!(env.searches().is_empty());
    assert_eq!(env.grabs_sent(), 0);

    // The RSS sync skips it too.
    let rss = env.rss().await;
    assert_eq!(rss.indexers[0].outcome, "skipped");
    assert!(env.searches().is_empty());
}

#[tokio::test]
async fn an_indexer_the_title_tags_exclude_is_not_asked() {
    let mut env = env().await;
    let films = env.library(KIND_MOVIES, "hd").await;
    let movie = env.movie(&films).await;
    let mut settings = indexer("Feed", &env.fake.url(), true);
    settings.tags = vec!["4k".into()];
    env.acq
        .update_indexer("i1", &settings, None, Some(true), Timestamp::now())
        .await
        .unwrap();
    env.list(&["The.Movie.2021.1080p.WEB-DL.H.264-GRP"]);
    // The film has no tags: a tagged indexer is not for it.
    let result = env.missing().await;
    assert_eq!(result.nothing_found, 1);
    assert!(env.searches().is_empty());

    // Sharing the tag lets it in.
    env.exec(
        "INSERT INTO title_tags (title_kind, title_id, tag, added_at) VALUES (?, ?, '4k', 0)",
        &[TITLE_MOVIE, &movie.id],
    )
    .await;
    env.exec("UPDATE movies SET searched_at = NULL", &[]).await;
    let result = env.missing().await;
    assert_eq!(result.grabbed, 1);
    assert_eq!(env.searches().len(), 1);
}

// --- wanted-cutoff --------------------------------------------------------------

#[tokio::test]
async fn the_cutoff_job_searches_items_below_the_cutoff_and_grabs_upgrades() {
    let mut env = env().await;
    let films = env.library(KIND_MOVIES, "hd").await;
    let movie = env.movie(&films).await;
    env.file(
        &films,
        OWNER_MOVIE,
        &movie.id,
        "The Movie (2021)/The.Movie.2021.720p.WEB-DL.H.264-OLD.mkv",
    )
    .await;
    env.list(&["The.Movie.2021.1080p.WEB-DL.H.264-GRP"]);
    // The missing job leaves a film with a file alone.
    assert_eq!(env.missing().await.wanted, 0);
    let result = env.run_job(wanted::JOB_CUTOFF).await;
    assert_eq!(result["wanted"], 1, "{result}");
    assert_eq!(result["grabbed"], 1);
    assert_eq!(
        result["grabs"][0]["release_title"],
        "The.Movie.2021.1080p.WEB-DL.H.264-GRP"
    );
    assert_eq!(env.grabs_sent(), 1);
}

#[tokio::test]
async fn the_cutoff_job_grabs_no_release_that_is_not_an_upgrade() {
    let mut env = env().await;
    let films = env.library(KIND_MOVIES, "hd").await;
    let movie = env.movie(&films).await;
    env.file(
        &films,
        OWNER_MOVIE,
        &movie.id,
        "The Movie (2021)/The.Movie.2021.720p.WEB-DL.H.264-OLD.mkv",
    )
    .await;
    env.list(&["The.Movie.2021.720p.WEB-DL.H.264-SAME"]);
    let result = env.cutoff().await;
    assert_eq!(result.wanted, 1);
    assert_eq!(result.nothing_found, 1);
    assert_eq!(env.searches().len(), 1);
    assert_eq!(env.grabs_sent(), 0);
}

#[tokio::test]
async fn the_cutoff_job_skips_profiles_without_upgrades_and_met_cutoffs() {
    let mut env = env().await;
    let no_upgrades = env.library(KIND_MOVIES, "nu").await;
    let movie = env.movie(&no_upgrades).await;
    env.file(
        &no_upgrades,
        OWNER_MOVIE,
        &movie.id,
        "The Movie (2021)/The.Movie.2021.720p.WEB-DL.H.264-OLD.mkv",
    )
    .await;
    let shows = env.library(KIND_SHOWS, "hd").await;
    let (_, eps) = env.series(&shows, &[(1, 1)]).await;
    env.file(
        &shows,
        OWNER_EPISODE,
        &eps["1.1"].id,
        "Show/Season 01/Show.S01E01.1080p.WEB-DL.H.264-TOP.mkv",
    )
    .await;
    env.list(&["The.Movie.2021.1080p.WEB-DL.H.264-GRP"]);
    let result = env.cutoff().await;
    assert_eq!(result.wanted, 0);
    assert!(env.searches().is_empty());
}

// --- rss-sync ------------------------------------------------------------------

#[tokio::test]
async fn the_rss_job_grabs_a_matched_item_and_skips_it_on_the_next_run() {
    let mut env = env().await;
    let films = env.library(KIND_MOVIES, "hd").await;
    let shows = env.library(KIND_SHOWS, "hd").await;
    env.movie(&films).await;
    let (_, eps) = env.series(&shows, &[(1, 1), (1, 2)]).await;
    env.list_dated(&[
        (
            "The.Movie.2021.1080p.WEB-DL.H.264-GRP",
            "Tue, 14 Nov 2023 22:13:20 +0000",
        ),
        (
            "Show.S01E02.1080p.WEB-DL.H.264-GRP",
            "Tue, 14 Nov 2023 22:10:00 +0000",
        ),
        (
            "Other.Show.S01E01.1080p.WEB-DL.H.264-GRP",
            "Tue, 14 Nov 2023 22:00:00 +0000",
        ),
    ]);
    let result = env.run_job(wanted::JOB_RSS).await;
    assert_eq!(result["indexers"][0]["outcome"], "read", "{result}");
    assert_eq!(result["items"], 3);
    assert_eq!(result["new_items"], 3);
    assert_eq!(result["unmatched"], 1);
    assert_eq!(result["matched"], 2);
    assert_eq!(result["grabbed"], 2);
    let grabs = result["grabs"].as_array().unwrap();
    assert_eq!(grabs.len(), 2);
    let kind = |k: &str| grabs.iter().find(|g| g["kind"] == k).expect(k);
    assert_eq!(
        kind("movie")["release_title"],
        "The.Movie.2021.1080p.WEB-DL.H.264-GRP"
    );
    assert_eq!(kind("episode")["episode_ids"], json!([eps["1.2"].id]));
    assert_eq!(env.grabs_sent(), 2);
    // A feed read: one request with no query.
    let searches = env.searches();
    assert_eq!(searches.len(), 1);
    assert_eq!(searches[0].q("t"), "search");
    assert_eq!(searches[0].q("q"), "");

    // The next sync reads the feed again and skips what it read.
    env.list_dated(&[
        (
            "The.Movie.2021.1080p.WEB-DL.H.264-GRP",
            "Tue, 14 Nov 2023 22:13:20 +0000",
        ),
        (
            "Show.S01E02.1080p.WEB-DL.H.264-GRP",
            "Tue, 14 Nov 2023 22:10:00 +0000",
        ),
        (
            "Other.Show.S01E01.1080p.WEB-DL.H.264-GRP",
            "Tue, 14 Nov 2023 22:00:00 +0000",
        ),
    ]);
    let again = env.rss().await;
    assert_eq!(again.items, 3);
    assert_eq!(again.new_items, 0);
    assert_eq!(again.skipped_read, 3);
    assert_eq!(again.matched, 0);
    assert_eq!(env.grabs_sent(), 2);
}

#[tokio::test]
async fn the_rss_job_does_not_read_an_indexer_with_rss_off() {
    let mut env = env().await;
    let films = env.library(KIND_MOVIES, "hd").await;
    env.movie(&films).await;
    env.acq
        .update_indexer(
            "i1",
            &indexer("Feed", &env.fake.url(), false),
            None,
            Some(true),
            Timestamp::now(),
        )
        .await
        .unwrap();
    env.acq
        .create_indexer(
            "i2",
            &indexer("Second", &env.fake.url(), true),
            &Secret::new("k2"),
            Some(true),
            Timestamp::now(),
        )
        .await
        .unwrap();
    env.list_dated(&[(
        "The.Movie.2021.1080p.WEB-DL.H.264-GRP",
        "Tue, 14 Nov 2023 22:13:20 +0000",
    )]);
    let result = env.rss().await;
    assert_eq!(result.indexers.len(), 1);
    assert_eq!(result.indexers[0].indexer_id, "i2");
    assert_eq!(result.grabbed, 1);
    let searches = env.searches();
    assert_eq!(searches.len(), 1);
    assert_eq!(searches[0].q("apikey"), "k2");
}

#[tokio::test]
async fn the_rss_job_grabs_a_season_pack_only_when_the_whole_season_is_wanted() {
    let mut env = env().await;
    let shows = env.library(KIND_SHOWS, "hd").await;
    let (_, eps) = env.series(&shows, &[(1, 1), (1, 2), (2, 1), (2, 2)]).await;
    // Season 2 has a file at the cutoff: its pack is not wanted.
    env.file(
        &shows,
        OWNER_EPISODE,
        &eps["2.1"].id,
        "Show/Season 02/Show.S02E01.1080p.WEB-DL.H.264-TOP.mkv",
    )
    .await;
    env.list_dated(&[
        (
            "Show.S01.1080p.WEB-DL.H.264-PACK",
            "Tue, 14 Nov 2023 22:13:20 +0000",
        ),
        (
            "Show.S01E01.1080p.WEB-DL.H.264-ONE",
            "Tue, 14 Nov 2023 22:13:00 +0000",
        ),
        (
            "Show.S02.1080p.WEB-DL.H.264-PACK",
            "Tue, 14 Nov 2023 22:12:00 +0000",
        ),
    ]);
    let result = env.rss().await;
    assert_eq!(result.not_wanted, 1, "{result:?}");
    assert_eq!(result.matched, 2);
    // The pack goes first; the single episode it covers is then in flight.
    assert_eq!(result.grabbed, 1);
    assert_eq!(result.skipped_in_flight, 1);
    assert_eq!(result.grabs[0].kind, "season");
    assert_eq!(result.grabs[0].season, Some(1));
    assert_eq!(env.grabs_sent(), 1);
}

#[tokio::test]
async fn the_rss_job_respects_title_tags() {
    let mut env = env().await;
    let films = env.library(KIND_MOVIES, "hd").await;
    env.movie(&films).await;
    let mut settings = indexer("Feed", &env.fake.url(), true);
    settings.tags = vec!["4k".into()];
    env.acq
        .update_indexer("i1", &settings, None, Some(true), Timestamp::now())
        .await
        .unwrap();
    env.list_dated(&[(
        "The.Movie.2021.1080p.WEB-DL.H.264-GRP",
        "Tue, 14 Nov 2023 22:13:20 +0000",
    )]);
    let result = env.rss().await;
    assert_eq!(result.new_items, 1);
    assert_eq!(result.not_wanted, 1);
    assert_eq!(result.grabbed, 0);
    assert_eq!(env.grabs_sent(), 0);
}

#[tokio::test]
async fn a_job_already_active_is_not_started_again() {
    let mut env = env().await;
    let films = env.library(KIND_MOVIES, "hd").await;
    env.movie(&films).await;
    let first = wanted::start(&env.scheduler, wanted::JOB_MISSING)
        .await
        .unwrap();
    assert!(matches!(first, wanted::Start::Started(_)), "{first:?}");
    let second = wanted::start(&env.scheduler, wanted::JOB_MISSING)
        .await
        .unwrap();
    assert!(matches!(second, wanted::Start::Running), "{second:?}");
}

// --- a held file (D19) ------------------------------------------------------

/// The group `GRP` scores 100; profile `fm` (720p and 1080p WEB-DL, cutoff
/// 1080p, upgrades on) stops at a format score of `format_cutoff`.
async fn group_scored_profile(env: &Env, id: &str, format_cutoff: i32) {
    let quality = QualityStore::new(env.db.db().clone());
    if quality.list_formats().await.unwrap().is_empty() {
        let format: crate::release::CustomFormat = serde_json::from_value(json!({
            "name": "Good group",
            "conditions": [{"type": "group", "pattern": "GRP"}],
        }))
        .unwrap();
        quality
            .create_format("grp", &format, Timestamp::now())
            .await
            .unwrap();
    }
    let profile: Profile = serde_json::from_value(json!({
        "name": format!("Formats {id}"),
        "items": [
            {"qualities": ["webdl-720p"], "allowed": true},
            {"qualities": ["webdl-1080p"], "allowed": true},
        ],
        "cutoff": 1,
        "upgrade_allowed": true,
        "formats": {"min": 0, "cutoff": format_cutoff, "min_upgrade": 1},
        "scores": [{"format": "grp", "score": 100}],
    }))
    .unwrap();
    quality
        .create_profile(id, &profile, Timestamp::now())
        .await
        .unwrap();
}

const SAME: &str = "The.Movie.2021.1080p.WEB-DL.H.264-GRP";

/// The manual search of film `id`: every release is refused, the one the
/// file came from as not an upgrade.
async fn assert_manual_search_refuses_all(env: &Env, id: &str) {
    use crate::release::{Reason, RejectionCode};
    let input = env.search.movie_input(id).await.unwrap();
    assert!(input.held.is_some(), "the held file reaches the search");
    let outcome = env.search.searcher().search(&input).await.unwrap();
    assert!(!outcome.found.is_empty());
    for found in &outcome.found {
        assert!(
            !found.decision.accepted(),
            "{} was accepted",
            found.item.title
        );
    }
    let same = outcome
        .found
        .iter()
        .find(|f| f.item.title == SAME)
        .expect("the same release is listed");
    assert_eq!(same.decision.upgrade, Some(Reason::FormatScoreNotHigher));
    assert!(same
        .decision
        .rejections
        .iter()
        .any(|r| r.code == RejectionCode::Upgrade(Reason::FormatScoreNotHigher)));
}

/// A film whose file (a stream marker or a renamed video file) meets the
/// quality and format cutoffs is wanted by no job, its title search grabs
/// nothing, and a manual search refuses every release. The file name lost
/// the group, so the release the file came from must give its score.
#[tokio::test]
async fn a_held_file_at_the_cutoff_is_not_wanted_and_grabs_nothing() {
    for rel in [
        "The Movie (2021)/The Movie (2021) WEBDL-1080p.kownip-stream",
        "The Movie (2021)/The Movie (2021) WEBDL-1080p.mkv",
    ] {
        let mut env = env().await;
        group_scored_profile(&env, "fm", 100).await;
        let films = env.library(KIND_MOVIES, "fm").await;
        let movie = env.movie(&films).await;
        env.imported_file(&films, OWNER_MOVIE, &movie.id, rel, SAME)
            .await;
        env.list(&[SAME, "The.Movie.2021.1080p.WEB-DL.H.264-OTHER"]);

        assert_eq!(env.missing().await.wanted, 0, "{rel}");
        assert_eq!(env.cutoff().await.wanted, 0, "{rel}");
        assert_eq!(env.rss().await.grabbed, 0, "{rel}");
        assert_eq!(env.grabs_sent(), 0, "{rel}");

        let result = env
            .search
            .search_title(super::titles::TitleKind::Movie, &movie.id, &quiet)
            .await
            .unwrap();
        assert_eq!(result.wanted, 1, "a film is searched by hand: {rel}");
        assert_eq!(result.grabbed, 0, "{rel}");
        assert_eq!(result.nothing_found, 1, "{rel}");
        assert_eq!(env.grabs_sent(), 0, "{rel}");

        assert_manual_search_refuses_all(&env, &movie.id).await;
    }
}

/// The live case: the format cutoff is out of reach, so the file is below
/// the cutoff and the cutoff job searches it, but the release the file came
/// from is never an upgrade over it.
#[tokio::test]
async fn the_release_a_held_file_came_from_is_never_an_upgrade() {
    let mut env = env().await;
    group_scored_profile(&env, "fx", 10_000).await;
    let films = env.library(KIND_MOVIES, "fx").await;
    let movie = env.movie(&films).await;
    env.imported_file(
        &films,
        OWNER_MOVIE,
        &movie.id,
        "The Movie (2021)/The Movie (2021) WEBDL-1080p.kownip-stream",
        SAME,
    )
    .await;
    env.list(&[SAME]);
    assert_eq!(env.missing().await.wanted, 0);
    let result = env.cutoff().await;
    assert_eq!(result.wanted, 1);
    assert_eq!(result.grabbed, 0);
    assert_eq!(result.nothing_found, 1);
    let result = env
        .search
        .search_title(super::titles::TitleKind::Movie, &movie.id, &quiet)
        .await
        .unwrap();
    assert_eq!(result.grabbed, 0);
    assert_eq!(env.grabs_sent(), 0);
    assert_manual_search_refuses_all(&env, &movie.id).await;
}

/// A stream marker below the cutoff, upgrades on: only the cutoff job
/// searches it, and it grabs the better quality.
#[tokio::test]
async fn a_held_file_below_the_cutoff_is_searched_only_by_the_cutoff_job() {
    let mut env = env().await;
    group_scored_profile(&env, "fm", 100).await;
    let films = env.library(KIND_MOVIES, "fm").await;
    let movie = env.movie(&films).await;
    env.imported_file(
        &films,
        OWNER_MOVIE,
        &movie.id,
        "The Movie (2021)/The Movie (2021) WEBDL-720p.kownip-stream",
        "The.Movie.2021.720p.WEB-DL.H.264-GRP",
    )
    .await;
    env.list(&[SAME]);
    assert_eq!(env.missing().await.wanted, 0);
    assert!(env.searches().is_empty());
    let result = env.cutoff().await;
    assert_eq!(result.wanted, 1);
    assert_eq!(result.grabbed, 1);
    assert_eq!(env.grabs_sent(), 1);
}

// --- requests ------------------------------------------------------------------

use super::grab::{GrabRecord, GrabStore};
use super::poll::GrabEvents;
use super::requests::{RequestRecord, RequestStore, Requests};

/// A unique request id (the job state of requests is process-wide).
fn request_id() -> String {
    format!("rq-{}", crate::platform::api::requestid::new_id())
}

/// Season 1 of "Show" (three aired episodes) in a shows library, linked to
/// the guide row `tm-show`, and the request service.
async fn request_env(
    env: &mut Env,
) -> (
    Library,
    std::collections::BTreeMap<String, Episode>,
    Requests,
) {
    let shows = env.library(KIND_SHOWS, "pa").await;
    let (series, eps) = env.series(&shows, &[(1, 1), (1, 2), (1, 3)]).await;
    env.exec(
        "INSERT INTO titles_metadata (id, kind, provider, provider_id, title, fetched_at) VALUES ('tm-show', 'series', 'tvdb', '81189', 'Show', 0)",
        &[],
    )
    .await;
    env.exec(
        "UPDATE series SET metadata_id = 'tm-show' WHERE id = ?",
        &[&series.id],
    )
    .await;
    let requests = Requests::from_db(
        env.db.db().clone(),
        Arc::clone(&env.catalog),
        crate::platform::background::Background::new(),
        crate::acquisition::poll::PollWaker::default(),
    );
    (shows, eps, requests)
}

/// An approved, wanted request for season 1 of `tm-show`.
async fn season_request(env: &Env, library: &Library) -> RequestRecord {
    let r = RequestRecord {
        id: request_id(),
        user_id: "u1".into(),
        metadata_id: "tm-show".into(),
        kind: "series".into(),
        library_id: library.id.clone(),
        profile_id: "pa".into(),
        season: Some(1),
        episodes: Vec::new(),
        state: "wanted".into(),
        reason: None,
        grab_id: None,
        approved_by: Some("admin".into()),
        searched_at: None,
        created_at: Timestamp::now(),
        updated_at: Timestamp::now(),
        options: super::requests::TitleOptions {
            series_type: Some("standard".into()),
            ..Default::default()
        },
        job_id: None,
        retry_at: None,
        retry_count: 0,
    };
    RequestStore::new(env.db.db().clone())
        .insert(&r)
        .await
        .unwrap();
    r
}

const SINGLES: [&str; 3] = [
    "Show.S01E01.720p.WEB-DL.H.264-ONE",
    "Show.S01E02.720p.WEB-DL.H.264-TWO",
    "Show.S01E03.720p.WEB-DL.H.264-THREE",
];

/// The request's grabs, by release title.
async fn grabs_by_title(
    env: &Env,
    request: &str,
) -> std::collections::BTreeMap<String, GrabRecord> {
    GrabStore::new(env.db.db().clone())
        .of_request(request)
        .await
        .unwrap()
        .into_iter()
        .map(|g| (g.release_title.clone(), g))
        .collect()
}

async fn settle(env: &Env, grab: &GrabRecord, grab_state: &str) {
    GrabStore::new(env.db.db().clone())
        .set_state(&grab.id, grab_state, None, Timestamp::now())
        .await
        .unwrap();
}

#[tokio::test]
async fn a_season_request_grabs_the_pack_when_there_is_one() {
    let mut env = env().await;
    let (shows, _, requests) = request_env(&mut env).await;
    env.list(&[
        "Show.S01.720p.WEB-DL.H.264-PACK",
        SINGLES[0],
        SINGLES[1],
        SINGLES[2],
    ]);
    let r = season_request(&env, &shows).await;
    let r = requests.run_search(r).await;
    assert_eq!(r.state, "grabbed", "{:?}", r.reason);
    assert_eq!(env.grabs_sent(), 1);
    let searches = env.searches();
    assert_eq!(searches.len(), 1, "one pack search: {searches:?}");
    assert_eq!(searches[0].q("season"), "1");
    assert_eq!(searches[0].q("ep"), "");
    let grabs = grabs_by_title(&env, &r.id).await;
    assert_eq!(
        grabs.keys().collect::<Vec<_>>(),
        ["Show.S01.720p.WEB-DL.H.264-PACK"]
    );
    assert_eq!(
        r.grab_id.as_deref(),
        Some(grabs.values().next().unwrap().id.as_str())
    );
}

#[tokio::test]
async fn a_season_request_without_a_pack_grabs_one_release_per_episode() {
    let mut env = env().await;
    let (shows, _, requests) = request_env(&mut env).await;
    env.list(&SINGLES);
    let r = season_request(&env, &shows).await;
    let r = requests.run_search(r).await;
    assert_eq!(r.state, "grabbed", "{:?}", r.reason);
    assert_eq!(env.grabs_sent(), 3);
    let grabs = grabs_by_title(&env, &r.id).await;
    assert_eq!(
        grabs.keys().collect::<Vec<_>>(),
        SINGLES.iter().collect::<Vec<_>>()
    );
}

#[tokio::test]
async fn a_request_follows_its_grabs_and_searches_only_what_is_missing() {
    let mut env = env().await;
    let (shows, eps, requests) = request_env(&mut env).await;
    env.list(&SINGLES);
    let r = season_request(&env, &shows).await;
    let r = requests.run_search(r).await;
    assert_eq!(env.grabs_sent(), 3);
    let grabs = grabs_by_title(&env, &r.id).await;
    let (one, two, three) = (&grabs[SINGLES[0]], &grabs[SINGLES[1]], &grabs[SINGLES[2]]);

    // A search while all three download grabs nothing more.
    let searched = env.searches().len();
    let r = requests.run_search(r).await;
    assert_eq!(r.state, "grabbed");
    assert_eq!(
        env.grabs_sent(),
        3,
        "in-flight episodes are not grabbed again"
    );
    assert_eq!(env.searches().len(), searched, "nothing is left to search");

    let store = RequestStore::new(env.db.db().clone());
    let state_of = |id: String| {
        let store = store.clone();
        async move { store.get(&id).await.unwrap().unwrap() }
    };
    // It stays grabbed while one of its grabs is open.
    settle(&env, one, "imported").await;
    env.file(&shows, OWNER_EPISODE, &eps["1.1"].id, "Show/S01E01.mkv")
        .await;
    requests.imported(&one.id).await;
    assert_eq!(state_of(r.id.clone()).await.state, "grabbed");
    settle(&env, three, "imported").await;
    env.file(&shows, OWNER_EPISODE, &eps["1.3"].id, "Show/S01E03.mkv")
        .await;
    requests.imported(&three.id).await;
    assert_eq!(state_of(r.id.clone()).await.state, "grabbed");

    // One imported, one failed: wanted, with what is missing.
    settle(&env, two, "failed").await;
    requests.failed(&two.id, "CRC failed", false, false).await;
    let now = state_of(r.id.clone()).await;
    assert_eq!(now.state, "wanted");
    let reason = now.reason.clone().unwrap();
    assert!(
        reason.starts_with("No release found yet for 1 of 3 episodes (E2)"),
        "{reason}"
    );
    assert!(reason.contains("CRC failed"), "{reason}");

    // The next search asks for episode 2 only.
    let searched = env.searches().len();
    let now = requests.run_search(now).await;
    assert_eq!(now.state, "grabbed", "{:?}", now.reason);
    let searches = env.searches();
    assert_eq!(searches.len(), searched + 1, "{searches:?}");
    assert_eq!(searches[searched].q("season"), "1");
    assert_eq!(searches[searched].q("ep"), "2");
    assert_eq!(env.grabs_sent(), 4);

    // All imported: available.
    let again = GrabStore::new(env.db.db().clone())
        .of_request(&r.id)
        .await
        .unwrap()
        .into_iter()
        .find(|g| g.state == "grabbed")
        .unwrap();
    settle(&env, &again, "imported").await;
    env.file(&shows, OWNER_EPISODE, &eps["1.2"].id, "Show/S01E02.mkv")
        .await;
    requests.imported(&again.id).await;
    let done = state_of(r.id.clone()).await;
    assert_eq!(done.state, "available", "{:?}", done.reason);
    let coverage = requests.coverage(&done).await.unwrap();
    assert_eq!((coverage.total, coverage.covered), (3, 3));
}

#[tokio::test]
async fn a_failed_grab_searches_the_request_again() {
    let mut env = env().await;
    let (shows, _, requests) = request_env(&mut env).await;
    env.list(&SINGLES[..1]);
    let r = season_request(&env, &shows).await;
    let r = requests.run_search(r).await;
    assert_eq!(env.grabs_sent(), 1);
    let grab = grabs_by_title(&env, &r.id)
        .await
        .remove(SINGLES[0])
        .unwrap();
    settle(&env, &grab, "failed").await;
    // No jobs: the re-run searches inline.
    let searched = env.searches().len();
    requests.failed(&grab.id, "CRC failed", true, false).await;
    assert!(env.searches().len() > searched, "it searched again");
    assert_eq!(env.grabs_sent(), 2);
}

#[tokio::test]
async fn a_transient_failure_retries_the_request_later() {
    let mut env = env().await;
    let (shows, _, requests) = request_env(&mut env).await;
    env.list(&SINGLES[..1]);
    let r = season_request(&env, &shows).await;
    let r = requests.run_search(r).await;
    let grab = grabs_by_title(&env, &r.id)
        .await
        .remove(SINGLES[0])
        .unwrap();
    settle(&env, &grab, "failed").await;
    let searched = env.searches().len();
    let before = Timestamp::now();
    requests
        .failed(&grab.id, "the Usenet provider is unavailable", true, true)
        .await;
    assert_eq!(env.searches().len(), searched, "no search now");
    assert_eq!(env.grabs_sent(), 1);
    let now = requests.store().get(&r.id).await.unwrap().unwrap();
    assert_eq!(now.state, "wanted");
    assert_eq!(now.retry_count, 1);
    let at = now.retry_at.expect("a retry is set");
    let wait = at.0 - before.0;
    assert!((9 * 60_000..=11 * 60_000).contains(&wait), "{wait}");
    // The sweep picks it up once it is due.
    let due: Vec<String> = requests
        .store()
        .due_at(Timestamp(0), Timestamp(at.0 + 1))
        .await
        .unwrap()
        .into_iter()
        .map(|r| r.id)
        .collect();
    assert!(due.contains(&r.id), "{due:?}");
    // A second outage waits longer.
    requests
        .failed(&grab.id, "the Usenet provider is unavailable", true, true)
        .await;
    let now = requests.store().get(&r.id).await.unwrap().unwrap();
    assert_eq!(now.retry_count, 2);
    assert!(now.retry_at.unwrap().0 - before.0 >= 29 * 60_000);
}

#[tokio::test]
async fn a_request_search_runs_as_a_request_search_job() {
    let mut env = env().await;
    let (shows, _, requests) = request_env(&mut env).await;
    env.list(&SINGLES);
    let requests = Arc::new(requests.with_jobs(Arc::clone(&env.scheduler)));
    requests.register_jobs().unwrap();
    let token = tokio_util::sync::CancellationToken::new();
    let run = {
        let scheduler = Arc::clone(&env.scheduler);
        let token = token.clone();
        tokio::spawn(async move { scheduler.run(token).await })
    };
    let r = season_request(&env, &shows).await;
    let done = requests.run_search(r.clone()).await;
    token.cancel();
    let _ = run.await;
    assert_eq!(done.state, "grabbed", "{:?}", done.reason);
    assert_eq!(env.grabs_sent(), 3);
    let job_id = done.job_id.clone().expect("the job is on the request");
    let job = env.tasks.get_job(&job_id).await.unwrap();
    assert_eq!(job.kind, "request-search");
    assert_eq!(job.key, r.id);
    assert_eq!(job.created_by, "u1");
    assert_eq!(job.subject.as_deref(), Some("Show · Season 1"));
    let result: Value = serde_json::from_str(job.result.as_ref().unwrap().get()).unwrap();
    assert_eq!(result["grabbed"], 3, "{result}");
    assert!(!requests.is_searching(&r.id));
}

#[tokio::test]
async fn a_film_request_job_is_named_by_the_film_and_its_year() {
    let mut env = env().await;
    let films = env.library(KIND_MOVIES, "hd").await;
    env.exec(
        "INSERT INTO titles_metadata (id, kind, provider, provider_id, title, year, fetched_at) VALUES ('tm-dune', 'movie', 'tmdb', '438631', 'Dune', 2021, 0)",
        &[],
    )
    .await;
    let requests = Requests::from_db(
        env.db.db().clone(),
        Arc::clone(&env.catalog),
        crate::platform::background::Background::new(),
        crate::acquisition::poll::PollWaker::default(),
    );
    let requests = Arc::new(requests.with_jobs(Arc::clone(&env.scheduler)));
    requests.register_jobs().unwrap();
    let r = RequestRecord {
        id: request_id(),
        user_id: "u1".into(),
        metadata_id: "tm-dune".into(),
        kind: "movie".into(),
        library_id: films.id.clone(),
        profile_id: "hd".into(),
        season: None,
        episodes: Vec::new(),
        state: "wanted".into(),
        reason: None,
        grab_id: None,
        approved_by: Some("admin".into()),
        searched_at: None,
        created_at: Timestamp::now(),
        updated_at: Timestamp::now(),
        options: Default::default(),
        job_id: None,
        retry_at: None,
        retry_count: 0,
    };
    RequestStore::new(env.db.db().clone())
        .insert(&r)
        .await
        .unwrap();
    let token = tokio_util::sync::CancellationToken::new();
    let run = {
        let scheduler = Arc::clone(&env.scheduler);
        let token = token.clone();
        tokio::spawn(async move { scheduler.run(token).await })
    };
    let done = requests.run_search(r.clone()).await;
    token.cancel();
    let _ = run.await;
    let job = env
        .tasks
        .get_job(&done.job_id.expect("the job is on the request"))
        .await
        .unwrap();
    assert_eq!(job.kind, "request-search");
    assert_eq!(job.subject.as_deref(), Some("Dune (2021)"));
}

#[tokio::test]
async fn the_migration_gives_old_grabs_their_request() {
    let mut env = env().await;
    let id = failed_grab(&mut env).await;
    let store = RequestStore::new(env.db.db().clone());
    let mut r = RequestRecord {
        id: "r-old".into(),
        user_id: "u1".into(),
        metadata_id: "t1".into(),
        kind: "movie".into(),
        library_id: "lm".into(),
        profile_id: "hd".into(),
        season: None,
        episodes: Vec::new(),
        state: "grabbed".into(),
        reason: None,
        grab_id: Some(id.clone()),
        approved_by: None,
        searched_at: None,
        created_at: Timestamp(1_700_000_000_000),
        updated_at: Timestamp(1_700_000_000_000),
        options: Default::default(),
        job_id: None,
        retry_at: None,
        retry_count: 0,
    };
    store.insert(&r).await.unwrap();
    // A newer request pointing at the same grab does not take it.
    r.id = "r-new".into();
    r.state = "cancelled".into();
    r.created_at = Timestamp(1_700_000_000_001);
    store.insert(&r).await.unwrap();
    let grabs = GrabStore::new(env.db.db().clone());
    assert_eq!(grabs.request_of(&id).await.unwrap(), None);
    let sql: String = include_str!("../../migrations/0056_request_jobs.sql")
        .lines()
        .filter(|l| !l.trim_start().starts_with("--"))
        .collect::<Vec<_>>()
        .join("\n");
    for statement in sql.split(';').filter(|s| s.trim().starts_with("UPDATE")) {
        env.db
            .db()
            .query(statement)
            .execute(env.db.db())
            .await
            .unwrap();
    }
    assert_eq!(
        grabs.request_of(&id).await.unwrap().as_deref(),
        Some("r-old")
    );
    assert_eq!(store.by_grab(&id).await.unwrap().unwrap().id, "r-old");
}

#[tokio::test]
async fn searches_asked_for_at_once_share_one_job() {
    let mut env = env().await;
    let (shows, _, requests) = request_env(&mut env).await;
    env.list(&SINGLES);
    let requests = Arc::new(requests.with_jobs(Arc::clone(&env.scheduler)));
    requests.register_jobs().unwrap();
    let token = tokio_util::sync::CancellationToken::new();
    let run = {
        let scheduler = Arc::clone(&env.scheduler);
        let token = token.clone();
        tokio::spawn(async move { scheduler.run(token).await })
    };
    let r = season_request(&env, &shows).await;
    let (a, b, c) = tokio::join!(
        requests.run_search(r.clone()),
        requests.run_search(r.clone()),
        requests.run_search(r.clone()),
    );
    token.cancel();
    let _ = run.await;
    for done in [a, b, c] {
        assert_eq!(done.state, "grabbed", "{:?}", done.reason);
    }
    // A search that came while the job ran searched again, but only for
    // what was not in flight: nothing was grabbed twice.
    assert_eq!(env.grabs_sent(), 3);
    let grabs = grabs_by_title(&env, &r.id).await;
    assert_eq!(grabs.len(), 3);
    for grab in grabs.values() {
        assert_eq!(grab.request_id.as_deref(), Some(r.id.as_str()));
    }
}

impl Env {
    /// Puts series `series_id` in absolute order (`absolute`) or seasons
    /// order, and gives each episode its place in the other order.
    async fn order(&self, series_id: &str, absolute: bool, alt: &[(&Episode, (i64, i64))]) {
        let order = if absolute { "absolute" } else { "seasons" };
        self.exec(
            "UPDATE series SET episode_order = ? WHERE id = ?",
            &[order, series_id],
        )
        .await;
        for (episode, (season, number)) in alt {
            self.db
                .db()
                .query("UPDATE episodes SET alt_season = ?, alt_number = ? WHERE id = ?")
                .bind(*season)
                .bind(*number)
                .bind(episode.id.as_str())
                .execute(self.db.db())
                .await
                .unwrap();
        }
    }
}

#[tokio::test]
async fn absolute_order_searches_packs_by_the_aired_season() {
    let mut env = env().await;
    let shows = env.library(KIND_SHOWS, "hd").await;
    let rows: Vec<(i64, i64)> = (1..=6).map(|n| (1, n)).collect();
    let (series, eps) = env.series(&shows, &rows).await;
    let alt: Vec<(&Episode, (i64, i64))> = (1..=6)
        .map(|n| (&eps[&format!("1.{n}")], (1 + (n - 1) / 3, 1 + (n - 1) % 3)))
        .collect();
    env.order(&series.id, true, &alt).await;
    env.list(&["Show.S02.1080p.WEB-DL.H.264-PACK"]);
    let result = env.missing().await;
    assert_eq!(result.wanted, 6);
    // One pack search per aired season, not one for season 1.
    let searches = env.searches();
    let seasons: Vec<&str> = searches.iter().map(|s| s.q("season")).collect();
    assert!(
        seasons.contains(&"1") && seasons.contains(&"2"),
        "{seasons:?}"
    );
    let pack = result
        .grabs
        .iter()
        .find(|g| g.kind == "season")
        .expect("the season 2 pack is grabbed");
    let mut ids = pack.episode_ids.clone();
    ids.sort();
    let mut want: Vec<String> = ["1.4", "1.5", "1.6"]
        .iter()
        .map(|k| eps[*k].id.clone())
        .collect();
    want.sort();
    assert_eq!(ids, want, "the aired S02 is the series' S01E04-E06");
}

#[tokio::test]
async fn absolute_order_searches_an_episode_by_its_aired_place() {
    let mut env = env().await;
    let shows = env.library(KIND_SHOWS, "hd").await;
    let (series, eps) = env.series(&shows, &[(1, 13)]).await;
    env.order(&series.id, true, &[(&eps["1.13"], (2, 1))]).await;
    env.list(&["Show.S02E01.1080p.WEB-DL.H.264-ONE"]);
    let result = env.missing().await;
    let searches = env.searches();
    assert_eq!(searches.len(), 1, "{searches:?}");
    assert_eq!(searches[0].q("season"), "2");
    assert_eq!(searches[0].q("ep"), "1");
    assert_eq!(result.grabbed, 1, "{result:?}");
    assert_eq!(result.grabs[0].episode_ids, vec![eps["1.13"].id.clone()]);
}

#[tokio::test]
async fn seasons_order_takes_a_release_named_in_absolute_order() {
    let mut env = env().await;
    let shows = env.library(KIND_SHOWS, "hd").await;
    let (series, eps) = env.series(&shows, &[(2, 1)]).await;
    env.order(&series.id, false, &[(&eps["2.1"], (1, 25))])
        .await;
    // A search asks for S02E01; the indexer answers with the S01E25 name.
    env.list(&["Show.S01E25.1080p.WEB-DL.H.264-ONE"]);
    let result = env.missing().await;
    let searches = env.searches();
    assert_eq!(searches[0].q("season"), "2");
    assert_eq!(searches[0].q("ep"), "1");
    assert_eq!(result.grabbed, 1, "{result:?}");
    assert_eq!(result.grabs[0].episode_ids, vec![eps["2.1"].id.clone()]);
}

#[tokio::test]
async fn the_rss_job_matches_releases_by_the_other_order() {
    let mut env = env().await;
    let shows = env.library(KIND_SHOWS, "hd").await;
    let rows: Vec<(i64, i64)> = (1..=4).map(|n| (1, n)).collect();
    let (series, eps) = env.series(&shows, &rows).await;
    let alt: Vec<(&Episode, (i64, i64))> = (1..=4)
        .map(|n| (&eps[&format!("1.{n}")], (1 + (n - 1) / 2, 1 + (n - 1) % 2)))
        .collect();
    env.order(&series.id, true, &alt).await;
    env.list_dated(&[
        (
            "Show.S02.1080p.WEB-DL.H.264-PACK",
            "Tue, 14 Nov 2023 22:13:20 +0000",
        ),
        (
            "Show.S02E09.1080p.WEB-DL.H.264-NONE",
            "Tue, 14 Nov 2023 22:12:00 +0000",
        ),
    ]);
    let result = env.rss().await;
    assert_eq!(result.matched, 1, "{result:?}");
    assert_eq!(result.grabbed, 1);
    assert_eq!(result.grabs[0].kind, "season");
    let mut ids = result.grabs[0].episode_ids.clone();
    ids.sort();
    let mut want = vec![eps["1.3"].id.clone(), eps["1.4"].id.clone()];
    want.sort();
    assert_eq!(ids, want);
}

/// A (season, number) place.
type At = (i64, i64);

fn moves(list: &[(At, At)], ids: &[String]) -> Vec<crate::catalog::EpisodeMove> {
    list.iter()
        .zip(ids)
        .map(|((from, to), id)| crate::catalog::EpisodeMove {
            id: id.clone(),
            from: *from,
            to: *to,
        })
        .collect()
}

/// The open requests of `tm-show`: (season, episodes), by season.
async fn open_requests(env: &Env) -> Vec<(Option<u32>, Vec<u32>, String)> {
    let mut out: Vec<(Option<u32>, Vec<u32>, String)> = env
        .db
        .db()
        .query(
            "SELECT id, season, episodes FROM requests WHERE metadata_id = 'tm-show' \
             AND state IN ('pending', 'wanted', 'grabbed')",
        )
        .fetch_all(env.db.db())
        .await
        .unwrap()
        .iter()
        .map(|r| {
            let season: Option<i64> = r.get("season").unwrap();
            let episodes: Option<String> = r.get("episodes").unwrap();
            (
                season.map(|s| s as u32),
                episodes
                    .map(|e| serde_json::from_str(&e).expect("episodes json"))
                    .unwrap_or_default(),
                r.get("id").unwrap(),
            )
        })
        .collect();
    out.sort();
    out
}

#[tokio::test]
async fn a_season_request_follows_its_episodes_when_the_seasons_split_and_join() {
    let mut env = env().await;
    let (shows, eps, _) = request_env(&mut env).await;
    let series_id = eps["1.1"].series_id.clone();
    let request = season_request(&env, &shows).await;
    let ids: Vec<String> = ["1.1", "1.2", "1.3"]
        .iter()
        .map(|k| eps[*k].id.clone())
        .collect();
    let store = RequestStore::new(env.db.db().clone());
    let mut changes = env.db.db().changes().subscribe();

    // Split: E2 and E3 become S02E01 and S02E02.
    let split = moves(
        &[((1, 1), (1, 1)), ((1, 2), (2, 1)), ((1, 3), (2, 2))],
        &ids,
    );
    store
        .remap_series(&series_id, &split, Timestamp::now())
        .await
        .unwrap();
    let open = open_requests(&env).await;
    assert_eq!(open.len(), 2, "{open:?}");
    assert_eq!((open[0].0, open[0].1.clone()), (Some(1), vec![]));
    assert_eq!(open[0].2, request.id, "the request keeps season 1");
    assert_eq!(
        (open[1].0, open[1].1.clone()),
        (Some(2), vec![]),
        "a whole season 2 request"
    );
    // One commit announces both requests, to their owner.
    let batch = changes.try_recv().expect("the remap's changes");
    assert_eq!(
        batch.to_vec(),
        vec![
            crate::platform::changes::Change::request(
                request.id.as_str(),
                request.user_id.as_str()
            ),
            crate::platform::changes::Change::request(open[1].2.as_str(), request.user_id.as_str()),
        ]
    );

    // Join: both seasons fold into season 1 again; one request stays.
    let join = moves(
        &[((1, 1), (1, 1)), ((2, 1), (1, 2)), ((2, 2), (1, 3))],
        &ids,
    );
    store
        .remap_series(&series_id, &join, Timestamp::now())
        .await
        .unwrap();
    let open = open_requests(&env).await;
    assert_eq!(open.len(), 1, "{open:?}");
    assert_eq!((open[0].0, open[0].1.clone()), (Some(1), vec![]));
    assert_eq!(open[0].2, request.id);
    let cancelled = env
        .db
        .db()
        .query(
            "SELECT COUNT(*) AS n FROM requests WHERE state = 'cancelled' AND reason = 'duplicate'",
        )
        .fetch_one(env.db.db())
        .await
        .unwrap()
        .get::<i64>("n")
        .unwrap();
    assert_eq!(cancelled, 1);
}

#[tokio::test]
async fn an_episode_request_moves_with_its_episodes() {
    let mut env = env().await;
    let (shows, eps, _) = request_env(&mut env).await;
    let series_id = eps["1.1"].series_id.clone();
    let request = season_request(&env, &shows).await;
    env.exec(
        "UPDATE requests SET episodes = '[3]' WHERE id = ?",
        &[&request.id],
    )
    .await;
    let ids: Vec<String> = ["1.1", "1.2", "1.3"]
        .iter()
        .map(|k| eps[*k].id.clone())
        .collect();
    let split = moves(
        &[((1, 1), (1, 1)), ((1, 2), (2, 1)), ((1, 3), (2, 2))],
        &ids,
    );
    RequestStore::new(env.db.db().clone())
        .remap_series(&series_id, &split, Timestamp::now())
        .await
        .unwrap();
    let open = open_requests(&env).await;
    assert_eq!(open, vec![(Some(2), vec![2], request.id.clone())]);
}

/// The single grab of the test env.
async fn only_grab(env: &Env) -> GrabRecord {
    let mut grabs = GrabStore::new(env.db.db().clone()).active().await.unwrap();
    assert_eq!(grabs.len(), 1, "{grabs:?}");
    grabs.remove(0)
}

#[tokio::test]
async fn a_grab_follows_its_episode_when_the_order_switches_and_imports_onto_the_row() {
    let mut env = env().await;
    let shows = env.library(KIND_SHOWS, "hd").await;
    // Absolute order: the series' S01E03 airs as S02E01.
    let (series, eps) = env.series(&shows, &[(1, 1), (1, 2), (1, 3)]).await;
    env.order(
        &series.id,
        true,
        &[
            (&eps["1.1"], (1, 1)),
            (&eps["1.2"], (1, 2)),
            (&eps["1.3"], (2, 1)),
        ],
    )
    .await;
    for k in ["1.1", "1.2"] {
        crate::catalog::tests::episode_file(
            &env.catalog,
            &shows,
            &eps[k],
            &format!("Show/Season 01/Show - S01E0{}.mkv", &k[2..]),
        )
        .await;
    }
    const RELEASE: &str = "Show.S02E01.1080p.WEB-DL.H.264-ONE";
    env.list(&[RELEASE]);
    assert_eq!(env.missing().await.grabbed, 1);
    let before = only_grab(&env).await;
    let target = before.target.clone().unwrap();
    assert_eq!(target["season"], 1);
    assert_eq!(target["episodes"][0]["number"], 3);

    // Switch to seasons order: the row moves to S02E01 and the grab with it.
    env.exec(
        "UPDATE series SET episode_order = 'seasons' WHERE id = ?",
        &[&series.id],
    )
    .await;
    let plan = crate::catalog::Regroup {
        target: vec![(1, 1), (1, 2), (2, 1)],
        sources: vec![vec![(1, 1), (1, 2), (1, 3)], vec![(1, 1), (1, 2), (2, 1)]],
        alternate: vec![(1, 1), (1, 2), (1, 3)],
    };
    let hook = RequestStore::new(env.db.db().clone());
    let done = env
        .catalog
        .regroup_episodes(&series.id, &plan, Some(&hook))
        .await
        .unwrap();
    assert!(done.moved());
    let grab = only_grab(&env).await;
    let target = grab.target.clone().unwrap();
    assert_eq!(target["season"], 2, "{target}");
    assert_eq!(target["episodes"][0]["number"], 1, "{target}");
    assert_eq!(target["episodes"][0]["alt"], json!([1, 3]), "{target}");
    // The grab still names the same rows.
    assert_eq!(target["title_id"], series.id.as_str(), "{target}");
    assert_eq!(
        target["episodes"][0]["id"],
        eps["1.3"].id.as_str(),
        "{target}"
    );
    // The moved row is still in flight, not wanted again.
    env.exec("UPDATE episodes SET searched_at = NULL", &[])
        .await;
    let result = env.missing().await;
    assert_eq!(result.skipped_in_flight, 1, "{result:?}");
    assert_eq!(result.wanted, 0, "{result:?}");

    // The import names the file by the row's new place, and the scanner
    // links it to that row.
    let downloads = tempfile::tempdir().unwrap();
    let job = downloads.path().join(RELEASE);
    std::fs::create_dir_all(&job).unwrap();
    std::fs::write(job.join(format!("{RELEASE}.mkv")), vec![7u8; 1000]).unwrap();
    let importer = super::import::Importer::new(
        Arc::clone(&env.catalog) as Arc<dyn super::import::Libraries>,
        crate::admin::naming::store::Store::new(env.db.db().clone()),
        QualityStore::new(env.db.db().clone()),
        None,
    );
    let target: super::import::Target = serde_json::from_value(target).unwrap();
    let imported = importer
        .import(
            Some(&target),
            job.to_str().unwrap(),
            RELEASE,
            crate::release::Protocol::Usenet,
        )
        .await
        .unwrap();
    assert_eq!(imported.files.len(), 1);
    let rel = imported.files[0]
        .strip_prefix(&shows.root_path)
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    assert!(rel.contains("S02E01"), "{rel}");
    let owner = crate::scan::shows::ShowIndex::new(Arc::clone(&env.catalog), &shows.id)
        .owner_for(&rel)
        .await
        .unwrap()
        .expect("an episode");
    assert_eq!(owner.id, eps["1.3"].id, "the file lands on the moved row");
    let row = Episode {
        id: owner.id.clone(),
        ..Episode::default()
    };
    crate::catalog::tests::episode_file(&env.catalog, &shows, &row, &rel).await;
    settle(&env, &grab, "imported").await;
    env.exec("UPDATE episodes SET searched_at = NULL", &[])
        .await;
    let result = env.missing().await;
    assert_eq!(result.wanted, 0, "Wanted no longer lists it: {result:?}");
    assert_eq!(result.skipped_in_flight, 0, "{result:?}");
}

#[tokio::test]
async fn a_merged_request_hands_its_grabs_to_the_request_that_stays() {
    let mut env = env().await;
    let (shows, eps, _) = request_env(&mut env).await;
    let series_id = eps["1.1"].series_id.clone();
    let request = season_request(&env, &shows).await;
    let ids: Vec<String> = ["1.1", "1.2", "1.3"]
        .iter()
        .map(|k| eps[*k].id.clone())
        .collect();
    let store = RequestStore::new(env.db.db().clone());
    let split = moves(
        &[((1, 1), (1, 1)), ((1, 2), (2, 1)), ((1, 3), (2, 2))],
        &ids,
    );
    store
        .remap_series(&series_id, &split, Timestamp::now())
        .await
        .unwrap();
    let open = open_requests(&env).await;
    let copy = open[1].2.clone();
    assert_ne!(copy, request.id);
    // The season 2 copy grabs a pack, and an issue names it.
    env.exec(
        "INSERT INTO grabs (id, client_name, client_item_id, protocol, release_title, guid, \
         state, created_at, updated_at, request_id) \
         VALUES ('g2', 'SAB', 'x', 'usenet', 'Show.S02.1080p', 'guid', 'downloading', 0, 0, ?)",
        &[&copy],
    )
    .await;
    env.exec(
        "UPDATE requests SET grab_id = 'g2', state = 'grabbed' WHERE id = ?",
        &[&copy],
    )
    .await;
    env.exec(
        "INSERT INTO issues (id, created_at, updated_at, reporter_name, request_id, code, \
         status, title, note, report) \
         VALUES ('is1', 0, 0, 'viewer', ?, 'other', 'open', 'Stuck', '', '{}')",
        &[&copy],
    )
    .await;
    // Join: the copy merges into the request and is cancelled.
    let join = moves(
        &[((1, 1), (1, 1)), ((2, 1), (1, 2)), ((2, 2), (1, 3))],
        &ids,
    );
    store
        .remap_series(&series_id, &join, Timestamp::now())
        .await
        .unwrap();
    let open = open_requests(&env).await;
    assert_eq!(open.len(), 1, "{open:?}");
    assert_eq!(open[0].2, request.id);
    let grab = GrabStore::new(env.db.db().clone())
        .get("g2")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(grab.request_id.as_deref(), Some(request.id.as_str()));
    let kept = store.get(&request.id).await.unwrap().unwrap();
    assert_eq!(kept.grab_id.as_deref(), Some("g2"), "it holds the grab now");
    let issue: String = env
        .db
        .db()
        .query("SELECT request_id FROM issues WHERE id = 'is1'")
        .fetch_one(env.db.db())
        .await
        .unwrap()
        .get("request_id")
        .unwrap();
    assert_eq!(issue, request.id);
}

#[tokio::test]
async fn request_seasons_follow_the_library_series_episode_order() {
    use super::requests::Titles;
    let mut env = env().await;
    let (shows, eps, _) = request_env(&mut env).await;
    let series_id = eps["1.1"].series_id.clone();
    // The guide (seasons order) lists two seasons of 2 and 1 episodes.
    for (id, kind, season, episode) in [
        ("g-s1", "season", 1, None),
        ("g-e1", "episode", 1, Some(1)),
        ("g-e2", "episode", 1, Some(2)),
        ("g-s2", "season", 2, None),
        ("g-e3", "episode", 2, Some(1)),
    ] {
        env.db
            .db()
            .query(
                "INSERT INTO titles_metadata (id, kind, provider, provider_id, title, fetched_at, \
                 parent_id, season_number, episode_number) \
                 VALUES (?, ?, 'tvdb:guide', ?, ?, 0, 'tm-show', ?, ?)",
            )
            .bind(id)
            .bind(kind)
            .bind(id)
            .bind(id)
            .bind(season)
            .bind(episode)
            .execute(env.db.db())
            .await
            .unwrap();
    }
    let counts = |seasons: Vec<super::requests::SeasonFacts>| -> Vec<(u32, u32)> {
        seasons
            .into_iter()
            .map(|s| (s.number, s.episode_count))
            .collect()
    };
    // The library series is in absolute order: one season of 3.
    env.order(&series_id, true, &[]).await;
    let library = env
        .catalog
        .seasons("tm-show", Some(&shows.id))
        .await
        .unwrap();
    assert_eq!(counts(library), vec![(1, 3)]);
    // A library that does not hold the title, or none, reads the guide.
    let elsewhere = env.catalog.seasons("tm-show", Some("other")).await.unwrap();
    assert_eq!(counts(elsewhere), vec![(1, 2), (2, 1)]);
    let guide = env.catalog.seasons("tm-show", None).await.unwrap();
    assert_eq!(counts(guide), vec![(1, 2), (2, 1)]);
    // Switched to seasons order, the library's seasons follow the rows.
    env.exec(
        "UPDATE series SET episode_order = 'seasons' WHERE id = ?",
        &[&series_id],
    )
    .await;
    let plan = crate::catalog::Regroup {
        target: vec![(1, 1), (1, 2), (2, 1)],
        sources: vec![vec![(1, 1), (1, 2), (1, 3)]],
        alternate: vec![(1, 1), (1, 2), (1, 3)],
    };
    env.catalog
        .regroup_episodes(&series_id, &plan, None)
        .await
        .unwrap();
    let library = env
        .catalog
        .seasons("tm-show", Some(&shows.id))
        .await
        .unwrap();
    assert_eq!(counts(library), vec![(1, 2), (2, 1)]);
}

// --- timed runs (question 29 (a)) --------------------------------------------

impl Env {
    /// Runs the scheduler until the token is cancelled.
    fn run(
        &self,
    ) -> (
        tokio_util::sync::CancellationToken,
        tokio::task::JoinHandle<()>,
    ) {
        let token = tokio_util::sync::CancellationToken::new();
        let scheduler = Arc::clone(&self.scheduler);
        let t = token.clone();
        let run = tokio::spawn(async move { scheduler.run(t).await.unwrap() });
        (token, run)
    }

    /// The timer's start of `kind`, run until it ends: the job when one was
    /// created, and whether it is still stored.
    async fn timed(&self, kind: &'static str) -> Option<(String, bool)> {
        match wanted::start(&self.scheduler, kind).await.unwrap() {
            wanted::Start::Started(id) => {
                tokio::time::timeout(
                    std::time::Duration::from_secs(10),
                    self.scheduler.until_job_done(&id),
                )
                .await
                .expect("the job ends");
                let kept = self.tasks.get_job(&id).await.is_ok();
                Some((id, kept))
            }
            wanted::Start::Idle => None,
            wanted::Start::Running => panic!("no job was active"),
        }
    }

    async fn job_count(&self) -> usize {
        self.tasks.list_jobs(&[]).await.unwrap().len()
    }
}

#[tokio::test]
async fn a_timed_wanted_job_with_nothing_monitored_creates_no_job() {
    let env = env().await;
    let (token, run) = env.run();
    for kind in [wanted::JOB_MISSING, wanted::JOB_CUTOFF, wanted::JOB_RSS] {
        assert_eq!(env.timed(kind).await, None, "{kind}");
    }
    assert_eq!(env.job_count().await, 0);
    assert!(env.fake.seen().is_empty(), "no indexer was asked");
    token.cancel();
    run.await.unwrap();
}

#[tokio::test]
async fn a_timed_rss_sync_whose_only_indexer_has_rss_off_creates_no_job() {
    let mut env = env().await;
    let (token, run) = env.run();
    let films = env.library(KIND_MOVIES, "hd").await;
    env.movie(&films).await;
    env.acq
        .update_indexer(
            "i1",
            &indexer("Feed", &env.fake.url(), false),
            None,
            Some(true),
            Timestamp::now(),
        )
        .await
        .unwrap();
    assert_eq!(env.timed(wanted::JOB_RSS).await, None);
    assert_eq!(env.job_count().await, 0);
    assert!(env.fake.seen().is_empty(), "the indexer was not asked");
    token.cancel();
    run.await.unwrap();
}

#[tokio::test]
async fn a_timed_rss_sync_with_no_rss_indexer_creates_no_job() {
    let mut env = env().await;
    let (token, run) = env.run();
    let films = env.library(KIND_MOVIES, "hd").await;
    env.movie(&films).await;
    env.exec("DELETE FROM indexers", &[]).await;
    assert_eq!(env.timed(wanted::JOB_RSS).await, None);
    assert_eq!(env.job_count().await, 0);
    token.cancel();
    run.await.unwrap();
}

#[tokio::test]
async fn a_timed_rss_sync_that_grabbed_nothing_leaves_no_job_and_one_that_grabbed_is_kept() {
    let mut env = env().await;
    let (token, run) = env.run();
    let films = env.library(KIND_MOVIES, "hd").await;
    env.movie(&films).await;
    env.list_dated(&[(
        "Other.Movie.2021.1080p.WEB-DL.H.264-GRP",
        "Tue, 14 Nov 2023 22:00:00 +0000",
    )]);
    let (_, kept) = env.timed(wanted::JOB_RSS).await.expect("a job ran");
    assert!(!kept, "an RSS sync that grabbed nothing leaves no history");
    assert_eq!(env.job_count().await, 0);

    env.list_dated(&[(
        "The.Movie.2021.1080p.WEB-DL.H.264-GRP",
        "Tue, 14 Nov 2023 22:13:20 +0000",
    )]);
    let (_, kept) = env.timed(wanted::JOB_RSS).await.expect("a job ran");
    assert!(kept, "a sync that grabbed is kept");
    assert_eq!(env.grabs_sent(), 1);
    token.cancel();
    run.await.unwrap();
}
