//! Download ahead jobs: the selection (row order, Usenet files only), the
//! switches, coalescing, the wait while busy, the wake after a saved
//! position, and the orphan sweep.

use std::collections::HashSet;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;
use std::time::Duration as StdDuration;

use tokio_util::sync::CancellationToken;

use super::fast_start::*;
use crate::clients::model::{ClientSettings, Mode};
use crate::clients::store::Store as ClientStore;
use moss_catalog::{
    Episode, Library, Movie, Season, Series, VideoFile, KIND_MOVIES, KIND_SHOWS, OWNER_EPISODE,
    OWNER_MOVIE,
};
use moss_download::engine_usenet::{self, StoredLayout, UsenetRuntime, UsenetRuntimes};
use moss_download::fast_start::{Settings, Store as FastStore};
use moss_download::usenet_testkit::{plain_layout, post, LoopbackServer};
use moss_jobs::tasks::{self as sched, Scheduler, TaskState};
use moss_platform::db::dbtest;
use moss_platform::timestamp::{Duration, Timestamp, MILLISECOND};
use moss_playback::progress::{self, Entry, Thresholds};
use moss_vodengine::storage::stream::OnDemand;

const ARTICLE: usize = 16 << 10;
const ARTICLES: usize = 8;

/// `(item id, file id)`.
type Item = (String, String);

struct Env {
    db: dbtest::TestDb,
    progress: Arc<progress::Store>,
    fast: Arc<FastStart>,
    layout: StoredLayout,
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
    wake: Arc<tokio::sync::Notify>,
    /// The downloader of the test's client.
    runtime: Arc<UsenetRuntime>,
    usenet: Arc<UsenetRuntimes>,
    _nntp: LoopbackServer,
    _folder: tempfile::TempDir,
    _root: tempfile::TempDir,
}

impl Env {
    /// An open stream on the provider of this test's client.
    async fn stream_open(&self) -> engine_usenet::Activity {
        self.runtime.activity()
    }
}

/// The on-demand Usenet client `u0` with one account on `127.0.0.1:port`.
fn client(port: u16) -> ClientSettings {
    crate::testing::usenet_client(
        "Usenet",
        Mode::OnDemand,
        vec![crate::testing::account("a0", "127.0.0.1", port, 4)],
    )
}

/// A file posted to a loopback server: its post list and the server.
async fn posted(prefix: &str) -> (StoredLayout, LoopbackServer) {
    let data: Vec<u8> = (0..(ARTICLES * ARTICLE) as u32)
        .map(|i| (i * 7 % 251) as u8)
        .collect();
    let articles = post(prefix, "a.mkv", &data, ARTICLE);
    let layout = StoredLayout::from_json(&plain_layout(&articles, data.len(), ARTICLE)).unwrap();
    let nntp = LoopbackServer::start(articles).await.unwrap();
    (layout, nntp)
}

/// The catalog row of a file at `rel` below `library` (nothing on disk).
fn file(library: &Library, owner_kind: &str, owner_id: &str, rel: &str) -> VideoFile {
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

async fn env(prefix: &str) -> Env {
    let folder = tempfile::tempdir().unwrap();
    let usenet = Arc::new(UsenetRuntimes::new(folder.path().to_path_buf()));
    let (layout, nntp) = posted(prefix).await;

    let db = dbtest::open_test_db().await;
    ClientStore::new(db.db().clone())
        .create_client(
            "u0",
            &client(nntp.addr().port()),
            &crate::testing::passwords(&[]),
            Timestamp::now(),
        )
        .await
        .unwrap();
    crate::downloaders::sync(db.db(), &usenet).await.unwrap();
    let runtime = usenet.get("u0").await.expect("the client's downloader");

    let catalog = Arc::new(moss_catalog::Store::new(db.db().clone()));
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

    let torrent = OnDemand::Torrent {
        hash: "00".repeat(20),
        file: 0,
        size: 100,
        name: "b.mkv".into(),
        client: None,
    };
    #[derive(Clone, Copy)]
    enum Kind {
        Usenet,
        Torrent,
        Disk,
    }
    let db_ = db.db().clone();
    let make = |kind: Kind, id: String| {
        let (db, usenet, layout, torrent) = (
            db_.clone(),
            Arc::clone(&usenet),
            layout.clone(),
            torrent.clone(),
        );
        async move {
            match kind {
                Kind::Usenet => {
                    crate::testing::usenet_stream(
                        &db,
                        &usenet,
                        &id,
                        &layout,
                        "a.mkv",
                        None,
                        Some("u0"),
                    )
                    .await;
                }
                Kind::Torrent => {
                    moss_vodengine::storage::stream_sources::record(&db, &id, &torrent, 1)
                        .await
                        .unwrap();
                }
                Kind::Disk => {}
            }
        }
    };

    let mut films = Vec::new();
    for (name, rel, kind) in [
        ("Movie A", "A/a.mkv", Kind::Usenet),
        ("Movie B", "B/a.mkv", Kind::Torrent),
        ("Movie C", "C/a.mkv", Kind::Disk),
    ] {
        let mut movie = Movie {
            library_id: movies.id.clone(),
            title: name.into(),
            sort_title: name.into(),
            year: 2020,
            ..Movie::default()
        };
        catalog.create_movie(&mut movie).await.unwrap();
        let mut f = file(&movies, OWNER_MOVIE, &movie.id, rel);
        catalog.save_video_file(&mut f, &mut []).await.unwrap();
        make(kind, f.id.clone()).await;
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
        let rel = format!("E{n}/a.mkv");
        let mut f = file(&shows, OWNER_EPISODE, &episode.id, &rel);
        catalog.save_video_file(&mut f, &mut []).await.unwrap();
        make(Kind::Usenet, f.id.clone()).await;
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
        Arc::clone(&usenet),
    ));
    let mut films = films.into_iter();
    let mut episodes = episodes.into_iter();
    Env {
        db,
        progress,
        fast,
        layout,
        movie_a: films.next().unwrap(),
        movie_b: films.next().unwrap(),
        movie_c: films.next().unwrap(),
        ep1: episodes.next().unwrap(),
        ep2: episodes.next().unwrap(),
        series: series.id,
        wake,
        runtime,
        usenet,
        _nntp: nntp,
        _folder: folder,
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
        format!("{}@{}", item.1, self.layout.key())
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

#[tokio::test]
async fn queueing_again_coalesces_per_file() {
    let e = env("coa").await;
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
    let e = env("bsy").await;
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

/// Reads `len` bytes at `at` of the posted file through vod's reader on a
/// blocking thread, as vod does, and checks them.
async fn play(reader: &Arc<moss_vodengine::storage::stream::BlockingReader>, at: u64, len: usize) {
    let reader = Arc::clone(reader);
    let read = tokio::task::spawn_blocking(move || {
        let mut buf = vec![0u8; len];
        reader.read_at(&mut buf, at).map(|n| (n, buf))
    })
    .await
    .unwrap()
    .unwrap();
    let want: Vec<u8> = (at..at + len as u64)
        .map(|i| (i as u32 * 7 % 251) as u8)
        .collect();
    assert!(read == (len, want), "the bytes at {at}");
}

/// Download ahead waits while a file plays and goes on once the player stops
/// reading, though vod keeps the file open: the reader's streams close
/// `IDLE_CLOSE` after its last read.
#[tokio::test]
async fn a_task_goes_on_once_playback_stops_reading() {
    use moss_vodengine::storage::stream::{
        BlockingReader, Opener, Reopen, IDLE_CLOSE, POOL_STREAMS,
    };
    let e = env("ply").await;
    // vod's open file of episode 1, through the app's opener.
    let opener: Arc<dyn Opener> = Arc::new(
        crate::streams::EngineOpener::new(tokio::runtime::Handle::current(), Arc::clone(&e.usenet))
            .with_clients(ClientStore::new(e.db.db().clone())),
    );
    let file = OnDemand::Usenet {
        file_id: e.ep1.1.clone(),
        layout_key: e.layout.key().to_string(),
        size: e.layout.size(),
        name: "a.mkv".into(),
        job: None,
        client: Some("u0".into()),
    };
    let size = e.layout.size();
    let reader = tokio::task::spawn_blocking(move || {
        let (first, runtime) = opener.open(&file).unwrap();
        let reopen: Reopen = Arc::new(move || {
            opener
                .open(&file)
                .map(|(stream, _)| stream)
                .map_err(|e| e.to_string())
        });
        BlockingReader::new(first, runtime, size).with_pool(reopen, POOL_STREAMS)
    })
    .await
    .unwrap();
    let reader = Arc::new(reader);
    play(&reader, 0, ARTICLE).await;
    assert!(e.runtime.busy(), "playing");

    let w = Want {
        file_id: e.movie_a.1.clone(),
        reason: Reason::Continue,
    };
    let fast = Arc::clone(&e.fast);
    let task = tokio::spawn(async move { fast.prefetch(&w, &CancellationToken::new()).await });
    e.runtime.wait_idle_waiters(1).await;

    // The player's last read, then nothing: the file stays open.
    tokio::time::pause();
    play(&reader, ARTICLE as u64, ARTICLE).await;
    tokio::time::advance(IDLE_CLOSE - StdDuration::from_millis(1)).await;
    assert!(e.runtime.busy());
    assert!(!task.is_finished(), "it waits while the file is read");

    tokio::time::advance(StdDuration::from_millis(1)).await;
    tokio::time::timeout(StdDuration::from_millis(1), e.runtime.wait_idle())
        .await
        .expect("idle IDLE_CLOSE after the last read");
    assert!(!e.runtime.busy());
    assert_eq!(reader.streams(), 0, "the file is open with no stream");

    tokio::time::resume();
    let outcome = tokio::time::timeout(StdDuration::from_secs(30), task)
        .await
        .expect("download ahead goes on")
        .unwrap()
        .unwrap();
    assert!(matches!(outcome, Outcome::Filled { .. }), "{outcome:?}");
}

#[tokio::test]
async fn a_saved_position_queues_the_next_episode() {
    let e = env("wak").await;
    let s = scheduler(e.db.db(), &e.fast);
    let background = moss_platform::background::Background::new();
    let timer = start_timer(
        Arc::clone(&e.fast),
        Arc::clone(&s),
        Arc::new(moss_jobs::schedules::Registry::new()),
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
async fn the_sweep_keeps_live_layouts() {
    let e = env("swp").await;
    let dir = tempfile::tempdir().unwrap();
    let store = FastStore::open(dir.path().to_path_buf(), Settings::default()).unwrap();
    let live = e.layout.key().to_string();
    store.put(&live, 1 << 20, 0, &[1; 4096]);
    store.put("orphan", 1 << 20, 0, &[2; 4096]);
    store.flushed().await;
    assert_eq!(store.stats().bytes, 8192);

    // The orphan goes, the live layout stays.
    let stores = [Arc::clone(&store)];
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
