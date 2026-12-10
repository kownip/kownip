//! The Go tests of `internal/vodengine` (the type layer).

use super::*;

/// Every probe fixture decodes into the aliased `MediaInfo`, names itself in
/// its ID, and survives a JSON round trip unchanged: the aliases cannot drift
/// from vod's wire shape.
#[test]
fn probe_fixtures_round_trip() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/probe");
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

/// A source with no media that records the ids vod asks for.
#[derive(Default)]
struct Asked(std::sync::Mutex<Vec<String>>);

impl Source for Asked {
    fn open(&self, _ctx: &vod::context::Context, id: &Id) -> Result<Box<dyn File>> {
        self.0.lock().unwrap().push(format!("{id:?}"));
        Err((*ERR_NOT_FOUND).clone())
    }
}

/// The `/video/` mount over the real engine: a signed link makes vod open its
/// own file only, however the path steps away from it. Nothing before the
/// mount cleans a path.
#[tokio::test]
async fn a_signed_link_opens_only_its_own_file() {
    use moss_platform::timestamp::{Timestamp, HOUR};
    use std::sync::Arc;
    use tower::ServiceExt as _;

    let asked = Arc::new(Asked::default());
    let engine = adapter::engine_over_source(Arc::clone(&asked) as Arc<dyn Source>);
    let engine = Arc::new(adapter::VodAdapter::new(engine.expect("engine")));
    let key = moss_platform::secrets::Secret::new("test-signing-key-0123456789");
    let signer = Arc::new(crate::playback::signedlink::Signer::new(&key).expect("signer"));
    let counter = crate::playback::mediabytes::Counter::new(None);
    let mut mux = moss_platform::api::Mux::new();
    Arc::new(crate::server::video::VideoMount::new(
        Arc::clone(&signer),
        engine,
        counter,
        None,
    ))
    .routes(&mut mux);
    let router = mux.router();
    let token = signer.issue("own", HOUR, Timestamp::now());
    let get = |path: String| {
        let request = http::Request::builder()
            .uri(format!("/video/{token}{path}"))
            .body(axum::body::Body::empty())
            .expect("request");
        let router = router.clone();
        async move { router.oneshot(request).await.expect("response").status() }
    };

    assert_eq!(get("/hls/own/master.m3u8".to_string()).await, 404);
    let own = asked.0.lock().unwrap().clone();
    assert!(!own.is_empty(), "the good path reaches the source");
    asked.0.lock().unwrap().clear();

    for step in [
        "/../",
        "/%2e%2e/",
        "/..%2f",
        "%2f..%2f",
        "//../",
        "/./../",
        "/x/../../",
        "%2f%2e%2e%2f",
    ] {
        for path in [
            format!("/hls/own{step}other/master.m3u8"),
            format!("/hls{step}hls/other/master.m3u8"),
            format!("{step}hls/other/master.m3u8"),
        ] {
            let status = get(path.clone()).await;
            assert!(
                matches!(status.as_u16(), 401 | 403 | 404),
                "{path}: {status}"
            );
        }
    }
    assert_eq!(get("/hls/own//master.m3u8".to_string()).await, 404);
    assert_eq!(*asked.0.lock().unwrap(), Vec::<String>::new());
}

/// A real engine over the two media fixtures with a media cache cap of
/// `cache_bytes`, and the ids vod parsed (cache misses), in order.
fn fixture_engine(
    cache_bytes: i64,
) -> (
    std::sync::Arc<adapter::VodAdapter>,
    std::sync::Arc<std::sync::Mutex<Vec<String>>>,
) {
    use std::sync::{Arc, Mutex};
    let loads = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&loads);
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/media");
    let engine = adapter::open_engine(adapter::EngineOptions {
        source: Arc::new(vod::source::DirSource::new(root)),
        media_cache_bytes: cache_bytes,
        hooks: Hooks {
            on_load: Some(Arc::new(move |event: &LoadEvent| {
                let id = event.id.as_str().unwrap_or_default().to_string();
                seen.lock().unwrap().push(id);
            })),
            ..Hooks::default()
        },
        ..adapter::EngineOptions::default()
    })
    .expect("engine");
    (Arc::new(engine), loads)
}

/// The master playlist of `id` through the engine; panics unless it is served.
async fn master(engine: &adapter::VodAdapter, id: &str) {
    let target = Target {
        protocol: PROTOCOL_HLS.to_string(),
        packager: PACKAGER_FMP4.to_string(),
        ..Target::default()
    };
    let path = location(id, &target).expect("location");
    let response = engine
        .serve(VodRequest {
            method: "GET".to_string(),
            path,
            ..VodRequest::default()
        })
        .await;
    assert_eq!(
        response.status,
        200,
        "{id}: {:?}",
        String::from_utf8_lossy(&response.body)
    );
}

/// M-FV1: the default cap (1 GiB) keeps both small files, so each is parsed
/// once however often it is asked for.
#[tokio::test]
async fn the_default_media_cache_keeps_small_files() {
    let (engine, loads) = fixture_engine(moss_platform::config::DEFAULT_MEDIA_CACHE_BYTES);
    for id in [
        "two-audio.mp4",
        "subtitles.mkv",
        "two-audio.mp4",
        "subtitles.mkv",
    ] {
        master(&engine, id).await;
    }
    assert_eq!(*loads.lock().unwrap(), ["two-audio.mp4", "subtitles.mkv"]);
}

/// M-FV1: a cap that one file fills (1 byte, far below the entry cap of 64)
/// evicts by bytes: the newer file pushes the older one out. A file bigger
/// than the cap is still served, and is kept on its own until another file
/// is parsed.
#[tokio::test]
async fn the_media_cache_evicts_by_bytes_and_keeps_an_oversized_file_alone() {
    let (engine, loads) = fixture_engine(1);
    master(&engine, "two-audio.mp4").await;
    master(&engine, "two-audio.mp4").await;
    assert_eq!(
        *loads.lock().unwrap(),
        ["two-audio.mp4"],
        "the one file over the cap stays cached"
    );
    master(&engine, "subtitles.mkv").await;
    master(&engine, "two-audio.mp4").await;
    master(&engine, "two-audio.mp4").await;
    assert_eq!(
        *loads.lock().unwrap(),
        ["two-audio.mp4", "subtitles.mkv", "two-audio.mp4"],
        "the newer file evicted the older one, which is parsed again"
    );
}
