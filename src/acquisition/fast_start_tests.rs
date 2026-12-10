//! Download ahead jobs: the selection (row order, Usenet files only), the
//! switches, coalescing, the wait while busy, the wake after a saved
//! position, and the orphan sweep.

use std::collections::HashSet;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;
use std::time::Duration as StdDuration;

use base64::Engine as _;
use infinidysk_core::{FileMeta, NzbFile, Segment, Segments};
use infinidysk_testkit::{post, LoopbackServer};
use tokio_util::sync::CancellationToken;

use super::fast_start::*;
use crate::acquisition::clients::model::{ClientSettings, FastStartFields};
use crate::acquisition::clients::store::Store as ClientStore;
use crate::catalog::{
    Episode, Library, Movie, Season, Series, VideoFile, KIND_MOVIES, KIND_SHOWS, OWNER_EPISODE,
    OWNER_MOVIE,
};
use crate::download::engine_usenet::{self, Server};
use crate::download::fast_start::{Settings, Store as FastStore};
use crate::playback::progress::{self, Entry, Thresholds};
use moss_platform::db::dbtest;
use moss_platform::secrets::Secret;
use moss_platform::tasks::{self as sched, Scheduler, TaskState};
use moss_platform::timestamp::{Duration, Timestamp, MILLISECOND};
use moss_vodengine::storage::stream::{self, Marker};

const ARTICLE: usize = 16 << 10;
const ARTICLES: usize = 8;

/// `(item id, file id)`.
type Item = (String, String);

struct Env {
    db: dbtest::TestDb,
    progress: Arc<progress::Store>,
    fast: Arc<FastStart>,
    layout: String,
    /// The Usenet marker body.
    usenet: String,
    movies: Library,
    /// A film with a Usenet file.
    movie_a: Item,
    /// A film with a torrent file.
    movie_b: Item,
    /// A film with a plain file.
    movie_c: Item,
    /// Episodes 1 and 2 of one show, Usenet files.
    ep1: Item,
    ep2: Item,
    /// The show of `ep1` and `ep2`.
    series: String,
    catalog: Arc<crate::catalog::Store>,
    wake: Arc<tokio::sync::Notify>,
    /// The provider of the client.
    server: Server,
    _root: tempfile::TempDir,
}

impl Env {
    /// An open stream on the provider of this test's client.
    async fn stream_open(&self) -> engine_usenet::Activity {
        engine_usenet::engine(&self.server)
            .await
            .unwrap()
            .activity()
    }
}

fn client(port: u16, fast_start: FastStartFields) -> ClientSettings {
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
        connections: Some(4),
        verify: None,
        on_unhealthy: None,
        on_import_failure: None,
        redownload_failed: None,
        repair: None,
        tags: Vec::new(),
        fast_start,
    }
}

/// A file posted to a loopback server: its marker layout and the port.
async fn posted(prefix: &str) -> (String, u16) {
    let data: Vec<u8> = (0..(ARTICLES * ARTICLE) as u32)
        .map(|i| (i * 7 % 251) as u8)
        .collect();
    let articles = post(prefix, "a.mkv", &data, ARTICLE);
    let meta = FileMeta::Nzb(NzbFile {
        segments: Segments {
            items: articles
                .iter()
                .map(|a| Segment {
                    id: a.message_id.clone(),
                    size: ARTICLE as u32,
                    fallbacks: Vec::new(),
                })
                .collect(),
            sizes_trusted: true,
            ..Segments::default()
        },
        proof: None,
    });
    // Lives for the test process, like the shared engine that reads it.
    let nntp: &'static LoopbackServer =
        Box::leak(Box::new(LoopbackServer::start(articles).await.unwrap()));
    let layout = base64::engine::general_purpose::STANDARD
        .encode(infinidysk_core::blob::encode_meta(&meta).unwrap());
    (layout, nntp.addr().port())
}

/// Writes `body` at `rel` below `library` and returns its catalog row.
fn file(library: &Library, owner_kind: &str, owner_id: &str, rel: &str, body: &[u8]) -> VideoFile {
    let path = std::path::Path::new(&library.root_path).join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, body).unwrap();
    VideoFile {
        owner_kind: owner_kind.into(),
        owner_id: owner_id.into(),
        library_id: library.id.clone(),
        rel_path: rel.into(),
        size: 100,
        mtime: Timestamp(1_000),
        version: "v1".into(),
        ..VideoFile::default()
    }
}

async fn env(prefix: &str, fast_start: FastStartFields) -> Env {
    let folder: &'static tempfile::TempDir = Box::leak(Box::new(tempfile::tempdir().unwrap()));
    engine_usenet::configure(folder.path().to_path_buf());
    let (layout, port) = posted(prefix).await;

    let db = dbtest::open_test_db().await;
    let settings = client(port, fast_start);
    let secret = Secret::new("");
    ClientStore::new(db.db().clone())
        .create_client("u0", &settings, &secret, Timestamp::now())
        .await
        .unwrap();
    let server = Server::of(&settings.connection(&secret));

    let catalog = Arc::new(crate::catalog::Store::new(db.db().clone()));
    let root = tempfile::tempdir().unwrap();
    let mut movies = Library {
        name: "Films".into(),
        kind: KIND_MOVIES.into(),
        root_path: root.path().join("films").to_str().unwrap().into(),
        ..Library::default()
    };
    catalog.create_library(&mut movies).await.unwrap();
    let mut shows = Library {
        name: "Shows".into(),
        kind: KIND_SHOWS.into(),
        root_path: root.path().join("shows").to_str().unwrap().into(),
        ..Library::default()
    };
    catalog.create_library(&mut shows).await.unwrap();

    let usenet = serde_json::to_string(&Marker::Usenet {
        server: server.key(),
        layout: layout.clone(),
        size: (ARTICLES * ARTICLE) as u64,
        name: "a.mkv".into(),
        job: None,
    })
    .unwrap();
    let torrent = serde_json::to_string(&Marker::Torrent {
        hash: "00".repeat(20),
        file: 0,
        size: 100,
        name: "b.mkv".into(),
    })
    .unwrap();
    let marker = |dir: &str| format!("{dir}/a{}", stream::MARKER_EXTENSION);

    let mut films = Vec::new();
    for (name, rel, body) in [
        ("Movie A", marker("A"), usenet.as_bytes()),
        ("Movie B", marker("B"), torrent.as_bytes()),
        ("Movie C", "C/a.mkv".to_string(), b"video".as_slice()),
    ] {
        let mut movie = Movie {
            library_id: movies.id.clone(),
            title: name.into(),
            sort_title: name.into(),
            year: 2020,
            ..Movie::default()
        };
        catalog.create_movie(&mut movie).await.unwrap();
        let mut f = file(&movies, OWNER_MOVIE, &movie.id, &rel, body);
        catalog.save_video_file(&mut f, &mut []).await.unwrap();
        films.push((movie.id, f.id));
    }

    let mut series = Series {
        library_id: shows.id.clone(),
        title: "Show".into(),
        sort_title: "Show".into(),
        year: 2020,
        ..Series::default()
    };
    catalog.create_series(&mut series).await.unwrap();
    let mut season = Season {
        series_id: series.id.clone(),
        number: 1,
        ..Season::default()
    };
    catalog.create_season(&mut season).await.unwrap();
    let mut episodes = Vec::new();
    for n in 1..=2 {
        let mut episode = Episode {
            season_id: season.id.clone(),
            series_id: series.id.clone(),
            number: n,
            absolute_number: n,
            title: format!("E{n}"),
            air_date: "2020-01-01".into(),
            runtime_s: 1500,
            ..Episode::default()
        };
        catalog.save_episode(&mut episode).await.unwrap();
        let rel = marker(&format!("E{n}"));
        let mut f = file(&shows, OWNER_EPISODE, &episode.id, &rel, usenet.as_bytes());
        catalog.save_video_file(&mut f, &mut []).await.unwrap();
        episodes.push((episode.id, f.id));
    }

    // Each save is one tick later, so the row order is the save order.
    let clock = Arc::new(AtomicI64::new(1_000));
    let now = Arc::new(move || Timestamp(clock.fetch_add(1, Ordering::SeqCst)));
    let wake = Arc::new(tokio::sync::Notify::new());
    let progress =
        Arc::new(progress::Store::new(db.db().clone(), Some(now)).with_saved(Arc::clone(&wake)));
    let fast = Arc::new(FastStart::new(
        db.db().clone(),
        Arc::clone(&progress),
        Arc::clone(&catalog),
        None,
        Thresholds::new(0, progress::DEFAULT_RESUME_MAX_PERCENT),
    ));
    let mut films = films.into_iter();
    let mut episodes = episodes.into_iter();
    Env {
        db,
        progress,
        fast,
        layout,
        usenet,
        movies,
        movie_a: films.next().unwrap(),
        movie_b: films.next().unwrap(),
        movie_c: films.next().unwrap(),
        ep1: episodes.next().unwrap(),
        ep2: episodes.next().unwrap(),
        series: series.id,
        catalog,
        wake,
        server,
        _root: root,
    }
}

fn scheduler(db: &moss_platform::db::Db, fast: &Arc<FastStart>) -> Arc<Scheduler> {
    let s = Arc::new(Scheduler::new(
        Arc::new(sched::Store::new(db.clone())),
        sched::Options {
            flush_interval: Duration(10 * MILLISECOND.0),
            procs: 4,
            ..sched::Options::default()
        },
    ));
    register(&s, fast).unwrap();
    s
}

impl Env {
    /// Saves a resumable position in `item`.
    async fn watch(&self, kind: &str, item: &Item) {
        self.save("", kind, item, false).await;
    }

    /// Saves a position in `item` for `user`, resumable or watched.
    async fn save(&self, user: &str, kind: &str, item: &Item, watched: bool) {
        self.progress
            .upsert(Entry {
                user_id: user.into(),
                owner_kind: kind.into(),
                owner_id: item.0.clone(),
                video_file_id: item.1.clone(),
                position_ms: 600_000,
                duration_ms: 6_000_000,
                watched,
                updated_at: Timestamp(0),
            })
            .await
            .unwrap();
    }

    /// Saves film A, episode 1, film B, film C: the row lists them newest
    /// first.
    async fn row(&self) {
        self.watch("movie", &self.movie_a).await;
        self.watch("episode", &self.ep1).await;
        self.watch("movie", &self.movie_b).await;
        self.watch("movie", &self.movie_c).await;
    }

    fn key(&self, item: &Item) -> String {
        format!("{}@{}", item.1, stream::layout_key(&self.layout))
    }

    /// The pending task keys of the active job.
    async fn pending(&self, s: &Arc<Scheduler>) -> HashSet<String> {
        let Some(job) = s.store().active_job(JOB, JOB).await.unwrap() else {
            return HashSet::new();
        };
        s.store()
            .job_tasks(&job.id, TaskState::Pending, 100)
            .await
            .unwrap()
            .into_iter()
            .map(|t| t.key)
            .collect()
    }
}

fn want(item: &Item, reason: Reason) -> (String, Reason) {
    (item.1.clone(), reason)
}

fn wants(q: &[Queued]) -> Vec<(String, Reason)> {
    q.iter()
        .map(|q| (q.want.file_id.clone(), q.want.reason))
        .collect()
}

#[tokio::test]
async fn the_selection_follows_the_row_and_keeps_only_usenet_files() {
    let e = env("sel", FastStartFields::default()).await;
    e.row().await;
    // The row: film C (plain file), film B (torrent), episode 1, film A.
    let got = e.fast.wanted().await.unwrap();
    assert_eq!(
        wants(&got),
        vec![
            want(&e.ep1, Reason::Continue),
            want(&e.ep2, Reason::NextEpisode),
            want(&e.movie_a, Reason::Continue),
        ]
    );
    let skipped = [&e.movie_b.1, &e.movie_c.1];
    assert!(got.iter().all(|q| !skipped.contains(&&q.want.file_id)));
    assert!(got
        .iter()
        .all(|q| q.layout_key == stream::layout_key(&e.layout)));
}

#[tokio::test]
async fn the_switches_choose_what_is_queued() {
    let off = env(
        "off",
        FastStartFields {
            fast_start: Some(false),
            ..FastStartFields::default()
        },
    )
    .await;
    off.row().await;
    let s = scheduler(off.db.db(), &off.fast);
    assert_eq!(off.fast.queue(&s).await.unwrap(), 0);
    assert!(s.store().active_job(JOB, JOB).await.unwrap().is_none());

    let next_only = env(
        "nxt",
        FastStartFields {
            prefetch_continue: Some(false),
            ..FastStartFields::default()
        },
    )
    .await;
    next_only.row().await;
    assert_eq!(
        wants(&next_only.fast.wanted().await.unwrap()),
        vec![want(&next_only.ep2, Reason::NextEpisode)]
    );

    let continue_only = env(
        "cnt",
        FastStartFields {
            prefetch_next_episode: Some(false),
            ..FastStartFields::default()
        },
    )
    .await;
    continue_only.row().await;
    assert_eq!(
        wants(&continue_only.fast.wanted().await.unwrap()),
        vec![
            want(&continue_only.ep1, Reason::Continue),
            want(&continue_only.movie_a, Reason::Continue),
        ]
    );
    // The task checks again (the switch may have changed since queueing).
    let w = Want {
        file_id: continue_only.ep2.1.clone(),
        reason: Reason::NextEpisode,
    };
    assert_eq!(
        continue_only
            .fast
            .prefetch(&w, &CancellationToken::new())
            .await
            .unwrap(),
        Outcome::Off
    );
}

#[tokio::test]
async fn queueing_again_coalesces_per_file() {
    let e = env("coa", FastStartFields::default()).await;
    e.row().await;
    let s = scheduler(e.db.db(), &e.fast);
    assert_eq!(e.fast.queue(&s).await.unwrap(), 3);
    assert_eq!(e.fast.queue(&s).await.unwrap(), 3);
    let expected: HashSet<String> = [&e.ep1, &e.ep2, &e.movie_a]
        .into_iter()
        .map(|i| e.key(i))
        .collect();
    assert_eq!(e.pending(&s).await, expected);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_task_waits_while_a_stream_is_open() {
    let e = env("bsy", FastStartFields::default()).await;
    let w = Want {
        file_id: e.movie_a.1.clone(),
        reason: Reason::Continue,
    };
    let open = e.stream_open().await;
    let fast = Arc::clone(&e.fast);
    let task = tokio::spawn(async move { fast.prefetch(&w, &CancellationToken::new()).await });
    tokio::time::sleep(StdDuration::from_millis(300)).await;
    assert!(!task.is_finished(), "it waits while the stream is open");
    drop(open);
    let outcome = tokio::time::timeout(StdDuration::from_secs(30), task)
        .await
        .expect("it runs once the stream closed")
        .unwrap()
        .unwrap();
    assert!(
        matches!(outcome, Outcome::Filled { bytes } if bytes > 0),
        "{outcome:?}"
    );

    // Cancelled while it waits: it ends without reading.
    let open = e.stream_open().await;
    let cancel = CancellationToken::new();
    cancel.cancel();
    let w = Want {
        file_id: e.ep1.1.clone(),
        reason: Reason::Continue,
    };
    assert_eq!(
        e.fast.prefetch(&w, &cancel).await.unwrap(),
        Outcome::Cancelled
    );
    drop(open);
}

#[tokio::test]
async fn a_saved_position_queues_the_next_episode() {
    let e = env("wak", FastStartFields::default()).await;
    let s = scheduler(e.db.db(), &e.fast);
    let background = moss_platform::background::Background::new();
    let timer = start_timer(
        Arc::clone(&e.fast),
        Arc::clone(&s),
        Arc::new(moss_platform::schedules::Registry::new()),
        Arc::clone(&e.wake),
        Timing {
            every: StdDuration::from_secs(3600),
            debounce: StdDuration::from_millis(50),
            sweep_every: StdDuration::from_secs(3600),
        },
        &background,
    );
    e.watch("episode", &e.ep1).await;
    let deadline = tokio::time::Instant::now() + StdDuration::from_secs(10);
    loop {
        let pending = e.pending(&s).await;
        if pending.contains(&e.key(&e.ep2)) {
            assert_eq!(pending.len(), 2, "{pending:?}");
            assert!(pending.contains(&e.key(&e.ep1)), "{pending:?}");
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "{pending:?}");
        tokio::time::sleep(StdDuration::from_millis(20)).await;
    }
    background.cancel();
    timer.await.unwrap();
}

#[tokio::test]
async fn the_sweep_keeps_live_layouts_and_skips_on_an_error() {
    let e = env("swp", FastStartFields::default()).await;
    let dir = tempfile::tempdir().unwrap();
    let store = FastStore::open(dir.path().to_path_buf(), Settings::default()).unwrap();
    let live = stream::layout_key(&e.layout);
    store.put(&live, 1 << 20, 0, &[1; 4096]);
    store.put("orphan", 1 << 20, 0, &[2; 4096]);
    let deadline = tokio::time::Instant::now() + StdDuration::from_secs(10);
    while store.stats().bytes < 8192 {
        assert!(tokio::time::Instant::now() < deadline);
        tokio::time::sleep(StdDuration::from_millis(20)).await;
    }

    // A marker that cannot be read: nothing is dropped.
    let rel = format!("D/a{}", stream::MARKER_EXTENSION);
    let mut broken = file(&e.movies, OWNER_MOVIE, &e.movie_c.0, &rel, b"not json");
    crate::catalog::Store::new(e.db.db().clone())
        .save_video_file(&mut broken, &mut [])
        .await
        .unwrap();
    let stores = [Arc::clone(&store)];
    assert!(sweep(e.db.db(), &stores).await.is_err());
    let mut keys = store.keys();
    keys.sort();
    let mut both = vec![live.clone(), "orphan".to_string()];
    both.sort();
    assert_eq!(keys, both);

    // Readable again: the orphan goes, the live layout stays.
    file(
        &e.movies,
        OWNER_MOVIE,
        &e.movie_c.0,
        &rel,
        e.usenet.as_bytes(),
    );
    sweep(e.db.db(), &stores).await.unwrap();
    assert_eq!(store.keys(), vec![live]);
}

/// The job result is an object tagged by `outcome`, never a bare string.
#[test]
fn outcomes_serialize_as_tagged_objects() {
    assert_eq!(
        serde_json::to_value(Outcome::Full).unwrap(),
        serde_json::json!({"outcome": "full"})
    );
    assert_eq!(
        serde_json::to_value(Outcome::Filled { bytes: 5 }).unwrap(),
        serde_json::json!({"outcome": "filled", "bytes": 5})
    );
    assert_eq!(
        serde_json::to_value(Outcome::NotUsenet).unwrap(),
        serde_json::json!({"outcome": "not_usenet"})
    );
}

#[path = "fast_start_http_tests.rs"]
mod routes;
