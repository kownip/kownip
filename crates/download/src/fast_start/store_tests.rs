use std::sync::Arc;

use super::store::{clear_dir, disk_stats, scope, tail_base, Ranges, Store, Writer, CHUNK, QUEUE};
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

/// Tees `a..b` of the test file `key` and lets the writer store it.
fn fill(store: &Store, writer: &mut Writer, key: &str, size: u64, a: u64, b: u64) {
    let mut x = a;
    while x < b {
        let y = b.min(x + CHUNK as u64);
        store.tee(key, size, x, &bytes(x, y));
        writer.drain();
        x = y;
    }
}

fn read_all(store: &Store, key: &str, a: u64, b: u64) -> Vec<u8> {
    let mut out = Vec::new();
    let mut x = a;
    while x < b {
        let got = store
            .read_at(key, x, (b - x) as usize)
            .expect("read")
            .expect("stored");
        x += got.len() as u64;
        out.extend(got);
    }
    out
}

#[test]
fn ranges_merge_and_report_gaps() {
    let mut r = Ranges::default();
    assert_eq!(r.insert(10, 20), 10);
    assert_eq!(r.insert(30, 40), 10);
    assert_eq!(r.insert(15, 35), 10, "only the gap is new");
    assert_eq!(r.as_slice(), &[(10, 40)]);
    assert_eq!(r.missing(0, 50), vec![(0, 10), (40, 50)]);
    assert_eq!(r.run_end(12), Some(40));
    assert_eq!(r.next_start(0), Some(10));
    assert!(r.covers(10, 40));
    assert!(!r.covers(5, 15));
}

#[test]
fn scope_is_head_and_tail_or_the_whole_small_file() {
    assert_eq!(
        scope(SIZE, HEAD, TAIL),
        vec![(0, HEAD), (SIZE - TAIL, SIZE)]
    );
    assert_eq!(scope(SIZE, HEAD, 0), vec![(0, HEAD)]);
    assert_eq!(scope(HEAD + TAIL, HEAD, TAIL), vec![(0, HEAD + TAIL)]);
    assert!(scope(0, HEAD, TAIL).is_empty());
}

#[test]
fn partial_fills_merge_and_read_back() {
    let dir = tempfile::tempdir().unwrap();
    let (store, mut writer) = open(dir.path(), settings());
    fill(&store, &mut writer, KEY, SIZE, 0, MIB);
    fill(&store, &mut writer, KEY, SIZE, 2 * MIB, 3 * MIB);
    assert_eq!(store.filled_run(KEY, 0), Some(MIB));
    assert_eq!(store.filled_run(KEY, MIB), None);
    assert_eq!(store.next_filled(KEY, MIB), Some(2 * MIB));
    fill(&store, &mut writer, KEY, SIZE, MIB / 2, 5 * MIB / 2);
    assert_eq!(store.filled_run(KEY, 0), Some(3 * MIB), "merged");
    // Out of scope bytes are not kept.
    fill(&store, &mut writer, KEY, SIZE, 10 * MIB, 11 * MIB);
    assert_eq!(store.filled_run(KEY, 10 * MIB), None);
    // The tail, from the tail file.
    fill(&store, &mut writer, KEY, SIZE, SIZE - 3 * MIB, SIZE);
    assert_eq!(store.filled_run(KEY, SIZE - TAIL), Some(SIZE));
    assert_eq!(store.filled_run(KEY, SIZE - TAIL - 1), None);
    assert_eq!(read_all(&store, KEY, 0, 3 * MIB), bytes(0, 3 * MIB));
    assert_eq!(
        read_all(&store, KEY, SIZE - TAIL, SIZE),
        bytes(SIZE - TAIL, SIZE)
    );
    let stats = store.stats();
    assert_eq!(stats.bytes, 3 * MIB + TAIL);
    assert_eq!(stats.files, 1);
}

#[test]
fn a_read_spanning_the_tail_base_joins_both_files() {
    let dir = tempfile::tempdir().unwrap();
    // A small file is kept whole, across the tail base.
    let size = 40 * MIB;
    let s = Settings {
        fast_start_head_bytes: 32 * MIB,
        fast_start_tail_bytes: 8 * MIB,
        ..Settings::default()
    };
    let (store, mut writer) = open(dir.path(), s);
    let base = tail_base(size);
    assert!(base > 0);
    fill(&store, &mut writer, KEY, size, base - MIB, base + MIB);
    assert_eq!(
        read_all(&store, KEY, base - MIB, base + MIB),
        bytes(base - MIB, base + MIB)
    );
}

#[test]
fn reopening_rebuilds_the_index_and_drops_bad_entries() {
    let dir = tempfile::tempdir().unwrap();
    {
        let (store, mut writer) = open(dir.path(), settings());
        fill(&store, &mut writer, KEY, SIZE, 0, 2 * MIB);
        fill(&store, &mut writer, KEY, SIZE, SIZE - TAIL, SIZE);
        fill(&store, &mut writer, "bb02", SIZE, 0, MIB);
    }
    std::fs::write(dir.path().join("bb02.meta"), b"not json").unwrap();
    std::fs::write(dir.path().join("cc03.head"), b"orphan").unwrap();
    std::fs::write(dir.path().join("aa01.meta.tmp"), b"half").unwrap();
    let (store, _writer) = open(dir.path(), settings());
    assert_eq!(store.filled_run(KEY, 0), Some(2 * MIB));
    assert_eq!(store.filled_run(KEY, SIZE - TAIL), Some(SIZE));
    assert_eq!(read_all(&store, KEY, 0, 2 * MIB), bytes(0, 2 * MIB));
    assert_eq!(
        store.filled_run("bb02", 0),
        None,
        "corrupt meta drops the entry"
    );
    assert_eq!(store.stats().files, 1);
    assert_eq!(store.stats().bytes, 2 * MIB + TAIL);
    for gone in ["bb02.meta", "bb02.head", "cc03.head", "aa01.meta.tmp"] {
        assert!(!dir.path().join(gone).exists(), "{gone} is deleted");
    }
}

#[test]
fn the_budget_evicts_the_least_recently_used_entries() {
    let dir = tempfile::tempdir().unwrap();
    let s = Settings {
        fast_start_bytes: 5 * MIB,
        ..settings()
    };
    let (store, mut writer) = open(dir.path(), s);
    fill(&store, &mut writer, "aa01", SIZE, 0, 2 * MIB);
    fill(&store, &mut writer, "bb02", SIZE, 0, 2 * MIB);
    // aa01 was made first; opening bb02 later makes aa01 the oldest even
    // when the clock has not moved.
    store.set_last_used("aa01", 100);
    store.set_last_used("bb02", 100);
    store.touch("bb02");
    fill(&store, &mut writer, "cc03", SIZE, 0, 2 * MIB);
    let stats = store.stats();
    assert!(stats.bytes <= 5 * MIB);
    assert_eq!(store.filled_run("aa01", 0), None, "oldest goes first");
    assert_eq!(store.filled_run("bb02", 0), Some(2 * MIB));
    assert!(!dir.path().join("aa01.head").exists());
}

#[test]
fn entries_past_the_max_age_are_dropped() {
    let dir = tempfile::tempdir().unwrap();
    {
        let (store, mut writer) = open(dir.path(), settings());
        fill(&store, &mut writer, KEY, SIZE, 0, MIB);
    }
    // Age the entry by 3 days on disk.
    let meta_path = dir.path().join("aa01.meta");
    let mut meta: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&meta_path).unwrap()).unwrap();
    let last = meta["last_used"].as_i64().unwrap();
    meta["last_used"] = (last - 3 * 86_400).into();
    std::fs::write(&meta_path, serde_json::to_vec(&meta).unwrap()).unwrap();

    let s = Settings {
        fast_start_max_age_days: 7,
        ..settings()
    };
    let (store, mut writer) = open(dir.path(), s);
    writer.sweep_now();
    assert_eq!(
        store.filled_run(KEY, 0),
        Some(MIB),
        "younger than the max age"
    );

    store.set_settings(Settings {
        fast_start_max_age_days: 2,
        ..settings()
    });
    writer.drain();
    assert_eq!(store.filled_run(KEY, 0), None);
    assert!(!meta_path.exists());
}

#[test]
fn a_smaller_head_or_tail_trims_entries() {
    let dir = tempfile::tempdir().unwrap();
    let (store, mut writer) = open(dir.path(), settings());
    fill(&store, &mut writer, KEY, SIZE, 0, HEAD);
    fill(&store, &mut writer, KEY, SIZE, SIZE - TAIL, SIZE);
    store.set_settings(Settings {
        fast_start_head_bytes: HEAD / 2,
        fast_start_tail_bytes: TAIL / 2,
        ..settings()
    });
    writer.drain();
    assert_eq!(store.filled_run(KEY, 0), Some(HEAD / 2));
    assert_eq!(store.filled_run(KEY, SIZE - TAIL), None);
    assert_eq!(store.filled_run(KEY, SIZE - TAIL / 2), Some(SIZE));
    assert_eq!(store.stats().bytes, HEAD / 2 + TAIL / 2);
    assert_eq!(read_all(&store, KEY, 0, HEAD / 2), bytes(0, HEAD / 2));
    assert_eq!(
        read_all(&store, KEY, SIZE - TAIL / 2, SIZE),
        bytes(SIZE - TAIL / 2, SIZE)
    );
    // The rewritten head file holds only what is kept.
    let on_disk = std::fs::metadata(dir.path().join("aa01.head"))
        .unwrap()
        .len();
    assert_eq!(on_disk, HEAD / 2);

    // A larger head leaves the entry partial; reads fill the rest.
    store.set_settings(settings());
    writer.drain();
    assert_eq!(store.filled_run(KEY, 0), Some(HEAD / 2));
    fill(&store, &mut writer, KEY, SIZE, 0, HEAD);
    assert_eq!(store.filled_run(KEY, 0), Some(HEAD));
}

#[test]
fn a_full_queue_skips_and_counts_the_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let s = Settings {
        fast_start_head_bytes: 128 * MIB,
        ..settings()
    };
    let (store, mut writer) = open(dir.path(), s);
    let size = 1024 * MIB;
    let kib = 1024u64;
    // QUEUE chunks fit; the rest is skipped, without waiting.
    for i in 0..(QUEUE as u64 + 3) {
        store.tee(KEY, size, i * kib, &bytes(i * kib, (i + 1) * kib));
    }
    assert_eq!(store.stats().skipped_bytes, 3 * kib);
    writer.drain();
    assert_eq!(store.filled_run(KEY, 0), Some(QUEUE as u64 * kib));
}

#[test]
fn the_same_range_written_twice_counts_once() {
    let dir = tempfile::tempdir().unwrap();
    let (store, mut writer) = open(dir.path(), settings());
    // Two streams tee the same bytes before the writer runs.
    store.tee(KEY, SIZE, 0, &bytes(0, MIB));
    store.tee(KEY, SIZE, MIB / 2, &bytes(MIB / 2, 3 * MIB / 2));
    store.tee(KEY, SIZE, 0, &bytes(0, MIB));
    writer.drain();
    assert_eq!(store.stats().bytes, 3 * MIB / 2);
    assert_eq!(store.filled_run(KEY, 0), Some(3 * MIB / 2));
    assert_eq!(read_all(&store, KEY, 0, 3 * MIB / 2), bytes(0, 3 * MIB / 2));
}

#[test]
fn a_poisoned_file_is_dropped_and_not_stored_again() {
    let dir = tempfile::tempdir().unwrap();
    let (store, mut writer) = open(dir.path(), settings());
    fill(&store, &mut writer, KEY, SIZE, 0, MIB);
    store.poison(KEY);
    assert_eq!(store.filled_run(KEY, 0), None);
    fill(&store, &mut writer, KEY, SIZE, 0, MIB);
    assert_eq!(store.filled_run(KEY, 0), None);
    assert!(!dir.path().join("aa01.head").exists());
}

#[test]
fn a_poison_drops_bytes_still_in_the_queue() {
    let dir = tempfile::tempdir().unwrap();
    let (store, mut writer) = open(dir.path(), settings());
    fill(&store, &mut writer, KEY, SIZE, 0, MIB);
    // The report comes after the zero-filled bytes were teed.
    store.tee(KEY, SIZE, MIB, &bytes(MIB, 2 * MIB));
    store.poison(KEY);
    writer.drain();
    assert_eq!(store.filled_run(KEY, 0), None);
    assert_eq!(store.stats().bytes, 0);
    assert_eq!(store.stats().files, 0);
    assert!(!dir.path().join("aa01.head").exists());
    assert!(!dir.path().join("aa01.meta").exists());
}

#[test]
fn a_poison_during_a_write_drops_what_it_wrote() {
    let dir = tempfile::tempdir().unwrap();
    let (store, mut writer) = open(dir.path(), settings());
    fill(&store, &mut writer, KEY, SIZE, 0, MIB);
    // The writer planned and wrote the bytes; the report comes before it
    // marks them filled.
    let plan = writer.plan(KEY, SIZE, MIB, MIB, false).expect("planned");
    for &(a, b) in &plan.pieces {
        writer.pwrite(KEY, SIZE, a, &bytes(a, b)).unwrap();
    }
    store.poison(KEY);
    writer.commit(KEY, &plan);
    assert_eq!(store.filled_run(KEY, 0), None);
    assert_eq!(store.stats().bytes, 0);
    writer.drain();
    assert!(!dir.path().join("aa01.head").exists());
    assert!(!dir.path().join("aa01.meta").exists());
}

#[test]
fn clear_drops_everything() {
    let dir = tempfile::tempdir().unwrap();
    let (store, mut writer) = open(dir.path(), settings());
    fill(&store, &mut writer, "aa01", SIZE, 0, MIB);
    fill(&store, &mut writer, "bb02", SIZE, 0, MIB);
    store.clear();
    writer.drain();
    assert_eq!(store.stats().bytes, 0);
    assert_eq!(store.stats().files, 0);
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    // It fills again.
    fill(&store, &mut writer, "aa01", SIZE, 0, MIB);
    assert_eq!(store.filled_run("aa01", 0), Some(MIB));
}

#[test]
fn fast_start_off_stores_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (store, mut writer) = open(
        dir.path(),
        Settings {
            fast_start: false,
            ..settings()
        },
    );
    fill(&store, &mut writer, KEY, SIZE, 0, MIB);
    assert_eq!(store.stats().files, 0);
    assert!(!store.enabled());
}

#[test]
fn the_writer_thread_stores_and_flushes_on_drop() {
    let dir = tempfile::tempdir().unwrap();
    {
        let store = Store::open(dir.path().to_path_buf(), settings()).unwrap();
        store.tee(KEY, SIZE, 0, &bytes(0, MIB));
        // Dropping the store ends the writer after the queue is handled.
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    // The writer handles the queue, then writes the meta (by rename) and ends.
    while !dir.path().join("aa01.meta").exists() {
        assert!(std::time::Instant::now() < deadline, "meta is written");
        std::thread::yield_now();
    }
    let (store, _writer) = open(dir.path(), settings());
    assert_eq!(store.filled_run(KEY, 0), Some(MIB));
    assert_eq!(read_all(&store, KEY, 0, MIB), bytes(0, MIB));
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
fn download_ahead_entries_go_before_played_ones() {
    let dir = tempfile::tempdir().unwrap();
    let s = Settings {
        fast_start_bytes: 5 * MIB,
        ..settings()
    };
    let (store, mut writer) = open(dir.path(), s);
    fill(&store, &mut writer, "aa01", SIZE, 0, 2 * MIB);
    // Made later, but never played.
    put(&store, &mut writer, "bb02", SIZE, 0, 2 * MIB);
    assert_eq!(store.times("bb02").map(|t| t.0), Some(0));
    fill(&store, &mut writer, "cc03", SIZE, 0, 2 * MIB);
    assert_eq!(store.filled_run("bb02", 0), None, "never played goes first");
    assert_eq!(store.filled_run("aa01", 0), Some(2 * MIB));
    assert_eq!(store.filled_run("cc03", 0), Some(2 * MIB));
}

#[test]
fn download_ahead_fills_only_free_budget() {
    let dir = tempfile::tempdir().unwrap();
    let s = Settings {
        fast_start_bytes: 3 * MIB,
        ..settings()
    };
    let (store, mut writer) = open(dir.path(), s);
    fill(&store, &mut writer, "aa01", SIZE, 0, 2 * MIB);
    assert_eq!(store.wanted("bb02", SIZE), super::Wanted::NoRoom);
    // Chunk by chunk, only what fits is stored.
    put(&store, &mut writer, "bb02", SIZE, 0, 2 * MIB);
    assert_eq!(store.filled_run("bb02", 0), Some(MIB));
    assert_eq!(store.stats().bytes, 3 * MIB);
    assert_eq!(
        store.filled_run("aa01", 0),
        Some(2 * MIB),
        "nothing evicted"
    );
    assert_eq!(store.stats().skipped_bytes, 0);
}

#[test]
fn wanted_lists_the_tail_then_the_missing_head() {
    let dir = tempfile::tempdir().unwrap();
    let (store, mut writer) = open(dir.path(), settings());
    assert_eq!(
        store.wanted(KEY, SIZE),
        super::Wanted::Ranges(vec![(SIZE - TAIL, SIZE), (0, HEAD)])
    );
    fill(&store, &mut writer, KEY, SIZE, MIB, 2 * MIB);
    assert_eq!(
        store.wanted(KEY, SIZE),
        super::Wanted::Ranges(vec![(SIZE - TAIL, SIZE), (0, MIB), (2 * MIB, HEAD)])
    );
    fill(&store, &mut writer, KEY, SIZE, 0, HEAD);
    fill(&store, &mut writer, KEY, SIZE, SIZE - TAIL, SIZE);
    assert_eq!(store.wanted(KEY, SIZE), super::Wanted::Full);
    store.poison(KEY);
    assert_eq!(store.wanted(KEY, SIZE), super::Wanted::Poisoned);
    store.set_settings(Settings {
        fast_start: false,
        ..settings()
    });
    assert_eq!(store.wanted("bb02", SIZE), super::Wanted::Off);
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

#[test]
fn retain_drops_the_other_keys() {
    let dir = tempfile::tempdir().unwrap();
    let (store, mut writer) = open(dir.path(), settings());
    fill(&store, &mut writer, "aa01", SIZE, 0, MIB);
    fill(&store, &mut writer, "bb02", SIZE, 0, MIB);
    store.poison("cc03");
    store.retain(&["aa01".to_string()].into_iter().collect());
    writer.drain();
    assert_eq!(store.keys(), vec!["aa01".to_string()]);
    assert_eq!(store.stats().bytes, MIB);
    assert!(!dir.path().join("bb02.head").exists());
    assert!(!dir.path().join("bb02.meta").exists());
    assert!(dir.path().join("aa01.head").exists());
}

/// One entry with its whole head and tail, one download ahead entry with
/// part of its head.
fn full_and_ahead(store: &Store, writer: &mut Writer) {
    fill(store, writer, "aa01", SIZE, 0, HEAD);
    fill(store, writer, "aa01", SIZE, SIZE - TAIL, SIZE);
    put(store, writer, "bb02", SIZE, 0, MIB);
}

#[test]
fn stats_count_full_and_download_ahead_entries() {
    let dir = tempfile::tempdir().unwrap();
    let (store, mut writer) = open(dir.path(), settings());
    full_and_ahead(&store, &mut writer);
    let stats = store.stats();
    assert_eq!(stats.files, 2);
    assert_eq!(stats.full_files, 1);
    assert_eq!(stats.ahead_files, 1);
    assert_eq!(stats.bytes, HEAD + TAIL + MIB);
    // A bigger head makes the full entry partial.
    store.set_settings(Settings {
        fast_start_head_bytes: 2 * HEAD,
        ..settings()
    });
    assert_eq!(store.stats().full_files, 0);
}

#[test]
fn disk_stats_read_the_index_without_changing_the_folder() {
    let dir = tempfile::tempdir().unwrap();
    let (store, mut writer) = open(dir.path(), settings());
    full_and_ahead(&store, &mut writer);
    let open_stats = store.stats();
    drop(store);
    drop(writer);
    // Opening would delete this unknown file; reading must not.
    std::fs::write(dir.path().join("stray"), b"x").unwrap();
    let names = |d: &std::path::Path| {
        let mut v: Vec<_> = std::fs::read_dir(d)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        v.sort();
        v
    };
    let before = names(dir.path());
    let stats = disk_stats(dir.path(), &settings());
    assert_eq!(names(dir.path()), before);
    assert_eq!(stats.files, open_stats.files);
    assert_eq!(stats.full_files, 1);
    assert_eq!(stats.ahead_files, 1);
    assert_eq!(stats.bytes, open_stats.bytes);
    assert_eq!(stats.hit_bytes, 0);
    assert_eq!(disk_stats(&dir.path().join("none"), &settings()).files, 0);
}

#[test]
fn clear_dir_empties_the_folder_and_accepts_a_missing_one() {
    let dir = tempfile::tempdir().unwrap();
    let (store, mut writer) = open(dir.path(), settings());
    full_and_ahead(&store, &mut writer);
    drop(store);
    drop(writer);
    clear_dir(dir.path()).unwrap();
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    clear_dir(&dir.path().join("none")).unwrap();
}

#[test]
fn remove_deletes_the_folder_and_stores_nothing_more() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("fs");
    let (store, mut writer) = open(&root, settings());
    fill(&store, &mut writer, KEY, SIZE, 0, MIB);
    // Queued before the remove, never written.
    store.tee("bb02", SIZE, 0, &bytes(0, MIB));
    let mut done = store.remove();
    writer.drain();
    assert!(done.try_recv().is_ok(), "the writer reports the delete");
    assert!(!root.exists());
    fill(&store, &mut writer, KEY, SIZE, 0, MIB);
    store.clear();
    writer.drain();
    assert!(!root.exists(), "no write recreates the folder");
    assert_eq!(store.stats().files, 0);
}
