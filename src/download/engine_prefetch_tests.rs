//! Download ahead (`UsenetEngine::prefetch`) against InfiniDysk's loopback
//! NNTP server, read through a proxy that logs each BODY request.

use std::time::Duration;

use base64::Engine as _;
use infinidysk_core::{FileMeta, NzbFile, Segment, Segments};
use infinidysk_testkit::{post, Article, LoopbackServer};
use tokio_util::sync::CancellationToken;

use super::engine_usenet::{Server, UsenetEngine};
use super::fast_start::{Filled, Settings, Store};
use super::usenet_testkit::{counting_proxy, CountingProxy};

const ARTICLE: usize = 16 << 10;
/// 20 articles; the head is 4 of them, the tail 2.
const ARTICLES: usize = 20;
const HEAD: u64 = 4 * ARTICLE as u64;
const TAIL: u64 = 2 * ARTICLE as u64;

struct Setup {
    data: Vec<u8>,
    articles: Vec<Article>,
    blob: String,
    key: String,
    other_articles: Vec<Article>,
    /// The second file's blob.
    other: String,
    nntp: LoopbackServer,
    proxy: CountingProxy,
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
    let key = moss_vodengine::storage::stream::layout_key(&blob);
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
        articles,
        blob,
        key,
        other_articles: other_articles.clone(),
        other: blob_of(&other_articles),
        nntp,
        proxy,
        engine,
        _folder: folder,
    }
}

impl Setup {
    fn store(&self) -> &Store {
        self.engine.fast_start().expect("the store opened")
    }

    /// The article numbers asked for so far, in order.
    fn bodies(&self) -> Vec<usize> {
        self.proxy
            .bodies
            .lock()
            .unwrap()
            .iter()
            .map(|id| {
                let id = id.trim_matches(|c| c == '<' || c == '>');
                self.articles
                    .iter()
                    .position(|a| a.message_id.trim_matches(|c| c == '<' || c == '>') == id)
                    .expect("a posted article")
            })
            .collect()
    }

    async fn prefetch(&self, connections: usize) -> Filled {
        self.fill(&self.blob, connections).await
    }

    async fn fill(&self, blob: &str, connections: usize) -> Filled {
        self.engine
            .prefetch(blob, connections, &CancellationToken::new())
            .await
            .unwrap()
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

fn split(bodies: &[usize]) -> (Vec<usize>, Vec<usize>) {
    let mut tail = bodies[..2].to_vec();
    let mut head = bodies[2..].to_vec();
    tail.sort_unstable();
    head.sort_unstable();
    (tail, head)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_fill_reads_the_tail_then_the_head_inside_its_connections() {
    let s = setup(None).await;
    let filled = s.prefetch(2).await;
    assert_eq!(filled, Filled::Filled { bytes: HEAD + TAIL });
    let bodies = s.bodies();
    assert_eq!(bodies.len(), 6, "{bodies:?}");
    assert_eq!(
        split(&bodies),
        (vec![ARTICLES - 2, ARTICLES - 1], vec![0, 1, 2, 3]),
        "{bodies:?}"
    );
    let peak = s.proxy.peak.load(std::sync::atomic::Ordering::SeqCst);
    assert_eq!(peak, 2, "articles in flight");
    s.stored(HEAD + TAIL).await;
    // Never played: last used stays 0.
    let (last_used, created_at) = s.store().times(&s.key).unwrap();
    assert_eq!(last_used, 0);
    assert!(created_at > 0);
    s.served_from_store(0, HEAD).await;
    s.served_from_store(s.data.len() as u64 - TAIL, s.data.len() as u64)
        .await;

    // A full file asks for nothing more.
    assert_eq!(s.prefetch(2).await, Filled::Full);
    assert_eq!(s.bodies().len(), 6, "only the reads above");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_partial_entry_gets_only_its_missing_ranges_and_keeps_its_last_use() {
    let s = setup(None).await;
    let store = s.store();
    let size = s.data.len() as u64;
    let half = 2 * ARTICLE;
    store.put(&s.key, size, 0, &s.data[..half]);
    s.stored(half as u64).await;
    store.touch(&s.key);
    let (played, _) = store.times(&s.key).unwrap();
    assert!(played > 0);

    let filled = s.prefetch(2).await;
    assert_eq!(
        filled,
        Filled::Filled {
            bytes: HEAD + TAIL - half as u64
        }
    );
    assert_eq!(
        split(&s.bodies()),
        (vec![ARTICLES - 2, ARTICLES - 1], vec![2, 3])
    );
    s.stored(HEAD + TAIL).await;
    assert_eq!(
        store.times(&s.key).unwrap().0,
        played,
        "last used unchanged"
    );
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

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancelling_stops_a_fill() {
    let s = setup(None).await;
    let (arrived, release) = s.nntp.hold_article(&s.articles[ARTICLES - 2].message_id);
    let cancel = CancellationToken::new();
    let fill = {
        let token = cancel.clone();
        let engine = &s.engine;
        let blob = s.blob.clone();
        async move { engine.prefetch(&blob, 2, &token).await }
    };
    let (filled, ()) = tokio::join!(fill, async {
        arrived.await.unwrap();
        cancel.cancel();
    });
    assert_eq!(filled.unwrap(), Filled::Cancelled);
    let _ = release.send(());
    assert!(
        s.bodies().iter().all(|&i| i >= ARTICLES - 2),
        "no head read"
    );
    assert_eq!(s.store().stats().bytes, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_full_budget_gets_no_fill() {
    let s = setup(None).await;
    let mut settings = s.store().settings();
    settings.fast_start_bytes = HEAD;
    s.store().set_settings(settings);
    assert_eq!(s.prefetch(2).await, Filled::NoRoom);
    assert!(s.bodies().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_fills_on_one_engine_share_one_fills_connections() {
    let s = setup(None).await;
    // A warm fill and a Continue Watching fill of two files, started together.
    let (warm, watching) = tokio::join!(s.fill(&s.blob, 2), s.fill(&s.other, 2));
    assert_eq!(warm, Filled::Filled { bytes: HEAD + TAIL });
    assert_eq!(watching, Filled::Filled { bytes: HEAD + TAIL });
    assert_eq!(s.proxy.bodies.lock().unwrap().len(), 12);
    let peak = s.proxy.peak.load(std::sync::atomic::Ordering::SeqCst);
    assert_eq!(peak, 2, "articles in flight");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_second_fill_of_the_same_file_returns_at_once() {
    let s = setup(None).await;
    let (arrived, release) = s.nntp.hold_article(&s.articles[ARTICLES - 2].message_id);
    let (first, ()) = tokio::join!(s.prefetch(2), async {
        arrived.await.unwrap();
        let again = tokio::time::timeout(Duration::from_secs(5), s.prefetch(2))
            .await
            .expect("returned at once");
        assert_eq!(again, Filled::InProgress);
        let _ = release.send(());
    });
    assert_eq!(first, Filled::Filled { bytes: HEAD + TAIL });
    assert_eq!(s.bodies().len(), 6, "read once");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancelling_a_fill_that_waits_for_its_turn() {
    let s = setup(None).await;
    let (arrived, release) = s.nntp.hold_article(&s.articles[ARTICLES - 2].message_id);
    let cancel = CancellationToken::new();
    let (engine, other) = (&s.engine, s.other.as_str());
    let (first, ()) = tokio::join!(s.prefetch(2), async {
        arrived.await.unwrap();
        let mut waiting = std::pin::pin!(engine.prefetch(other, 2, &cancel));
        // Polled once: it waits for its turn behind the first fill.
        assert!(futures_util::poll!(waiting.as_mut()).is_pending());
        cancel.cancel();
        let waited = waiting.await;
        assert_eq!(waited.unwrap(), Filled::Cancelled);
        let _ = release.send(());
    });
    assert_eq!(first, Filled::Filled { bytes: HEAD + TAIL });
    let other: Vec<String> = s
        .other_articles
        .iter()
        .map(|a| a.message_id.clone())
        .collect();
    assert!(
        !s.proxy.bodies.lock().unwrap().iter().any(|id| other
            .iter()
            .any(|o| id.contains(o.trim_matches(|c| c == '<' || c == '>')))),
        "the cancelled fill read nothing"
    );
    // The cancelled fill left no claim on its file.
    assert_eq!(
        s.fill(&s.other, 2).await,
        Filled::Filled { bytes: HEAD + TAIL }
    );
}
