use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use moss_usenet::layout::{Layout, Segment};
use moss_usenet::plan::Source;

use super::layouts::{
    decode, encode, layout_key, LayoutCache, LayoutError, LayoutHeader, LayoutStore, FORMAT, MAGIC,
};

const ID: &str = "3fa2c9d1-65cc-4c86-af4b-8d824fe36c20";

fn source(articles: usize) -> Source {
    let segments = (0..articles)
        .map(|i| Segment {
            message_id: format!("k6ymL3JRqFGnegmFTfXqxwv6zm{i:06}@Pr1vsWOf.4AD"),
            size: if i + 1 == articles { 1234 } else { 716_800 },
            begin: None,
            alternates: Vec::new(),
        })
        .collect();
    Source::Plain {
        layout: Arc::new(Layout::new(segments).unwrap()),
    }
}

fn header(file_id: &str) -> LayoutHeader {
    LayoutHeader {
        database: "db-1".into(),
        file_id: file_id.to_string(),
        library_id: "lib-1".into(),
        library_root: "/media/movies".into(),
        rel_path: "Film (2020)/Film (2020) WEBDL-1080p.mkv".into(),
        name: "Film.2020.1080p.WEB-DL.mkv".into(),
        size: 0,
        job: Some("job-9".into()),
        layout_key: String::new(),
        target: Some(serde_json::json!({"kind": "movie", "id": "m1"})),
    }
}

#[test]
fn a_blob_round_trips_and_sets_key_and_size() {
    let src = source(300);
    let bytes = encode(&header(ID), &src).unwrap();
    assert_eq!(&bytes[..4], MAGIC);
    let (read, back) = decode(&bytes).unwrap();
    assert_eq!(back, src);
    assert_eq!(read.size, src.len());
    assert_eq!(read.layout_key, layout_key(&src.to_compact()));
    assert_eq!(read.target, header(ID).target);
}

#[test]
fn a_damaged_blob_is_refused() {
    let bytes = encode(&header(ID), &source(50)).unwrap();

    let mut bad = bytes.clone();
    bad[0] = b'X';
    assert!(matches!(decode(&bad), Err(LayoutError::Magic)));

    let mut bad = bytes.clone();
    bad[4..6].copy_from_slice(&(FORMAT + 1).to_le_bytes());
    assert!(matches!(decode(&bad), Err(LayoutError::Format(_))));

    for len in [0, 3, 9, 20] {
        assert!(decode(&bytes[..len]).is_err(), "{len} bytes read");
    }
    // A cut body cannot decompress.
    assert!(matches!(
        decode(&bytes[..bytes.len() - 5]),
        Err(LayoutError::Body(_))
    ));

    // A flipped byte in the body fails the frame checksum.
    let mut flipped = bytes.clone();
    let at = bytes.len() - 12;
    flipped[at] ^= 0x40;
    assert!(matches!(decode(&flipped), Err(LayoutError::Body(_))));

    // A body from another list does not match the header's size.
    let other = encode(&header(ID), &source(51)).unwrap();
    let head_len = 10 + u32::from_le_bytes(bytes[6..10].try_into().unwrap()) as usize;
    let other_head = 10 + u32::from_le_bytes(other[6..10].try_into().unwrap()) as usize;
    let mut swapped = bytes[..head_len].to_vec();
    swapped.extend_from_slice(&other[other_head..]);
    assert!(matches!(decode(&swapped), Err(LayoutError::Body(_))));
}

#[test]
fn the_store_shards_by_file_id_and_refuses_unsafe_ids() {
    let store = LayoutStore::new("/data/usenet/layouts");
    assert_eq!(
        store.path(ID).unwrap(),
        std::path::Path::new("/data/usenet/layouts/3f/a2").join(format!("{ID}.layout"))
    );
    for bad in [
        "",
        "abc",
        "../../etc/passwd",
        "ab/cd",
        "abcd.layout",
        "ab\\cd",
    ] {
        assert!(
            matches!(store.path(bad), Err(LayoutError::BadId(_))),
            "{bad:?}"
        );
    }
}

#[test]
fn the_store_writes_reads_lists_and_removes() {
    let dir = tempfile::tempdir().unwrap();
    let store = LayoutStore::new(dir.path().join("layouts"));
    assert!(
        store.list().unwrap().is_empty(),
        "a missing folder is an empty store"
    );
    assert!(matches!(store.read(ID), Err(LayoutError::Missing)));

    let src = source(40);
    let stored = store.write(&header(ID), &src).unwrap();
    assert_eq!(stored.size, src.len());
    assert_eq!(store.read_header(ID).unwrap(), stored);
    assert_eq!(store.read(ID).unwrap(), (stored, src));
    let second = "01f59a7d-4abd-4829-9423-f432d0871b3c";
    store.write(&header(second), &source(3)).unwrap();
    assert_eq!(
        store.list().unwrap(),
        vec![second.to_string(), ID.to_string()]
    );

    // Replacing keeps one blob.
    store.write(&header(ID), &source(41)).unwrap();
    assert_eq!(store.read(ID).unwrap().1, source(41));
    assert_eq!(store.list().unwrap().len(), 2);

    assert!(store.remove(ID).unwrap());
    assert!(!store.remove(ID).unwrap());
    assert!(
        !dir.path().join("layouts/3f").exists(),
        "emptied folders go"
    );
    assert!(dir.path().join("layouts/01/f5").exists(), "others stay");
}

#[test]
fn the_header_is_read_without_the_body() {
    let dir = tempfile::tempdir().unwrap();
    let store = LayoutStore::new(dir.path());
    let stored = store.write(&header(ID), &source(20)).unwrap();
    let path = store.path(ID).unwrap();
    let mut bytes = std::fs::read(&path).unwrap();
    let len = bytes.len();
    bytes[len - 8..].fill(0); // damage the body only
    std::fs::write(&path, &bytes).unwrap();
    assert_eq!(store.read_header(ID).unwrap(), stored);
    assert!(store.read(ID).is_err());
}

#[test]
fn stale_partials_are_swept_and_fresh_ones_kept() {
    let dir = tempfile::tempdir().unwrap();
    let store = LayoutStore::new(dir.path());
    store.write(&header(ID), &source(5)).unwrap();
    let partial = store.path(ID).unwrap().with_extension("layout.partial");
    std::fs::write(&partial, b"half").unwrap();
    assert_eq!(store.sweep_partials(Duration::from_secs(3600)).unwrap(), 0);
    assert_eq!(store.sweep_partials(Duration::ZERO).unwrap(), 1);
    assert!(!partial.exists());
    assert!(store.read(ID).is_ok(), "the blob itself stays");
}

#[test]
fn the_cache_loads_once_and_shares_one_source() {
    let cache = LayoutCache::new(64 * 1024 * 1024);
    let loads = AtomicUsize::new(0);
    let readers: Vec<Arc<Source>> = (0..4)
        .map(|_| {
            cache
                .get_or_load("key-a", || {
                    loads.fetch_add(1, Ordering::SeqCst);
                    Ok::<_, LayoutError>(source(100))
                })
                .unwrap()
        })
        .collect();
    assert_eq!(loads.load(Ordering::SeqCst), 1);
    assert!(readers.iter().all(|r| Arc::ptr_eq(r, &readers[0])));

    let failed: Result<_, &str> = cache.get_or_load("key-b", || Err("broken"));
    assert_eq!(failed.err(), Some("broken"));
    // A failed load is not cached.
    assert!(cache
        .get_or_load("key-b", || Ok::<_, &str>(source(2)))
        .is_ok());

    cache.forget("key-a");
    cache
        .get_or_load("key-a", || {
            loads.fetch_add(1, Ordering::SeqCst);
            Ok::<_, LayoutError>(source(100))
        })
        .unwrap();
    assert_eq!(loads.load(Ordering::SeqCst), 2);
}

/// The SL1 gate on a real marker (`KOWNIP_LAYOUT_MARKER`, a `.kownip-stream` file):
/// the blob is at most 2.8 MB for the 6.6 MB Avengers marker, and after the first load a
/// cached open takes under 1 ms with every reader on one `Source`.
#[test]
#[ignore = "needs KOWNIP_LAYOUT_MARKER"]
fn real_marker_blob_size_and_cached_open() {
    let path = std::env::var("KOWNIP_LAYOUT_MARKER").expect("KOWNIP_LAYOUT_MARKER");
    let marker_bytes = std::fs::metadata(&path).unwrap().len();
    let marker: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let src = Source::from_json(marker["layout"].as_str().unwrap()).unwrap();

    let dir = tempfile::tempdir().unwrap();
    let store = LayoutStore::new(dir.path());
    store.write(&header(ID), &src).unwrap();
    let blob_bytes = std::fs::metadata(store.path(ID).unwrap()).unwrap().len();

    let cache = LayoutCache::new(256 * 1024 * 1024);
    let t = Instant::now();
    let first = cache
        .get_or_load("k", || store.read(ID).map(|(_, s)| s))
        .unwrap();
    let first_open = t.elapsed();
    let t = Instant::now();
    let readers: Vec<Arc<Source>> = (0..4)
        .map(|_| {
            cache
                .get_or_load("k", || store.read(ID).map(|(_, s)| s))
                .unwrap()
        })
        .collect();
    let cached_open = t.elapsed() / 4;
    eprintln!(
        "marker {marker_bytes} B, blob {blob_bytes} B; first open {first_open:?}, cached open {cached_open:?}"
    );
    assert!(blob_bytes <= 2_800_000, "blob {blob_bytes} B");
    assert!(
        cached_open < Duration::from_millis(1),
        "cached open {cached_open:?}"
    );
    assert!(readers.iter().all(|r| Arc::ptr_eq(r, &first)));
}
