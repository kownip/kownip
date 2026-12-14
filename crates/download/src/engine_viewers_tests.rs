//! Several viewers of one on-demand file, over the loopback NNTP server: what
//! they share (the reader pool, the decoded articles, the fast start store)
//! must give each of them the file's bytes.

use std::sync::Arc;
use std::time::Duration;

use moss_vodengine::storage::stream::{with_read_cancel, BlockingReader, POOL_STREAMS};
use tokio_util::sync::CancellationToken;

use super::engine_usenet::layouts::StoredLayout;
use super::engine_usenet::{Server, UsenetRuntime};
use super::fast_start::Settings;
use super::usenet_testkit::{plain_layout, post, Article, Impairment, LoopbackServer};

/// Large enough that a slow provider sends it in several pieces.
const ARTICLE: usize = 256 << 10;
const ARTICLES: usize = 24;

fn file() -> Vec<u8> {
    (0..(ARTICLES * ARTICLE) as u32)
        .map(|i| (i * 7 % 251) as u8)
        .collect()
}

/// A runtime whose store keeps the first 4 articles and the last one, reading
/// from `providers` in order.
async fn runtime_on(
    providers: &[&LoopbackServer],
    folder: &tempfile::TempDir,
) -> Arc<UsenetRuntime> {
    let server = |provider: &&LoopbackServer| Server {
        host: "127.0.0.1".into(),
        port: provider.addr().port(),
        tls: false,
        username: String::new(),
        password: String::new(),
        connections: 8,
        fast_start: Settings {
            fast_start_head_bytes: 4 * ARTICLE as u64,
            fast_start_tail_bytes: ARTICLE as u64,
            idle_connections: 0,
            ..Settings::default()
        },
    };
    let servers: Vec<Server> = providers.iter().map(server).collect();
    let runtime = Arc::new(UsenetRuntime::new(folder.path().to_path_buf()));
    runtime.sync_providers(servers.clone()).await.unwrap();
    runtime.engine(&servers[0]).await.unwrap();
    runtime
}

fn layout(articles: &[Article]) -> StoredLayout {
    StoredLayout::from_json(&plain_layout(articles, ARTICLES * ARTICLE, ARTICLE)).unwrap()
}

/// More viewers than the pool has streams read the whole file through one
/// [`BlockingReader`], as vod's requests do, while others leave in the middle
/// of their reads. Each viewer gets the file and no provider is asked for an
/// article per viewer.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn viewers_of_one_file_each_get_its_bytes_while_others_leave() {
    const VIEWERS: usize = POOL_STREAMS + 2;
    let data = Arc::new(file());
    let articles = post("v", "movie.mkv", &data, ARTICLE);
    let nntp = LoopbackServer::start(articles.clone()).await.unwrap();
    let folder = tempfile::tempdir().unwrap();
    let runtime = runtime_on(&[&nntp], &folder).await;
    let layout = layout(&articles);
    let first = runtime.open_stored(&layout, "movie.mkv", None).await;
    let handle = tokio::runtime::Handle::current();
    let reopen = {
        let (runtime, handle) = (Arc::clone(&runtime), handle.clone());
        move || {
            handle
                .block_on(runtime.open_stored(&layout, "movie.mkv", None))
                .map_err(|e| e.to_string())
        }
    };
    let reader = BlockingReader::new(first.unwrap(), handle, data.len() as u64)
        .with_pool(Arc::new(reopen), POOL_STREAMS);
    let reader = Arc::new(reader);

    let leaving = (0..VIEWERS).map(|i| {
        let reader = Arc::clone(&reader);
        std::thread::spawn(move || {
            for n in 0..20 {
                let cancel = CancellationToken::new();
                let at = ((i * 5 + n * 3) % ARTICLES * ARTICLE) as u64;
                let timer = {
                    let cancel = cancel.clone();
                    std::thread::spawn(move || {
                        std::thread::sleep(Duration::from_micros(200 * n as u64));
                        cancel.cancel();
                    })
                };
                let _ = with_read_cancel(cancel, || reader.read_at(&mut vec![0; ARTICLE], at));
                timer.join().unwrap();
            }
        })
    });
    let leaving: Vec<_> = leaving.collect();
    let staying = (0..VIEWERS).map(|i| {
        let (reader, data) = (Arc::clone(&reader), Arc::clone(&data));
        std::thread::spawn(move || {
            const READ: usize = 100_000;
            let reads = data.len().div_ceil(READ);
            for n in 0..reads {
                let at = (i * reads / VIEWERS + n) % reads * READ;
                let mut buf = vec![0; READ.min(data.len() - at)];
                let got = reader.read_at(&mut buf, at as u64).unwrap();
                assert_eq!(got, buf.len());
                assert!(buf == data[at..at + got], "viewer {i}: wrong bytes at {at}");
                assert!(reader.streams() <= POOL_STREAMS);
            }
        })
    });
    let staying: Vec<_> = staying.collect();
    let joined = tokio::task::spawn_blocking(move || {
        staying.into_iter().chain(leaving).all(|t| t.join().is_ok())
    });
    assert!(joined.await.unwrap(), "a viewer failed");
    let asked = nntp.body_commands();
    assert!(
        asked < 2 * ARTICLES,
        "{asked} requests for {ARTICLES} articles"
    );
}

/// Two viewers of a file whose first provider has a corrupt first article and
/// whose second has an intact one. The first viewer takes `taken` bytes as
/// they arrive, before the article's checksum; the second must get the file.
async fn second_viewer_of_a_corrupt_copy(taken: usize) {
    use tokio::io::AsyncReadExt;
    let data = file();
    let articles = post("c", "movie.mkv", &data, ARTICLE);
    let mut corrupt = articles.clone();
    let wrong: Vec<u8> = data.iter().map(|b| b ^ 0x5A).collect();
    corrupt[0] = post("c", "movie.mkv", &wrong, ARTICLE)[0].clone();
    let wire = &mut corrupt[0].wire;
    let crc = wire.windows(7).position(|w| w == b"pcrc32=").unwrap() + 7;
    wire[crc..crc + 8].copy_from_slice(b"00000000");
    let slow = Impairment {
        bandwidth: Some(1 << 20),
        ..Impairment::default()
    };
    let bad = LoopbackServer::start_impaired(corrupt, slow).await.unwrap();
    let good = LoopbackServer::start(articles.clone()).await.unwrap();
    let folder = tempfile::tempdir().unwrap();
    let runtime = runtime_on(&[&bad, &good], &folder).await;
    let layout = layout(&articles);
    let open = || runtime.open_stored(&layout, "movie.mkv", None);

    let mut first = open().await.unwrap();
    let mut seen = vec![0; taken];
    first.read_exact(&mut seen).await.unwrap();
    assert!(
        seen[..16] != data[..16],
        "the corrupt copy was not streamed"
    );
    drop(first);

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let mut got = vec![0; ARTICLE];
        let mut second = open().await.unwrap();
        second.read_exact(&mut got).await.unwrap();
        if got == data[..ARTICLE] {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the store keeps serving the corrupt copy"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_corrupt_copy_another_provider_replaced_is_not_kept() {
    second_viewer_of_a_corrupt_copy(2 * ARTICLE).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_corrupt_copy_is_not_kept_when_its_viewer_leaves() {
    second_viewer_of_a_corrupt_copy(64).await;
}
