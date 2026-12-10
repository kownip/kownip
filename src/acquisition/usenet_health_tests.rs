//! Usenet health checks against the fake NNTP server: schedule, seeding,
//! the two-miss rule and each action, inconclusive checks, the blocklist,
//! playback misses, the request bound, the open-stream yield, and the admin
//! route and files listing.

use std::sync::{Arc, Mutex};
use std::time::Duration as StdDuration;

use axum::body::Body;
use base64::Engine as _;
use http::{Method, Request, StatusCode};
use http_body_util::BodyExt as _;
use infinidysk_core::{FileMeta, NzbFile, Segment, Segments};
use infinidysk_testkit::LoopbackServer;
use serde_json::{json, Value};
use tokio::io::AsyncReadExt as _;
use tower::ServiceExt as _;

use super::blocklist::Blocklist;
use super::grab::{state as grab_state, GrabRecord, GrabStore};
use super::usenet_health::*;
use crate::acquisition::clients::model::ClientSettings;
use crate::acquisition::clients::store::Store as ClientStore;
use crate::catalog::{Library, Movie, VideoFile, KIND_MOVIES, OWNER_MOVIE};
use crate::download::engine_usenet::{self, Server};
use crate::download::usenet_testkit::{counting_proxy, release, Release, ARTICLE};
use crate::download::OnUnhealthy;
use moss_platform::api;
use moss_platform::db::dbtest;
use moss_platform::identity::{with_user, User};
use moss_platform::secrets::Secret;
use moss_platform::timestamp::Timestamp;
use moss_release::{
    decide, Context, FormatSet, Profile, Propers, Protocol, RejectionCode, Release as Candidate,
    TermSet,
};
use moss_vodengine::storage::stream::{self, Marker};

const TITLE: &str = "The.Movie.2021.1080p.WEB-DL.H.264-GRP";
const JOB_ID: &str = "job1";
const POSTED: i64 = 1_700_000_000_000;
const MIN: i64 = 60_000;
const DAY: i64 = 24 * 60 * MIN;

// ---- schedule ----

#[test]
fn the_schedule_doubles_the_age() {
    let now = POSTED + 10 * DAY;
    // posted + 2 × (now − posted) = now + 10 days.
    assert_eq!(next_check_at(POSTED, now, 0.0), now + 10 * DAY);
    assert_eq!(
        next_check_at(POSTED, POSTED + 40 * DAY, 0.0),
        POSTED + 80 * DAY
    );
}

#[test]
fn the_schedule_clamps_to_one_and_ninety_days() {
    // A post from an hour ago waits a day, not an hour.
    let now = POSTED + 60 * MIN;
    assert_eq!(next_check_at(POSTED, now, 0.0), now + DAY);
    // A post from the future too.
    assert_eq!(next_check_at(now + DAY, now, 0.0), now + DAY);
    // A post from 3 years ago waits 90 days.
    let now = POSTED + 3 * 365 * DAY;
    assert_eq!(next_check_at(POSTED, now, 0.0), now + 90 * DAY);
}

#[test]
fn the_schedule_jitter_stays_within_ten_percent() {
    let now = POSTED + 10 * DAY;
    assert_eq!(next_check_at(POSTED, now, 1.0), now + 11 * DAY);
    assert_eq!(next_check_at(POSTED, now, -1.0), now + 9 * DAY);
    // Out-of-range jitter is clamped.
    assert_eq!(next_check_at(POSTED, now, 7.0), now + 11 * DAY);
    // Clamp first, then jitter: 90 days ± 9.
    let old = POSTED + 3 * 365 * DAY;
    assert_eq!(next_check_at(POSTED, old, 1.0), old + 99 * DAY);
    assert_eq!(next_check_at(POSTED, old, -1.0), old + 81 * DAY);
    for _ in 0..500 {
        let at = schedule(POSTED, now);
        assert!(at >= now + 9 * DAY && at <= now + 11 * DAY, "{at}");
    }
}

// ---- fixture ----

/// Records the searches after a `research` removal.
#[derive(Default)]
struct Searches(Mutex<Vec<Owner>>);

#[async_trait::async_trait]
impl Research for Searches {
    async fn search(&self, owner: &Owner) {
        self.0.lock().unwrap().push(owner.clone());
    }
}

struct Env {
    db: dbtest::TestDb,
    catalog: Arc<crate::catalog::Store>,
    health: Arc<UsenetHealth>,
    searches: Arc<Searches>,
    release: Release,
    server: Server,
    layout: String,
    library: Library,
    movie: Movie,
    file_id: String,
    marker: std::path::PathBuf,
    _root: tempfile::TempDir,
}

struct Setup<'a> {
    prefix: &'a str,
    /// Video segments the server does not serve.
    missing: &'a [usize],
    action: OnUnhealthy,
    /// `usenet_downloads.verify` of the import.
    verify: Option<&'a str>,
    /// The port the client uses; `None`: the fake server's.
    port: Option<u16>,
    connections: u32,
    /// Whether the client is enabled.
    enabled: bool,
}

impl<'a> Setup<'a> {
    fn new(prefix: &'a str) -> Setup<'a> {
        Setup {
            prefix,
            missing: &[],
            action: OnUnhealthy::Research,
            verify: None,
            port: None,
            connections: 4,
            enabled: true,
        }
    }
}

fn client(port: u16, action: OnUnhealthy, connections: u32) -> ClientSettings {
    ClientSettings {
        name: "Usenet".into(),
        kind: "usenet".into(),
        host: "127.0.0.1".into(),
        port,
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
        on_demand: true,
        seed_ratio: None,
        seed_minutes: None,
        connections: Some(connections),
        verify: None,
        on_unhealthy: Some(action),
        on_import_failure: None,
        redownload_failed: None,
        repair: None,
        tags: Vec::new(),
        fast_start: Default::default(),
    }
}

/// The video of `r` as a marker layout.
fn layout_of(r: &Release) -> String {
    let items = r.files[0]
        .articles
        .iter()
        .enumerate()
        .map(|(i, a)| Segment {
            id: a.message_id.clone(),
            size: ARTICLE.min(r.files[0].len - i * ARTICLE) as u32,
            fallbacks: Vec::new(),
        })
        .collect();
    let meta = FileMeta::Nzb(NzbFile {
        segments: Segments {
            items,
            sizes_trusted: true,
            missing: Vec::new(),
            corrupt: Vec::new(),
        },
        proof: None,
    });
    base64::engine::general_purpose::STANDARD
        .encode(infinidysk_core::blob::encode_meta(&meta).unwrap())
}

/// A monitored film with one Usenet stream file, its grab and its
/// `usenet_downloads` row, a fake server, and the checker.
async fn env(setup: Setup<'_>) -> Env {
    let folder: &'static tempfile::TempDir = Box::leak(Box::new(tempfile::tempdir().unwrap()));
    engine_usenet::configure(folder.path().to_path_buf());
    let r = release(setup.prefix);
    let nntp = LoopbackServer::start(r.served(setup.missing))
        .await
        .unwrap();
    let nntp: &'static LoopbackServer = Box::leak(Box::new(nntp));
    let port = setup.port.unwrap_or(nntp.addr().port());

    let db = dbtest::open_test_db().await;
    let settings = ClientSettings {
        enabled: setup.enabled,
        ..client(port, setup.action, setup.connections)
    };
    let secret = Secret::new("");
    ClientStore::new(db.db().clone())
        .create_client("u0", &settings, &secret, Timestamp::now())
        .await
        .unwrap();
    let server = Server::of(&settings.connection(&secret));

    let catalog = Arc::new(crate::catalog::Store::new(db.db().clone()));
    let root = tempfile::tempdir().unwrap();
    let mut library = Library {
        name: "Films".into(),
        kind: KIND_MOVIES.into(),
        root_path: root.path().to_str().unwrap().into(),
        ..Library::default()
    };
    catalog.create_library(&mut library).await.unwrap();
    let mut movie = Movie {
        library_id: library.id.clone(),
        title: "The Movie".into(),
        sort_title: "The Movie".into(),
        year: 2021,
        ..Movie::default()
    };
    catalog.create_movie(&mut movie).await.unwrap();
    db.db()
        .query("UPDATE movies SET monitored = TRUE WHERE id = ?")
        .bind(movie.id.as_str())
        .execute(db.db())
        .await
        .unwrap();

    let layout = layout_of(&r);
    let rel = format!("The Movie (2021)/{TITLE}{}", stream::MARKER_EXTENSION);
    let marker = root.path().join(&rel);
    std::fs::create_dir_all(marker.parent().unwrap()).unwrap();
    let body = Marker::Usenet {
        server: server.key(),
        layout: layout.clone(),
        size: r.files[0].len as u64,
        name: r.files[0].name.clone(),
        job: Some(JOB_ID.into()),
    };
    std::fs::write(&marker, serde_json::to_string(&body).unwrap()).unwrap();
    let mut file = VideoFile {
        owner_kind: OWNER_MOVIE.into(),
        owner_id: movie.id.clone(),
        library_id: library.id.clone(),
        rel_path: rel,
        size: 100,
        mtime: Timestamp(1_000),
        version: "v1".into(),
        ..VideoFile::default()
    };
    catalog.save_video_file(&mut file, &mut []).await.unwrap();

    let now = Timestamp::now();
    GrabStore::new(db.db().clone())
        .insert(&GrabRecord {
            custom_formats: Vec::new(),
            languages: Vec::new(),
            id: "g1".into(),
            client_id: Some("u0".into()),
            client_name: "Usenet".into(),
            client_item_id: JOB_ID.into(),
            protocol: Protocol::Usenet,
            indexer_id: Some("i1".into()),
            release_title: TITLE.into(),
            guid: TITLE.into(),
            info_hash: None,
            size: None,
            quality: None,
            target: None,
            state: grab_state::IMPORTED.into(),
            message: None,
            created_at: now,
            updated_at: now,
            request_id: None,
        })
        .await
        .unwrap();
    db.db()
        .query(
            "INSERT INTO usenet_downloads (download_id, grab_id, release_title, posted_at, \
             created_at, verify) VALUES (?, 'g1', ?, ?, ?, ?)",
        )
        .bind(JOB_ID)
        .bind(TITLE)
        .bind(POSTED)
        .bind(now.0)
        .bind(setup.verify)
        .execute(db.db())
        .await
        .unwrap();

    let searches = Arc::new(Searches::default());
    let health = Arc::new(
        UsenetHealth::new(
            db.db().clone(),
            Arc::clone(&catalog),
            None,
            &moss_platform::background::Background::new(),
        )
        .with_research(Arc::clone(&searches) as Arc<dyn Research>),
    );
    Env {
        db,
        catalog,
        health,
        searches,
        release: r,
        server,
        layout,
        library,
        movie,
        file_id: file.id,
        marker,
        _root: root,
    }
}

#[derive(Debug)]
struct Row {
    state: String,
    misses: i64,
    missing_count: i64,
    last_check_at: Option<i64>,
    next_check_at: i64,
    posted_at: Option<i64>,
    last_error: Option<String>,
}

impl Env {
    async fn row(&self) -> Option<Row> {
        let r = self
            .db
            .db()
            .query(
                "SELECT state, misses, missing_count, last_check_at, next_check_at, posted_at, \
                 last_error FROM usenet_health WHERE file_id = ?",
            )
            .bind(self.file_id.as_str())
            .fetch_optional(self.db.db())
            .await
            .unwrap()?;
        Some(Row {
            state: r.get("state").unwrap(),
            misses: r.get("misses").unwrap(),
            missing_count: r.get("missing_count").unwrap(),
            last_check_at: r.get("last_check_at").unwrap(),
            next_check_at: r.get("next_check_at").unwrap(),
            posted_at: r.get("posted_at").unwrap(),
            last_error: r.get("last_error").unwrap(),
        })
    }

    async fn set(&self, sql: &str) {
        self.db
            .db()
            .query(&format!("UPDATE usenet_health SET {sql} WHERE file_id = ?"))
            .bind(self.file_id.as_str())
            .execute(self.db.db())
            .await
            .unwrap();
    }

    /// The `health_check_failed` events, as their `data`.
    async fn events(&self) -> Vec<Value> {
        self.db
            .db()
            .query("SELECT data FROM title_history WHERE event = ?")
            .bind(crate::catalog::history::event::HEALTH_CHECK_FAILED)
            .fetch_all(self.db.db())
            .await
            .unwrap()
            .iter()
            .map(|r| serde_json::from_str(&r.get::<String>("data").unwrap()).unwrap())
            .collect()
    }

    async fn removed(&self) -> bool {
        let r = self
            .db
            .db()
            .query("SELECT removed_at FROM video_files WHERE id = ?")
            .bind(self.file_id.as_str())
            .fetch_one(self.db.db())
            .await
            .unwrap();
        r.get::<Option<i64>>("removed_at").unwrap().unwrap_or(0) > 0
    }

    async fn blocked(&self) -> Vec<super::blocklist::BlockEntry> {
        Blocklist::new(self.db.db().clone()).list().await.unwrap()
    }
}

fn now() -> i64 {
    Timestamp::now().0
}

// ---- seeding ----

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn seeding_counts_a_full_import_check_as_the_first_health_check() {
    let e = env(Setup {
        verify: Some("full"),
        ..Setup::new("sf")
    })
    .await;
    assert_eq!(e.health.seed(now()).await.unwrap(), 1);
    let row = e.row().await.unwrap();
    let imported: i64 =
        e.db.db()
            .query("SELECT created_at FROM usenet_downloads WHERE download_id = ?")
            .bind(JOB_ID)
            .fetch_one(e.db.db())
            .await
            .unwrap()
            .get("created_at")
            .unwrap();
    assert_eq!(row.state, state::HEALTHY);
    assert_eq!(row.last_check_at, Some(imported));
    assert_eq!(row.posted_at, Some(POSTED));
    // The post is years old: 90 days ± 10 %.
    assert!(row.next_check_at >= imported + 81 * DAY, "{row:?}");
    assert!(row.next_check_at <= imported + 99 * DAY, "{row:?}");
    // Seeding again adds nothing.
    assert_eq!(e.health.seed(now()).await.unwrap(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn seeding_makes_a_file_without_a_full_check_due_now() {
    let e = env(Setup {
        verify: Some("sample"),
        ..Setup::new("ss")
    })
    .await;
    let at = now();
    e.health.seed(at).await.unwrap();
    let row = e.row().await.unwrap();
    assert_eq!(row.state, state::UNKNOWN);
    assert_eq!(row.last_check_at, None);
    assert_eq!(row.next_check_at, at);
    assert_eq!(
        due(e.db.db(), at, 10).await.unwrap(),
        std::slice::from_ref(&e.file_id)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn seeding_drops_the_row_of_a_file_that_left_the_catalog() {
    let e = env(Setup::new("sd")).await;
    e.health.seed(now()).await.unwrap();
    assert!(e.row().await.is_some());
    e.catalog
        .mark_file_removed(&e.file_id, Timestamp::now())
        .await
        .unwrap();
    e.health.seed(now()).await.unwrap();
    assert!(e.row().await.is_none());
}

// ---- checks ----

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_check_with_every_article_present_is_healthy() {
    let e = env(Setup::new("ch")).await;
    e.health.seed(now()).await.unwrap();
    e.set("misses = 1, state = 'suspect'").await;
    let at = now();
    let h = e.health.check(&e.file_id).await.unwrap().unwrap();
    assert_eq!(h.state, state::HEALTHY);
    let row = e.row().await.unwrap();
    assert_eq!(row.misses, 0);
    assert_eq!(row.missing_count, 0);
    assert!(row.next_check_at >= at + 81 * DAY, "{row:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_miss_makes_the_file_suspect_without_an_action() {
    let e = env(Setup {
        missing: &[5, 77],
        ..Setup::new("c1")
    })
    .await;
    e.health.seed(now()).await.unwrap();
    let at = now();
    let h = e.health.check(&e.file_id).await.unwrap().unwrap();
    assert_eq!(h.state, state::SUSPECT);
    assert_eq!(h.missing_count, 2);
    let row = e.row().await.unwrap();
    assert_eq!(row.misses, 1);
    let soon = row.next_check_at - at;
    assert!((15 * MIN..15 * MIN + 60_000).contains(&soon), "{row:?}");
    assert!(!e.removed().await);
    assert!(e.marker.exists());
    assert!(e.blocked().await.is_empty());
    assert!(e.events().await.is_empty());
    assert!(e.searches.0.lock().unwrap().is_empty());
}

/// Checks the file twice with segment 5 gone.
async fn two_misses(prefix: &str, action: OnUnhealthy) -> Env {
    let e = env(Setup {
        missing: &[5],
        action,
        ..Setup::new(prefix)
    })
    .await;
    e.health.seed(now()).await.unwrap();
    let first = e.health.check(&e.file_id).await.unwrap().unwrap();
    assert_eq!(first.state, state::SUSPECT);
    e.health.check(&e.file_id).await.unwrap();
    e
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_second_miss_with_research_blocklists_removes_and_searches() {
    let e = two_misses("cr", OnUnhealthy::Research).await;
    let blocked = e.blocked().await;
    assert_eq!(blocked.len(), 1);
    assert_eq!(blocked[0].release_title, TITLE);
    assert_eq!(blocked[0].reason, REASON);
    assert_eq!(blocked[0].grab_id.as_deref(), Some("g1"));
    assert_eq!(blocked[0].indexer_id.as_deref(), Some("i1"));
    assert!(e.removed().await);
    assert!(!e.marker.exists());
    assert!(e.row().await.is_none());
    let events = e.events().await;
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(events[0]["reason"], REASON);
    assert_eq!(events[0]["action"], "research");
    assert_eq!(events[0]["removed"], true);
    assert_eq!(events[0]["missing"], 1);
    assert_eq!(
        *e.searches.0.lock().unwrap(),
        [Owner::Movie(e.movie.id.clone())]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn research_does_not_search_an_unmonitored_film() {
    let e = env(Setup {
        missing: &[5],
        ..Setup::new("cu")
    })
    .await;
    e.db.db()
        .query("UPDATE movies SET monitored = FALSE WHERE id = ?")
        .bind(e.movie.id.as_str())
        .execute(e.db.db())
        .await
        .unwrap();
    e.health.seed(now()).await.unwrap();
    e.health.check(&e.file_id).await.unwrap();
    e.health.check(&e.file_id).await.unwrap();
    assert!(e.removed().await);
    assert_eq!(e.blocked().await.len(), 1);
    assert_eq!(e.events().await.len(), 1);
    assert!(e.searches.0.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_second_miss_with_remove_blocklists_and_removes_without_a_search() {
    let e = two_misses("cm", OnUnhealthy::Remove).await;
    assert_eq!(e.blocked().await.len(), 1);
    assert!(e.removed().await);
    assert!(!e.marker.exists());
    let events = e.events().await;
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(events[0]["action"], "remove");
    assert!(e.searches.0.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_second_miss_with_nothing_only_writes_the_history_event() {
    let e = two_misses("cn", OnUnhealthy::Nothing).await;
    assert!(e.blocked().await.is_empty());
    assert!(!e.removed().await);
    assert!(e.marker.exists());
    let row = e.row().await.unwrap();
    assert_eq!(row.state, state::UNHEALTHY);
    assert_eq!(row.misses, 2);
    assert!(row.next_check_at > now() + DAY / 2, "{row:?}");
    let events = e.events().await;
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(events[0]["action"], "nothing");
    assert_eq!(events[0]["removed"], false);
    // A later miss of a file already unhealthy writes no second event.
    e.health.check(&e.file_id).await.unwrap();
    assert_eq!(e.events().await.len(), 1);
    assert!(e.searches.0.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_blocklist_stops_a_new_grab_of_the_same_release() {
    let e = two_misses("cb", OnUnhealthy::Research).await;
    let blocklist: Vec<_> = Blocklist::new(e.db.db().clone()).blocked().await.unwrap();
    let profile: Profile = serde_json::from_value(json!({
        "name": "HD",
        "items": [{"qualities": ["webdl-1080p"], "allowed": true}],
        "cutoff": 0,
        "upgrade_allowed": false,
    }))
    .unwrap();
    let (formats, terms) = (FormatSet::default(), TermSet::default());
    let ctx = Context {
        profile: &profile,
        formats: &formats,
        terms: &terms,
        limits: &[],
        runtime_minutes: Some(100.0),
        blocklist: &blocklist,
        held: None,
        propers: Propers::default(),
        preferred_protocol: None,
        prefer_indexer_flags: false,
        anime: false,
    };
    let codes = |name: &str| -> Vec<RejectionCode> {
        decide(&ctx, &Candidate::new(name, Protocol::Usenet))
            .rejections
            .iter()
            .map(|r| r.code)
            .collect()
    };
    assert!(codes(TITLE).contains(&RejectionCode::Blocklisted));
    assert!(!codes("The.Movie.2021.1080p.WEB-DL.H.264-OTHER").contains(&RejectionCode::Blocklisted));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_connection_error_is_inconclusive_and_never_acts() {
    let closed = crate::mock::http::closed_port().await;
    let e = env(Setup {
        port: Some(closed),
        ..Setup::new("ce")
    })
    .await;
    e.health.seed(now()).await.unwrap();
    // One miss already: a failed check must not count as the second.
    e.set("state = 'suspect', misses = 1").await;
    let at = now();
    let h = tokio::time::timeout(StdDuration::from_secs(60), e.health.check(&e.file_id))
        .await
        .expect("the check ends")
        .unwrap()
        .unwrap();
    assert_eq!(h.state, state::INCONCLUSIVE);
    let row = e.row().await.unwrap();
    assert_eq!(row.misses, 1);
    let later = row.next_check_at - at;
    assert!((30 * MIN..30 * MIN + 120_000).contains(&later), "{row:?}");
    let error = row.last_error.unwrap();
    assert!(!error.contains("127.0.0.1"), "{error}");
    assert!(!e.removed().await);
    assert!(e.blocked().await.is_empty());
    assert!(e.events().await.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_check_keeps_at_most_ten_requests_in_flight() {
    let r = release("cf");
    let nntp = LoopbackServer::start(r.served(&[])).await.unwrap();
    let nntp: &'static LoopbackServer = Box::leak(Box::new(nntp));
    let proxy = counting_proxy(nntp.addr(), StdDuration::from_millis(2)).await;
    // 20 connections × 4 pipelined: the pool alone would allow 80.
    let e = env(Setup {
        port: Some(proxy.addr.port()),
        connections: 20,
        ..Setup::new("cf")
    })
    .await;
    e.health.seed(now()).await.unwrap();
    let h = e.health.check(&e.file_id).await.unwrap().unwrap();
    assert_eq!(h.state, state::HEALTHY);
    let peak = proxy.peak.load(std::sync::atomic::Ordering::SeqCst);
    assert!((2..=MAX_IN_FLIGHT).contains(&peak), "peak {peak}");

    // The proxy does see more when the bound is raised.
    let proxy = counting_proxy(nntp.addr(), StdDuration::from_millis(2)).await;
    let wide = env(Setup {
        port: Some(proxy.addr.port()),
        connections: 20,
        ..Setup::new("cf")
    })
    .await;
    let health = UsenetHealth::new(
        wide.db.db().clone(),
        Arc::clone(&wide.catalog),
        None,
        &moss_platform::background::Background::new(),
    )
    .with_in_flight(60);
    health.seed(now()).await.unwrap();
    health.check(&wide.file_id).await.unwrap();
    let peak = proxy.peak.load(std::sync::atomic::Ordering::SeqCst);
    assert!(peak > MAX_IN_FLIGHT, "peak {peak}");
}

// ---- stream signals ----

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_job_does_not_start_a_file_while_a_stream_is_open() {
    let e = env(Setup::new("cy")).await;
    e.health.seed(now()).await.unwrap();
    let open = engine_usenet::engine(&e.server).await.unwrap().activity();
    let result = e.health.tick(BUDGET, &|_| {}).await.unwrap();
    assert!(result.yielded, "{result:?}");
    assert_eq!(result.checked, 0);
    assert_eq!(result.left, 1);
    assert_eq!(e.row().await.unwrap().state, state::UNKNOWN);
    drop(open);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stream_counts_as_open_from_its_first_provider_read_until_dropped() {
    let e = env(Setup::new("co")).await;
    let engine = engine_usenet::engine(&e.server).await.unwrap();
    let mut reader = engine
        .open_blob(&e.layout, &e.release.files[0].name)
        .unwrap();
    // Nothing of the file is in the fast start store: the read goes to
    // the provider and counts the stream.
    let mut byte = [0u8; 1];
    reader.read_exact(&mut byte).await.unwrap();
    assert!(engine.busy());
    drop(reader);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_streaming_miss_makes_the_file_due_and_keeps_its_state() {
    let e = env(Setup {
        missing: &[3],
        verify: Some("full"),
        ..Setup::new("cs")
    })
    .await;
    e.health.seed(now()).await.unwrap();
    assert!(e.row().await.unwrap().next_check_at > now() + DAY);

    let engine = engine_usenet::engine(&e.server).await.unwrap();
    let mut reader = engine
        .open_blob(&e.layout, &e.release.files[0].name)
        .unwrap();
    let mut buf = Vec::new();
    reader.read_to_end(&mut buf).await.unwrap();
    drop(reader);
    // The missing article reads as zeros.
    assert!(buf[3 * ARTICLE..4 * ARTICLE].iter().all(|b| *b == 0));

    let at = now();
    assert_eq!(drain_misses(e.db.db(), at).await.unwrap(), 1);
    let row = e.row().await.unwrap();
    assert_eq!(row.next_check_at, at);
    assert_eq!(row.state, state::HEALTHY);
    // Taken once: nothing left to drain.
    assert_eq!(drain_misses(e.db.db(), at + 1).await.unwrap(), 0);
}

// Playback reads through a disabled client's provider too.

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stream_of_a_disabled_client_holds_the_job_back() {
    let e = env(Setup {
        enabled: false,
        ..Setup::new("cdy")
    })
    .await;
    e.health.seed(now()).await.unwrap();
    let open = engine_usenet::engine(&e.server).await.unwrap().activity();
    let result = e.health.tick(BUDGET, &|_| {}).await.unwrap();
    assert!(result.yielded, "{result:?}");
    assert_eq!(result.checked, 0);
    drop(open);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_streaming_miss_of_a_disabled_client_is_taken() {
    let e = env(Setup {
        missing: &[3],
        verify: Some("full"),
        enabled: false,
        ..Setup::new("cdm")
    })
    .await;
    e.health.seed(now()).await.unwrap();
    assert!(e.row().await.unwrap().next_check_at > now() + DAY);
    let engine = engine_usenet::engine(&e.server).await.unwrap();
    let mut reader = engine
        .open_blob(&e.layout, &e.release.files[0].name)
        .unwrap();
    let mut buf = Vec::new();
    reader.read_to_end(&mut buf).await.unwrap();
    drop(reader);
    let at = now();
    assert_eq!(drain_misses(e.db.db(), at).await.unwrap(), 1);
    assert_eq!(e.row().await.unwrap().next_check_at, at);
}

// ---- admin route and files listing ----

async fn call(app: &axum::Router, method: Method, uri: &str, admin: bool) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .method(method)
        .uri(uri)
        .body(Body::empty())
        .unwrap();
    with_user(
        request.extensions_mut(),
        User {
            id: "u1".into(),
            username: "u".into(),
            display_name: "U".into(),
            is_admin: admin,
        },
    );
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap()
    };
    (status, value)
}

fn router(e: &Env) -> axum::Router {
    let mut mux = api::Mux::new();
    crate::admin::titles::Handler::new(crate::admin::titles::store::Store::new(e.db.db().clone()))
        .with_catalog(Arc::clone(&e.catalog))
        .with_health(Arc::clone(&e.health))
        .routes(&mut mux);
    mux.router()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_health_check_route_checks_now_and_obeys_the_two_miss_rule() {
    let e = env(Setup {
        missing: &[5],
        ..Setup::new("ra")
    })
    .await;
    let app = router(&e);
    let uri = format!("/api/v1/admin/files/{}/health-check", e.file_id);

    let (status, _) = call(&app, Method::POST, &uri, false).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // No row yet: the route seeds, then checks. One miss: suspect only.
    let (status, body) = call(&app, Method::POST, &uri, true).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["file_id"], e.file_id.as_str());
    assert_eq!(body["health"]["state"], "suspect");
    assert_eq!(body["health"]["missing_count"], 1);
    assert!(body["health"]["last_check_at"].is_string(), "{body}");
    assert!(!e.removed().await);
    assert!(e.blocked().await.is_empty());

    // The second miss acts: the file is gone, health null.
    let (status, body) = call(&app, Method::POST, &uri, true).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["health"], Value::Null);
    assert!(e.removed().await);

    let (status, body) = call(
        &app,
        Method::POST,
        "/api/v1/admin/files/nope/health-check",
        true,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_files_listing_shows_health_and_null_for_other_files() {
    let e = env(Setup {
        verify: Some("full"),
        ..Setup::new("rf")
    })
    .await;
    std::fs::write(e._root.path().join("plain.mkv"), b"x").unwrap();
    let mut plain = VideoFile {
        owner_kind: OWNER_MOVIE.into(),
        owner_id: e.movie.id.clone(),
        library_id: e.library.id.clone(),
        rel_path: "plain.mkv".into(),
        size: 1,
        mtime: Timestamp(1_000),
        version: "v1".into(),
        ..VideoFile::default()
    };
    e.catalog
        .save_video_file(&mut plain, &mut [])
        .await
        .unwrap();
    e.health.seed(now()).await.unwrap();

    let app = router(&e);
    let (status, body) = call(
        &app,
        Method::GET,
        &format!("/api/v1/admin/movies/{}/files", e.movie.id),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let items = body["items"].as_array().unwrap();
    let by_id = |id: &str| items.iter().find(|f| f["id"] == id).unwrap().clone();
    let stream_file = by_id(&e.file_id);
    assert_eq!(stream_file["health"]["state"], "healthy");
    assert_eq!(stream_file["health"]["missing_count"], 0);
    assert!(stream_file["health"]["next_check_at"].is_string());
    assert!(stream_file["health"]["last_check_at"].is_string());
    assert_eq!(by_id(&plain.id)["health"], Value::Null);
}

// --- timed runs (question 29 (a)) --------------------------------------------

fn health_scheduler(e: &Env) -> Arc<moss_platform::tasks::Scheduler> {
    let s = Arc::new(moss_platform::tasks::Scheduler::new(
        Arc::new(moss_platform::tasks::Store::new(e.db.db().clone())),
        moss_platform::tasks::Options::default(),
    ));
    register(&s, &e.health).unwrap();
    s
}

/// No file due: the timer's start creates no job row.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_timed_start_with_no_file_due_creates_no_job() {
    let e = env(Setup {
        verify: Some("full"),
        ..Setup::new("ti")
    })
    .await;
    e.health.seed(now()).await.unwrap();
    let s = health_scheduler(&e);
    assert_eq!(start(&s).await.unwrap(), Start::Idle);
    assert!(s.store().list_jobs(&[]).await.unwrap().is_empty());

    // The idle pass still counts as the last run: it checked for work.
    let schedules = moss_platform::schedules::Registry::new();
    schedules.register(
        SCHEDULE_ID,
        "Usenet health check",
        &moss_platform::schedule::Schedule::Every(EVERY),
        true,
    );
    pass(&s, &schedules).await;
    let row = schedules.snapshot().remove(0);
    assert!(row.last_run.is_some(), "{row:?}");
    assert!(s.store().list_jobs(&[]).await.unwrap().is_empty());
}

/// A due file found healthy: the job ran and left no history.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_timed_check_that_found_every_file_healthy_leaves_no_job() {
    let e = env(Setup {
        verify: Some("sample"),
        ..Setup::new("th")
    })
    .await;
    e.health.seed(now()).await.unwrap();
    let s = health_scheduler(&e);
    let token = tokio_util::sync::CancellationToken::new();
    let run = {
        let (s, token) = (Arc::clone(&s), token.clone());
        tokio::spawn(async move { s.run(token).await })
    };
    assert_eq!(start(&s).await.unwrap(), Start::Started);
    let job = s.store().list_jobs(&[]).await.unwrap().remove(0);
    tokio::time::timeout(StdDuration::from_secs(20), s.until_job_done(&job.id))
        .await
        .expect("the job ends");
    assert_eq!(e.row().await.unwrap().state, state::HEALTHY);
    assert!(s.store().list_jobs(&[]).await.unwrap().is_empty());
    token.cancel();
    run.await.unwrap().unwrap();
}
