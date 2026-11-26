//! The built-in Usenet engine against InfiniDysk's loopback NNTP server: a
//! posted file is imported, then downloaded whole or read on demand.

use std::fmt::Write as _;
use std::time::Duration;

use infinidysk_testkit::{post, Article, LoopbackServer};
use tokio::io::{AsyncReadExt, AsyncSeekExt};

use super::engine_usenet::{Server, UsenetEngine, DEFAULT_CONNECTIONS, STREAM_PREFIX};
use super::ItemStatus;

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
    let id = engine.add(&xml, "The.Movie.2021", "kownip", false).unwrap();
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
        .add(&xml, "The.Movie.2021.OD", "kownip", true)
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
    let id = engine.add(&xml, "Gone", "kownip", false).unwrap();
    let item = wait_done(&engine, &id).await;
    assert_eq!(item.status, ItemStatus::Failed);
    assert!(item.message.is_some());
    assert!(engine.add(b"not an nzb", "x", "kownip", false).is_err());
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
    let id = first.add(&xml, "Kept", "kownip", true).unwrap();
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

    let id = engine.add(&xml, "The.Movie.2021", "kownip", false).unwrap();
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
    let id = first.add(&xml, "Window", "kownip", true).unwrap();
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
