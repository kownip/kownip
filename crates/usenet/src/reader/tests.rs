// Derived from InfiniDysk (MIT), https://github.com/infinidysk/infinidysk crates/stream/tests/reader.rs at aef7af05. See LICENSES/infinidysk-MIT.txt.
//! Readers against loopback NNTP servers.

use std::io::SeekFrom;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeekExt};
use tokio_util::sync::CancellationToken;

use super::{
    BlockingReader, Budget, Cache, Fault, Filler, Gaps, ReaderOpts, Report, SegmentReader,
};
use crate::layout::{Layout, Segment};
use crate::nntp::{Client, Stage};
use crate::testkit::{self, Corpus, Impairment, LoopbackServer};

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

/// Playback with exactly `window` segments in flight once reading.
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

/// Polls one read of `reader` once, so it queues its opening window, and
/// drops the read.
async fn start_fetches(reader: &mut SegmentReader) {
    std::future::poll_fn(|cx| {
        let mut byte = [0; 1];
        let mut buf = tokio::io::ReadBuf::new(&mut byte);
        let _ = std::pin::Pin::new(&mut *reader).poll_read(cx, &mut buf);
        std::task::Poll::Ready(())
    })
    .await;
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
async fn a_repost_stands_in_for_a_missing_or_corrupt_article() {
    let corpus = Corpus::generate(1025, 6, ARTICLE_SIZE);
    let mut served = corpus.articles.clone();
    let mut repost = served[1].clone();
    repost.message_id = "repost-1@loopback".into();
    served.remove(1);
    served.push(repost);
    // Segment 3's posted copy fails its CRC; its repost is intact.
    let mut good = served[2].clone();
    good.message_id = "repost-3@loopback".into();
    let at = served[2]
        .wire
        .windows(7)
        .position(|w| w == b"pcrc32=")
        .unwrap()
        + 7;
    served[2].wire[at] = if served[2].wire[at] == b'0' {
        b'1'
    } else {
        b'0'
    };
    served.push(good);
    let server = LoopbackServer::start(served).await.unwrap();
    let (client, layout) = setup(&corpus, &[&server]);
    let mut segments = layout.segments().to_vec();
    segments[1].alternates = vec!["gone@loopback".into(), "repost-1@loopback".into()];
    segments[3].alternates = vec!["repost-3@loopback".into()];
    let layout = Arc::new(Layout::new(segments).unwrap());

    for opts in [ReaderOpts::playback(), ReaderOpts::download()] {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let report: Report = Arc::new(move |index, fault| {
            let _ = tx.send((index, fault));
        });
        let mut reader =
            SegmentReader::new(Arc::clone(&client), Arc::clone(&layout), opts, budget())
                .with_report(report);
        let mut all = Vec::new();
        reader.read_to_end(&mut all).await.unwrap();
        assert!(all == corpus.data, "every byte as posted");
        drop(reader);
        assert_eq!(rx.recv().await, None, "nothing filled or reported");
    }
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
async fn reading_back_into_the_previous_segment_fetches_nothing_again() {
    let corpus = Corpus::generate(1025, 12, ARTICLE_SIZE);
    let server = LoopbackServer::start(corpus.articles.clone())
        .await
        .unwrap();
    let (client, layout) = setup(&corpus, &[&server]);
    let mut reader = SegmentReader::new(client, layout, playback(1), budget());
    let mut buf = vec![0; 2 * ARTICLE_SIZE];
    reader.read_exact(&mut buf).await.unwrap();
    let fetched = server.body_commands();

    reader.seek(SeekFrom::Start(10)).await.unwrap();
    let mut back = vec![0; 100];
    reader.read_exact(&mut back).await.unwrap();
    assert_eq!(back, corpus.data[10..110]);
    assert_eq!(server.body_commands(), fetched);
}

#[tokio::test]
async fn bounded_reads_fetch_beyond_the_hint_only_on_demand() {
    let corpus = Corpus::generate(1025, 12, ARTICLE_SIZE);
    let server = LoopbackServer::start(corpus.articles.clone())
        .await
        .unwrap();
    for (end, start) in [
        (0, 0),
        (ARTICLE_SIZE, ARTICLE_SIZE - 1),
        (3 * ARTICLE_SIZE + 7, 3 * ARTICLE_SIZE + 2),
    ] {
        let (client, layout) = setup(&corpus, &[&server]);
        let mut reader = SegmentReader::new(client, layout, ReaderOpts::download(), budget());
        reader.set_end(end as u64);
        reader.seek(SeekFrom::Start(start as u64)).await.unwrap();
        let mut byte = [0; 1];
        reader.read_exact(&mut byte).await.unwrap();
        assert_eq!(byte[0], corpus.data[start]);
        let index = start / ARTICLE_SIZE;
        assert_eq!(
            reader.queued_end(),
            index + 1,
            "no speculative fetch past the hint"
        );

        let next = (index + 1) * ARTICLE_SIZE;
        reader.seek(SeekFrom::Start(next as u64)).await.unwrap();
        reader.read_exact(&mut byte).await.unwrap();
        assert_eq!(byte[0], corpus.data[next]);
        assert_eq!(
            reader.queued_end(),
            index + 2,
            "an explicit read still works"
        );
    }
}

#[tokio::test]
async fn the_window_opens_fully_once_the_first_segment_is_read() {
    let corpus = Corpus::generate(1025, 64, ARTICLE_SIZE);
    let server = LoopbackServer::start(corpus.articles.clone())
        .await
        .unwrap();
    let (client, layout) = setup(&corpus, &[&server]);
    let mut reader = SegmentReader::new(client, layout, playback(32), budget());
    start_fetches(&mut reader).await;
    assert_eq!(reader.queued_end(), 8, "the opening window");
    // A playback read can be served from the head's streamed prefix, which
    // is not reading the segment and leaves the window at 8. Once the head
    // fetch has ended, the read takes the whole segment.
    until(Duration::from_secs(5), "the first segment fetched", || {
        reader.head_settled()
    })
    .await;
    reader.read_exact(&mut [0; 1]).await.unwrap();
    assert_eq!(
        reader.queued_end(),
        33,
        "the read segment plus a full window"
    );
    until(Duration::from_secs(5), "33 requests", || {
        server.body_commands() >= 33
    })
    .await;
    assert_eq!(server.body_commands(), 33);
}

#[tokio::test]
async fn large_articles_ramp_the_window_up_instead_of_queueing_it_at_once() {
    const SIZE: usize = 1024 * 1024;
    let corpus = Corpus::generate(1025, 40, SIZE);
    let server = LoopbackServer::start(corpus.articles.clone())
        .await
        .unwrap();
    let (client, layout) = setup(&corpus, &[&server]);
    let mut reader = SegmentReader::new(client, layout, playback(32), budget());
    reader.read_exact(&mut [0; 1]).await.unwrap();
    // At most one segment read: 8 or 16 ahead, not the full 32.
    let queued = reader.queued_end();
    assert!(queued <= 17, "queued up to segment {queued}");
}

#[tokio::test]
async fn presets_keep_their_windows() {
    let corpus = Corpus::generate(1025, 80, ARTICLE_SIZE);
    let server = LoopbackServer::start(corpus.articles.clone())
        .await
        .unwrap();
    for (opts, opening, reading) in [
        (ReaderOpts::playback(), 8, 64),
        (ReaderOpts::probe(), 4, 8),
        (ReaderOpts::download(), 64, 64),
    ] {
        let (client, layout) = setup(&corpus, &[&server]);
        let mut reader = SegmentReader::new(client, layout, opts, budget());
        start_fetches(&mut reader).await;
        assert_eq!(reader.queued_end(), opening, "{opts:?} opening window");
        // Playback is not strict: its read could take a byte from the head's
        // streamed prefix, which does not open the window. Probe and download
        // are strict and wait for the segment anyway.
        until(Duration::from_secs(5), "the first segment fetched", || {
            reader.head_settled()
        })
        .await;
        reader.read_exact(&mut [0; 1]).await.unwrap();
        assert_eq!(reader.queued_end(), 1 + reading, "{opts:?} reading window");
    }
}

#[tokio::test]
async fn readers_sharing_a_budget_smaller_than_a_segment_still_finish() {
    let corpus = Corpus::generate(1025, 12, ARTICLE_SIZE);
    let server = LoopbackServer::start(corpus.articles.clone())
        .await
        .unwrap();
    let (client, layout) = setup(&corpus, &[&server]);
    let budget = Budget::new(ARTICLE_SIZE / 2);

    let read = |offset: u64| {
        let mut reader = SegmentReader::new(
            Arc::clone(&client),
            Arc::clone(&layout),
            playback(8),
            budget.clone(),
        );
        async move {
            reader.seek(SeekFrom::Start(offset)).await.unwrap();
            let mut all = Vec::new();
            reader.read_to_end(&mut all).await.unwrap();
            all
        }
    };
    let half = corpus.data.len() / 2;
    let (a, b) = tokio::join!(read(0), read(half as u64));
    assert!(a == corpus.data, "first reader");
    assert!(b == corpus.data[half..], "second reader");
    assert_eq!(budget.available(), ARTICLE_SIZE / 2, "budget returned");
}

#[tokio::test]
async fn an_idle_reader_holding_the_budget_does_not_freeze_another() {
    let corpus = Corpus::generate(1025, 12, ARTICLE_SIZE);
    let server = LoopbackServer::start(corpus.articles.clone())
        .await
        .unwrap();
    let (client, layout) = setup(&corpus, &[&server]);
    let budget = Budget::new(4 * ARTICLE_SIZE);
    let reader = || {
        SegmentReader::new(
            Arc::clone(&client),
            Arc::clone(&layout),
            playback(8),
            budget.clone(),
        )
    };
    // Its window takes the whole budget and queues more; it never reads again.
    let mut idle = reader();
    idle.read_exact(&mut [0; 1]).await.unwrap();

    let mut all = Vec::new();
    tokio::time::timeout(Duration::from_secs(10), reader().read_to_end(&mut all))
        .await
        .expect("the second reader finishes")
        .unwrap();
    assert!(all == corpus.data, "second reader");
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

#[tokio::test]
async fn a_reader_joining_a_fetch_follows_the_leaders_stage() {
    let corpus = Corpus::generate(1025, 12, ARTICLE_SIZE);
    // Never greets, so every fetch waits for a connection.
    let server = LoopbackServer::start_hanging(corpus.articles.clone(), 0, 0, Duration::ZERO)
        .await
        .unwrap();
    let (client, layout) = setup(&corpus, &[&server]);
    let cache = Arc::new(Cache::new(64 * ARTICLE_SIZE as u64));
    let reader = || {
        SegmentReader::new(
            Arc::clone(&client),
            Arc::clone(&layout),
            playback(8),
            budget(),
        )
        .with_cache(Arc::clone(&cache))
    };
    let (mut leader, mut follower) = (reader(), reader());
    let wait = Duration::from_millis(300);
    assert!(tokio::time::timeout(wait, leader.read(&mut [0; 1]))
        .await
        .is_err());
    assert!(tokio::time::timeout(wait, follower.read(&mut [0; 1]))
        .await
        .is_err());
    assert_eq!(leader.head_stage(), Some(Stage::Connection));
    assert_eq!(follower.head_stage(), Some(Stage::Connection));
    assert_eq!(
        cache.stats().misses,
        8,
        "the follower joined the leader's fetches"
    );
}

#[tokio::test]
async fn a_prefetch_that_failed_while_the_reader_paused_is_fetched_again() {
    let corpus = Corpus::generate(1025, 8, ARTICLE_SIZE);
    let server = LoopbackServer::start(corpus.articles.clone())
        .await
        .unwrap();
    // Shorter than the hedge delay, so the head is fetched again on demand, not hedged.
    let (client, layout) = setup_timed(&corpus, &[&server], Duration::from_millis(200));
    let id = &corpus.articles[2].message_id;

    // The read-ahead stall fails while the reader pauses; the demand fetch works.
    server.stall_article(id, 1, Duration::from_secs(2));
    let mut reader = SegmentReader::new(
        Arc::clone(&client),
        Arc::clone(&layout),
        playback(8),
        budget(),
    );
    let mut all = vec![0; 2 * ARTICLE_SIZE];
    reader.read_exact(&mut all).await.unwrap();
    until(Duration::from_secs(5), "the stalled prefetch fails", || {
        reader.head_settled()
    })
    .await;
    reader.read_to_end(&mut all).await.unwrap();
    assert!(all == corpus.data, "the paused read continues intact");
    assert_eq!(server.stalled(id), 1);

    // A demand fetch that fails too is the read's error, not a third request.
    server.stall_article(id, usize::MAX, Duration::from_secs(2));
    let mut reader = SegmentReader::new(client, layout, playback(8), budget());
    let mut head = vec![0; 2 * ARTICLE_SIZE];
    reader.read_exact(&mut head).await.unwrap();
    until(Duration::from_secs(5), "the stalled prefetch fails", || {
        reader.head_settled()
    })
    .await;
    assert!(reader.read_to_end(&mut Vec::new()).await.is_err());
    assert_eq!(server.stalled(id), 2);
}

#[tokio::test]
async fn a_stalled_segment_is_hedged_instead_of_blocking_the_reader() {
    const STALL: Duration = Duration::from_secs(4);
    let corpus = Corpus::generate(1025, 12, ARTICLE_SIZE);
    for midway in [false, true] {
        let server = if midway {
            LoopbackServer::start_stalling_midway(corpus.articles.clone(), 3, STALL).await
        } else {
            LoopbackServer::start_stalling(corpus.articles.clone(), 3, STALL).await
        }
        .unwrap();
        let (client, layout) = setup(&corpus, &[&server]);
        let started = Instant::now();
        let mut all = Vec::new();
        SegmentReader::new(client, layout, playback(8), budget())
            .read_to_end(&mut all)
            .await
            .unwrap();
        assert!(all == corpus.data, "sequential read");
        assert!(
            started.elapsed() < STALL / 2,
            "midway {midway}: took {:?}",
            started.elapsed()
        );
    }
}

#[tokio::test]
async fn without_hedging_a_stalled_segment_is_waited_for() {
    const STALL: Duration = Duration::from_millis(1500);
    let corpus = Corpus::generate(1025, 6, ARTICLE_SIZE);
    let server = LoopbackServer::start_stalling(corpus.articles.clone(), 2, STALL)
        .await
        .unwrap();
    let (client, layout) = setup(&corpus, &[&server]);
    let started = Instant::now();
    let mut all = Vec::new();
    SegmentReader::new(client, layout, ReaderOpts::download(), budget())
        .read_to_end(&mut all)
        .await
        .unwrap();
    assert!(all == corpus.data);
    assert!(started.elapsed() >= STALL, "took {:?}", started.elapsed());
    assert_eq!(server.body_commands(), 6, "no duplicate request");
}

#[tokio::test]
async fn the_segment_being_waited_on_is_served_before_it_fully_arrives() {
    const SIZE: usize = 256 * 1024;
    let corpus = Corpus::generate(1025, 2, SIZE);
    // A second per article.
    let impairment = Impairment {
        bandwidth: Some(SIZE as u64),
        ..Impairment::default()
    };
    let server = LoopbackServer::start_impaired(corpus.articles.clone(), impairment)
        .await
        .unwrap();
    let (client, layout) = setup(&corpus, &[&server]);
    let mut reader = SegmentReader::new(client, layout, playback(1), budget());
    reader
        .seek(SeekFrom::Start(SIZE as u64 + 10))
        .await
        .unwrap();

    let started = Instant::now();
    let mut buf = vec![0; 1000];
    reader.read_exact(&mut buf).await.unwrap();
    assert!(
        started.elapsed() < Duration::from_millis(500),
        "took {:?}",
        started.elapsed()
    );
    assert_eq!(buf, corpus.data[SIZE + 10..SIZE + 1010]);
}

#[tokio::test]
async fn a_streamed_segment_that_fails_its_crc_is_still_reported() {
    const SIZE: usize = 256 * 1024;
    let corpus = Corpus::generate(1025, 2, SIZE);
    let mut bad = corpus.articles.clone();
    // Flip an encoded data byte on the third line: it decodes, but the CRC fails.
    let wire = &mut bad[0].wire;
    let line = wire
        .iter()
        .enumerate()
        .filter(|&(_, &b)| b == b'\n')
        .nth(2)
        .unwrap()
        .0;
    let at = line
        + 1
        + wire[line + 1..]
            .iter()
            .position(|&b| b.is_ascii_lowercase() && b != b'z')
            .unwrap();
    wire[at] += 1;
    // A second per article: the reader streams segment 0 whole from the first provider
    // and moves on while the second one, holding the same corrupt copy, is retried.
    let impairment = Impairment {
        bandwidth: Some(SIZE as u64),
        ..Impairment::default()
    };
    let a = LoopbackServer::start_impaired(bad.clone(), impairment)
        .await
        .unwrap();
    let b = LoopbackServer::start_impaired(bad, impairment)
        .await
        .unwrap();
    let (client, layout) = setup(&corpus, &[&a, &b]);
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let report: Report = Arc::new(move |index, fault| {
        let _ = tx.send((index, fault));
    });
    let mut reader = SegmentReader::new(client, layout, playback(1), budget()).with_report(report);
    reader.read_to_end(&mut Vec::new()).await.unwrap();
    drop(reader);
    let reported = tokio::time::timeout(Duration::from_secs(3), rx.recv()).await;
    assert_eq!(reported.unwrap(), Some((0, Fault::Corrupt)));
}

#[tokio::test]
async fn an_article_padded_or_cut_to_the_layout_size_is_reported_corrupt() {
    let corpus = Corpus::generate(1025, 6, ARTICLE_SIZE);
    let server = LoopbackServer::start(corpus.articles.clone())
        .await
        .unwrap();
    let (client, _) = setup(&corpus, &[&server]);
    // The layout says segment 1 is 100 bytes longer and segment 4 100 bytes shorter.
    let sizes = |i: usize| match i {
        1 => ARTICLE_SIZE + 100,
        4 => ARTICLE_SIZE - 100,
        _ => ARTICLE_SIZE,
    };
    let layout = Layout::new(
        corpus
            .articles
            .iter()
            .enumerate()
            .map(|(i, a)| Segment {
                message_id: a.message_id.clone(),
                size: sizes(i) as u64,
                begin: None,
                alternates: Vec::new(),
            })
            .collect(),
    )
    .unwrap();
    let layout = Arc::new(layout);
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let report: Report = Arc::new(move |index, fault| {
        let _ = tx.send((index, fault));
    });
    let mut reader = SegmentReader::new(
        Arc::clone(&client),
        Arc::clone(&layout),
        playback(8),
        budget(),
    )
    .with_report(report);
    let mut all = Vec::new();
    reader.read_to_end(&mut all).await.unwrap();
    drop(reader);
    let mut expected = Vec::new();
    for (i, article) in corpus.data.chunks(ARTICLE_SIZE).enumerate() {
        let mut segment = article.to_vec();
        segment.resize(sizes(i), 0);
        expected.extend(segment);
    }
    assert!(all == expected, "padded with zeros and cut to the layout");
    let mut reported = Vec::new();
    while let Some(fault) = rx.recv().await {
        reported.push(fault);
    }
    reported.sort_by_key(|&(index, _)| index);
    assert_eq!(reported, [(1, Fault::Corrupt), (4, Fault::Corrupt)]);

    let mut strict = SegmentReader::new(client, layout, ReaderOpts::probe(), budget());
    assert!(strict.read_to_end(&mut Vec::new()).await.is_err());
}

#[tokio::test]
async fn playback_keeps_more_than_two_articles_in_flight() {
    const SIZE: usize = 256 * 1024;
    let corpus = Corpus::generate(1025, 48, SIZE);
    // 4 MB/s per connection: one connection cannot keep up, so several serve at once.
    let impairment = Impairment {
        bandwidth: Some(4 * 1024 * 1024),
        ..Impairment::default()
    };
    let server = LoopbackServer::start_impaired(corpus.articles.clone(), impairment)
        .await
        .unwrap();
    let client = testkit::client(&[&server], 8);
    let layout = testkit::layout(&corpus.articles, corpus.data.len(), SIZE);
    let mut reader = SegmentReader::new(client, layout, ReaderOpts::playback(), budget());
    let mut all = Vec::new();
    reader.read_to_end(&mut all).await.unwrap();
    assert!(all == corpus.data);
    let peak = server.peak_bodies_in_flight();
    assert!(peak > 2, "at most {peak} bodies in flight at once");
}

#[tokio::test]
async fn the_probe_window_reads_ahead() {
    let corpus = Corpus::generate(1025, 24, ARTICLE_SIZE);
    let server = LoopbackServer::start(corpus.articles.clone())
        .await
        .unwrap();
    let (client, layout) = setup(&corpus, &[&server]);
    let mut probe = SegmentReader::new(client, layout, ReaderOpts::probe(), budget());
    let mut head = [0; 64];
    probe.read_exact(&mut head).await.unwrap();
    assert_eq!(head, corpus.data[..64]);
    until(Duration::from_secs(5), "the window's requests", || {
        server.body_commands() == 9
    })
    .await;
    assert_eq!(probe.queued_end(), 9, "the segment read plus 8 ahead");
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

#[test]
fn fills_whole_ts_packets_inside_the_gap_only() {
    assert_eq!(Filler::for_name("a.MKV").fill(5, 400), vec![0; 400]);

    // Gap 100..600: packets at 188 and 376 fit, 564 runs past the end.
    let ts = Filler::for_name("a.ts").fill(100, 500);
    let null = |at: usize| {
        ts[at..at + 4] == super::TS_NULL_HEADER && ts[at + 4..at + 188].iter().all(|&b| b == 0xFF)
    };
    assert!(null(88) && null(276));
    assert!(ts[..88].iter().all(|&b| b == 0));
    assert!(ts[464..].iter().all(|&b| b == 0));

    let m2ts = Filler::for_name("a.m2ts").fill(0, 384);
    assert_eq!(m2ts[..4], [0; 4]);
    assert_eq!(m2ts[4..8], super::TS_NULL_HEADER);
    assert_eq!(m2ts[196..200], super::TS_NULL_HEADER);
}

/// Throughput, first byte and first 4 MiB after seeks, for one playback reader over a
/// loopback provider with 50 connections. `USENET_BENCH_MB` sets the file size (default
/// 16); run with `--nocapture` to see the numbers.
#[tokio::test(flavor = "multi_thread")]
async fn playback_speed_against_the_fake_server() {
    const SIZE: usize = 700 * 1024;
    let mb: usize = std::env::var("USENET_BENCH_MB")
        .ok()
        .and_then(|mb| mb.parse().ok())
        .unwrap_or(16);
    let corpus = Corpus::generate(1025, (mb << 20).div_ceil(SIZE), SIZE);
    let server = LoopbackServer::start(corpus.articles.clone())
        .await
        .unwrap();
    let client = testkit::client(&[&server], 50);
    let layout = testkit::layout(&corpus.articles, corpus.data.len(), SIZE);
    let mut reader = SegmentReader::new(
        Arc::clone(&client),
        Arc::clone(&layout),
        ReaderOpts::playback(),
        Budget::new(256 << 20),
    );
    let started = Instant::now();
    let mut buf = vec![0; 1 << 20];
    let mut at = 0;
    let mut first_byte = None;
    loop {
        let n = reader.read(&mut buf).await.unwrap();
        if n == 0 {
            break;
        }
        first_byte.get_or_insert_with(|| started.elapsed());
        assert!(buf[..n] == corpus.data[at..at + n], "bytes at {at}");
        at += n;
    }
    let took = started.elapsed();
    assert_eq!(at, corpus.data.len());
    let rate = corpus.data.len() as f64 / took.as_secs_f64() / 1e6;

    let mut seeks = Vec::new();
    let len = corpus.data.len() as u64;
    for step in 1..=5_u64 {
        let mut reader = SegmentReader::new(
            Arc::clone(&client),
            Arc::clone(&layout),
            ReaderOpts::playback(),
            Budget::new(256 << 20),
        );
        let offset = (len / 7 * step).min(len.saturating_sub(4 << 20));
        let started = Instant::now();
        reader.seek(SeekFrom::Start(offset)).await.unwrap();
        let mut head = vec![0; (4 << 20).min(usize::try_from(len - offset).unwrap())];
        let n = reader.read(&mut head).await.unwrap();
        let first = started.elapsed();
        reader.read_exact(&mut head[n..]).await.unwrap();
        seeks.push((first, started.elapsed()));
    }
    eprintln!(
        "usenet playback over loopback: {mb} MiB at {rate:.1} MB/s, first byte {first_byte:?}, \
         peak connections {}, peak bodies in flight {}; after seeks (first byte, first 4 MiB): {seeks:?}",
        server.peak_connections(),
        server.peak_bodies_in_flight(),
    );
    assert!(server.peak_connections() <= 50, "never more than the limit");
}
