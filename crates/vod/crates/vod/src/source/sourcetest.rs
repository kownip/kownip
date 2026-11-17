//! Package sourcetest provides Source and File test doubles for exercising vod
//! without touching the filesystem.

use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use super::{File, Id, Source};
use crate::context::Context;
use crate::error::{Error, Result, ERR_UNEXPECTED_EOF};
use crate::gotime::Time;

/// Forwards the File methods a wrapper does not override.
macro_rules! delegate_file {
    ($field:ident) => {
        fn close(&self) -> Result<()> {
            self.$field.close()
        }
        fn size(&self) -> i64 {
            self.$field.size()
        }
        fn mod_time(&self) -> Time {
            self.$field.mod_time()
        }
        fn version(&self) -> String {
            self.$field.version()
        }
    };
}

#[derive(Default)]
struct Counters {
    opens: AtomicI64,
    read_ats: AtomicI64,
    bytes: AtomicI64,
}

/// CountingSource wraps a Source and counts Open calls plus ReadAt calls and
/// bytes on every File it returns. The counters are safe for concurrent use.
pub struct CountingSource {
    src: Arc<dyn Source>,
    c: Arc<Counters>,
}

impl CountingSource {
    pub fn new(src: Arc<dyn Source>) -> CountingSource {
        CountingSource {
            src,
            c: Arc::new(Counters::default()),
        }
    }

    pub fn open_calls(&self) -> i64 {
        self.c.opens.load(Ordering::SeqCst)
    }

    pub fn read_at_calls(&self) -> i64 {
        self.c.read_ats.load(Ordering::SeqCst)
    }

    pub fn bytes_read(&self) -> i64 {
        self.c.bytes.load(Ordering::SeqCst)
    }

    /// Reset zeroes the counters and leaves the wrapped Source untouched.
    pub fn reset(&self) {
        self.c.opens.store(0, Ordering::SeqCst);
        self.c.read_ats.store(0, Ordering::SeqCst);
        self.c.bytes.store(0, Ordering::SeqCst);
    }
}

impl Source for CountingSource {
    fn open(&self, ctx: &Context, id: &Id) -> Result<Box<dyn File>> {
        self.c.opens.fetch_add(1, Ordering::SeqCst);
        let f = self.src.open(ctx, id)?;
        Ok(Box::new(CountingFile {
            file: f,
            c: self.c.clone(),
        }))
    }
}

struct CountingFile {
    file: Box<dyn File>,
    c: Arc<Counters>,
}

impl File for CountingFile {
    fn read_at(&self, p: &mut [u8], off: i64) -> (usize, Option<Error>) {
        let (n, err) = self.file.read_at(p, off);
        self.c.read_ats.fetch_add(1, Ordering::SeqCst);
        self.c.bytes.fetch_add(n as i64, Ordering::SeqCst);
        (n, err)
    }
    delegate_file!(file);
}

/// CloseTracker wraps a Source and counts Close calls on every File it returns.
/// Lease/lifecycle tests use it to prove a cache entry's handle is closed only
/// when its last lease is released, never under a reader.
pub struct CloseTracker {
    src: Arc<dyn Source>,
    opens: Arc<AtomicI64>,
    closes: Arc<AtomicI64>,
}

impl CloseTracker {
    pub fn new(src: Arc<dyn Source>) -> CloseTracker {
        CloseTracker {
            src,
            opens: Arc::default(),
            closes: Arc::default(),
        }
    }

    pub fn opens(&self) -> i64 {
        self.opens.load(Ordering::SeqCst)
    }

    pub fn closes(&self) -> i64 {
        self.closes.load(Ordering::SeqCst)
    }
}

impl Source for CloseTracker {
    fn open(&self, ctx: &Context, id: &Id) -> Result<Box<dyn File>> {
        let f = self.src.open(ctx, id)?;
        self.opens.fetch_add(1, Ordering::SeqCst);
        Ok(Box::new(CloseTrackFile {
            file: f,
            closes: self.closes.clone(),
        }))
    }
}

struct CloseTrackFile {
    file: Box<dyn File>,
    closes: Arc<AtomicI64>,
}

impl File for CloseTrackFile {
    fn read_at(&self, p: &mut [u8], off: i64) -> (usize, Option<Error>) {
        self.file.read_at(p, off)
    }
    fn close(&self) -> Result<()> {
        self.closes.fetch_add(1, Ordering::SeqCst);
        self.file.close()
    }
    fn size(&self) -> i64 {
        self.file.size()
    }
    fn mod_time(&self) -> Time {
        self.file.mod_time()
    }
    fn version(&self) -> String {
        self.file.version()
    }
}

/// ShortReadFile simulates a truncated source: a read that reaches or crosses
/// Limit returns only the bytes below Limit plus an error. Err defaults to
/// io.ErrUnexpectedEOF, never io.EOF, so a short read cannot be mistaken for a
/// normal end of file.
pub struct ShortReadFile {
    pub file: Box<dyn File>,
    pub limit: i64,
    pub err: Option<Error>,
}

impl ShortReadFile {
    fn err(&self) -> Error {
        match &self.err {
            Some(e) => e.clone(),
            None => ERR_UNEXPECTED_EOF.clone(),
        }
    }
}

impl File for ShortReadFile {
    fn read_at(&self, p: &mut [u8], off: i64) -> (usize, Option<Error>) {
        if off >= self.limit {
            return (0, Some(self.err()));
        }
        if off + p.len() as i64 <= self.limit {
            return self.file.read_at(p, off);
        }
        let mut n = (self.limit - off) as usize;
        if n > p.len() {
            n = p.len();
        }
        let (rn, _) = self.file.read_at(&mut p[..n], off);
        if rn < n {
            return (rn, Some(self.err()));
        }
        (rn, Some(self.err()))
    }
    delegate_file!(file);
}

/// ShortReadSource wraps every File it opens in a ShortReadFile.
pub struct ShortReadSource {
    pub source: Arc<dyn Source>,
    pub limit: i64,
    pub err: Option<Error>,
}

impl Source for ShortReadSource {
    fn open(&self, ctx: &Context, id: &Id) -> Result<Box<dyn File>> {
        let f = self.source.open(ctx, id)?;
        Ok(Box::new(ShortReadFile {
            file: f,
            limit: self.limit,
            err: self.err.clone(),
        }))
    }
}

/// BlockingFile calls Hook before every ReadAt. Tests use it to hold a read
/// open while another thread exercises the surrounding code.
pub struct BlockingFile {
    pub file: Box<dyn File>,
    pub hook: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl File for BlockingFile {
    fn read_at(&self, p: &mut [u8], off: i64) -> (usize, Option<Error>) {
        if let Some(h) = &self.hook {
            h();
        }
        self.file.read_at(p, off)
    }
    delegate_file!(file);
}

/// SlowSource sleeps Delay before every ReadAt, simulating a high-latency
/// remote source.
pub struct SlowSource {
    pub source: Arc<dyn Source>,
    pub delay: Duration,
}

impl Source for SlowSource {
    fn open(&self, ctx: &Context, id: &Id) -> Result<Box<dyn File>> {
        let f = self.source.open(ctx, id)?;
        Ok(Box::new(SlowFile {
            file: f,
            delay: self.delay,
        }))
    }
}

struct SlowFile {
    file: Box<dyn File>,
    delay: Duration,
}

impl File for SlowFile {
    fn read_at(&self, p: &mut [u8], off: i64) -> (usize, Option<Error>) {
        std::thread::sleep(self.delay);
        self.file.read_at(p, off)
    }
    delegate_file!(file);
}
