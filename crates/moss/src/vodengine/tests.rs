//! The Go tests of `internal/vodengine` (the type layer).

use super::*;

/// Every probe fixture decodes into the aliased `MediaInfo`, names itself in
/// its ID, and survives a JSON round trip unchanged: the aliases cannot drift
/// from vod's wire shape.
#[test]
fn probe_fixtures_round_trip() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/probe");
    let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(&dir)
        .expect("testdata/probe")
        .filter_map(|entry| {
            let path = entry.ok()?.path();
            (path.extension().and_then(|e| e.to_str()) == Some("json")).then_some(path)
        })
        .collect();
    files.sort();
    assert!(!files.is_empty(), "no probe fixtures found");
    for file in files {
        let name = file
            .file_stem()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let data = std::fs::read(&file).expect("read fixture");
        let first: MediaInfo = serde_json::from_slice(&data).expect("decode fixture");
        assert_eq!(first.id.as_str(), Some(name.as_str()), "{name}: ID");
        assert!(!first.tracks.is_empty(), "{name}: no tracks decoded");

        let encoded = serde_json::to_vec(&first).expect("encode");
        let second: MediaInfo = serde_json::from_slice(&encoded).expect("re-decode");
        assert_eq!(first, second, "{name}: round trip changed MediaInfo");
    }
}

/// The reason strings are vod's own bytes, not a moss copy.
#[test]
fn reason_constants_match_vod() {
    assert_eq!(REASON_SUBTITLE_IMAGE_BASED, "subtitle_image_based");
}

/// An engine with no media behind it: enough for capabilities, a verdict and a
/// location, which never open the item. `open` fails like a deleted file.
struct NoMedia;

impl Source for NoMedia {
    fn open(&self, _ctx: &vod::context::Context, _id: &Id) -> Result<Box<dyn File>> {
        Err((*ERR_NOT_FOUND).clone())
    }
}

/// What a `spawn_blocking` hop costs (O31), as an ignored benchmark:
/// `cargo test -p moss --release --lib benchmark_engine_hop -- --ignored --nocapture`.
///
/// One hop that asks the three questions the playback start asks, against the
/// same three questions as three hops: the difference is what O31 removed from
/// every `POST /api/v1/items/{id}/playback`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "benchmark: times 2000 engine calls"]
async fn benchmark_engine_hop() {
    let engine: std::sync::Arc<dyn Engine> = std::sync::Arc::new(adapter::VodAdapter::new(
        adapter::engine_over_source(std::sync::Arc::new(NoMedia)).expect("engine"),
    ));
    let info = MediaInfo {
        id: Id::new("f1"),
        container: "mp4".to_string(),
        duration_ms: 12_000,
        ..MediaInfo::default()
    };
    let target = Target {
        protocol: PROTOCOL_HLS.to_string(),
        packager: PACKAGER_FMP4.to_string(),
        ..Target::default()
    };
    const ROUNDS: usize = 2000;

    // Warm the pool and the engine up, so neither measurement pays for first use.
    for _ in 0..32 {
        let _ = engine.capabilities().await;
    }

    let started = std::time::Instant::now();
    for _ in 0..ROUNDS {
        let _ = engine.capabilities().await;
        let _ = engine.can_serve(&info, &target).await;
        let _ = engine.location("f1", &target).await;
    }
    let three_hops = started.elapsed();

    // The task handed to `with_engine` must be `'static`, so each round owns its
    // own copies; they are made before the timer so the clone is not measured.
    let work: Vec<(MediaInfo, Target)> = (0..ROUNDS)
        .map(|_| (info.clone(), target.clone()))
        .collect();
    let started = std::time::Instant::now();
    for (info, target) in work {
        let _ = run_on_engine(engine.as_ref(), move |sync| {
            (
                sync.capabilities(),
                sync.can_serve(&info, &target),
                sync.location("f1", &target),
            )
        })
        .await;
    }
    let one_hop = started.elapsed();

    println!(
        "three hops: {:?}/op, one hop: {:?}/op, saved {:?}/op",
        three_hops / (ROUNDS as u32),
        one_hop / (ROUNDS as u32),
        (three_hops.saturating_sub(one_hop)) / (ROUNDS as u32)
    );
}
