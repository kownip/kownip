use std::sync::Arc;

use super::store::{Store, Writer, CHUNK};
use super::{Settings, MIB};

const HEAD: u64 = 4 * MIB;
const TAIL: u64 = MIB;
const SIZE: u64 = 64 * MIB;
const KEY: &str = "aa01";

fn settings() -> Settings {
    Settings {
        fast_start_head_bytes: HEAD,
        fast_start_tail_bytes: TAIL,
        ..Settings::default()
    }
}

/// Byte `i` of a test file.
fn byte(i: u64) -> u8 {
    (i % 251) as u8
}

fn bytes(a: u64, b: u64) -> Vec<u8> {
    (a..b).map(byte).collect()
}

fn open(dir: &std::path::Path, settings: Settings) -> (Arc<Store>, Writer) {
    Store::build(dir.to_path_buf(), settings).expect("store")
}

/// [`fill`] through the download ahead write.
fn put(store: &Store, writer: &mut Writer, key: &str, size: u64, a: u64, b: u64) {
    let mut x = a;
    while x < b {
        let y = b.min(x + CHUNK as u64);
        store.put(key, size, x, &bytes(x, y));
        writer.drain();
        x = y;
    }
}

#[test]
fn a_never_played_entry_ages_from_when_it_was_made() {
    let dir = tempfile::tempdir().unwrap();
    {
        let (store, mut writer) = open(dir.path(), settings());
        put(&store, &mut writer, KEY, SIZE, 0, MIB);
    }
    let meta_path = dir.path().join("aa01.meta");
    let mut meta: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&meta_path).unwrap()).unwrap();
    assert_eq!(meta["last_used"].as_i64(), Some(0));
    let made = meta["created_at"].as_i64().unwrap();
    meta["created_at"] = (made - 3 * 86_400).into();
    std::fs::write(&meta_path, serde_json::to_vec(&meta).unwrap()).unwrap();

    let s = Settings {
        fast_start_max_age_days: 7,
        ..settings()
    };
    let (store, mut writer) = open(dir.path(), s);
    writer.sweep_now();
    assert_eq!(store.filled_run(KEY, 0), Some(MIB));
    store.set_settings(Settings {
        fast_start_max_age_days: 2,
        ..settings()
    });
    writer.drain();
    assert_eq!(store.filled_run(KEY, 0), None);
}

/// A flush request is answered only once the writer handled it, after the
/// writes queued before it: an early answer would find the bytes missing.
#[test]
fn a_flush_is_answered_after_the_writes_before_it() {
    let dir = tempfile::tempdir().unwrap();
    let (store, mut writer) = open(dir.path(), settings());
    store.put(KEY, SIZE, 0, &bytes(0, MIB));
    let mut answer = store.flush_request();
    assert_eq!(
        answer.try_recv(),
        Err(tokio::sync::oneshot::error::TryRecvError::Empty),
        "not answered before the writer ran"
    );
    assert_eq!(store.filled_run(KEY, 0), None);
    assert!(!dir.path().join("aa01.meta").exists());

    writer.drain();
    assert_eq!(answer.try_recv(), Ok(()));
    assert_eq!(store.filled_run(KEY, 0), Some(MIB));
    assert!(dir.path().join("aa01.meta").exists());
}

/// [`Store::flushed`] with the writer thread running: the bytes, the stats
/// and the meta of every earlier write are there when it returns.
#[tokio::test]
async fn flushed_returns_with_earlier_writes_applied() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path().to_path_buf(), settings()).unwrap();
    for at in (0..HEAD).step_by(CHUNK) {
        store.put(KEY, SIZE, at, &bytes(at, at + CHUNK as u64));
    }
    store.flushed().await;
    assert_eq!(store.stats().bytes, HEAD);
    assert_eq!(store.filled_run(KEY, 0), Some(HEAD));
    assert!(dir.path().join("aa01.meta").exists());

    store.clear();
    store.flushed().await;
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

/// Once the store folder is removed the writer drops requests, and
/// [`Store::flushed`] still returns.
#[tokio::test]
async fn flushed_returns_after_the_folder_is_removed() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path().join("fs"), settings()).unwrap();
    store.remove().await.unwrap();
    store.flushed().await;
    assert!(!dir.path().join("fs").exists());
}
