// Derived from InfiniDysk (MIT), https://github.com/infinidysk/infinidysk crates/stream/tests/reader.rs at aef7af05. See LICENSES/infinidysk-MIT.txt.
//! Readers against loopback NNTP servers.

use std::io::SeekFrom;
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio_util::sync::CancellationToken;

use super::{BlockingReader, Budget, Cache, Fault, Filler, Gaps, ReaderOpts, SegmentReader};
use crate::layout::Layout;
use crate::nntp::Client;
use crate::testkit::{self, Corpus, LoopbackServer};

const ARTICLE_SIZE: usize = 16 * 1024;
const MISSING: usize = 5;

fn setup(corpus: &Corpus, servers: &[&LoopbackServer]) -> (Arc<Client>, Arc<Layout>) {
    setup_timed(corpus, servers, Duration::from_secs(5))
}

fn setup_timed(
    corpus: &Corpus,
    servers: &[&LoopbackServer],
    timeout: Duration,
) -> (Arc<Client>, Arc<Layout>) {
    let article_size = corpus.data.len() / corpus.articles.len();
    (
        testkit::client_timed(servers, 4, timeout),
        testkit::layout(&corpus.articles, corpus.data.len(), article_size),
    )
}

fn budget() -> Budget {
    Budget::new(64 << 20)
}

/// Playback with up to `window` segments in flight.
fn playback(window: usize) -> ReaderOpts {
    ReaderOpts {
        max_ahead: window,
        initial_ahead: 8.min(window),
        ..ReaderOpts::playback()
    }
}

async fn until(within: Duration, what: &str, mut done: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + within;
    while !done() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "never happened: {what}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn reads_and_seeks_across_segments_filling_missing_ones() {
    let corpus = Corpus::generate(1025, 24, ARTICLE_SIZE);
    let mut served = corpus.articles.clone();
    served.remove(MISSING);
    let server = LoopbackServer::start(served).await.unwrap();
    let (client, layout) = setup(&corpus, &[&server]);
    let mut expected = corpus.data.clone();
    expected[MISSING * ARTICLE_SIZE..(MISSING + 1) * ARTICLE_SIZE].fill(0);

    let mut reader = SegmentReader::new(client, layout, playback(8), budget());
    let mut all = Vec::new();
    reader.read_to_end(&mut all).await.unwrap();
    assert!(all == expected, "sequential read");

    // Backwards out of the window, forwards inside it, far forwards, from the end.
    for (seek, len) in [
        (
            SeekFrom::Start(2 * ARTICLE_SIZE as u64 + 7),
            3 * ARTICLE_SIZE,
        ),
        (SeekFrom::Current(i64::try_from(ARTICLE_SIZE).unwrap()), 100),
        (SeekFrom::Start(20 * ARTICLE_SIZE as u64 - 1), 2),
        (SeekFrom::End(-100), 100),
    ] {
        let pos = usize::try_from(reader.seek(seek).await.unwrap()).unwrap();
        let mut buf = vec![0; len];
        reader.read_exact(&mut buf).await.unwrap();
        assert!(buf == expected[pos..pos + len], "read at {pos}");
    }
    assert_eq!(reader.read(&mut [0; 8]).await.unwrap(), 0, "end of file");

    for opts in [ReaderOpts::probe(), ReaderOpts::download()] {
        let (client, layout) = setup(&corpus, &[&server]);
        let mut strict = SegmentReader::new(client, layout, opts, budget());
        let mut head = vec![0; MISSING * ARTICLE_SIZE];
        strict.read_exact(&mut head).await.unwrap();
        assert_eq!(head, corpus.data[..head.len()]);
        assert!(
            strict.read(&mut [0; 8]).await.is_err(),
            "strict reads fail instead of filling"
        );
    }

    let (client, layout) = setup(&corpus, &[&server]);
    let opts = playback(8).with_filler(Filler::Ts188);
    let mut ts = SegmentReader::new(client, layout, opts, budget());
    let mut all = Vec::new();
    ts.read_to_end(&mut all).await.unwrap();
    let gap = MISSING * ARTICLE_SIZE;
    assert_eq!(
        all[gap..gap + ARTICLE_SIZE],
        Filler::Ts188.fill(gap as u64, ARTICLE_SIZE),
        "null packets on the file's packet grid"
    );
    assert_eq!(all[..gap], corpus.data[..gap]);
}

#[tokio::test]
async fn known_holes_skip_providers_and_too_many_in_a_row_fail() {
    let corpus = Corpus::generate(1025, 12, ARTICLE_SIZE);
    let server = LoopbackServer::start(corpus.articles.clone())
        .await
        .unwrap();
    let gaps = Arc::new(Gaps::default());
    gaps.refresh([3, 4].into(), false);
    let (client, layout) = setup(&corpus, &[&server]);
    let mut reader =
        SegmentReader::new(client, layout, playback(8), budget()).with_gaps(Arc::clone(&gaps));
    let mut all = Vec::new();
    reader.read_to_end(&mut all).await.unwrap();
    assert_eq!(server.body_commands(), 10, "known holes are not requested");
    assert!(all[3 * ARTICLE_SIZE..5 * ARTICLE_SIZE]
        .iter()
        .all(|&b| b == 0));

    gaps.refresh([3, 4, 5].into(), false);
    let (client, layout) = setup(&corpus, &[&server]);
    let mut reader = SegmentReader::new(client, layout, playback(8), budget()).with_gaps(gaps);
    assert!(reader.read_to_end(&mut Vec::new()).await.is_err());
}

#[tokio::test]
async fn readers_share_fetches_and_reread_from_the_cache() {
    let corpus = Corpus::generate(1025, 12, ARTICLE_SIZE);
    let server = LoopbackServer::start(corpus.articles.clone())
        .await
        .unwrap();
    let (client, layout) = setup(&corpus, &[&server]);
    let cache = Arc::new(Cache::new(64 * ARTICLE_SIZE as u64));

    let read = || {
        let mut reader = SegmentReader::new(
            Arc::clone(&client),
            Arc::clone(&layout),
            playback(8),
            budget(),
        )
        .with_cache(Arc::clone(&cache));
        async move {
            let mut all = Vec::new();
            reader.read_to_end(&mut all).await.unwrap();
            all
        }
    };
    let (a, b) = tokio::join!(read(), read());
    assert!(a == corpus.data && b == corpus.data, "concurrent readers");
    assert_eq!(server.body_commands(), 12, "one request per segment");
    assert!(read().await == corpus.data, "cached reread");
    assert_eq!(server.body_commands(), 12, "reread from memory");
    let stats = cache.stats();
    assert_eq!((stats.misses, stats.memory_hits + stats.joined), (12, 24));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn blocking_reads_return_exact_bytes_and_stop_when_cancelled() {
    let corpus = Corpus::generate(1025, 24, ARTICLE_SIZE);
    let server = LoopbackServer::start(corpus.articles.clone())
        .await
        .unwrap();
    let (client, layout) = setup(&corpus, &[&server]);
    let reader = SegmentReader::new(client, layout, ReaderOpts::playback(), budget());
    let mut blocking = BlockingReader::new(reader, tokio::runtime::Handle::current());
    let data = corpus.data.clone();
    tokio::task::spawn_blocking(move || {
        let cancel = CancellationToken::new();
        for (offset, len) in [
            (0, 100),
            (5 * ARTICLE_SIZE - 3, 2 * ARTICLE_SIZE),
            (data.len() - 10, 64),
        ] {
            let mut buf = vec![0; len];
            let n = blocking.read_at(offset as u64, &mut buf, &cancel).unwrap();
            assert_eq!(n, len.min(data.len() - offset));
            assert_eq!(buf[..n], data[offset..offset + n]);
        }
        cancel.cancel();
        let error = blocking.read_at(0, &mut [0; 8], &cancel).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::Interrupted);
    })
    .await
    .unwrap();

    let hanging = LoopbackServer::start_hanging(corpus.articles.clone(), 0, 0, Duration::ZERO)
        .await
        .unwrap();
    let (client, layout) = setup(&corpus, &[&hanging]);
    let reader = SegmentReader::new(client, layout, ReaderOpts::playback(), budget());
    let mut blocking = BlockingReader::new(reader, tokio::runtime::Handle::current());
    let cancel = CancellationToken::new();
    let read = tokio::task::spawn_blocking({
        let cancel = cancel.clone();
        move || blocking.read_at(0, &mut [0; 8], &cancel)
    });
    until(
        Duration::from_secs(5),
        "the read reaches the server",
        || hanging.open_connections() > 0,
    )
    .await;
    cancel.cancel();
    let error = tokio::time::timeout(Duration::from_secs(1), read)
        .await
        .expect("a cancelled read returns at once")
        .unwrap()
        .unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::Interrupted);
}

#[tokio::test]
async fn flight_rechecks_memory_under_inflight_lock_without_duplicate_fetch() {
    use super::cache::FlightLookup;
    use crate::nntp::Workload;
    use bytes::Bytes;

    let corpus = Corpus::generate(77, 1, ARTICLE_SIZE);
    let article = &corpus.articles[0];
    let server = LoopbackServer::start(corpus.articles.clone())
        .await
        .unwrap();
    let (client, _) = setup(&corpus, &[&server]);
    let cache = Arc::new(Cache::new(4 * ARTICLE_SIZE as u64));

    // Simulate Flight 1 finishing (inserting into memory and dropping Landing)
    // after Reader 2 missed the lock-free check in `Cache::body` and before
    // Reader 2 acquired `inflight.lock()` inside `Cache::flight`.
    let expected = Bytes::from(corpus.data.clone());
    cache.insert(&article.message_id, expected.clone());

    match cache.flight(
        &client,
        &article.message_id,
        Workload::Stream,
        None,
        None,
        None,
    ) {
        FlightLookup::Hit(got) => assert_eq!(got, expected),
        FlightLookup::Join(..) => panic!("unexpected in-flight join"),
        FlightLookup::Start(_) => panic!("flight started a duplicate fetch for cached article"),
    }

    assert_eq!(server.body_commands(), 0, "no NNTP BODY command issued");
    let stats = cache.stats();
    assert_eq!(stats.misses, 0);
    assert_eq!(stats.memory_hits, 1);
    assert_eq!(stats.bytes_served, expected.len() as u64);

    // Concurrent `Cache::body` calls on an uncached held article share one NNTP fetch.
    let cache = Arc::new(Cache::new(4 * ARTICLE_SIZE as u64));
    let (arrived, release) = server.hold_article(&article.message_id);
    let f1 = tokio::spawn({
        let cache = Arc::clone(&cache);
        let client = Arc::clone(&client);
        let id = article.message_id.clone();
        async move {
            cache
                .body(&client, &id, Workload::Stream, None, None, None)
                .await
                .unwrap()
        }
    });
    arrived.await.unwrap();
    let f2 = cache.body(
        &client,
        &article.message_id,
        Workload::Stream,
        None,
        None,
        None,
    );
    let f3 = cache.body(
        &client,
        &article.message_id,
        Workload::Stream,
        None,
        None,
        None,
    );
    let _ = release.send(());
    let (r1, r2, r3) = tokio::join!(f1, f2, f3);
    assert_eq!(r1.unwrap(), expected);
    assert_eq!(r2.unwrap(), expected);
    assert_eq!(r3.unwrap(), expected);
    assert_eq!(server.body_commands(), 1, "at most one NNTP BODY command");
}

#[tokio::test]
async fn a_strict_read_reports_the_segment_it_fails_on() {
    let corpus = Corpus::generate(1026, 8, ARTICLE_SIZE);
    let mut served = corpus.articles.clone();
    served.remove(MISSING);
    let server = LoopbackServer::start(served).await.unwrap();
    let (client, layout) = setup(&corpus, &[&server]);
    let reported = Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = Arc::clone(&reported);
    let mut reader = SegmentReader::new(client, layout, ReaderOpts::download(), budget())
        .with_report(Arc::new(move |index, fault| {
            sink.lock().unwrap().push((index, fault));
        }));

    assert!(reader.read_to_end(&mut Vec::new()).await.is_err());
    assert_eq!(*reported.lock().unwrap(), [(MISSING, Fault::Missing)]);
    assert_eq!(reader.segments_read(), MISSING as u64, "the five before it");
}

#[tokio::test]
async fn a_reader_that_let_go_of_its_read_ahead_reads_on_from_where_it_stood() {
    let corpus = Corpus::generate(1027, 8, ARTICLE_SIZE);
    let server = LoopbackServer::start(corpus.articles.clone())
        .await
        .unwrap();
    let (client, layout) = setup(&corpus, &[&server]);
    let budget = budget();
    let mut reader = SegmentReader::new(client, layout, ReaderOpts::download(), budget.clone());

    let mut head = vec![0; 3 * ARTICLE_SIZE];
    reader.read_exact(&mut head).await.unwrap();
    assert!(head == corpus.data[..3 * ARTICLE_SIZE]);
    assert_eq!(reader.segments_read(), 3);

    reader.release_ahead();
    // The read-ahead held budget; letting go gives it back. Only the segment the
    // reader stands in stays held, which the rest of the budget being free at once shows.
    let all = tokio::time::timeout(
        Duration::from_secs(5),
        budget
            .semaphore
            .acquire_many(budget.capacity() - ARTICLE_SIZE as u32),
    )
    .await
    .expect("the read-ahead let go of the budget")
    .unwrap();
    drop(all);

    let mut rest = Vec::new();
    reader.read_to_end(&mut rest).await.unwrap();
    assert!(rest == corpus.data[3 * ARTICLE_SIZE..]);
    assert_eq!(reader.segments_read(), 8);
}

/// The read-ahead of a playback reader grows with what it reads: one that stops
/// after a short read (a playlist's, an index's, a seek away) has asked the
/// provider for the opening window plus about what it read, not the whole window;
/// one that reads on has the whole window, so steady playback keeps its rate.
#[tokio::test]
async fn playback_read_ahead_grows_with_what_the_reader_read() {
    const READ: usize = 10;
    let opts = ReaderOpts::playback();
    let corpus = Corpus::generate(17, 4 * opts.max_ahead, ARTICLE_SIZE);
    let server = LoopbackServer::start(corpus.articles.clone())
        .await
        .unwrap();
    let (client, layout) = setup(&corpus, &[&server]);
    let mut reader = SegmentReader::new(client, layout, opts, budget());
    assert_eq!(reader.ahead(), opts.initial_ahead, "a fresh reader");

    let mut head = vec![0; READ * ARTICLE_SIZE];
    reader.read_exact(&mut head).await.unwrap();
    assert!(head == corpus.data[..head.len()]);
    // It stands at most on segment READ, having moved past at most READ
    // segments: its window ahead of it is the opening one plus those.
    let scheduled = reader.next;
    assert!(
        scheduled <= READ + opts.initial_ahead + READ,
        "scheduled {scheduled} segments after reading {READ}"
    );
    until(
        Duration::from_secs(5),
        "the scheduled fetches arrive",
        || server.body_commands() >= scheduled,
    )
    .await;
    assert_eq!(
        server.body_commands(),
        scheduled,
        "asked the provider for more than the reader scheduled"
    );
    assert!(
        scheduled < opts.max_ahead,
        "a short read must not open the whole window ({scheduled})"
    );

    let mut rest = vec![0; opts.max_ahead * ARTICLE_SIZE];
    reader.read_exact(&mut rest).await.unwrap();
    assert_eq!(reader.ahead(), opts.max_ahead, "a reader that reads on");
    assert_eq!(reader.next - reader.head, opts.max_ahead);
}
