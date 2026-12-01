//! The built-in Usenet engine against InfiniDysk's loopback NNTP server: a
//! posted file is imported, then downloaded whole or read on demand.

use std::fmt::Write as _;
use std::time::Duration;

use infinidysk_testkit::{post, Article, LoopbackServer};
use tokio::io::{AsyncReadExt, AsyncSeekExt};

use super::engine_usenet::{Server, UsenetEngine, DEFAULT_CONNECTIONS, STREAM_PREFIX};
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

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_post_is_downloaded_or_read_on_demand() {
    let data = mkv(100_000);
    let articles = post("m", "movie.mkv", &data, ARTICLE);
    let xml = nzb("movie.mkv", &articles, data.len());
    let nntp = LoopbackServer::start(articles).await.unwrap();
    let folder = tempfile::tempdir().unwrap();
    let engine = UsenetEngine::start(&server(nntp.addr().port()), folder.path().to_path_buf())
        .await
        .unwrap();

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
    let mut reader = engine.open_blob(&files[0].2, &files[0].0).unwrap();
    reader.seek(std::io::SeekFrom::Start(40_000)).await.unwrap();
    let mut buf = vec![0u8; 30_000];
    reader.read_exact(&mut buf).await.unwrap();
    assert_eq!(buf, data[40_000..70_000]);

    engine.remove(&id, true).await.unwrap();
    assert!(engine.items("kownip").iter().all(|i| i.id != id));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_post_with_missing_articles_fails() {
    let data = mkv(100_000);
    let articles = post("x", "movie.mkv", &data, ARTICLE);
    let xml = nzb("movie.mkv", &articles, data.len());
    // The provider has none of the articles.
    let nntp = LoopbackServer::start(Vec::new()).await.unwrap();
    let folder = tempfile::tempdir().unwrap();
    let engine = UsenetEngine::start(&server(nntp.addr().port()), folder.path().to_path_buf())
        .await
        .unwrap();
    let id = engine
        .add(&xml, "Gone", "kownip", false, Verify::Full)
        .unwrap();
    let item = wait_done(&engine, &id).await;
    assert_eq!(item.status, ItemStatus::Failed);
    assert!(item.message.is_some());
    assert!(!item.retryable, "missing articles are the post's fault");
    assert!(engine
        .add(b"not an nzb", "x", "kownip", false, Verify::Full)
        .is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unavailable_providers_are_retried_then_fail_as_retryable() {
    let data = mkv(100_000);
    let articles = post("u", "movie.mkv", &data, ARTICLE);
    let xml = nzb("movie.mkv", &articles, data.len());
    // A port nothing listens on: every connection is refused.
    let port = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    };
    let folder = tempfile::tempdir().unwrap();
    let engine = UsenetEngine::start(&server(port), folder.path().to_path_buf())
        .await
        .unwrap();
    engine.set_retry_delays(vec![Duration::from_millis(400), Duration::from_millis(400)]);
    let id = engine
        .add(&xml, "Down", "kownip", false, Verify::Full)
        .unwrap();

    // While it waits, the item says so and the wait is the eta.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    let waiting = loop {
        let item = engine
            .items("kownip")
            .into_iter()
            .find(|i| i.id == id)
            .unwrap();
        if item.step.as_deref() == Some(super::engine_usenet::WAITING_STEP) {
            break item;
        }
        assert_ne!(item.status, ItemStatus::Failed, "{:?}", item.message);
        assert!(tokio::time::Instant::now() < deadline, "no wait was shown");
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    assert_eq!(waiting.status, ItemStatus::Checking);
    assert!(waiting.eta.is_some_and(|e| e <= Duration::from_millis(400)));
    // The wait is saved with the job, so a restart keeps it.
    let saved =
        std::fs::read_to_string(folder.path().join(".jobs").join(format!("{id}.json"))).unwrap();
    let saved: serde_json::Value = serde_json::from_str(&saved).unwrap();
    assert!(saved["retry_at"].is_i64(), "{saved}");
    assert!(saved["retry_attempt"].as_u64().unwrap() >= 1);

    // Three tries in all, then it fails as retryable.
    let item = wait_done(&engine, &id).await;
    assert_eq!(item.status, ItemStatus::Failed);
    assert!(item.retryable, "{:?}", item.message);
    assert!(
        item.message.as_deref().unwrap().contains("after 3 tries"),
        "{:?}",
        item.message
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn jobs_survive_a_restart() {
    let data = mkv(60_000);
    let articles = post("r", "movie.mkv", &data, ARTICLE);
    let xml = nzb("movie.mkv", &articles, data.len());
    let nntp = LoopbackServer::start(articles).await.unwrap();
    let folder = tempfile::tempdir().unwrap();
    let first = UsenetEngine::start(&server(nntp.addr().port()), folder.path().to_path_buf())
        .await
        .unwrap();
    let id = first
        .add(&xml, "Kept", "kownip", true, Verify::Full)
        .unwrap();
    assert_eq!(wait_done(&first, &id).await.status, ItemStatus::Completed);
    drop(first);

    let second = UsenetEngine::start(&server(nntp.addr().port()), folder.path().to_path_buf())
        .await
        .unwrap();
    let item = second
        .items("kownip")
        .into_iter()
        .find(|i| i.id == id)
        .expect("the job is back");
    assert_eq!(item.status, ItemStatus::Completed);
    let files = second.files(&id).unwrap();
    let mut reader = second.open_blob(&files[0].2, &files[0].0).unwrap();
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reconfigured_engine_still_downloads() {
    let data = mkv(100_000);
    let articles = post("m", "movie.mkv", &data, ARTICLE);
    let xml = nzb("movie.mkv", &articles, data.len());
    let nntp = LoopbackServer::start(articles).await.unwrap();
    let port = nntp.addr().port();
    let folder = tempfile::tempdir().unwrap();
    let engine = UsenetEngine::start(&server(port), folder.path().to_path_buf())
        .await
        .unwrap();

    // The same settings change nothing; new ones swap the pool.
    engine.apply(&server(port)).unwrap();
    assert_eq!(engine.applied().connections, 4);
    engine
        .apply(&Server {
            connections: 2,
            ..server(port)
        })
        .unwrap();
    assert_eq!(engine.applied().connections, 2);

    let id = engine
        .add(&xml, "The.Movie.2021", "kownip", false, Verify::Full)
        .unwrap();
    let item = wait_done(&engine, &id).await;
    assert_eq!(item.status, ItemStatus::Completed, "{:?}", item.message);
    let dir = std::path::PathBuf::from(item.output_path.unwrap());
    let written: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(written.len(), 1, "{written:?}");
    assert_eq!(std::fs::read(&written[0]).unwrap(), data);
}

#[test]
fn server_of_uses_the_set_connections() {
    let mut c = crate::download::Connection {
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
    let first = UsenetEngine::start(&server(import.addr().port()), folder.path().to_path_buf())
        .await
        .unwrap();
    let id = first
        .add(&xml, "Window", "kownip", true, Verify::Full)
        .unwrap();
    assert_eq!(wait_done(&first, &id).await.status, ItemStatus::Completed);
    let files = first.files(&id).unwrap();

    let impairment = infinidysk_testkit::Impairment {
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
    let engine = UsenetEngine::start(&reading, other.path().to_path_buf())
        .await
        .unwrap();
    let mut reader = engine.open_blob(&files[0].2, &files[0].0).unwrap();
    let mut got = Vec::new();
    reader.read_to_end(&mut got).await.unwrap();
    assert!(got == data, "the bytes read back as posted");
    // The analysis reader held exactly 2 articles in flight, so 2 sockets.
    let peak = nntp.peak_connections();
    assert!(peak > 2, "{peak} connections at most");
}

// --- verify at grab, and the PAR2 set ---

use super::engine_usenet::{Par2Segment, UsenetRelease};
use super::usenet_testkit::{self as kit, drop_proxy, release, UNSAMPLED, VIDEO_SEGMENTS};

fn server_of(port: u16, connections: usize) -> Server {
    Server {
        connections,
        ..server(port)
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn full_verify_fails_a_post_with_one_unsampled_segment_gone() {
    let r = release("fv");
    // The provider refuses a fifth connection: the check must stay within 4.
    let nntp = LoopbackServer::start_limited(r.served(&[UNSAMPLED]), 4)
        .await
        .unwrap();
    let folder = tempfile::tempdir().unwrap();
    let engine = UsenetEngine::start(&server_of(nntp.addr().port(), 4), folder.path().into())
        .await
        .unwrap();
    let id = engine
        .add(&r.nzb, "Full", "kownip", true, Verify::Full)
        .unwrap();
    let item = wait_done(&engine, &id).await;
    assert_eq!(item.status, ItemStatus::Failed, "{:?}", item.message);
    assert!(nntp.peak_connections() <= 4, "{}", nntp.peak_connections());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sample_verify_imports_the_same_post() {
    let r = release("sv");
    let nntp = LoopbackServer::start(r.served(&[UNSAMPLED])).await.unwrap();
    let folder = tempfile::tempdir().unwrap();
    let engine = UsenetEngine::start(&server_of(nntp.addr().port(), 4), folder.path().into())
        .await
        .unwrap();
    let id = engine
        .add(&r.nzb, "Sample", "kownip", true, Verify::Sample)
        .unwrap();
    let item = wait_done(&engine, &id).await;
    assert_eq!(item.status, ItemStatus::Completed, "{:?}", item.message);
    assert!(
        nntp.stat_commands() < VIDEO_SEGMENTS,
        "a sample, not every segment: {}",
        nntp.stat_commands()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn full_verify_checks_every_segment_of_a_healthy_post() {
    let r = release("fh");
    let nntp = LoopbackServer::start_limited(r.served(&[]), 4)
        .await
        .unwrap();
    let folder = tempfile::tempdir().unwrap();
    let engine = UsenetEngine::start(&server_of(nntp.addr().port(), 4), folder.path().into())
        .await
        .unwrap();
    let id = engine
        .add(&r.nzb, "Healthy", "kownip", true, Verify::Full)
        .unwrap();
    let item = wait_done(&engine, &id).await;
    assert_eq!(item.status, ItemStatus::Completed, "{:?}", item.message);
    assert!(
        nntp.stat_commands() >= VIDEO_SEGMENTS,
        "every segment: {}",
        nntp.stat_commands()
    );
    assert!(nntp.peak_connections() <= 4);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_dropped_connection_during_the_full_check_is_retried() {
    let r = release("dr");
    let nntp = LoopbackServer::start(r.served(&[])).await.unwrap();
    // The first connection is cut after 20 STATs; requests in flight fail.
    let proxy = drop_proxy(nntp.addr(), 20).await;
    let folder = tempfile::tempdir().unwrap();
    let engine = UsenetEngine::start(&server_of(proxy.addr.port(), 1), folder.path().into())
        .await
        .unwrap();
    let id = engine
        .add(&r.nzb, "Dropped", "kownip", true, Verify::Full)
        .unwrap();
    let item = wait_done(&engine, &id).await;
    assert_eq!(item.status, ItemStatus::Completed, "{:?}", item.message);
    assert_eq!(proxy.drops.load(std::sync::atomic::Ordering::SeqCst), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_import_keeps_the_par2_set_and_posted_date() {
    let r = release("pr");
    let nntp = LoopbackServer::start(r.served(&[])).await.unwrap();
    let folder = tempfile::tempdir().unwrap();
    let engine = UsenetEngine::start(&server_of(nntp.addr().port(), 4), folder.path().into())
        .await
        .unwrap();
    let id = engine
        .add(&r.nzb, "Par2", "kownip", true, Verify::Full)
        .unwrap();
    let item = wait_done(&engine, &id).await;
    assert_eq!(item.status, ItemStatus::Completed, "{:?}", item.message);
    let got: UsenetRelease = engine.release(&id).expect("the release is kept");
    assert_eq!(got.posted_at, Some(1_700_000_000_000));
    assert_eq!(got.par2.len(), 2);
    let index = &got.par2[0];
    assert_eq!(index.name, "The.Movie.2021.1080p.WEB-DL.H.264-GRP.par2");
    assert_eq!(index.size, Some(1000));
    assert_eq!(
        index.segments,
        vec![Par2Segment {
            id: "prp-0@loopback".into(),
            bytes: kit::nzb_bytes(1000) as u32,
            size: Some(1000),
        }]
    );
    let volume = &got.par2[1];
    assert_eq!(
        volume.name,
        "The.Movie.2021.1080p.WEB-DL.H.264-GRP.vol00+02.PAR2"
    );
    assert_eq!(volume.size, Some(40_000));
    let sizes = [kit::ARTICLE, kit::ARTICLE, 40_000 - 2 * kit::ARTICLE];
    let want: Vec<Par2Segment> = sizes
        .iter()
        .enumerate()
        .map(|(i, s)| Par2Segment {
            id: format!("prq-{i}@loopback"),
            bytes: kit::nzb_bytes(*s) as u32,
            size: Some(*s as u32),
        })
        .collect();
    assert_eq!(volume.segments, want);

    // The release survives a restart (it is in the saved job).
    drop(engine);
    let again = UsenetEngine::start(&server_of(nntp.addr().port(), 4), folder.path().into())
        .await
        .unwrap();
    assert_eq!(again.release(&id), Some(got));
}

/// While the engine checks a post, its item is `checking` with the step,
/// the step's percent and the post's size; once done, it says when.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_checked_job_reports_its_step() {
    let data = mkv(100_000);
    let articles = post("c", "movie.mkv", &data, ARTICLE);
    let xml = nzb("movie.mkv", &articles, data.len());
    let first = articles[0].message_id.clone();
    let nntp = LoopbackServer::start(articles).await.unwrap();
    // The check reads the first article for the file's headers: hold it.
    let (arrived, release) = nntp.hold_article(&first);
    let folder = tempfile::tempdir().unwrap();
    let engine = UsenetEngine::start(&server(nntp.addr().port()), folder.path().to_path_buf())
        .await
        .unwrap();
    let id = engine
        .add(
            &xml,
            "The.Movie.2021.Checked",
            "kownip",
            false,
            Verify::Full,
        )
        .unwrap();
    tokio::time::timeout(Duration::from_secs(20), arrived)
        .await
        .expect("the check asks for the first article")
        .unwrap();
    let item = engine
        .items("kownip")
        .into_iter()
        .find(|i| i.id == id)
        .unwrap();
    assert_eq!(item.status, ItemStatus::Checking);
    assert!(
        item.step.as_deref().is_some_and(|s| !s.is_empty()),
        "{item:?}"
    );
    assert!(item.step_percent.is_some_and(|p| p <= 100), "{item:?}");
    assert!(item.total_bytes.is_some_and(|b| b > 100_000), "{item:?}");
    assert!(item.finished_at.is_none());
    release.send(()).unwrap();

    let item = wait_done(&engine, &id).await;
    assert_eq!(item.status, ItemStatus::Completed, "{:?}", item.message);
    assert_eq!(item.step, None);
    assert_eq!(item.step_percent, None);
    assert!(item.finished_at.is_some());
}
