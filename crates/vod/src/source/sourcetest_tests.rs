use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::sourcetest::*;
use super::*;
use crate::error::ERR_UNEXPECTED_EOF;

fn write_media() -> (tempfile::TempDir, Vec<u8>) {
    let dir = tempfile::tempdir().unwrap();
    let data: Vec<u8> = (0..1024usize).map(|i| (i * 7 + 1) as u8).collect();
    std::fs::write(dir.path().join("a.bin"), &data).unwrap();
    (dir, data)
}

fn dir_src(dir: &Path) -> Arc<dyn Source> {
    Arc::new(DirSource {
        root: dir.to_str().unwrap().to_string(),
    })
}

fn open_base(dir: &Path) -> Box<dyn File> {
    dir_src(dir)
        .open(&Context::background(), &"a.bin".into())
        .unwrap()
}

#[test]
fn counting_source() {
    let (dir, data) = write_media();
    let base = open_base(dir.path());
    let cs = Arc::new(CountingSource::new(dir_src(dir.path())));

    let f: Arc<dyn File> = Arc::from(cs.open(&Context::background(), &"a.bin".into()).unwrap());

    assert_eq!(cs.open_calls(), 1, "OpenCalls");
    assert_eq!(cs.read_at_calls(), 0, "ReadAtCalls");
    assert_eq!(cs.bytes_read(), 0, "BytesRead");
    assert!(
        f.size() == base.size()
            && f.mod_time().equal(&base.mod_time())
            && f.version() == base.version(),
        "counting source changed File metadata"
    );

    let mut buf = vec![0u8; 10];
    let (n, err) = f.read_at(&mut buf, 0);
    assert!(
        err.is_none() && n == 10 && buf == data[..10],
        "ReadAt(10, 0) = {n}, {err:?}; want 10, nil"
    );
    let mut buf = vec![0u8; 20];
    let (n, err) = f.read_at(&mut buf, 5);
    assert!(
        err.is_none() && n == 20 && buf == data[5..25],
        "ReadAt(20, 5) = {n}, {err:?}; want 20, nil"
    );
    assert_eq!(cs.read_at_calls(), 2, "ReadAtCalls");
    assert_eq!(cs.bytes_read(), 30, "BytesRead");

    const GOROUTINES: usize = 8;
    const READS_EACH: usize = 50;
    const READ_SIZE: usize = 16;
    let handles: Vec<_> = (0..GOROUTINES)
        .map(|g| {
            let (f, len) = (f.clone(), data.len());
            std::thread::spawn(move || {
                let mut b = vec![0u8; READ_SIZE];
                for i in 0..READS_EACH {
                    let off = (g * 37 + i * 53) % (len - READ_SIZE);
                    let (_, err) = f.read_at(&mut b, off as i64);
                    assert!(err.is_none(), "concurrent ReadAt: {err:?}");
                }
            })
        })
        .collect();
    for h in handles {
        h.join().unwrap();
    }
    assert_eq!(
        cs.read_at_calls(),
        (2 + GOROUTINES * READS_EACH) as i64,
        "ReadAtCalls"
    );
    assert_eq!(
        cs.bytes_read(),
        (30 + GOROUTINES * READS_EACH * READ_SIZE) as i64,
        "BytesRead"
    );

    let e = cs
        .open(&Context::background(), &"missing.bin".into())
        .err()
        .expect("Open(missing)");
    assert!(
        e.is(&ERR_NOT_FOUND),
        "Open(missing) error = {e}, want ErrNotFound"
    );
    assert_eq!(cs.open_calls(), 2, "OpenCalls after failed open");

    cs.reset();
    assert!(
        cs.open_calls() == 0 && cs.read_at_calls() == 0 && cs.bytes_read() == 0,
        "Reset did not zero the counters"
    );
    let _ = f.close();
}

#[test]
fn close_tracker() {
    let (dir, _) = write_media();
    let ct = CloseTracker::new(dir_src(dir.path()));
    let f = ct.open(&Context::background(), &"a.bin".into()).unwrap();
    assert_eq!((ct.opens(), ct.closes()), (1, 0));
    f.close().unwrap();
    assert_eq!((ct.opens(), ct.closes()), (1, 1));
    assert!(ct
        .open(&Context::background(), &"missing.bin".into())
        .is_err());
    assert_eq!(ct.opens(), 1, "a failed open is not counted");
}

#[test]
fn short_read_file() {
    let (dir, data) = write_media();
    let base = open_base(dir.path());
    let mut f = ShortReadFile {
        file: base,
        limit: 100,
        err: None,
    };

    let mut buf = vec![0u8; 20];
    let (n, err) = f.read_at(&mut buf, 90);
    assert!(
        n == 10 && err.as_ref().is_some_and(|e| e.is(&ERR_UNEXPECTED_EOF)),
        "ReadAt(20, 90) across limit = {n}, {err:?}; want 10, io.ErrUnexpectedEOF"
    );
    assert_eq!(&buf[..n], &data[90..100], "across-limit bytes");

    let (n, err) = f.read_at(&mut buf, 100);
    assert!(
        n == 0 && err.is_some(),
        "ReadAt at limit = {n}, {err:?}; want 0, non-nil error"
    );
    let (n, err) = f.read_at(&mut buf, 80);
    assert!(
        n == 20 && err.is_none() && buf == data[80..100],
        "ReadAt below limit = {n}, {err:?}; want 20, nil"
    );

    let boom = Error::new("boom");
    f.err = Some(boom.clone());
    let (n, err) = f.read_at(&mut buf, 95);
    assert!(
        n == 5 && err.as_ref().is_some_and(|e| e.is(&boom)),
        "custom error read = {n}, {err:?}; want 5, boom"
    );
}

#[test]
fn short_read_source() {
    let (dir, data) = write_media();
    let ss = ShortReadSource {
        source: dir_src(dir.path()),
        limit: 100,
        err: None,
    };
    let f = ss.open(&Context::background(), &"a.bin".into()).unwrap();

    let mut buf = vec![0u8; 20];
    let (n, err) = f.read_at(&mut buf, 90);
    assert!(
        n == 10 && err.is_some() && buf[..n] == data[90..100],
        "wrapped read = {n}, {err:?}; want 10 and a non-nil error"
    );
    let _ = f.close();
}

#[test]
fn blocking_file() {
    let (dir, data) = write_media();
    let base = open_base(dir.path());
    let calls = Arc::new(AtomicUsize::new(0));
    let c2 = calls.clone();
    let f = BlockingFile {
        file: base,
        hook: Some(Arc::new(move || {
            c2.fetch_add(1, Ordering::SeqCst);
        })),
    };

    let mut buf = vec![0u8; 4];
    let (n, err) = f.read_at(&mut buf, 2);
    assert!(
        n == 4 && err.is_none() && buf == data[2..6],
        "ReadAt = {n}, {err:?}, {buf:?}; want 4, nil"
    );
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "Hook called wrong number of times"
    );

    let plain = BlockingFile {
        file: open_base(dir.path()),
        hook: None,
    };
    let (n, err) = plain.read_at(&mut buf, 0);
    assert!(
        n == 4 && err.is_none(),
        "nil-Hook ReadAt = {n}, {err:?}; want 4, nil"
    );
}

#[test]
fn slow_source() {
    let (dir, data) = write_media();
    let delay = Duration::from_millis(5);
    let ss = SlowSource {
        source: dir_src(dir.path()),
        delay,
    };
    let f = ss.open(&Context::background(), &"a.bin".into()).unwrap();

    let mut buf = vec![0u8; 8];
    let start = Instant::now();
    let (n, err) = f.read_at(&mut buf, 16);
    let elapsed = start.elapsed();
    assert!(
        n == 8 && err.is_none() && buf == data[16..24],
        "ReadAt = {n}, {err:?}; want 8, nil"
    );
    assert!(
        elapsed >= delay,
        "ReadAt took {elapsed:?}, want at least {delay:?}"
    );
    let _ = f.close();
}
