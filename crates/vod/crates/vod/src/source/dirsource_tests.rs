use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use super::*;
use crate::error::EOF;

fn write_test_file(dir: &Path, name: &str, data: &[u8]) -> std::path::PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, data).unwrap();
    path
}

fn chtimes(path: &Path, t: SystemTime) {
    let f = std::fs::File::options().write(true).open(path).unwrap();
    f.set_modified(t).unwrap();
}

fn open_test_file(d: &DirSource, id: &str) -> Box<dyn File> {
    d.open(&Context::background(), id)
        .unwrap_or_else(|e| panic!("Open({id:?}): {e}"))
}

fn dir_source(dir: &Path) -> DirSource {
    DirSource { root: dir.to_str().unwrap().to_string() }
}

/// `time.Now().Add(-d).Truncate(time.Second)`.
fn ago_truncated(d: Duration) -> SystemTime {
    let t = Time::now().sub_duration(d).truncate_secs(1);
    t.to_system_time()
}

#[test]
fn dir_source_open() {
    let dir = tempfile::tempdir().unwrap();
    let want = b"hello from dirsource";
    let path = write_test_file(dir.path(), "movie.mp4", want);

    let f = open_test_file(&dir_source(dir.path()), "movie.mp4");

    let fi = std::fs::metadata(&path).unwrap();
    assert_eq!(f.size(), fi.len() as i64, "Size");
    assert!(f.mod_time().equal(&Time::from(fi.modified().unwrap())), "ModTime");
    assert!(!f.version().is_empty(), "Version is empty");

    let mut got = vec![0u8; want.len()];
    let (_, err) = f.read_at(&mut got, 0);
    assert!(err.is_none(), "ReadAt: {err:?}");
    assert_eq!(&got[..], &want[..]);
    let _ = f.close();
}

#[test]
fn dir_source_not_found() {
    let dir = tempfile::tempdir().unwrap();
    write_test_file(dir.path(), "movie.mp4", b"data");
    std::fs::create_dir(dir.path().join("sub")).unwrap();

    let ids = [
        "",
        ".",
        "..",
        "../x",
        "a/b",
        "/abs",
        "a\\b",
        "....//....//etc/passwd",
        "..\\..\\x",
        "movie\x00.mp4",
        "missing.mp4",
        "sub", // a directory, not a regular file
    ];
    for id in ids {
        let r = dir_source(dir.path()).open(&Context::background(), id);
        match r {
            Ok(f) => {
                let _ = f.close();
                panic!("Open({id:?}) succeeded, want ErrNotFound");
            }
            Err(e) => assert!(e.is(&ERR_NOT_FOUND), "Open({id:?}) error = {e}, want ErrNotFound"),
        }
    }
}

#[test]
fn dir_source_error_text() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir_source(dir.path());
    let e = d.open(&Context::background(), "a/b").err().unwrap();
    assert_eq!(e.to_string(), "vod: not found: bad id \"a/b\"");
    let e = d.open(&Context::background(), "missing.mp4").err().unwrap();
    assert_eq!(e.to_string(), "vod: not found: \"missing.mp4\"");
}

#[test]
fn dir_source_version() {
    let dir = tempfile::tempdir().unwrap();
    let path = write_test_file(dir.path(), "movie.mp4", b"abcdefgh");

    let t1 = ago_truncated(Duration::from_secs(2 * 3600));
    chtimes(&path, t1);
    let d = dir_source(dir.path());
    let v1 = open_test_file(&d, "movie.mp4").version();
    let v1again = open_test_file(&d, "movie.mp4").version();
    assert_eq!(v1, v1again, "Version of unchanged file changed");

    // Same size, different bytes and mtime: the version must change.
    std::fs::write(&path, b"ABCDEFGH").unwrap();
    let t2 = t1 + Duration::from_secs(3600);
    chtimes(&path, t2);
    let v2 = open_test_file(&d, "movie.mp4").version();
    assert_ne!(v2, v1, "Version after rewrite = {v1:?}, want a different value");
}

#[test]
fn dir_file_read_at() {
    let dir = tempfile::tempdir().unwrap();
    write_test_file(dir.path(), "movie.mp4", b"0123456789");
    let f = open_test_file(&dir_source(dir.path()), "movie.mp4");

    let mut buf = [0u8; 4];
    let (n, err) = f.read_at(&mut buf, 3);
    assert!(err.is_none() && n == 4 && &buf == b"3456", "ReadAt(4, 3) = {n}, {err:?}, {buf:?}");

    let (n, err) = f.read_at(&mut buf, 8);
    assert!(err.as_ref().is_some_and(|e| e.is(&EOF)), "short ReadAt at EOF error = {err:?}, want io.EOF");
    assert!(n == 2 && &buf[..n] == b"89", "short ReadAt = {n}, {:?}; want 2, \"89\"", &buf[..n]);

    let (n, err) = f.read_at(&mut buf, 20);
    assert!(err.as_ref().is_some_and(|e| e.is(&EOF)) && n == 0, "ReadAt past EOF = {n}, {err:?}; want 0, io.EOF");
}

#[test]
fn dir_file_concurrent_read_at() {
    let dir = tempfile::tempdir().unwrap();
    let data: Vec<u8> = (0..64 * 1024usize).map(|i| (i * 31) as u8).collect();
    write_test_file(dir.path(), "movie.mp4", &data);
    let f: Arc<dyn File> = Arc::from(open_test_file(&dir_source(dir.path()), "movie.mp4"));

    const GOROUTINES: usize = 16;
    const READS_EACH: usize = 200;
    const READ_SIZE: usize = 256;
    let data = Arc::new(data);
    let handles: Vec<_> = (0..GOROUTINES)
        .map(|g| {
            let (f, data) = (f.clone(), data.clone());
            std::thread::spawn(move || -> std::result::Result<(), String> {
                let mut buf = vec![0u8; READ_SIZE];
                for i in 0..READS_EACH {
                    let off = (g * 101 + i * 7919) % (data.len() - READ_SIZE);
                    let (n, err) = f.read_at(&mut buf, off as i64);
                    if let Some(e) = err {
                        return Err(e.to_string());
                    }
                    if n != READ_SIZE || buf[..] != data[off..off + READ_SIZE] {
                        return Err("concurrent ReadAt returned wrong bytes".into());
                    }
                }
                Ok(())
            })
        })
        .collect();
    for h in handles {
        h.join().unwrap().unwrap();
    }
}

#[test]
fn dir_file_close_twice() {
    let dir = tempfile::tempdir().unwrap();
    write_test_file(dir.path(), "movie.mp4", b"data");
    let f = dir_source(dir.path()).open(&Context::background(), "movie.mp4").unwrap();
    f.close().expect("first Close");
    let e = f.close().expect_err("second Close reports ErrClosed"); // must not panic
    assert!(e.is(&crate::error::ERR_CLOSED));
    let mut b = [0u8; 1];
    let (n, err) = f.read_at(&mut b, 0);
    assert!(n == 0 && err.unwrap().is(&crate::error::ERR_CLOSED));
}

/// IDs that name a real, readable file must still be refused when the file is
/// not directly under Root. The ids in dir_source_not_found name nothing that
/// exists, so they would also fail on a plain open.
#[test]
fn dir_source_refuses_existing_files_outside_root_flat_namespace() {
    let parent = tempfile::tempdir().unwrap();
    let root = parent.path().join("root");
    std::fs::create_dir_all(root.join("sub")).unwrap();
    write_test_file(&root, "movie.mp4", b"data");
    write_test_file(&root.join("sub"), "inner.mp4", b"nested");
    write_test_file(parent.path(), "outside.mp4", b"secret");

    let d = dir_source(&root);
    for id in [
        "sub/inner.mp4",    // nested file that exists
        "../outside.mp4",   // file outside Root that exists
        "./movie.mp4",      // not a clean name, though it resolves to a served file
        "movie.mp4/",       // trailing separator
        "sub/../movie.mp4", // dot-dot that resolves inside Root
        "sub//inner.mp4",
    ] {
        match d.open(&Context::background(), id) {
            Ok(f) => {
                let _ = f.close();
                panic!("Open({id:?}) succeeded, want ErrNotFound");
            }
            Err(e) => assert!(e.is(&ERR_NOT_FOUND), "Open({id:?}) error = {e}, want ErrNotFound"),
        }
    }
    // The one valid name still opens, so the refusals above are not a broken Root.
    open_test_file(&d, "movie.mp4");
}

/// A file replaced by another with the same size and the same mtime is the
/// case the inode exists for.
#[cfg(unix)]
#[test]
fn dir_source_version_sees_replacement_with_same_size_and_mtime() {
    let dir = tempfile::tempdir().unwrap();
    let path = write_test_file(dir.path(), "movie.mp4", b"aaaaaaaa");
    let mt = ago_truncated(Duration::from_secs(3600));
    chtimes(&path, mt);
    let d = dir_source(dir.path());
    let v1 = open_test_file(&d, "movie.mp4").version();

    let repl = write_test_file(dir.path(), "replacement.tmp", b"bbbbbbbb");
    chtimes(&repl, mt);
    std::fs::rename(&repl, dir.path().join("movie.mp4")).unwrap();
    let v2 = open_test_file(&d, "movie.mp4").version();
    assert_ne!(v1, v2, "Version unchanged ({v1:?}) after a same-size, same-mtime replacement");
}
