use std::io::SeekFrom;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};

use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncSeek, AsyncSeekExt as _, ReadBuf};

use super::store::{Store, Writer};
use super::{FastStart, Settings, MIB};
use moss_vodengine::storage::stream::Stream;

const HEAD: u64 = 4 * MIB;
const TAIL: u64 = MIB;
const SIZE: u64 = 64 * MIB;
const KEY: &str = "aa01";

fn byte(i: u64) -> u8 {
    (i % 251) as u8
}

fn bytes(a: u64, b: u64) -> Vec<u8> {
    (a..b).map(byte).collect()
}

#[derive(Debug, Default)]
struct Log {
    /// (position, bytes) of each read.
    reads: Vec<(u64, usize)>,
    seeks: Vec<u64>,
    ends: Vec<u64>,
}

/// An engine stream over [`byte`] that logs what it is asked.
struct Fake {
    size: u64,
    pos: u64,
    log: Arc<Mutex<Log>>,
}

impl AsyncRead for Fake {
    fn poll_read(
        mut self: Pin<&mut Self>,
        _cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let n = (buf.remaining() as u64).min(self.size.saturating_sub(self.pos));
        buf.put_slice(&bytes(self.pos, self.pos + n));
        let pos = self.pos;
        self.log.lock().unwrap().reads.push((pos, n as usize));
        self.pos += n;
        Poll::Ready(Ok(()))
    }
}

impl AsyncSeek for Fake {
    fn start_seek(mut self: Pin<&mut Self>, position: SeekFrom) -> std::io::Result<()> {
        let SeekFrom::Start(n) = position else {
            panic!("the wrapper seeks from the start");
        };
        self.pos = n;
        self.log.lock().unwrap().seeks.push(n);
        Ok(())
    }

    fn poll_complete(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<std::io::Result<u64>> {
        Poll::Ready(Ok(self.pos))
    }
}

impl Stream for Fake {
    fn set_end(self: Pin<&mut Self>, end: u64) {
        self.log.lock().unwrap().ends.push(end);
    }
}

struct Rig {
    _dir: tempfile::TempDir,
    store: Arc<Store>,
    writer: Writer,
}

impl Rig {
    fn new(settings: Settings) -> Rig {
        let dir = tempfile::tempdir().unwrap();
        let (store, writer) = Store::build(dir.path().join("fs"), settings).unwrap();
        Rig {
            _dir: dir,
            store,
            writer,
        }
    }

    /// A wrapper over a fresh fake, its log, and its count of activity
    /// starts.
    fn open(&self) -> (FastStart, Arc<Mutex<Log>>, Arc<AtomicUsize>) {
        let log = Arc::new(Mutex::new(Log::default()));
        let starts = Arc::new(AtomicUsize::new(0));
        let fake = Fake {
            size: SIZE,
            pos: 0,
            log: Arc::clone(&log),
        };
        let counter = Arc::clone(&starts);
        let stream = FastStart::new(
            Arc::clone(&self.store),
            KEY.to_string(),
            SIZE,
            Box::pin(fake),
            Box::new(move || {
                counter.fetch_add(1, Ordering::SeqCst);
                Box::new(())
            }),
        );
        (stream, log, starts)
    }

    /// Reads `a..b` through a fresh wrapper and lets the writer store it.
    async fn fill(&mut self, a: u64, b: u64) {
        let (mut s, _, _) = self.open();
        read_at(&mut s, a, b).await;
        self.writer.drain();
    }
}

fn settings() -> Settings {
    Settings {
        fast_start_head_bytes: HEAD,
        fast_start_tail_bytes: TAIL,
        ..Settings::default()
    }
}

/// Reads `a..b` the way the blocking reader does: end, seek, read.
async fn read_at(s: &mut FastStart, a: u64, b: u64) -> Vec<u8> {
    Pin::new(&mut *s).set_end(b);
    s.seek(SeekFrom::Start(a)).await.unwrap();
    let mut buf = vec![0u8; (b - a) as usize];
    s.read_exact(&mut buf).await.unwrap();
    buf
}

#[tokio::test]
async fn stored_reads_never_touch_the_engine() {
    let mut rig = Rig::new(settings());
    rig.fill(0, HEAD).await;
    rig.fill(SIZE - TAIL, SIZE).await;
    let (mut s, log, starts) = rig.open();
    assert_eq!(read_at(&mut s, 0, 3 * MIB).await, bytes(0, 3 * MIB));
    assert_eq!(
        read_at(&mut s, SIZE - TAIL, SIZE).await,
        bytes(SIZE - TAIL, SIZE)
    );
    let log = log.lock().unwrap();
    assert!(log.reads.is_empty(), "{log:?}");
    assert!(log.seeks.is_empty(), "{log:?}");
    assert!(log.ends.is_empty(), "{log:?}");
    assert_eq!(starts.load(Ordering::SeqCst), 0, "no engine activity");
    assert_eq!(rig.store.stats().hit_bytes, 3 * MIB + TAIL);
}

#[tokio::test]
async fn the_first_miss_seeks_the_engine_there_and_starts_activity() {
    let rig = Rig::new(settings());
    let (mut s, log, starts) = rig.open();
    let at = 10 * MIB;
    assert_eq!(read_at(&mut s, at, at + 1000).await, bytes(at, at + 1000));
    // Sequential reads do not seek again.
    assert_eq!(
        read_at(&mut s, at + 1000, at + 2000).await,
        bytes(at + 1000, at + 2000)
    );
    let log = log.lock().unwrap();
    assert_eq!(log.seeks, vec![at]);
    assert_eq!(log.reads.first().map(|r| r.0), Some(at));
    assert_eq!(starts.load(Ordering::SeqCst), 1);
    assert_eq!(rig.store.stats().miss_bytes, 2000);
}

#[tokio::test]
async fn a_read_from_the_start_needs_no_engine_seek() {
    let rig = Rig::new(settings());
    let (mut s, log, _) = rig.open();
    assert_eq!(read_at(&mut s, 0, 1000).await, bytes(0, 1000));
    assert!(log.lock().unwrap().seeks.is_empty());
}

#[tokio::test]
async fn the_tee_fills_the_store_for_the_next_stream() {
    let mut rig = Rig::new(settings());
    let (mut first, first_log, _) = rig.open();
    assert_eq!(read_at(&mut first, 0, 2 * MIB).await, bytes(0, 2 * MIB));
    assert_eq!(
        read_at(&mut first, SIZE - TAIL, SIZE).await,
        bytes(SIZE - TAIL, SIZE)
    );
    // Out of scope bytes pass through and are not stored.
    assert_eq!(
        read_at(&mut first, 20 * MIB, 21 * MIB).await,
        bytes(20 * MIB, 21 * MIB)
    );
    assert!(!first_log.lock().unwrap().reads.is_empty());
    rig.writer.drain();
    assert_eq!(rig.store.stats().bytes, 2 * MIB + TAIL);

    let (mut second, log, starts) = rig.open();
    assert_eq!(read_at(&mut second, 0, 2 * MIB).await, bytes(0, 2 * MIB));
    assert_eq!(
        read_at(&mut second, SIZE - TAIL, SIZE).await,
        bytes(SIZE - TAIL, SIZE)
    );
    assert!(log.lock().unwrap().reads.is_empty());
    assert_eq!(starts.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn the_engine_end_stops_at_the_next_stored_range() {
    let mut rig = Rig::new(settings());
    rig.fill(2 * MIB, 3 * MIB).await;
    let (mut s, log, _) = rig.open();
    // A read across the stored range: the engine reads up to it, the
    // store serves it, the engine reads on after it.
    assert_eq!(read_at(&mut s, MIB, 4 * MIB).await, bytes(MIB, 4 * MIB));
    let log = log.lock().unwrap();
    assert_eq!(log.ends, vec![2 * MIB, 4 * MIB], "{log:?}");
    assert_eq!(log.seeks, vec![MIB, 3 * MIB], "{log:?}");
    let engine_bytes: usize = log.reads.iter().map(|r| r.1).sum();
    assert_eq!(engine_bytes as u64, 2 * MIB);
    assert!(log.reads.iter().all(|&(at, n)| {
        let end = at + n as u64;
        end <= 2 * MIB || at >= 3 * MIB
    }));
}

#[tokio::test]
async fn the_engine_end_is_the_asked_end_when_nothing_is_stored_before_it() {
    let rig = Rig::new(settings());
    let (mut s, log, _) = rig.open();
    read_at(&mut s, 5 * MIB, 6 * MIB).await;
    assert_eq!(log.lock().unwrap().ends, vec![6 * MIB]);
}

#[tokio::test]
async fn a_disk_failure_falls_back_to_the_engine() {
    let mut rig = Rig::new(settings());
    rig.fill(0, 2 * MIB).await;
    // The data file goes away behind the index.
    std::fs::remove_file(rig.store.dir().join(format!("{KEY}.head"))).unwrap();
    let (mut s, log, starts) = rig.open();
    assert_eq!(read_at(&mut s, 0, 2 * MIB).await, bytes(0, 2 * MIB));
    assert!(!log.lock().unwrap().reads.is_empty());
    assert_eq!(starts.load(Ordering::SeqCst), 1);
    rig.writer.drain();
    // The broken entry is dropped, then filled again from the engine read.
    assert_eq!(rig.store.filled_run(KEY, 0), Some(2 * MIB));
    let (mut again, log, _) = rig.open();
    assert_eq!(read_at(&mut again, 0, 2 * MIB).await, bytes(0, 2 * MIB));
    assert!(log.lock().unwrap().reads.is_empty());
}

#[tokio::test]
async fn with_fast_start_off_every_read_goes_to_the_engine() {
    let mut rig = Rig::new(settings());
    rig.fill(0, 2 * MIB).await;
    rig.store.set_settings(Settings {
        fast_start: false,
        ..settings()
    });
    let (mut s, log, _) = rig.open();
    assert_eq!(read_at(&mut s, 0, MIB).await, bytes(0, MIB));
    assert_eq!(log.lock().unwrap().reads.first().map(|r| r.0), Some(0));
    let before = rig.store.stats();
    rig.writer.drain();
    assert_eq!(rig.store.stats().miss_bytes, before.miss_bytes);
}

#[tokio::test]
async fn reads_past_the_end_return_nothing() {
    let rig = Rig::new(settings());
    let (mut s, log, _) = rig.open();
    s.seek(SeekFrom::Start(SIZE)).await.unwrap();
    let mut buf = [0u8; 16];
    assert_eq!(s.read(&mut buf).await.unwrap(), 0);
    assert!(log.lock().unwrap().reads.is_empty());
    assert!(s.seek(SeekFrom::Current(-(SIZE as i64) - 1)).await.is_err());
}

#[tokio::test]
async fn a_clear_during_a_stream_falls_back_to_the_engine() {
    let mut rig = Rig::new(settings());
    rig.fill(0, 3 * MIB).await;
    let (mut s, log, _) = rig.open();
    assert_eq!(read_at(&mut s, 0, MIB).await, bytes(0, MIB));
    assert!(log.lock().unwrap().reads.is_empty());
    // Cleared, with the files still on disk until the writer runs.
    rig.store.clear();
    assert_eq!(read_at(&mut s, MIB, 2 * MIB).await, bytes(MIB, 2 * MIB));
    assert_eq!(log.lock().unwrap().reads.first().map(|r| r.0), Some(MIB));
    // The writer deletes the files.
    rig.writer.drain();
    log.lock().unwrap().reads.clear();
    assert_eq!(
        read_at(&mut s, 2 * MIB, 3 * MIB).await,
        bytes(2 * MIB, 3 * MIB)
    );
    assert_eq!(
        log.lock().unwrap().reads.first().map(|r| r.0),
        Some(2 * MIB)
    );
}
