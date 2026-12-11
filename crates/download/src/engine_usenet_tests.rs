//! The built-in Usenet engine against the loopback NNTP server: a
//! posted file is imported, then downloaded whole or read on demand.

use std::fmt::Write as _;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncSeekExt};

use super::engine_usenet::{
    Patch, Server, UsenetEngine, UsenetRuntime, DEFAULT_CONNECTIONS, STREAM_PREFIX,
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
    assert_eq!(files[0].1, data.len() as u64);
    let mut reader = runtime
        .open_marker(&files[0].2, &files[0].0, Some(&id))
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
        .open_marker(&files[0].2, &files[0].0, Some(&id))
        .await
        .unwrap();
    let mut buf = vec![0u8; 1000];
    reader.read_exact(&mut buf).await.unwrap();
    assert_eq!(buf, data[..1000]);
    second.remove(&id, true).await.unwrap();
    assert!(!folder
        .path()
        .join(".jobs")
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
        .open_marker(&files[0].2, &files[0].0, None)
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
        .open_marker(&layout_a, "a.mkv", Some(&id))
        .await
        .unwrap();
    let mut buf = Vec::new();
    reader_a.read_to_end(&mut buf).await.unwrap();
    assert_eq!(buf, data_a);
    assert!(rt_a.take_misses().is_empty());

    let mut reader_b = rt_b.open_marker(&layout_a, "a.mkv", None).await.unwrap();
    let mut dummy = Vec::new();
    reader_b.read_to_end(&mut dummy).await.unwrap();
    assert_eq!(dummy, vec![0u8; data_a.len()]);
    assert!(!rt_b.take_misses().is_empty());
    assert!(rt_a.take_misses().is_empty());

    let mut strict_b = rt_b.open_window(&layout_a, 1).unwrap();
    let mut strict_buf = vec![0u8; 64];
    assert!(strict_b.read_exact(&mut strict_buf).await.is_err());
}
