//! Download ahead (`UsenetEngine::prefetch`) against InfiniDysk's loopback
//! NNTP server, read through a proxy that logs each BODY request.

use std::time::Duration;

use base64::Engine as _;
use infinidysk_core::{FileMeta, NzbFile, Segment, Segments};
use infinidysk_testkit::{post, Article, LoopbackServer};
use tokio_util::sync::CancellationToken;

use super::engine_usenet::{Server, UsenetEngine};
use super::fast_start::{Settings, Store};
use super::usenet_testkit::{counting_proxy, CountingProxy};

const ARTICLE: usize = 16 << 10;
/// 20 articles; the head is 4 of them, the tail 2.
const ARTICLES: usize = 20;
const HEAD: u64 = 4 * ARTICLE as u64;
const TAIL: u64 = 2 * ARTICLE as u64;

struct Setup {
    data: Vec<u8>,
    blob: String,
    _nntp: LoopbackServer,
    _proxy: CountingProxy,
    engine: std::sync::Arc<UsenetEngine>,
    _folder: tempfile::TempDir,
}

/// The stream blob of `articles`, each [`ARTICLE`] bytes.
fn blob_of(articles: &[Article]) -> String {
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
    base64::engine::general_purpose::STANDARD
        .encode(infinidysk_core::blob::encode_meta(&meta).unwrap())
}

/// A posted file, an engine with a small head and tail reading it through
/// the proxy, and the file's stream blob. `gone` names an article the
/// provider does not have. A second file (`other`) is posted too.
async fn setup(gone: Option<usize>) -> Setup {
    let data: Vec<u8> = (0..(ARTICLES * ARTICLE) as u32)
        .map(|i| (i * 7 % 251) as u8)
        .collect();
    let articles = post("a", "movie.mkv", &data, ARTICLE);
    let other_data: Vec<u8> = data.iter().map(|b| b ^ 0x5A).collect();
    let other_articles = post("b", "other.mkv", &other_data, ARTICLE);
    let mut layout = articles.clone();
    if let Some(i) = gone {
        layout[i].message_id = "gone@test".into();
    }
    let blob = blob_of(&layout);
    let served: Vec<Article> = articles.iter().chain(&other_articles).cloned().collect();
    let nntp = LoopbackServer::start(served).await.unwrap();
    let proxy = counting_proxy(nntp.addr(), Duration::from_millis(10)).await;
    let server = Server {
        host: "127.0.0.1".into(),
        port: proxy.addr.port(),
        tls: false,
        username: String::new(),
        password: String::new(),
        connections: 8,
        fast_start: Settings {
            fast_start_head_bytes: HEAD,
            fast_start_tail_bytes: TAIL,
            idle_connections: 0,
            ..Settings::default()
        },
    };
    let folder = tempfile::tempdir().unwrap();
    let engine = UsenetEngine::start(&server, folder.path().to_path_buf())
        .await
        .unwrap();
    Setup {
        data,

        blob,
        _nntp: nntp,
        _proxy: proxy,

        engine,
        _folder: folder,
    }
}

impl Setup {
    fn store(&self) -> &Store {
        self.engine.fast_start().expect("the store opened")
    }

    /// Waits until the store holds `bytes`.
    async fn stored(&self, bytes: u64) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        while self.store().stats().bytes < bytes {
            assert!(
                tokio::time::Instant::now() < deadline,
                "stored: {:?}",
                self.store().stats()
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// Reads `a..b` through a stream and checks it came from the store.
    async fn served_from_store(&self, a: u64, b: u64) {
        use tokio::io::{AsyncReadExt, AsyncSeekExt};
        let before = self.store().stats().hit_bytes;
        let mut reader = self.engine.open_blob(&self.blob, "movie.mkv").unwrap();
        reader.seek(std::io::SeekFrom::Start(a)).await.unwrap();
        let mut buf = vec![0; (b - a) as usize];
        reader.read_exact(&mut buf).await.unwrap();
        assert!(buf == self.data[a as usize..b as usize]);
        assert_eq!(self.store().stats().hit_bytes - before, b - a);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_missing_article_fails_the_fill_and_stores_only_real_bytes() {
    let s = setup(Some(2)).await;
    let size = s.data.len() as u64;
    assert!(s
        .engine
        .prefetch(&s.blob, 2, &CancellationToken::new())
        .await
        .is_err());
    // The tail came first and is real; nothing of the head is stored.
    s.stored(TAIL).await;
    assert_eq!(s.store().stats().bytes, TAIL);
    s.served_from_store(size - TAIL, size).await;
}
