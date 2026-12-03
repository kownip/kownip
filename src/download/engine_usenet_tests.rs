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

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn segment_cache_fetches_each_article_once_across_readers() {
    // 2 MiB in 16 KiB articles, read whole by three readers.
    let data = mkv(2 << 20);
    let articles = post("c", "movie.mkv", &data, ARTICLE);
    let xml = nzb("movie.mkv", &articles, data.len());
    let import = LoopbackServer::start(articles.clone()).await.unwrap();
    let folder = tempfile::tempdir().unwrap();
    let first = UsenetEngine::start(&server(import.addr().port()), folder.path().to_path_buf())
        .await
        .unwrap();
    let id = first
        .add(&xml, "Cache", "kownip", true, Verify::Full)
        .unwrap();
    assert_eq!(wait_done(&first, &id).await.status, ItemStatus::Completed);
    let files = first.files(&id).unwrap();

    // Read through a fresh provider, so its counter sees only these reads.
    let nntp = LoopbackServer::start(articles).await.unwrap();
    let other = tempfile::tempdir().unwrap();
    let off = Server {
        fast_start: super::fast_start::Settings {
            fast_start: false,
            ..Default::default()
        },
        ..server(nntp.addr().port())
    };
    let engine = UsenetEngine::start(&off, other.path().to_path_buf())
        .await
        .unwrap();
    let read = |engine: &UsenetEngine| {
        let mut reader = engine.open_blob(&files[0].2, &files[0].0).unwrap();
        async move {
            let mut buf = Vec::new();
            reader.read_to_end(&mut buf).await.unwrap();
            buf
        }
    };
    let (a, b) = tokio::join!(read(&engine), read(&engine));
    assert!(a == data && b == data);
    assert!(read(&engine).await == data);

    // Read-ahead stops at the end of the file, so with the cache every article was
    // fetched exactly once, whatever the number of readers.
    assert_eq!(nntp.body_commands(), data.len() / ARTICLE);
}

/// Waits until the engine's fast start store holds `bytes`.
async fn stored(engine: &UsenetEngine, bytes: u64) -> super::fast_start::Stats {
    let store = engine.fast_start().expect("the store opened");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        let stats = store.stats();
        if stats.bytes >= bytes {
            return stats;
        }
        assert!(tokio::time::Instant::now() < deadline, "stored: {stats:?}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_second_read_of_a_stored_file_comes_from_disk() {
    let data = mkv(100_000);
    let articles = post("f", "movie.mkv", &data, ARTICLE);
    let xml = nzb("movie.mkv", &articles, data.len());
    let nntp = LoopbackServer::start(articles).await.unwrap();
    let folder = tempfile::tempdir().unwrap();
    let engine = UsenetEngine::start(&server(nntp.addr().port()), folder.path().to_path_buf())
        .await
        .unwrap();
    let id = engine
        .add(&xml, "Fast.Start", "kownip", true, Verify::Full)
        .unwrap();
    assert_eq!(wait_done(&engine, &id).await.status, ItemStatus::Completed);
    let files = engine.files(&id).unwrap();

    // The file is smaller than head and tail: a full read stores it whole.
    let mut first = engine.open_blob(&files[0].2, &files[0].0).unwrap();
    let mut got = Vec::new();
    first.read_to_end(&mut got).await.unwrap();
    assert!(got == data);
    let before = stored(&engine, data.len() as u64).await;
    assert_eq!(before.miss_bytes, data.len() as u64);
    assert_eq!(before.files, 1);

    let mut second = engine.open_blob(&files[0].2, &files[0].0).unwrap();
    second.seek(std::io::SeekFrom::Start(40_000)).await.unwrap();
    let mut buf = vec![0u8; 30_000];
    second.read_exact(&mut buf).await.unwrap();
    assert_eq!(buf, data[40_000..70_000]);
    let after = engine.fast_start().unwrap().stats();
    assert_eq!(after.hit_bytes - before.hit_bytes, 30_000);
    assert_eq!(
        after.miss_bytes, before.miss_bytes,
        "the provider read nothing"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn fast_start_off_reads_through_the_provider_only() {
    let data = mkv(100_000);
    let articles = post("o", "movie.mkv", &data, ARTICLE);
    let xml = nzb("movie.mkv", &articles, data.len());
    let nntp = LoopbackServer::start(articles).await.unwrap();
    let folder = tempfile::tempdir().unwrap();
    let off = Server {
        fast_start: super::fast_start::Settings {
            fast_start: false,
            ..Default::default()
        },
        ..server(nntp.addr().port())
    };
    let engine = UsenetEngine::start(&off, folder.path().to_path_buf())
        .await
        .unwrap();
    let id = engine
        .add(&xml, "Fast.Start.Off", "kownip", true, Verify::Full)
        .unwrap();
    assert_eq!(wait_done(&engine, &id).await.status, ItemStatus::Completed);
    let files = engine.files(&id).unwrap();
    let mut reader = engine.open_blob(&files[0].2, &files[0].0).unwrap();
    let mut got = Vec::new();
    reader.read_to_end(&mut got).await.unwrap();
    assert!(got == data);
    let store = engine.fast_start().expect("the store opened");
    assert_eq!(store.stats(), super::fast_start::Stats::default());
    assert_eq!(std::fs::read_dir(store.dir()).unwrap().count(), 0);

    // Turned on live: the next stream fills the store.
    engine.apply(&server(nntp.addr().port())).unwrap();
    let mut reader = engine.open_blob(&files[0].2, &files[0].0).unwrap();
    let mut got = Vec::new();
    reader.read_to_end(&mut got).await.unwrap();
    assert!(got == data);
    stored(&engine, data.len() as u64).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_missing_article_in_an_archive_member_keeps_it_out_of_the_store() {
    use base64::Engine as _;
    use infinidysk_core::{ByteRange, FileMeta, FilePart, MultipartFile, Segment, Segments};

    let volume = mkv(3 * ARTICLE - 10);
    let mut articles = post("v", "b.part1.rar", &volume, ARTICLE);
    let nntp = LoopbackServer::start(articles.clone()).await.unwrap();
    articles[1].message_id = "gone@test".into();
    let (start, end) = (37, volume.len() - 5);
    let meta = FileMeta::Multipart(MultipartFile {
        parts: vec![FilePart {
            segments: Segments {
                items: articles
                    .iter()
                    .enumerate()
                    .map(|(i, a)| Segment {
                        id: a.message_id.clone(),
                        size: ARTICLE.min(volume.len() - i * ARTICLE) as u32,
                        fallbacks: Vec::new(),
                    })
                    .collect(),
                sizes_trusted: true,
                ..Segments::default()
            },
            offset: 0,
            data: ByteRange {
                start: start as u64,
                end: end as u64,
            },
            split_after: false,
            proof: None,
        }],
        crypt: None,
    });
    let blob = base64::engine::general_purpose::STANDARD
        .encode(infinidysk_core::blob::encode_meta(&meta).unwrap());
    let folder = tempfile::tempdir().unwrap();
    let engine = UsenetEngine::start(&server(nntp.addr().port()), folder.path().to_path_buf())
        .await
        .unwrap();
    let store = engine.fast_start().expect("the store opened");

    // The member is smaller than head and tail, so all of it is in scope.
    let mut expected = volume[start..end].to_vec();
    expected[ARTICLE - start..2 * ARTICLE - start].fill(0);
    for _ in 0..2 {
        let mut reader = engine.open_blob(&blob, "b.mkv").unwrap();
        let mut got = Vec::new();
        reader.read_to_end(&mut got).await.unwrap();
        assert!(got == expected, "the hole reads as zeros");
        drop(reader);
        let stats = store.stats();
        assert_eq!((stats.files, stats.bytes, stats.hit_bytes), (0, 0, 0));
    }
    // The writer removes what it wrote before the report.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    while std::fs::read_dir(store.dir()).unwrap().count() > 0 {
        assert!(tokio::time::Instant::now() < deadline, "files stay");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_article_padded_to_the_layout_size_keeps_the_file_out_of_the_store() {
    use base64::Engine as _;
    use infinidysk_core::{FileMeta, NzbFile, Segment, Segments};

    let data = mkv(3 * ARTICLE);
    let articles = post("p", "movie.mkv", &data, ARTICLE);
    let nntp = LoopbackServer::start(articles.clone()).await.unwrap();
    // The layout says the second article is 100 bytes longer than it decodes.
    let size = |i: usize| if i == 1 { ARTICLE + 100 } else { ARTICLE };
    let meta = FileMeta::Nzb(NzbFile {
        segments: Segments {
            items: articles
                .iter()
                .enumerate()
                .map(|(i, a)| Segment {
                    id: a.message_id.clone(),
                    size: size(i) as u32,
                    fallbacks: Vec::new(),
                })
                .collect(),
            sizes_trusted: false,
            ..Segments::default()
        },
        proof: None,
    });
    let blob = base64::engine::general_purpose::STANDARD
        .encode(infinidysk_core::blob::encode_meta(&meta).unwrap());
    let folder = tempfile::tempdir().unwrap();
    let engine = UsenetEngine::start(&server(nntp.addr().port()), folder.path().to_path_buf())
        .await
        .unwrap();
    let store = engine.fast_start().expect("the store opened");

    let mut expected = data[..2 * ARTICLE].to_vec();
    expected.extend([0; 100]);
    expected.extend(&data[2 * ARTICLE..]);
    for _ in 0..2 {
        let mut reader = engine.open_blob(&blob, "movie.mkv").unwrap();
        let mut got = Vec::new();
        reader.read_to_end(&mut got).await.unwrap();
        assert!(got == expected, "the article is padded to the layout");
        drop(reader);
        let stats = store.stats();
        assert_eq!((stats.files, stats.bytes, stats.hit_bytes), (0, 0, 0));
    }
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    while std::fs::read_dir(store.dir()).unwrap().count() > 0 {
        assert!(tokio::time::Instant::now() < deadline, "files stay");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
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

// ---- kept-open connections ----

/// A short idle timeout, so the warm loop ticks every 150 ms.
const IDLE: Duration = Duration::from_millis(300);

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
async fn kept_open_connections_open_without_a_read() {
    let nntp = LoopbackServer::start(Vec::new()).await.unwrap();
    let folder = tempfile::tempdir().unwrap();
    let _engine = UsenetEngine::start_with(
        &kept(nntp.addr().port(), 4, 2),
        folder.path().to_path_buf(),
        IDLE,
    )
    .await
    .unwrap();
    open_now(&nntp, 2).await;
    // Several warm ticks later it is still 2, never more.
    tokio::time::sleep(IDLE * 2).await;
    assert_eq!(nntp.open_connections(), 2);
    assert_eq!(nntp.peak_connections(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn no_kept_open_connections_open_nothing() {
    let nntp = LoopbackServer::start(Vec::new()).await.unwrap();
    let folder = tempfile::tempdir().unwrap();
    let _engine = UsenetEngine::start_with(
        &kept(nntp.addr().port(), 4, 0),
        folder.path().to_path_buf(),
        IDLE,
    )
    .await
    .unwrap();
    tokio::time::sleep(IDLE * 2).await;
    assert_eq!(nntp.peak_connections(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn kept_open_connections_stay_inside_the_connections() {
    let nntp = LoopbackServer::start(Vec::new()).await.unwrap();
    let folder = tempfile::tempdir().unwrap();
    let _engine = UsenetEngine::start_with(
        &kept(nntp.addr().port(), 2, 5),
        folder.path().to_path_buf(),
        IDLE,
    )
    .await
    .unwrap();
    open_now(&nntp, 2).await;
    tokio::time::sleep(IDLE * 2).await;
    assert_eq!(nntp.peak_connections(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn after_a_burst_idle_connections_close_down_to_the_kept_open_ones() {
    let data = mkv(64 * ARTICLE);
    let articles = post("k", "movie.mkv", &data, ARTICLE);
    let xml = nzb("movie.mkv", &articles, data.len());
    // Slow replies, so the download needs more than the kept-open two.
    let impairment = infinidysk_testkit::Impairment {
        response_delay: Duration::from_millis(20),
        ..Default::default()
    };
    let nntp = LoopbackServer::start_impaired(articles, impairment)
        .await
        .unwrap();
    let folder = tempfile::tempdir().unwrap();
    let engine = UsenetEngine::start_with(
        &kept(nntp.addr().port(), 4, 2),
        folder.path().to_path_buf(),
        IDLE,
    )
    .await
    .unwrap();
    open_now(&nntp, 2).await;
    let id = engine
        .add(&xml, "Burst", "kownip", false, Verify::Full)
        .unwrap();
    assert_eq!(wait_done(&engine, &id).await.status, ItemStatus::Completed);
    let peak = nntp.peak_connections();
    assert!(peak > 2 && peak <= 4, "{peak} connections at most");
    open_now(&nntp, 2).await;
    // Kept alive past further idle timeouts.
    tokio::time::sleep(IDLE * 3).await;
    assert_eq!(nntp.open_connections(), 2);
    assert!(nntp.peak_connections() <= 4);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn halting_closes_the_kept_open_connections_for_good() {
    let nntp = LoopbackServer::start(Vec::new()).await.unwrap();
    let folder = tempfile::tempdir().unwrap();
    let engine = UsenetEngine::start_with(
        &kept(nntp.addr().port(), 4, 2),
        folder.path().to_path_buf(),
        IDLE,
    )
    .await
    .unwrap();
    open_now(&nntp, 2).await;
    engine.halt();
    open_now(&nntp, 0).await;
    // The engine is still held, yet its warm loop ended: nothing reopens.
    tokio::time::sleep(IDLE * 3).await;
    assert_eq!(nntp.open_connections(), 0);
    assert_eq!(nntp.peak_connections(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stop_closes_the_kept_open_connections() {
    let folder: &'static tempfile::TempDir = Box::leak(Box::new(tempfile::tempdir().unwrap()));
    super::engine_usenet::configure(folder.path().to_path_buf());
    let nntp = LoopbackServer::start(Vec::new()).await.unwrap();
    let server = kept(nntp.addr().port(), 4, 2);
    super::engine_usenet::engine(&server).await.unwrap();
    open_now(&nntp, 2).await;
    assert!(super::engine_usenet::stop(&server.key()).await);
    open_now(&nntp, 0).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn dropping_the_engine_closes_the_kept_open_connections() {
    let nntp = LoopbackServer::start(Vec::new()).await.unwrap();
    let folder = tempfile::tempdir().unwrap();
    let engine = UsenetEngine::start_with(
        &kept(nntp.addr().port(), 4, 2),
        folder.path().to_path_buf(),
        IDLE,
    )
    .await
    .unwrap();
    open_now(&nntp, 2).await;
    // The warm loop holds the client: they close only when it ends too.
    drop(engine);
    open_now(&nntp, 0).await;
    tokio::time::sleep(IDLE * 3).await;
    assert_eq!(nntp.open_connections(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_changed_count_applies_at_once() {
    let nntp = LoopbackServer::start(Vec::new()).await.unwrap();
    let folder = tempfile::tempdir().unwrap();
    // The production timeout: only `apply` can warm within the test.
    let engine = UsenetEngine::start_with(
        &kept(nntp.addr().port(), 4, 0),
        folder.path().to_path_buf(),
        super::engine_usenet::IDLE_TIMEOUT,
    )
    .await
    .unwrap();
    engine.apply(&kept(nntp.addr().port(), 4, 2)).unwrap();
    open_now(&nntp, 2).await;
    // The old pool goes with its connections; the new one keeps 1.
    engine.apply(&kept(nntp.addr().port(), 4, 1)).unwrap();
    open_now(&nntp, 1).await;
    engine.apply(&kept(nntp.addr().port(), 4, 0)).unwrap();
    open_now(&nntp, 0).await;
    assert!(nntp.peak_connections() <= 4);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_provider_change_during_a_read_stays_inside_the_connections() {
    let data = mkv(64 * ARTICLE);
    let articles = post("c", "movie.mkv", &data, ARTICLE);
    let xml = nzb("movie.mkv", &articles, data.len());
    let held = articles[10].message_id.clone();
    let impairment = infinidysk_testkit::Impairment {
        response_delay: Duration::from_millis(20),
        ..Default::default()
    };
    let nntp = LoopbackServer::start_impaired(articles, impairment)
        .await
        .unwrap();
    let folder = tempfile::tempdir().unwrap();
    // Every read goes to the provider.
    let mut before = kept(nntp.addr().port(), 4, 2);
    before.fast_start.fast_start = false;
    let engine = UsenetEngine::start_with(&before, folder.path().to_path_buf(), IDLE)
        .await
        .unwrap();
    let id = engine
        .add(&xml, "Change", "kownip", true, Verify::Full)
        .unwrap();
    assert_eq!(wait_done(&engine, &id).await.status, ItemStatus::Completed);
    let files = engine.files(&id).unwrap();

    // One read waits on the old pool while the provider changes.
    let (arrived, release) = nntp.hold_article(&held);
    let mut first = engine.open_blob(&files[0].2, &files[0].0).unwrap();
    let reading = tokio::spawn(async move {
        let mut got = Vec::new();
        first.read_to_end(&mut got).await.unwrap();
        got
    });
    arrived.await.unwrap();
    let after = Server {
        password: "changed".into(),
        ..before.clone()
    };
    engine.apply(&after).unwrap();

    // A second read bursts on the new pool meanwhile.
    let mut second = engine.open_blob(&files[0].2, &files[0].0).unwrap();
    let mut got = Vec::new();
    second.read_to_end(&mut got).await.unwrap();
    assert!(got == data);
    release.send(()).unwrap();
    assert!(reading.await.unwrap() == data);

    let peak = nntp.peak_connections();
    assert!(peak <= 4, "{peak} connections at once");
    open_now(&nntp, 2).await;
}
