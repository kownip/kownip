//! The built-in Usenet engine against the loopback NNTP server: a
//! posted file is imported, then downloaded whole or read on demand.

use crate::engine_usenet::layouts::StoredLayout;
use std::fmt::Write as _;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncSeekExt};

use super::engine_usenet::{
    safe, JobState, Level, Patch, Pause, Server, UsenetEngine, UsenetRuntime, DEFAULT_CONNECTIONS,
    STREAM_PREFIX, WAITING_STEP,
};
use super::usenet_testkit::{plain_layout, post, Article, Impairment, LoopbackServer};
use super::ItemStatus;
use super::Verify;

const ARTICLE: usize = 16 << 10;

/// `len` bytes behind a Matroska signature, so the planner sees a video.
fn mkv(len: usize) -> Vec<u8> {
    let mut data: Vec<u8> = (0..len as u32).map(|i| (i * 13 % 241) as u8).collect();
    data[..4].copy_from_slice(&[0x1A, 0x45, 0xDF, 0xA3]);
    data
}

/// An NZB for one posted file, segment sizes padded like yEnc overhead.
fn nzb(name: &str, articles: &[Article], len: usize) -> Vec<u8> {
    nzb_sized(name, articles, len, ARTICLE)
}

/// [`nzb`] for articles of `article` bytes.
fn nzb_sized(name: &str, articles: &[Article], len: usize, article: usize) -> Vec<u8> {
    let mut xml = String::from("<?xml version=\"1.0\"?>\n<nzb>\n");
    write!(
        xml,
        "<file poster=\"p\" date=\"0\" subject=\"{name}\"><groups><group>a.b</group></groups><segments>"
    )
    .unwrap();
    for (i, a) in articles.iter().enumerate() {
        let payload = article.min(len - i * article);
        let bytes = payload + payload / 50 + 1;
        write!(
            xml,
            "<segment bytes=\"{bytes}\" number=\"{}\">{}</segment>",
            i + 1,
            a.message_id
        )
        .unwrap();
    }
    xml.push_str("</segments></file>\n</nzb>\n");
    xml.into_bytes()
}

fn server(port: u16) -> Server {
    Server {
        host: "127.0.0.1".into(),
        port,
        tls: false,
        username: String::new(),
        password: String::new(),
        connections: 4,
        fast_start: Default::default(),
    }
}

async fn wait_done(engine: &UsenetEngine, id: &str) -> super::DownloadItem {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        let item = engine
            .items("kownip")
            .into_iter()
            .find(|i| i.id == id)
            .expect("the job is listed");
        if matches!(item.status, ItemStatus::Completed | ItemStatus::Failed) {
            return item;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the job did not finish"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn start_runtime(
    server: &Server,
    folder: std::path::PathBuf,
) -> (Arc<UsenetRuntime>, Arc<UsenetEngine>) {
    let runtime = Arc::new(UsenetRuntime::new(folder));
    runtime.sync_providers(vec![server.clone()]).await.unwrap();
    let engine = runtime.engine(server).await.unwrap();
    (runtime, engine)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_post_is_downloaded_or_read_on_demand() {
    let data = mkv(100_000);
    let articles = post("m", "movie.mkv", &data, ARTICLE);
    let xml = nzb("movie.mkv", &articles, data.len());
    let nntp = LoopbackServer::start(articles).await.unwrap();
    let folder = tempfile::tempdir().unwrap();
    let (runtime, engine) =
        start_runtime(&server(nntp.addr().port()), folder.path().to_path_buf()).await;

    // Download mode: the file lands in the job folder.
    let id = engine
        .add(&xml, "The.Movie.2021", "kownip", false, Verify::Full)
        .unwrap();
    let item = wait_done(&engine, &id).await;
    assert_eq!(item.status, ItemStatus::Completed, "{:?}", item.message);
    let dir = std::path::PathBuf::from(item.output_path.unwrap());
    assert_eq!(dir, folder.path().join("kownip").join("The.Movie.2021"));
    let written: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(written.len(), 1, "{written:?}");
    assert_eq!(std::fs::read(&written[0]).unwrap(), data);

    // On demand: the layout is kept and bytes are read as asked.
    let id = engine
        .add(&xml, "The.Movie.2021.OD", "kownip", true, Verify::Full)
        .unwrap();
    let item = wait_done(&engine, &id).await;
    assert_eq!(item.status, ItemStatus::Completed, "{:?}", item.message);
    assert_eq!(
        item.output_path.as_deref(),
        Some(format!("{STREAM_PREFIX}{id}").as_str())
    );
    let files = engine.files(&id).unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].1.size(), data.len() as u64);
    let mut reader = runtime
        .open_stored(&files[0].1, &files[0].0, Some(&id))
        .await
        .unwrap();
    reader.seek(std::io::SeekFrom::Start(40_000)).await.unwrap();
    let mut buf = vec![0u8; 30_000];
    reader.read_exact(&mut buf).await.unwrap();
    assert_eq!(buf, data[40_000..70_000]);

    engine.remove(&id, true).await.unwrap();
    assert!(engine.items("kownip").iter().all(|i| i.id != id));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn jobs_survive_a_restart() {
    let data = mkv(60_000);
    let articles = post("r", "movie.mkv", &data, ARTICLE);
    let xml = nzb("movie.mkv", &articles, data.len());
    let nntp = LoopbackServer::start(articles).await.unwrap();
    let folder = tempfile::tempdir().unwrap();
    let (first_rt, first) =
        start_runtime(&server(nntp.addr().port()), folder.path().to_path_buf()).await;
    let id = first
        .add(&xml, "Kept", "kownip", true, Verify::Full)
        .unwrap();
    assert_eq!(wait_done(&first, &id).await.status, ItemStatus::Completed);
    drop(first);
    drop(first_rt);

    let (second_rt, second) =
        start_runtime(&server(nntp.addr().port()), folder.path().to_path_buf()).await;
    let item = second
        .items("kownip")
        .into_iter()
        .find(|i| i.id == id)
        .expect("the job is back");
    assert_eq!(item.status, ItemStatus::Completed);
    let files = second.files(&id).unwrap();
    let mut reader = second_rt
        .open_stored(&files[0].1, &files[0].0, Some(&id))
        .await
        .unwrap();
    let mut buf = vec![0u8; 1000];
    reader.read_exact(&mut buf).await.unwrap();
    assert_eq!(buf, data[..1000]);
    second.remove(&id, true).await.unwrap();
    assert!(!folder
        .path()
        .join(".jobs")
        .join(safe(second.key()))
        .join(format!("{id}.json"))
        .exists());
}

#[test]
fn server_of_uses_the_set_connections() {
    let mut c = crate::Connection {
        host: "news.example".into(),
        port: 563,
        tls: true,
        connections: None,
        ..Default::default()
    };
    assert_eq!(Server::of(&c).connections, DEFAULT_CONNECTIONS);
    c.connections = Some(30);
    assert_eq!(Server::of(&c).connections, 30);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_playback_read_keeps_the_window_in_flight() {
    // 8 MiB in 256 KiB articles.
    let article = 256 << 10;
    let data = mkv(8 << 20);
    let articles = post("w", "movie.mkv", &data, article);
    let xml = nzb_sized("movie.mkv", &articles, data.len(), article);

    // Import on one provider; read the kept layout through another that
    // answers each BODY after 20 ms and counts its connections.
    let import = LoopbackServer::start(articles.clone()).await.unwrap();
    let folder = tempfile::tempdir().unwrap();
    let (_first_rt, first) =
        start_runtime(&server(import.addr().port()), folder.path().to_path_buf()).await;
    let id = first
        .add(&xml, "Window", "kownip", true, Verify::Full)
        .unwrap();
    assert_eq!(wait_done(&first, &id).await.status, ItemStatus::Completed);
    let files = first.files(&id).unwrap();

    let impairment = Impairment {
        response_delay: Duration::from_millis(20),
        ..Default::default()
    };
    let nntp = LoopbackServer::start_impaired(articles, impairment)
        .await
        .unwrap();
    let other = tempfile::tempdir().unwrap();
    let reading = Server {
        connections: 16,
        ..server(nntp.addr().port())
    };
    let (rt, _engine) = start_runtime(&reading, other.path().to_path_buf()).await;
    let mut reader = rt
        .open_stored(&files[0].1, &files[0].0, None)
        .await
        .unwrap();
    let mut got = Vec::new();
    reader.read_to_end(&mut got).await.unwrap();
    assert!(got == data, "the bytes read back as posted");
    // The analysis reader held exactly 2 articles in flight, so 2 sockets.
    let peak = nntp.peak_connections();
    assert!(peak > 2, "{peak} connections at most");
}

// --- verify at grab, and the PAR2 set ---

// ---- kept-open connections ----

fn kept(port: u16, connections: usize, idle_connections: u32) -> Server {
    let mut server = Server {
        connections,
        ..server(port)
    };
    server.fast_start.idle_connections = idle_connections;
    server
}

/// Waits until the server has exactly `n` connections open.
async fn open_now(nntp: &LoopbackServer, n: usize) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while nntp.open_connections() != n {
        assert!(
            tokio::time::Instant::now() < deadline,
            "{} connections open, not {n}",
            nntp.open_connections()
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stop_closes_the_kept_open_connections() {
    let folder = tempfile::tempdir().unwrap();
    let runtime = Arc::new(UsenetRuntime::new(folder.path().to_path_buf()));
    let nntp = LoopbackServer::start(Vec::new()).await.unwrap();
    let server = kept(nntp.addr().port(), 4, 2);
    runtime.engine(&server).await.unwrap();
    open_now(&nntp, 2).await;
    assert!(runtime.stop(&server.key()).await);
    open_now(&nntp, 0).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_usenet_runtimes_are_isolated_in_the_same_process() {
    let data_a = mkv(32_000);
    let data_b = mkv(32_000)
        .into_iter()
        .map(|b| b ^ 0x5A)
        .collect::<Vec<_>>();
    let articles_a = post("iso-a", "a.mkv", &data_a, ARTICLE);
    let articles_b = post("iso-b", "b.mkv", &data_b, ARTICLE);
    let xml_a = nzb("a.mkv", &articles_a, data_a.len());
    let layout_a = plain_layout(&articles_a, data_a.len(), ARTICLE);

    let nntp_a = LoopbackServer::start(articles_a).await.unwrap();
    let nntp_b = LoopbackServer::start(articles_b).await.unwrap();
    let srv_a = server(nntp_a.addr().port());
    let srv_b = server(nntp_b.addr().port());

    let folder_a = tempfile::tempdir().unwrap();
    let folder_b = tempfile::tempdir().unwrap();
    let rt_a = Arc::new(UsenetRuntime::new(folder_a.path().to_path_buf()));
    let rt_b = Arc::new(UsenetRuntime::new(folder_b.path().to_path_buf()));

    let settled_a = Arc::new(AtomicUsize::new(0));
    let settled_b = Arc::new(AtomicUsize::new(0));
    {
        let c = Arc::clone(&settled_a);
        rt_a.on_settled(move || {
            c.fetch_add(1, Ordering::SeqCst);
        });
    }
    {
        let c = Arc::clone(&settled_b);
        rt_b.on_settled(move || {
            c.fetch_add(1, Ordering::SeqCst);
        });
    }

    rt_a.sync_providers(vec![srv_a.clone()]).await.unwrap();
    rt_b.sync_providers(vec![srv_b.clone()]).await.unwrap();

    // Patches are isolated per runtime.
    let seg_id = format!("patch-{}", srv_a.port);
    let patch_rel = "job-a/0.bin".to_string();
    let patch_file = rt_a.patches_dir().join(&patch_rel);
    std::fs::create_dir_all(patch_file.parent().unwrap()).unwrap();
    std::fs::write(&patch_file, b"repaired").unwrap();
    rt_a.add_patches(
        "job-a",
        vec![Patch {
            message_id: seg_id.clone(),
            path: patch_rel,
            offset: 0,
            length: 8,
            file_size: 8,
        }],
    );
    assert!(rt_a.patched(&seg_id));
    assert!(!rt_b.patched(&seg_id));

    // Engine lookup & callback firing are isolated per runtime.
    let eng_a = rt_a.engine(&srv_a).await.unwrap();
    assert!(rt_b.running(&srv_a.key()).await.is_none());
    let id = eng_a
        .add(&xml_a, "Iso.A", "kownip", true, Verify::Full)
        .unwrap();
    assert_eq!(wait_done(&eng_a, &id).await.status, ItemStatus::Completed);
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(settled_a.load(Ordering::SeqCst) >= 1);
    assert_eq!(settled_b.load(Ordering::SeqCst), 0);

    // Providers are isolated per runtime: rt_a reads real bytes with zero misses;
    // rt_b only knows srv_b, so playback zero-fills + records a miss on rt_b alone,
    // and strict reading fails on rt_b while succeeding on rt_a.
    let mut reader_a = rt_a
        .open_stored(
            &StoredLayout::from_json(&layout_a).unwrap(),
            "a.mkv",
            Some(&id),
        )
        .await
        .unwrap();
    let mut buf = Vec::new();
    reader_a.read_to_end(&mut buf).await.unwrap();
    assert_eq!(buf, data_a);
    assert!(rt_a.take_misses().is_empty());

    let mut reader_b = rt_b
        .open_stored(&StoredLayout::from_json(&layout_a).unwrap(), "a.mkv", None)
        .await
        .unwrap();
    let mut dummy = Vec::new();
    reader_b.read_to_end(&mut dummy).await.unwrap();
    assert_eq!(dummy, vec![0u8; data_a.len()]);
    assert!(!rt_b.take_misses().is_empty());
    assert!(rt_a.take_misses().is_empty());

    let mut strict_b = rt_b
        .open_window(&StoredLayout::from_json(&layout_a).unwrap(), 1)
        .unwrap();
    let mut strict_buf = vec![0u8; 64];
    assert!(strict_b.read_exact(&mut strict_buf).await.is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn second_engine_on_same_runtime_does_not_resume_first_engines_jobs() {
    let data = mkv(ARTICLE * 8);
    let articles = post("shared-rt", "movie.mkv", &data, ARTICLE);
    let xml = nzb("movie.mkv", &articles, data.len());
    let nntp_a = LoopbackServer::start(articles.clone()).await.unwrap();
    let nntp_b = LoopbackServer::start(Vec::new()).await.unwrap();
    let srv_a = server(nntp_a.addr().port());
    let srv_b = server(nntp_b.addr().port());

    let folder = tempfile::tempdir().unwrap();
    let runtime = Arc::new(UsenetRuntime::new(folder.path().to_path_buf()));
    let settled = Arc::new(AtomicUsize::new(0));
    {
        let c = Arc::clone(&settled);
        runtime.on_settled(move || {
            c.fetch_add(1, Ordering::SeqCst);
        });
    }
    runtime
        .sync_providers(vec![srv_a.clone(), srv_b.clone()])
        .await
        .unwrap();

    // Start Engine A and pause its download mid-flight after `<id>.json` is saved.
    let eng_a = runtime.engine(&srv_a).await.unwrap();
    let (arrived, release) = nntp_a.hold_article(&articles[5].message_id);
    let id = eng_a
        .add(&xml, "Scoped.Job", "kownip", false, Verify::Full)
        .unwrap();
    tokio::time::timeout(Duration::from_secs(10), arrived)
        .await
        .expect("download reaches held middle segment")
        .unwrap();

    assert!(folder
        .path()
        .join(".jobs")
        .join(safe(eng_a.key()))
        .join(format!("{id}.json"))
        .exists());

    // Starting Engine B on the same runtime must NOT load or run Engine A's job.
    let eng_b = runtime.engine(&srv_b).await.unwrap();
    assert!(eng_b.items("kownip").is_empty());
    assert_eq!(
        runtime.with_job(&id).await.map(|e| e.key().to_string()),
        Some(eng_a.key().to_string())
    );

    let _ = release.send(());
    let item = wait_done(&eng_a, &id).await;
    assert_eq!(item.status, ItemStatus::Completed, "{:?}", item.message);
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(settled.load(Ordering::SeqCst), 1);
    assert!(eng_b.items("kownip").is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn remove_active_download_cancels_task_and_deletes_state_and_files() {
    let data = mkv(ARTICLE * 8);
    let articles = post("cancel-dl", "movie.mkv", &data, ARTICLE);
    let xml = nzb("movie.mkv", &articles, data.len());
    let nntp = LoopbackServer::start(articles.clone()).await.unwrap();
    let srv = server(nntp.addr().port());
    let folder = tempfile::tempdir().unwrap();
    let (_rt, engine) = start_runtime(&srv, folder.path().to_path_buf()).await;

    let (arrived, release) = nntp.hold_article(&articles[5].message_id);
    let id = engine
        .add(&xml, "Cancel.Download", "kownip", false, Verify::Full)
        .unwrap();
    tokio::time::timeout(Duration::from_secs(10), arrived)
        .await
        .expect("download reaches held middle segment")
        .unwrap();

    let job_dir = folder.path().join("kownip").join("Cancel.Download");
    let partial = job_dir.join("Cancel.Download.kownip-partial");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !partial.exists() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "partial download never created partial file"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    tokio::time::timeout(Duration::from_secs(5), engine.remove(&id, true))
        .await
        .expect("remove cancels active download promptly")
        .unwrap();

    // Releasing the held article after removal must not resurrect files or JSON.
    let _ = release.send(());
    tokio::time::sleep(Duration::from_millis(50)).await;

    let job_file = folder
        .path()
        .join(".jobs")
        .join(safe(engine.key()))
        .join(format!("{id}.json"));
    assert!(!job_file.exists(), "job json must stay deleted");
    assert!(!job_file.with_extension("json.tmp").exists());
    assert!(!job_dir.exists(), "job dir must stay deleted");

    let (_rt2, fresh) = start_runtime(&srv, folder.path().to_path_buf()).await;
    assert!(fresh.items("kownip").is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn remove_importing_job_mid_plan_or_retry_wait_never_resurrects_json() {
    // 1. Mid-plan cancellation when first article is held on NNTP.
    let data = mkv(ARTICLE);
    let articles = post("cancel-plan", "movie.mkv", &data, ARTICLE);
    let xml = nzb("movie.mkv", &articles, data.len());
    let nntp = LoopbackServer::start(articles.clone()).await.unwrap();
    let srv = server(nntp.addr().port());
    let folder = tempfile::tempdir().unwrap();
    let (_rt, engine) = start_runtime(&srv, folder.path().to_path_buf()).await;

    let (arrived, release) = nntp.hold_article(&articles[0].message_id);
    let id = engine
        .add(&xml, "Cancel.Plan", "kownip", false, Verify::Full)
        .unwrap();
    tokio::time::timeout(Duration::from_secs(10), arrived)
        .await
        .expect("plan requests first article")
        .unwrap();

    tokio::time::timeout(Duration::from_secs(5), engine.remove(&id, true))
        .await
        .expect("remove cancels mid-plan promptly")
        .unwrap();
    let _ = release.send(());
    tokio::time::sleep(Duration::from_millis(50)).await;

    let job_file = folder
        .path()
        .join(".jobs")
        .join(safe(engine.key()))
        .join(format!("{id}.json"));
    assert!(!job_file.exists(), "mid-plan job json must not resurrect");

    // 2. Mid-retry-wait cancellation when providers are unavailable.
    let closed_port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let offline = server(closed_port);
    let folder2 = tempfile::tempdir().unwrap();
    let (_rt2, engine2) = start_runtime(&offline, folder2.path().to_path_buf()).await;
    engine2.set_retry_delays(vec![Duration::from_secs(30)]);
    let id2 = engine2
        .add(&xml, "Cancel.RetryWait", "kownip", false, Verify::Full)
        .unwrap();

    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        if engine2
            .items("kownip")
            .into_iter()
            .any(|i| i.id == id2 && i.step.as_deref() == Some(WAITING_STEP))
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "job never entered retry wait"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    tokio::time::timeout(Duration::from_secs(5), engine2.remove(&id2, true))
        .await
        .expect("remove cancels retry wait promptly")
        .unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;
    let job_file2 = folder2
        .path()
        .join(".jobs")
        .join(safe(engine2.key()))
        .join(format!("{id2}.json"));
    assert!(
        !job_file2.exists(),
        "retry-wait job json must not resurrect"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_sync_providers_and_engine_calls_converge_to_synced() {
    let srv1 = server(11191);
    let srv2 = server(11192);
    let srv3 = server(11193);

    for _ in 0..8 {
        let folder = tempfile::tempdir().unwrap();
        let runtime = Arc::new(UsenetRuntime::new(folder.path().to_path_buf()));

        let mut tasks = tokio::task::JoinSet::new();
        for round in 0..6 {
            let rt = Arc::clone(&runtime);
            let s1 = srv1.clone();
            let s2 = srv2.clone();
            tasks.spawn(async move {
                let list = match round % 3 {
                    0 => vec![s1],
                    1 => vec![s2],
                    _ => vec![s1, s2],
                };
                rt.sync_providers(list).await.unwrap();
            });
        }
        for s in [&srv1, &srv3] {
            let rt = Arc::clone(&runtime);
            let srv = s.clone();
            tasks.spawn(async move {
                let _ = rt.engine(&srv).await.unwrap();
            });
        }
        while let Some(res) = tasks.join_next().await {
            res.unwrap();
        }

        let synced = runtime.synced_provider_keys().expect("sync_providers ran");
        assert_eq!(runtime.provider_keys(), synced);
        assert_eq!(runtime.client_provider_keys(), synced);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_refused_post_fails_with_the_reason_alone() {
    let data = mkv(100_000);
    let articles = post("m", "movie.mkv", &data, ARTICLE);
    let xml = nzb("movie.mkv", &articles, data.len());
    let mut served = articles.clone();
    served.remove(2);
    let nntp = LoopbackServer::start(served).await.unwrap();
    let folder = tempfile::tempdir().unwrap();
    let (_runtime, engine) =
        start_runtime(&server(nntp.addr().port()), folder.path().to_path_buf()).await;

    let id = engine
        .add(&xml, "The.Movie.2021", "kownip", false, Verify::Full)
        .unwrap();
    let item = wait_done(&engine, &id).await;
    assert_eq!(item.status, ItemStatus::Failed);
    // The message is the reason alone, without the file it names.
    let message = item.message.expect("a message");
    assert!(message.starts_with("Missing articles"), "{message}");
    assert!(!message.contains(".mkv"), "{message}");
}

/// The download client's provider account changed (here its user name): the
/// jobs of the old key's engine move to the new key's engine, which finishes
/// them. Before, the jobs stayed in the old key's folder, which no engine
/// read, and their grabs were lost.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_account_change_moves_the_jobs_to_the_new_key() {
    let data = mkv(ARTICLE * 8);
    let articles = post("rekey", "movie.mkv", &data, ARTICLE);
    let xml = nzb("movie.mkv", &articles, data.len());
    let nntp = LoopbackServer::start(articles.clone()).await.unwrap();
    let old = Server {
        username: "old".into(),
        ..server(nntp.addr().port())
    };
    let new = Server {
        username: "new".into(),
        ..old.clone()
    };
    let folder = tempfile::tempdir().unwrap();
    let runtime = Arc::new(UsenetRuntime::new(folder.path().to_path_buf()));
    runtime.sync_providers(vec![old.clone()]).await.unwrap();
    let engine = runtime.engine(&old).await.unwrap();
    let (arrived, release) = nntp.hold_article(&articles[5].message_id);
    let id = engine
        .add(&xml, "Moved.Job", "kownip", false, Verify::Full)
        .unwrap();
    tokio::time::timeout(Duration::from_secs(10), arrived)
        .await
        .expect("download reaches held middle segment")
        .unwrap();
    let old_dir = folder.path().join(".jobs").join(safe(&old.key()));
    assert!(old_dir.join(format!("{id}.json")).exists());

    runtime.sync_providers(vec![new.clone()]).await.unwrap();
    let rekey = {
        let runtime = Arc::clone(&runtime);
        let new = new.clone();
        let old = old.key();
        tokio::spawn(async move { runtime.rekey(&old, &new).await })
    };
    let _ = release.send(());
    rekey.await.unwrap().unwrap();
    drop(engine);

    assert!(runtime.running(&old.key()).await.is_none());
    assert!(!old_dir.exists(), "the old key's folder is gone");
    let moved = runtime
        .with_job(&id)
        .await
        .expect("a running engine has the job");
    assert_eq!(moved.key(), new.key());
    let item = wait_done(&moved, &id).await;
    assert_eq!(item.status, ItemStatus::Completed, "{:?}", item.message);
}

/// A rekey moves only the jobs the old engine still holds. A `<id>.json`
/// that it does not hold (a `remove` took the job out and has not yet
/// deleted the file) is deleted, not moved: the removed download does not
/// come back on the new key. After the rekey, the old engine adds nothing
/// (a grab that still holds it gets an error, not a job in a folder that no
/// engine reads).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_account_change_moves_only_the_held_jobs_and_retires_the_old_engine() {
    let data = mkv(ARTICLE * 4);
    let articles = post("retire", "movie.mkv", &data, ARTICLE);
    let xml = nzb("movie.mkv", &articles, data.len());
    let nntp = LoopbackServer::start(articles.clone()).await.unwrap();
    let old = Server {
        username: "old".into(),
        ..server(nntp.addr().port())
    };
    let new = Server {
        username: "new".into(),
        ..old.clone()
    };
    let folder = tempfile::tempdir().unwrap();
    let runtime = Arc::new(UsenetRuntime::new(folder.path().to_path_buf()));
    runtime.sync_providers(vec![old.clone()]).await.unwrap();
    let engine = runtime.engine(&old).await.unwrap();
    let (_arrived, release) = nntp.hold_article(&articles[1].message_id);
    let id = engine
        .add(&xml, "Held.Job", "kownip", false, Verify::Full)
        .unwrap();
    let old_dir = folder.path().join(".jobs").join(safe(&old.key()));
    let new_dir = folder.path().join(".jobs").join(safe(&new.key()));
    std::fs::copy(
        old_dir.join(format!("{id}.json")),
        old_dir.join("removing.json"),
    )
    .unwrap();

    runtime.sync_providers(vec![new.clone()]).await.unwrap();
    let rekey = {
        let runtime = Arc::clone(&runtime);
        let new = new.clone();
        let old = old.key();
        tokio::spawn(async move { runtime.rekey(&old, &new).await })
    };
    let _ = release.send(());
    rekey.await.unwrap().unwrap();

    assert!(
        new_dir.join(format!("{id}.json")).exists(),
        "the held job moved"
    );
    assert!(
        !new_dir.join("removing.json").exists() && !old_dir.join("removing.json").exists(),
        "a job the engine let go of is not moved"
    );
    assert!(runtime.with_job("removing").await.is_none());
    let refused = engine.add(&xml, "Late.Job", "kownip", false, Verify::Full);
    assert!(refused.is_err(), "the retired engine adds nothing");
    assert!(
        !old_dir.exists(),
        "nothing was written to the old key's folder"
    );
}

/// Fires each time a job of `runtime` completes or fails.
fn settled(runtime: &UsenetRuntime) -> Arc<tokio::sync::Notify> {
    let settled = Arc::new(tokio::sync::Notify::new());
    let hook = Arc::clone(&settled);
    runtime.on_settled(move || hook.notify_one());
    settled
}

/// `f`, failing the test if it takes over 30 s.
async fn within<T>(f: impl std::future::Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(30), f)
        .await
        .expect("did not happen in time")
}

fn downloaded(folder: &std::path::Path, job: &str) -> Vec<u8> {
    let dir = folder.join("kownip").join(job);
    let files: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(files.len(), 1, "{files:?}");
    std::fs::read(&files[0]).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_download_shows_in_the_snapshot_by_server_job_and_rate() {
    let data = mkv(ARTICLE * 8);
    let articles = post("snap", "movie.mkv", &data, ARTICLE);
    let xml = nzb("movie.mkv", &articles, data.len());
    let nntp = LoopbackServer::start(articles).await.unwrap();
    let folder = tempfile::tempdir().unwrap();
    let (runtime, engine) =
        start_runtime(&server(nntp.addr().port()), folder.path().to_path_buf()).await;
    let settled = settled(&runtime);

    let idle = runtime.snapshot().await;
    assert!(!idle.paused && idle.jobs.is_empty() && idle.warnings.is_empty());
    assert_eq!(idle.speed_limit_bytes_per_second, None);
    assert_eq!(idle.rate_history.len(), 300);
    assert_eq!(idle.working_folder, folder.path());
    assert!(idle.free_bytes.is_some_and(|free| free > 0));
    assert_eq!(idle.servers.len(), 1);
    assert_eq!(idle.servers[0].key, server(nntp.addr().port()).key());
    assert_eq!(idle.servers[0].articles.ok, 0);

    let id = engine
        .add(&xml, "The.Movie.2021", "kownip", false, Verify::Full)
        .unwrap();
    within(settled.notified()).await;

    let snapshot = runtime.snapshot().await;
    let [job] = snapshot.jobs.as_slice() else {
        panic!("one job: {:?}", snapshot.jobs)
    };
    assert_eq!(job.id, id);
    assert_eq!(job.state, JobState::Completed);
    assert_eq!(job.articles_done, 8);
    assert_eq!(job.articles_missing, 0);
    assert_eq!(job.total_bytes, Some(data.len() as u64));
    assert_eq!(job.remaining_bytes, Some(0));
    assert!(job.finished_at.is_some_and(|at| at >= job.added_at));
    assert_eq!(snapshot.remaining_bytes, 0);
    assert_eq!(snapshot.downloads, 0);

    // Every written byte is in the history, in the last seconds.
    assert_eq!(snapshot.rate_history.iter().sum::<u64>(), data.len() as u64);
    // The server counted the articles of the check and of the download, and their bytes.
    let server = &snapshot.servers[0];
    assert!(server.articles.ok >= 8, "{:?}", server.articles);
    assert_eq!((server.articles.missing, server.articles.failed), (0, 0));
    assert!(server.bytes >= data.len() as u64);
    assert_eq!(server.error, None);
    assert!(snapshot.warnings.is_empty(), "{:?}", snapshot.warnings);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_missing_article_fails_the_job_and_is_counted_and_warned_about() {
    let data = mkv(ARTICLE * 8);
    let articles = post("gone", "movie.mkv", &data, ARTICLE);
    let xml = nzb("movie.mkv", &articles, data.len());
    // The header check reads the first articles and the tail; the fourth is only
    // reached by the download.
    let mut served = articles.clone();
    served.remove(4);
    let nntp = LoopbackServer::start(served).await.unwrap();
    let folder = tempfile::tempdir().unwrap();
    let (runtime, engine) =
        start_runtime(&server(nntp.addr().port()), folder.path().to_path_buf()).await;
    let settled = settled(&runtime);

    let id = engine
        .add(&xml, "The.Movie.2021", "kownip", false, Verify::Header)
        .unwrap();
    within(settled.notified()).await;

    let snapshot = runtime.snapshot().await;
    let job = &snapshot.jobs[0];
    assert_eq!(job.state, JobState::Failed, "{:?}", job.message);
    assert_eq!(job.articles_missing, 1);
    assert_eq!(job.articles_done, 4, "the four before it were written");
    assert!(job.message.is_some());
    assert!(snapshot.servers[0].articles.missing >= 1);

    let [warning] = snapshot.warnings.as_slice() else {
        panic!("one warning: {:?}", snapshot.warnings)
    };
    assert_eq!(warning.level, Level::Error);
    assert_eq!(warning.job.as_deref(), Some(id.as_str()));
    assert!(
        warning.text.starts_with("The.Movie.2021: "),
        "{}",
        warning.text
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pause_holds_the_check_and_asks_no_server_until_it_ends() {
    let data = mkv(ARTICLE * 8);
    let articles = post("hold", "movie.mkv", &data, ARTICLE);
    let xml = nzb("movie.mkv", &articles, data.len());
    let nntp = LoopbackServer::start(articles).await.unwrap();
    let folder = tempfile::tempdir().unwrap();
    let (runtime, engine) =
        start_runtime(&server(nntp.addr().port()), folder.path().to_path_buf()).await;
    let settled = settled(&runtime);

    runtime.set_pause(Some(Pause::Indefinite));
    engine
        .add(&xml, "The.Movie.2021", "kownip", false, Verify::Full)
        .unwrap();
    within(runtime.wait_parked(1)).await;

    let held = runtime.snapshot().await;
    assert!(held.paused);
    assert_eq!(held.resume_at, None);
    assert_eq!(held.jobs[0].state, JobState::Waiting);
    assert_eq!(held.jobs[0].step.as_deref(), Some("Paused"));
    assert_eq!(nntp.body_commands() + nntp.stat_commands(), 0);

    runtime.set_pause(None);
    within(settled.notified()).await;
    let done = runtime.snapshot().await;
    assert!(!done.paused);
    assert_eq!(done.jobs[0].state, JobState::Completed);
    assert_eq!(downloaded(folder.path(), "The.Movie.2021"), data);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pause_stops_a_download_at_the_next_article_and_it_goes_on_whole() {
    let data = mkv(ARTICLE * 8);
    let articles = post("mid", "movie.mkv", &data, ARTICLE);
    let xml = nzb("movie.mkv", &articles, data.len());
    let nntp = LoopbackServer::start(articles.clone()).await.unwrap();
    let folder = tempfile::tempdir().unwrap();
    let (runtime, engine) =
        start_runtime(&server(nntp.addr().port()), folder.path().to_path_buf()).await;
    let settled = settled(&runtime);

    // The download's read-ahead asks for the sixth article, which waits; the check
    // never asks for it.
    let (arrived, release) = nntp.hold_article(&articles[5].message_id);
    engine
        .add(&xml, "The.Movie.2021", "kownip", false, Verify::Header)
        .unwrap();
    within(arrived).await.unwrap();
    runtime.set_pause(Some(Pause::Indefinite));
    let _ = release.send(());
    within(runtime.wait_parked(1)).await;

    let held = runtime.snapshot().await;
    let job = &held.jobs[0];
    assert_eq!(job.state, JobState::Waiting);
    // The reader cannot pass the held article before the pause was set, so it stopped
    // at the next boundary, short of the end; what it wrote is whole articles.
    assert!(job.articles_done <= 6, "{job:?}");
    assert_eq!(
        job.remaining_bytes,
        Some((8 - job.articles_done) * ARTICLE as u64)
    );
    assert_eq!(held.downloads, 0, "a held download is no activity");
    assert!(!runtime.busy());

    runtime.set_pause(None);
    within(settled.notified()).await;
    let done = runtime.snapshot().await;
    assert_eq!(done.jobs[0].state, JobState::Completed);
    assert_eq!(done.jobs[0].articles_done, 8, "{:?}", done.jobs[0]);
    assert_eq!(downloaded(folder.path(), "The.Movie.2021"), data);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_timed_pause_reports_when_it_ends() {
    let folder = tempfile::tempdir().unwrap();
    let runtime = UsenetRuntime::new(folder.path().to_path_buf());
    let at = std::time::SystemTime::now() + Duration::from_secs(3600);
    runtime.set_pause(Some(Pause::Until(at)));
    let snapshot = runtime.snapshot().await;
    assert!(snapshot.paused);
    assert_eq!(snapshot.resume_at, Some(at));
    assert_eq!(runtime.pause(), Some(Pause::Until(at)));

    runtime.set_pause(Some(Pause::Until(
        std::time::SystemTime::now() - Duration::from_secs(1),
    )));
    assert!(!runtime.snapshot().await.paused);
    assert_eq!(runtime.pause(), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn controls_read_and_applied_together_and_a_failed_read_changes_nothing() {
    let folder = tempfile::tempdir().unwrap();
    let runtime = UsenetRuntime::new(folder.path().to_path_buf());
    runtime
        .apply_controls(async { Ok::<_, ()>((Some(Pause::Indefinite), Some(4096))) })
        .await
        .unwrap();
    assert_eq!(runtime.pause(), Some(Pause::Indefinite));
    assert_eq!(runtime.speed_limit(), Some(4096));

    let failed = runtime
        .apply_controls(async { Err::<(Option<Pause>, Option<u64>), _>("gone") })
        .await;
    assert_eq!(failed, Err("gone"));
    assert_eq!(runtime.pause(), Some(Pause::Indefinite));
    assert_eq!(runtime.speed_limit(), Some(4096));

    runtime
        .apply_controls(async { Ok::<_, ()>((None, None)) })
        .await
        .unwrap();
    assert_eq!(runtime.pause(), None);
    assert_eq!(runtime.speed_limit(), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_speed_limit_slows_downloads_and_not_playback_and_a_change_applies_at_once() {
    let data = mkv(ARTICLE * 8);
    let articles = post("slow", "movie.mkv", &data, ARTICLE);
    let xml = nzb("movie.mkv", &articles, data.len());
    let nntp = LoopbackServer::start(articles).await.unwrap();
    let folder = tempfile::tempdir().unwrap();
    let (runtime, engine) =
        start_runtime(&server(nntp.addr().port()), folder.path().to_path_buf()).await;
    let settled = settled(&runtime);

    // An on-demand copy to play while the download is limited.
    let od = engine
        .add(&xml, "The.Movie.OD", "kownip", true, Verify::Full)
        .unwrap();
    within(settled.notified()).await;
    let files = engine.files(&od).unwrap();

    // 1 KiB/s: the download of 128 KiB would take over two minutes.
    runtime.set_speed_limit(Some(1024));
    assert_eq!(
        runtime.snapshot().await.speed_limit_bytes_per_second,
        Some(1024)
    );
    engine
        .add(&xml, "The.Movie.2021", "kownip", false, Verify::Header)
        .unwrap();

    // Playback is not charged: 64 KiB are read while the download waits on its limit.
    let mut reader = runtime
        .open_stored(&files[0].1, &files[0].0, Some(&od))
        .await
        .unwrap();
    let mut buf = vec![0u8; 64 * 1024];
    within(reader.read_exact(&mut buf)).await.unwrap();
    assert_eq!(buf, data[..64 * 1024]);
    assert!(
        settled_count(&runtime).await == 0,
        "the download is still limited"
    );

    // Lifting the limit frees the running download at once.
    runtime.set_speed_limit(None);
    within(settled.notified()).await;
    assert_eq!(downloaded(folder.path(), "The.Movie.2021"), data);
}

/// Jobs of `runtime` that are over and are downloads.
async fn settled_count(runtime: &UsenetRuntime) -> usize {
    runtime
        .snapshot()
        .await
        .jobs
        .iter()
        .filter(|j| !j.is_active() && j.name == "The.Movie.2021")
        .count()
}
