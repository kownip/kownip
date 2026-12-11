use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::*;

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
    d.open(&Context::background(), &sid(id))
        .unwrap_or_else(|e| panic!("Open({id:?}): {e}"))
}

fn dir_source(dir: &Path) -> DirSource {
    DirSource {
        root: dir.to_str().unwrap().to_string(),
    }
}

fn sid(id: &str) -> Id {
    Id::from(id)
}

/// `time.Now().Add(-d).Truncate(time.Second)`.
fn ago_truncated(d: Duration) -> SystemTime {
    let t = SystemTime::now() - d;
    UNIX_EPOCH + Duration::from_secs(t.duration_since(UNIX_EPOCH).unwrap().as_secs())
}
