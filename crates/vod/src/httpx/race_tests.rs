//! Port of `internal/hardening/race_test.go`'s `TestConcurrentRangedRequests`.
//!
//! Serves overlapping and duplicate ranged requests concurrently through the
//! real engine path, full re-parses of the shared input bytes, and per-request
//! MKV readers over one buffer. Every concurrent response must be byte-identical
//! to its single-threaded baseline; the cache must hold one asset per file.
use super::{parse_route, Engine, InitMode, Route};
use crate::context::Context;
use crate::media::{FrameReader, ParseParams};
use crate::mkv;
use crate::mp4;
use crate::source::DirSource;
use sha2::{Digest, Sha256};
use std::sync::Arc;

fn corpus() -> Option<std::path::PathBuf> {
    std::env::var_os("VOD_TEST_CORPUS").map(std::path::PathBuf::from)
}

struct Job {
    uri: &'static str,
    is_init: bool,
    route: Route,
    base_sum: Vec<u8>,
}

#[test]
fn concurrent_ranged_requests() {
    let Some(corpus) = corpus() else {
        return;
    };
    // Stage the two fixtures into a private root, as Go's test does.
    let root = tempfile::tempdir().unwrap();
    for name in ["avc_aac.mp4", "avc_aac.mkv"] {
        let data = std::fs::read(corpus.join(name)).unwrap();
        std::fs::write(root.path().join(name), data).unwrap();
    }
    let engine = Arc::new(
        Engine::new(
            Arc::new(DirSource::new(root.path().to_string_lossy())),
            4000,
        )
        .unwrap(),
    );

    let seg_uris = [
        "/hlsfmp4/avc_aac.mp4/seg-1-v1-a1.m4s",
        "/hlsfmp4/avc_aac.mp4/seg-2-v1-a1.m4s",
        "/hlsfmp4/avc_aac.mp4/seg-1-v1-a1.m4s", // duplicate
        "/hlsfmp4/avc_aac.mkv/seg-1-v1-a1.m4s",
        "/hlsfmp4/avc_aac.mkv/seg-2-v1-a1.m4s",
        "/hlsfmp4/avc_aac.mkv/seg-1-v1-a1.m4s", // duplicate
        "/dash/avc_aac.mp4/fragment-1-v1.m4s",
        "/dash/avc_aac.mkv/fragment-1-v1.m4s",
    ];
    let init_uris = [
        "/hlsfmp4/avc_aac.mp4/init-v1-a1.mp4",
        "/hlsfmp4/avc_aac.mkv/init-v1-a1.mp4",
    ];

    let serve = |uri: &'static str, is_init: bool| -> Job {
        let route = parse_route(uri).unwrap_or_else(|error| panic!("ParseRoute({uri}): {error}"));
        let ctx = Context::background();
        let lease = engine
            .load_asset(&ctx, &route.id)
            .unwrap_or_else(|error| panic!("LoadAsset({uri}): {error}"));
        let body = if is_init {
            engine
                .init_body(InitMode::Hls, &route, lease.asset())
                .unwrap_or_else(|error| panic!("InitBody({uri}): {error}"))
                .0
        } else {
            engine
                .fragment_body(&route, &lease)
                .unwrap_or_else(|error| panic!("FragmentBody({uri}): {error}"))
                .0
        };
        Job {
            uri,
            is_init,
            route,
            base_sum: Sha256::digest(&body).to_vec(),
        }
    };
    let mut jobs = Vec::new();
    for uri in seg_uris {
        jobs.push(serve(uri, false));
    }
    for uri in init_uris {
        jobs.push(serve(uri, true));
    }

    // Exactly one cached asset per file after the warm-up: every lease for one
    // file must share the cached asset.
    let ctx = Context::background();
    for name in ["avc_aac.mp4", "avc_aac.mkv"] {
        let a = engine.load_asset(&ctx, name).unwrap();
        let b = engine.load_asset(&ctx, name).unwrap();
        assert!(
            std::ptr::eq(a.asset(), b.asset()),
            "{name}: cache returned distinct assets for one file"
        );
    }

    let mp4_data = std::fs::read(root.path().join("avc_aac.mp4")).unwrap();
    let mkv_data = std::fs::read(root.path().join("avc_aac.mkv")).unwrap();
    let params = ParseParams {
        codecs_mask: u64::MAX,
        ..Default::default()
    };
    let mkv_tracks = mkv::parse_all(&mkv_data, &params).unwrap();

    const WORKERS: usize = 32;
    const ITERS: usize = 25;
    let mut joins = Vec::new();
    for worker in 0..WORKERS {
        let engine = engine.clone();
        let jobs = jobs
            .iter()
            .map(|j| (j.uri, j.is_init, j.route.clone(), j.base_sum.clone()))
            .collect::<Vec<_>>();
        let params = params.clone();
        let mp4_data = mp4_data.clone();
        let mkv_data = mkv_data.clone();
        let mkv_tracks = mkv_tracks.clone();
        joins.push(std::thread::spawn(move || -> Result<(), String> {
            let ctx = Context::background();
            for _ in 0..ITERS {
                for (uri, is_init, route, base_sum) in &jobs {
                    let lease = engine
                        .load_asset(&ctx, &route.id)
                        .map_err(|error| format!("worker {worker} {uri}: {error}"))?;
                    let body = if *is_init {
                        engine
                            .init_body(InitMode::Hls, route, lease.asset())
                            .map_err(|error| format!("worker {worker} {uri}: {error}"))?
                            .0
                    } else {
                        engine
                            .fragment_body(route, &lease)
                            .map_err(|error| format!("worker {worker} {uri}: {error}"))?
                            .0
                    };
                    if Sha256::digest(&body).as_slice() != base_sum.as_slice() {
                        return Err(format!("worker {worker} {uri}: body mismatch vs baseline"));
                    }
                }
                mp4::parse_file(&mp4_data, Default::default())
                    .map_err(|error| format!("worker {worker} mp4 reparse: {error}"))?;
                mkv::parse_all(&mkv_data, &params)
                    .map_err(|error| format!("worker {worker} mkv reparse: {error}"))?;
                for (track_index, track) in mkv_tracks.iter().enumerate() {
                    for (frame_index, frame) in track.frames.iter().enumerate() {
                        let mut reader = mkv::MemoryReader::new(&mkv_data);
                        reader.start_frame(frame, 0);
                        let (buf, done) = reader
                            .read()
                            .map_err(|error| format!("worker {worker} mkv window read t{track_index} f{frame_index}: {error}"))?;
                        if !done || buf.len() != frame.size as usize {
                            return Err(format!(
                                "worker {worker} mkv window read t{track_index} f{frame_index}: done={done} len={} want={}",
                                buf.len(),
                                frame.size
                            ));
                        }
                    }
                }
            }
            Ok(())
        }));
    }
    let mut failures = Vec::new();
    for join in joins {
        match join.join() {
            Ok(Ok(())) => {}
            Ok(Err(error)) => failures.push(error),
            Err(_) => failures.push("worker panicked".to_string()),
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
