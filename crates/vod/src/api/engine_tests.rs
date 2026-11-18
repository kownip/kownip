//! Ports of the public-engine behaviour tests: CORS, the Authorizer, hooks, and
//! the transcode wiring matrix (cors_preflight_test.go, transcode_wiring_test.go,
//! transcode_initcache_test.go).
use super::capability::{capability_matrix, transcode_targets};
use super::engine::*;
use super::types::*;
use crate::context::Context;
use crate::database::{Column, Database, Dialect, Value};
use crate::error::Error;
use crate::httpx::Request;
use crate::source::Id;
use crate::transcode::initcache;
use crate::transcode::{ffargs, session, spec};
use crate::verr;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

fn corpus_dir() -> Option<String> {
    std::env::var_os("VOD_TEST_CORPUS").map(|path| path.to_string_lossy().into_owned())
}

fn request(method: &str, path: &str, headers: &[(&str, &str)]) -> Request {
    Request {
        method: method.into(),
        path: path.into(),
        query: Vec::new(),
        headers: headers
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect::<crate::httpx::Headers>(),
        ..Default::default()
    }
}

fn corpus_engine(options: Options) -> Option<Arc<Engine>> {
    let root = corpus_dir()?;
    let engine = new(Options {
        root,
        segment_duration_ms: 4000,
        ..options
    })
    .unwrap();
    Some(Arc::new(engine))
}

fn transcode_wiring_target() -> Target {
    Target {
        protocol: PROTOCOL_HLS.into(),
        packager: PACKAGER_MPEGTS.into(),
        video: 1,
        audio: 1,
        only_selected: true,
        transcode: Some(TranscodeSpec {
            video_codec: "h264".into(),
            max_height: 480,
            max_bitrate_bps: 1_000_000,
            burn_subtitle: 0,
        }),
        ..Default::default()
    }
}

#[test]
fn cors_preflight() {
    let Some(_) = corpus_dir() else {
        return;
    };
    // A denied preflight must not reach the Authorizer.
    let denied = Arc::new(AtomicBool::new(false));
    let flag = denied.clone();
    let engine = corpus_engine(Options {
        authorizer: Some(Arc::new(
            move |_: &crate::httpx::AuthorizerRequest, _: &Id| {
                flag.store(true, Ordering::SeqCst);
                Err(verr::ERR_FORBIDDEN.clone())
            },
        )),
        ..Default::default()
    })
    .unwrap();
    let handler = engine.handler();
    let path = "/hls/avc_aac.mp4/seg-1-v1-a1.ts";

    let response = handler.handle(&request(
        "OPTIONS",
        path,
        &[
            ("origin", "http://player.test"),
            ("access-control-request-method", "GET"),
            ("access-control-request-headers", "authorization, range"),
        ],
    ));
    assert_eq!(response.status, 204);
    assert!(
        !denied.load(Ordering::SeqCst),
        "a preflight ran the Authorizer"
    );
    for (name, want) in [
        ("access-control-allow-origin", "*"),
        ("access-control-allow-methods", "GET, HEAD, OPTIONS"),
        ("access-control-allow-headers", "authorization, range"),
        ("access-control-max-age", "86400"),
    ] {
        assert_eq!(
            response.headers.get(name).map(String::as_str),
            Some(want),
            "{name}"
        );
    }
    assert!(response.body.is_empty());

    assert_eq!(handler.handle(&request("OPTIONS", path, &[])).status, 405);
    assert_eq!(
        handler
            .handle(&request(
                "POST",
                path,
                &[
                    ("origin", "http://x"),
                    ("access-control-request-method", "GET"),
                ]
            ))
            .status,
        405
    );
    assert_eq!(handler.handle(&request("GET", path, &[])).status, 403);
    assert!(denied.load(Ordering::SeqCst));
    engine.close().unwrap();
}

#[test]
fn authorizer_status_mapping() {
    let Some(_) = corpus_dir() else {
        return;
    };
    for (error, want) in [
        (verr::ERR_UNAUTHORIZED.clone(), 401u16),
        (verr::ERR_FORBIDDEN.clone(), 403),
        (crate::source::ERR_NOT_FOUND.clone(), 404),
        (Error::new("boom"), 500),
    ] {
        let message = error.to_string();
        let engine = corpus_engine(Options {
            authorizer: Some(Arc::new(
                move |_: &crate::httpx::AuthorizerRequest, _: &Id| Err(error.clone()),
            )),
            ..Default::default()
        })
        .unwrap();
        let response =
            engine
                .handler()
                .handle(&request("GET", "/hls/avc_aac.mp4/seg-1-v1-a1.ts", &[]));
        assert_eq!(response.status, want, "{message}");
        let text = match want {
            401 => "Unauthorized",
            403 => "Forbidden",
            404 => "Not Found",
            _ => "Internal Server Error",
        };
        assert_eq!(response.body, format!("{text}\n").into_bytes());
        engine.close().unwrap();
    }
}

/// Ports `testdata/consumer`'s `TestAuthorizerAndMountedHandler` at the library
/// boundary: an HMAC-signed token in the QUERY (Go's `r.URL.Query().Get`), a
/// mounted handler, every relative manifest URL followed with the same token,
/// and a Range segment that still authorises. The HTTP mux/client and the
/// custom public `Source` in the Go test are transport/API-shape details the
/// port covers elsewhere (`httpx::non_utf8_tests` implements `Source`).
#[test]
fn authorizer_sees_the_signed_query_token() {
    use sha2::{Digest, Sha256};

    fn hmac_sha256(key: &[u8], message: &[u8]) -> [u8; 32] {
        const BLOCK: usize = 64;
        let mut block = [0u8; BLOCK];
        if key.len() > BLOCK {
            block[..32].copy_from_slice(&Sha256::digest(key));
        } else {
            block[..key.len()].copy_from_slice(key);
        }
        let mut inner = Sha256::new();
        inner.update(block.map(|b| b ^ 0x36));
        inner.update(message);
        let inner = inner.finalize();
        let mut outer = Sha256::new();
        outer.update(block.map(|b| b ^ 0x5c));
        outer.update(inner);
        let mut out = [0u8; 32];
        out.copy_from_slice(&outer.finalize());
        out
    }

    fn sign(key: &[u8], id: &str) -> String {
        hmac_sha256(key, id.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    fn get(engine: &Engine, path: &str, query: &[u8], range: bool) -> crate::httpx::Response {
        let headers = if range {
            [("range", "bytes=0-99")]
                .into_iter()
                .collect::<crate::httpx::Headers>()
        } else {
            crate::httpx::Headers::new()
        };
        engine.handler().handle(&Request {
            method: "GET".into(),
            path: path.into(),
            query: query.to_vec(),
            headers,
            ..Default::default()
        })
    }

    let Some(_) = corpus_dir() else {
        return;
    };
    let key = b"consumer-test-key";
    let requests = Arc::new(Mutex::new(Vec::new()));
    let loads = Arc::new(Mutex::new(Vec::new()));
    let request_sink = requests.clone();
    let load_sink = loads.clone();
    let engine = corpus_engine(Options {
        authorizer: Some(Arc::new(
            move |request: &crate::httpx::AuthorizerRequest, id: &Id| {
                let Some(token) = request.query_get("token") else {
                    return Err(verr::ERR_UNAUTHORIZED.clone());
                };
                if token != sign(key, &crate::gofmt::lossy_utf8(id.as_bytes())).into_bytes() {
                    return Err(verr::ERR_FORBIDDEN.clone());
                }
                Ok(())
            },
        )),
        hooks: Hooks {
            on_request: Some(Arc::new(move |event: &RequestEvent| {
                request_sink.lock().unwrap().push(event.clone());
            })),
            on_load: Some(Arc::new(move |event: &LoadEvent| {
                load_sink.lock().unwrap().push(event.clone());
            })),
            ..Default::default()
        },
        ..Default::default()
    })
    .unwrap();

    let id = "avc_aac_2audio.mp4";
    let token = sign(key, id);
    let master = format!("/hls/{id}/master.m3u8");
    assert_eq!(get(&engine, &master, b"", false).status, 401);
    assert_eq!(get(&engine, &master, b"token=deadbeef", false).status, 403);
    let signed_query = format!("token={token}");
    let response = get(&engine, &master, signed_query.as_bytes(), false);
    assert_eq!(response.status, 200);

    // Follow every relative URL the master and the media playlist list, the
    // way the Go test does (relative names, same query token).
    let mut fetched = 0;
    let mut queue: Vec<(String, String)> =
        vec![(master.clone(), String::from_utf8(response.body).unwrap())];
    while let Some((path, body)) = queue.pop() {
        let parent = path.rsplit_once('/').map_or("", |(dir, _)| dir);
        for line in body.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let child = format!("{parent}/{line}");
            let response = get(&engine, &child, signed_query.as_bytes(), false);
            assert_eq!(response.status, 200, "{child}");
            fetched += 1;
            if response.body.starts_with(b"#EXTM3U") {
                queue.push((child, String::from_utf8(response.body).unwrap()));
            }
        }
    }
    assert!(fetched > 0, "the master lists no relative URLs");

    // A Range request on a segment also passes the Authorizer (Go's 206).
    let segment = format!("/hls/{id}/seg-1-v1-a1.ts");
    assert_eq!(
        get(&engine, &segment, signed_query.as_bytes(), false).status,
        200
    );
    assert_eq!(
        get(&engine, &segment, signed_query.as_bytes(), true).status,
        206
    );

    let requests = requests.lock().unwrap();
    assert!(!loads.lock().unwrap().is_empty(), "no LoadEvent collected");
    let mut saw_master = false;
    let mut saw_range_segment = false;
    for event in requests.iter() {
        if event.kind == "master" && event.status == 200 {
            saw_master = true;
        }
        if event.kind == "segment" && event.range {
            saw_range_segment = true;
        }
    }
    assert!(
        saw_master && saw_range_segment,
        "hook events missing: master={saw_master} range-segment={saw_range_segment}"
    );
    drop(requests);
    engine.close().unwrap();
}

#[test]
fn hooks_fire_once_per_request_and_load() {
    let Some(_) = corpus_dir() else {
        return;
    };
    let requests = Arc::new(Mutex::new(Vec::new()));
    let loads = Arc::new(Mutex::new(Vec::new()));
    let request_sink = requests.clone();
    let load_sink = loads.clone();
    let engine = corpus_engine(Options {
        hooks: Hooks {
            on_request: Some(Arc::new(move |event: &RequestEvent| {
                request_sink.lock().unwrap().push(event.clone());
            })),
            on_load: Some(Arc::new(move |event: &LoadEvent| {
                load_sink.lock().unwrap().push(event.clone());
            })),
            ..Default::default()
        },
        ..Default::default()
    })
    .unwrap();
    let handler = engine.handler();
    let path = "/hls/avc_aac.mp4/master.m3u8";
    assert_eq!(handler.handle(&request("GET", path, &[])).status, 200);
    assert_eq!(handler.handle(&request("GET", path, &[])).status, 200);
    let events = requests.lock().unwrap();
    assert_eq!(events.len(), 2);
    for event in events.iter() {
        assert_eq!((event.status, event.kind.as_str()), (200, "master"));
        assert_eq!(event.id, "avc_aac.mp4");
        assert_eq!(event.bytes, handler_bytes(path));
        assert!(!event.range);
    }
    drop(events);
    let loads = loads.lock().unwrap();
    assert_eq!(loads.len(), 1, "a warm load must not fire OnLoad");
    assert_eq!(loads[0].id, "avc_aac.mp4");
    assert!(!loads[0].version.is_empty());
    assert!(!loads[0].source.is_empty());
    assert!(loads[0].read_at_calls >= 0);
    engine.close().unwrap();
}

fn handler_bytes(path: &str) -> i64 {
    let Some(_) = corpus_dir() else {
        return 0;
    };
    let engine = corpus_engine(Options::default()).unwrap();
    engine
        .handler()
        .handle(&request("GET", path, &[]))
        .body
        .len() as i64
}

#[test]
fn new_transcode_availability_matrix() {
    let Some(_) = corpus_dir() else {
        return;
    };
    const MASTER: &str = "/hls/avc_aac.mp4/master-v1-a1-qh480r1000.m3u8";

    // Transcoding off: the matrix stays remux-only, CanServe refuses every
    // transcode track, and a -q URL is a 404.
    let off = corpus_engine(Options::default()).unwrap();
    let caps = off.capabilities();
    assert!(caps.transcode.is_none());
    assert_eq!(caps.entries.len(), capability_matrix().entries.len());
    let info = off.probe(&Context::background(), "avc_aac.mp4").unwrap();
    let verdict = off.can_serve(&info, &transcode_wiring_target()).unwrap();
    assert!(!verdict.ok);
    assert!(!verdict.tracks.is_empty());
    for track in &verdict.tracks {
        assert!(!track.served);
        assert_eq!(track.reason, REASON_TRANSCODE_UNAVAILABLE);
    }
    assert_eq!(
        off.handler().handle(&request("GET", MASTER, &[])).status,
        404
    );

    let Some(ffmpeg) = look_path("ffmpeg") else {
        off.close().unwrap();
        return;
    };
    let on = corpus_engine(Options {
        transcode: TranscodeOptions {
            ffmpeg_path: ffmpeg,
            storage: STORAGE_MEMORY.into(),
            cache_bytes: 64 << 20,
            ..Default::default()
        },
        ..Default::default()
    })
    .unwrap();
    let caps = on.capabilities();
    let section = caps.transcode.as_ref().expect("transcode section");
    assert_eq!(section.video_codecs, vec!["h264".to_string()]);
    assert_eq!(section.audio_codecs, vec!["aac".to_string()]);
    assert_eq!(
        section.burn_in,
        vec!["pgs".to_string(), "vobsub".to_string()]
    );
    assert!(!section.hdr);
    assert_eq!(section.hwaccel, "");
    assert_eq!(section.max_height, 2160);
    assert!(
        section.ffmpeg.contains("ffmpeg version"),
        "{}",
        section.ffmpeg
    );
    let mut rows: BTreeMap<(String, String), Vec<String>> = BTreeMap::new();
    for entry in &caps.entries {
        if entry.mode != MODE_TRANSCODE {
            continue;
        }
        assert_eq!(entry.target.protocol, PROTOCOL_HLS);
        rows.entry((entry.target.protocol.clone(), entry.target.packager.clone()))
            .or_default()
            .push(entry.codec.clone());
    }
    for packager in [PACKAGER_MPEGTS, PACKAGER_FMP4] {
        let codecs = rows
            .get(&(PROTOCOL_HLS.to_string(), packager.to_string()))
            .unwrap_or_else(|| panic!("no transcode rows on {packager}"));
        assert!(codecs.contains(&"h264".to_string()) && codecs.contains(&"aac".to_string()));
    }
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert_eq!(section.targets, transcode_targets());

    let verdict = on.can_serve(&info, &transcode_wiring_target()).unwrap();
    assert!(verdict.ok);
    assert_eq!(verdict.mode, MODE_TRANSCODE);
    let response = on.handler().handle(&request("GET", MASTER, &[]));
    assert_eq!(response.status, 200);
    let body = String::from_utf8_lossy(&response.body);
    assert!(body.contains("-qh480r1000"), "{body}");
    on.close().unwrap();
    off.close().unwrap();
}

#[test]
fn transcode_event_mapping() {
    let inner = session::Event {
        kind: "end".into(),
        id: "item".into(),
        stream: "0123456789abcdef".into(),
        run_id: 7,
        spec: spec::Spec {
            video_codec: "h264".into(),
            max_height: 720,
            max_bitrate_bps: 3_000_000,
            burn_subtitle: 2,
        },
        start_segment: 3,
        segments: 5,
        reason: "idle".into(),
        duration: std::time::Duration::from_millis(1500),
        err: Some(crate::error::EOF.clone()),
        running: 1,
        ..Default::default()
    };
    let got = transcode_event_from_session(&inner);
    assert_eq!(got.kind, "end");
    assert_eq!(got.id, "item");
    assert_eq!(got.stream, "0123456789abcdef");
    assert_eq!(got.run_id, 7);
    assert_eq!(
        got.spec,
        TranscodeSpec {
            video_codec: "h264".into(),
            max_height: 720,
            max_bitrate_bps: 3_000_000,
            burn_subtitle: 2,
        }
    );
    assert_eq!((got.start_segment, got.segments), (3, 5));
    assert_eq!(got.reason, "idle");
    assert_eq!(got.duration, std::time::Duration::from_millis(1500));
    assert_eq!(got.running, 1);
    assert!(got.err.is_some());
}

#[test]
fn detect_confirms_transcode_decoders() {
    let Some(ffmpeg) = look_path("ffmpeg") else {
        return;
    };
    let info = ffargs::detect(&Context::background(), &ffmpeg).unwrap();
    info.require().unwrap();
    let missing = super::capability::missing_transcode_decoders(&info);
    assert!(missing.is_empty(), "ffmpeg lacks {missing:?}");
}

#[test]
fn new_rejects_unknown_dialect() {
    let dir = tempfile::tempdir().unwrap();
    let database = Arc::new(crate::database::Database::sqlite_memory().unwrap());
    let error = match new(Options {
        root: dir.path().to_string_lossy().into_owned(),
        index_db: Some(database),
        index_dialect: IndexDialect::default(),
        ..Default::default()
    }) {
        Err(error) => error,
        Ok(_) => panic!("unknown dialect accepted"),
    };
    assert_eq!(
        error.to_string(),
        "vod: Options.IndexDialect is required when IndexDB is set (got \"\")"
    );
}

fn init_cache_key() -> initcache::Key {
    initcache::Key {
        stream: "stream".into(),
        ffmpeg: "ffmpeg version 8.1".into(),
        args: "args".into(),
    }
}

fn init_table_exists(db: &Arc<Database>) -> bool {
    let row = db
        .lock()
        .query_one(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'vod_transcode_init'",
            &[],
            &[Column::Int64],
        )
        .unwrap();
    matches!(row.as_deref(), Some([Value::Int(1)]))
}

/// Port of `TestNewInitCacheMemoryOnly`: without IndexDB the cache is the
/// memory tier only, and the first init of a key wins.
#[test]
fn new_init_cache_memory_only() {
    let st = new_init_cache(None, None, None).unwrap();
    let key = init_cache_key();
    assert!(st.get(&key).unwrap().is_none(), "cold Get must be a miss");
    let (pinned, stored) = st.pin(&key, b"init-bytes").unwrap();
    assert!(stored);
    assert_eq!(pinned, b"init-bytes");
    let got = st.get(&key).unwrap();
    assert_eq!(got.as_deref(), Some(&b"init-bytes"[..]));
    // First writer wins: a second run that produced other bytes must not
    // replace the pinned init.
    let (pinned, stored) = st.pin(&key, b"other-init").unwrap();
    assert!(!stored);
    assert_eq!(pinned, b"init-bytes");
}

/// Port of `TestNewInitCacheSQLiteTier`: IndexDB adds the database tier, whose
/// table the constructor creates, and the first init survives a restart.
#[test]
fn new_init_cache_sqlite_tier() {
    let dir = tempfile::tempdir().unwrap();
    let db = Arc::new(Database::sqlite(dir.path().join("init.db")).unwrap());
    let st = new_init_cache(Some(&db), Some(Dialect::SQLite), None).unwrap();
    assert!(
        init_table_exists(&db),
        "vod_transcode_init does not exist after new_init_cache"
    );
    let key = init_cache_key();
    let (_, stored) = st.pin(&key, b"init-bytes").unwrap();
    assert!(stored);

    let restarted = new_init_cache(Some(&db), Some(Dialect::SQLite), None).unwrap();
    let got = restarted.get(&key).unwrap();
    assert_eq!(
        got.as_deref(),
        Some(&b"init-bytes"[..]),
        "Get after restart must return the pinned init"
    );
}

/// Port of `TestNewTranscodeInitCacheWiring`: an engine without IndexDB builds
/// memory-only; with IndexDB the init table exists before the first request.
#[test]
fn new_transcode_init_cache_wiring() {
    let Some(ffmpeg) = look_path("ffmpeg") else {
        return;
    };
    let root = tempfile::tempdir().unwrap();
    let root = root.path().to_string_lossy().into_owned();

    let no_db = new(Options {
        root: root.clone(),
        transcode: TranscodeOptions {
            ffmpeg_path: ffmpeg.clone(),
            storage: STORAGE_MEMORY.into(),
            ..Default::default()
        },
        ..Default::default()
    })
    .unwrap();
    no_db.close().unwrap();

    let dir = tempfile::tempdir().unwrap();
    let db = Arc::new(Database::sqlite(dir.path().join("init.db")).unwrap());
    let with_db = new(Options {
        root,
        index_db: Some(db.clone()),
        index_dialect: IndexDialect::Sqlite,
        transcode: TranscodeOptions {
            ffmpeg_path: ffmpeg,
            storage: STORAGE_MEMORY.into(),
            ..Default::default()
        },
        ..Default::default()
    })
    .unwrap();
    assert!(
        init_table_exists(&db),
        "an engine with transcoding and IndexDB did not create vod_transcode_init"
    );
    with_db.close().unwrap();
}

/// Go's public `ErrCloseTimeout` sentinel: `Engine.Close` wraps it with the
/// httpx timeout's text (`fmt.Errorf("%w: %v", ...)`), so an embedder can both
/// print the Go bytes and test with `errors.Is`. The timeout itself needs an
/// in-flight lease, which the public API does not expose, so the construction
/// is pinned directly.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn new_reports_go_content_root_error() {
    let directory = tempfile::tempdir().unwrap();
    let missing = directory.path().join("missing");
    let error = match new(Options {
        root: missing.to_string_lossy().into_owned(),
        ..Default::default()
    }) {
        Ok(_) => panic!("New accepted a missing content root"),
        Err(error) => error,
    };
    assert_eq!(
        error.to_string(),
        format!(
            "vod: content root: stat {}: no such file or directory",
            missing.display()
        ),
        "Go's *os.PathError text"
    );
}

#[test]
fn close_error_matches_go() {
    // A cache/index timeout wins over a transcode error, exactly as in Go's
    // Engine.Close (the CloseWithTimeout branch returns first).
    let error = super::engine::close_error(Some(crate::httpx::CloseError::TimedOut)).unwrap();
    assert!(error.is(&ERR_CLOSE_TIMEOUT));
    assert_eq!(
        error.to_string(),
        "vod: close timeout: httpx: close timed out"
    );
    // Otherwise the manager's error is reported as `vod: close transcode: <err>`
    // and stays reachable through `Error::is` (Go's %w).
    let cause = crate::error::DEADLINE_EXCEEDED.clone();
    let error =
        super::engine::close_error(Some(crate::httpx::CloseError::Transcode(cause.clone())))
            .unwrap();
    assert!(error.is(&cause), "the manager's error is not wrapped");
    assert_eq!(
        error.to_string(),
        format!("vod: close transcode: {}", cause.message())
    );
    assert!(super::engine::close_error(None).is_none());
}

#[test]
fn close_timeout_error_matches_go() {
    let error = super::engine::close_timeout_error();
    assert!(
        error.is(&ERR_CLOSE_TIMEOUT),
        "error does not wrap the sentinel"
    );
    assert_eq!(
        error.to_string(),
        "vod: close timeout: httpx: close timed out"
    );
    assert_eq!(ERR_CLOSE_TIMEOUT.to_string(), "vod: close timeout");
}

/// Port of `TestCloseClosesManagerBeforeSegmentCache`: the plan's Close order
/// proven with a real run. The transcode hook fires while the Manager is
/// closing and reads the segment cache: a cache closed first would report zero
/// bytes. Afterwards no run is left and the work directory holds only its
/// marker.
#[test]
fn close_closes_manager_before_segment_cache() {
    let Some(ffmpeg) = look_path("ffmpeg") else {
        return;
    };
    let Some(dir) = corpus_dir() else {
        return;
    };
    let work = tempfile::tempdir().unwrap();
    let events: Arc<Mutex<Vec<TranscodeEvent>>> = Arc::default();
    let bytes_at_end = Arc::new(Mutex::new(-1i64));
    let closed_ended = Arc::new(AtomicBool::new(false));
    let slot: Arc<Mutex<Option<Arc<Engine>>>> = Arc::default();

    let hook_events = events.clone();
    let hook_slot = slot.clone();
    let hook_bytes = bytes_at_end.clone();
    let hook_closed = closed_ended.clone();
    let hooks = Hooks {
        on_transcode: Some(Arc::new(move |ev: &TranscodeEvent| {
            hook_events.lock().unwrap().push(ev.clone());
            if ev.kind == "end" {
                if let Some(engine) = hook_slot.lock().unwrap().as_ref() {
                    *hook_bytes.lock().unwrap() = engine
                        .transcode_segments()
                        .map_or(-1, |segments| segments.bytes());
                }
                if ev.reason == "closed" {
                    hook_closed.store(true, Ordering::SeqCst);
                }
            }
        })),
        ..Default::default()
    };
    let engine = Arc::new(
        new(Options {
            root: dir,
            hooks,
            transcode: TranscodeOptions {
                ffmpeg_path: ffmpeg,
                storage: STORAGE_DISK.into(),
                work_dir: work.path().to_string_lossy().into_owned(),
                cache_bytes: 1 << 30,
                idle_timeout: std::time::Duration::from_secs(60),
                segment_timeout: std::time::Duration::from_secs(30),
                max_ahead: 1,
                ..Default::default()
            },
            ..Default::default()
        })
        .unwrap(),
    );
    *slot.lock().unwrap() = Some(engine.clone());

    let response = engine.handler().handle(&request(
        "GET",
        "/hls/avc_aac.mp4/seg-1-v1-a1-qh480r1000.ts",
        &[],
    ));
    assert_eq!(response.status, 200, "segment status");
    assert!(!response.body.is_empty(), "segment body is empty");
    assert!(
        engine.transcode_running() > 0,
        "the run ended before Close; the ordering check needs a live one"
    );

    engine.close().unwrap();

    let events = events.lock().unwrap();
    let mut starts = BTreeMap::<u64, i64>::new();
    let mut ends = BTreeMap::<u64, i64>::new();
    for ev in events.iter() {
        match ev.kind.as_str() {
            "start" => *starts.entry(ev.run_id).or_default() += 1,
            "end" => *ends.entry(ev.run_id).or_default() += 1,
            _ => {}
        }
    }
    assert!(!starts.is_empty(), "no start event was delivered");
    for (id, count) in &starts {
        assert_eq!(
            (*count, ends.get(id).copied().unwrap_or(0)),
            (1, 1),
            "run {id} start/end counts"
        );
    }
    assert!(
        closed_ended.load(Ordering::SeqCst),
        "no end event with reason closed: {events:?}"
    );
    assert_eq!(
        events.last().map(|e| e.running),
        Some(0),
        "last event Running"
    );
    assert!(
        *bytes_at_end.lock().unwrap() > 0,
        "segment cache was empty when the manager delivered end; the cache was closed first"
    );

    let names: Vec<_> = std::fs::read_dir(work.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(
        names,
        [std::ffi::OsString::from(".vod-transcode")],
        "work dir still holds leftovers after Close"
    );
    // Go's `assertNoFFmpegChildren` scans the process table for children of
    // the test process. Rust's harness runs tests in one process in parallel,
    // so an unrelated test's live ffmpeg would be indistinguishable from this
    // run's; the manager's end event and the empty work directory are the
    // portable half. (Recorded in docs/rust-port-notes.md.)
}

#[test]
fn close_without_transcode_returns() {
    let dir = tempfile::tempdir().unwrap();
    let engine = new(Options {
        root: dir.path().to_string_lossy().into_owned(),
        close_timeout: std::time::Duration::from_millis(10),
        ..Default::default()
    })
    .unwrap();
    engine.close().unwrap();
    // A second close is still safe.
    engine.close().unwrap();
}

/// Ports the window rows of `tests/api/hooks_test.go`
/// (`TestHookEventOrderAndFields`): a segment event carries the media time its
/// body covers, a master carries none, and a request that never produced a
/// body (a missing item, a segment past the end) carries none either.
#[test]
fn hook_reports_the_segment_media_window() {
    let Some(_) = corpus_dir() else {
        return;
    };
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = events.clone();
    let engine = corpus_engine(Options {
        hooks: Hooks {
            on_request: Some(Arc::new(move |event: &RequestEvent| {
                sink.lock().unwrap().push(event.clone());
            })),
            ..Default::default()
        },
        ..Default::default()
    })
    .unwrap();
    let handler = engine.handler();
    for (path, want) in [
        ("/hls/avc_aac.mp4/master.m3u8", (0, 0)),
        ("/hls/avc_aac.mp4/seg-1-v1-a1.ts", (0, 4_000)),
        ("/hls/avc_aac.mp4/seg-2-v1-a1.ts", (4_000, 8_000)),
        ("/hlsfmp4/avc_aac.mp4/seg-1-v1-a1.m4s", (0, 4_000)),
        ("/hls/no-such.mp4/master.m3u8", (0, 0)),
        ("/hls/avc_aac.mp4/seg-9-v1-a1.ts", (0, 0)),
    ] {
        handler.handle(&request("GET", path, &[]));
        let event = events.lock().unwrap().last().cloned().unwrap();
        assert_eq!(
            (event.start_ms, event.end_ms),
            want,
            "{path} (status {})",
            event.status
        );
    }
    engine.close().unwrap();
}

/// A level-and-message capture sink, the Rust spelling of Go's
/// `newCaptureLog` handler.
#[derive(Clone, Default)]
struct CaptureLog {
    lines: Arc<Mutex<Vec<(String, String)>>>,
}

impl CaptureLog {
    fn logger(&self) -> session::Logger {
        let sink = self.lines.clone();
        session::Logger::new(Arc::new(move |level: &str, message: &str| {
            sink.lock()
                .unwrap()
                .push((level.to_string(), message.to_string()));
        }))
    }
    /// Records at or above `minimum`, like a slog handler's `Enabled` gate.
    fn at_least(&self, minimum: &str) -> Vec<(String, String)> {
        fn rank(level: &str) -> u8 {
            match level {
                "DEBUG" => 0,
                "INFO" => 1,
                "WARN" => 2,
                _ => 3,
            }
        }
        self.lines
            .lock()
            .unwrap()
            .iter()
            .filter(|(level, _)| rank(level) >= rank(minimum))
            .cloned()
            .collect()
    }
}

/// Ports `TestWarnLevelPlaybackIsSilent`: at Warn a full playback session
/// produces nothing, because every line it emits is Info or Debug.
#[test]
fn warn_level_playback_is_silent() {
    let Some(_) = corpus_dir() else {
        return;
    };
    let capture = CaptureLog::default();
    let engine = corpus_engine(Options {
        logger: Some(capture.logger()),
        ..Default::default()
    })
    .unwrap();
    let handler = engine.handler();
    for path in [
        "/hls/avc_aac.mp4/master.m3u8",
        "/hls/avc_aac.mp4/index.m3u8",
        "/hls/avc_aac.mp4/seg-1-v1-a1.ts",
        "/hls/avc_aac.mp4/seg-2-v1-a1.ts",
        "/hls/no-such.mp4/master.m3u8",
    ] {
        handler.handle(&request("GET", path, &[]));
    }
    let warn = capture.at_least("WARN");
    assert!(
        warn.is_empty(),
        "a playback session at Warn logged {} lines: {warn:#?}",
        warn.len()
    );
    engine.close().unwrap();
}

/// Ports `TestDebugLogsOneLinePerSegment`: at Debug each served segment has
/// exactly one request line, and it is the segment kind.
#[test]
fn debug_logs_one_line_per_segment() {
    let Some(_) = corpus_dir() else {
        return;
    };
    let capture = CaptureLog::default();
    let engine = corpus_engine(Options {
        logger: Some(capture.logger()),
        ..Default::default()
    })
    .unwrap();
    let handler = engine.handler();
    for path in [
        "/hls/avc_aac.mp4/seg-1-v1-a1.ts",
        "/hls/avc_aac.mp4/seg-2-v1-a1.ts",
        "/hls/avc_aac.mp4/seg-3-v1-a1.ts",
    ] {
        assert_eq!(handler.handle(&request("GET", path, &[])).status, 200);
    }
    let lines: Vec<_> = capture
        .lines
        .lock()
        .unwrap()
        .iter()
        .filter(|(_, text)| text.starts_with("vod: request "))
        .cloned()
        .collect();
    assert_eq!(
        lines.len(),
        3,
        "want one line per served segment: {lines:#?}"
    );
    for (level, text) in &lines {
        assert_eq!(level, "DEBUG", "{text}");
        assert!(text.contains("kind=segment"), "{text}");
        assert!(text.contains("status=200"), "{text}");
    }
    engine.close().unwrap();
}

/// Ports the index half of Go's `TestGlobalLogSilentDuringIndexRead`: closing
/// the index database before the first request makes both the index read and
/// the queued save fail, and both reach the embedder's logger at Warn (through
/// `Options.logger`, never a global log).
#[test]
fn index_failures_reach_the_options_logger() {
    let Some(_) = corpus_dir() else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let db = Arc::new(Database::sqlite(dir.path().join("index.db")).unwrap());
    let capture = CaptureLog::default();
    let engine = corpus_engine(Options {
        index_db: Some(db.clone()),
        index_dialect: IndexDialect::Sqlite,
        logger: Some(capture.logger()),
        ..Default::default()
    })
    .unwrap();
    db.close();
    let handler = engine.handler();
    assert_eq!(
        handler
            .handle(&request("GET", "/hls/avc_aac.mkv/master.m3u8", &[]))
            .status,
        200
    );
    engine.close().unwrap();

    let lines = capture.at_least("WARN");
    assert!(
        lines
            .iter()
            .any(|(level, text)| level == "WARN" && text.starts_with("vod: index read failed ")),
        "no index read line in {lines:#?}"
    );
    assert!(
        lines
            .iter()
            .any(|(level, text)| level == "WARN" && text.starts_with("vod: index write failed ")),
        "no index write line in {lines:#?}"
    );
}
