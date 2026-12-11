use std::path::Path;
use std::sync::Arc;

use super::*;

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
