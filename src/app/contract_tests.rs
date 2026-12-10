//! The contract tests of `internal/app/contract_test.go`: scan, probe, choose
//! a target, fetch the manifest and its first segment through the real vod
//! engine. They need vod's generated corpus and skip without
//! `KOWNIP_TEST_CORPUS`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::tests::test_config;
use super::*;
use moss_mock::vod as stub;
use moss_platform::tasks::JobState;
use moss_vodengine::{Target, VodRequest};

/// The corpus directory, or `None` when the caller did not name one.
fn corpus_dir() -> Option<PathBuf> {
    let dir = std::env::var("KOWNIP_TEST_CORPUS").ok()?;
    if dir.is_empty() {
        None
    } else {
        Some(PathBuf::from(dir))
    }
}

fn skip(what: &str) {
    eprintln!("skipping {what}: set KOWNIP_TEST_CORPUS to vod's corpus/files directory");
}

/// The candidate targets, tried in order.
fn targets() -> Vec<Target> {
    let target = |protocol: &str, packager: &str| Target {
        protocol: protocol.to_string(),
        packager: packager.to_string(),
        ..Target::default()
    };
    vec![
        target(moss_vodengine::PROTOCOL_HLS, moss_vodengine::PACKAGER_FMP4),
        target(
            moss_vodengine::PROTOCOL_HLS,
            moss_vodengine::PACKAGER_MPEGTS,
        ),
        target(moss_vodengine::PROTOCOL_DASH, moss_vodengine::PACKAGER_FMP4),
        target(moss_vodengine::PROTOCOL_DASH, moss_vodengine::PACKAGER_WEBM),
    ]
}

/// Builds an app over a file database with the real vod engine and a movies
/// library holding `corpus_file` under a name the scanner parses.
async fn real_app(
    corpus_file: &str,
) -> Option<(Arc<App>, moss_catalog::Library, PathBuf, tempfile::TempDir)> {
    real_app_with(corpus_file, |_| {}).await
}

async fn real_app_with(
    corpus_file: &str,
    mutate: impl FnOnce(&mut Config),
) -> Option<(Arc<App>, moss_catalog::Library, PathBuf, tempfile::TempDir)> {
    let dir = corpus_dir()?;
    let source = dir.join(corpus_file);
    let bytes = match std::fs::read(&source) {
        Ok(bytes) => bytes,
        Err(e) => {
            eprintln!("skipping {corpus_file}: {e}");
            return None;
        }
    };
    let base = tempfile::tempdir().expect("temp dir");
    let root = base.path().join("library");
    std::fs::create_dir_all(&root).expect("library dir");
    let extension = Path::new(corpus_file)
        .extension()
        .map(|e| e.to_string_lossy().into_owned())
        .unwrap_or_default();
    let path = root.join(format!("Tiny Film (2020).{extension}"));
    std::fs::write(&path, &bytes).expect("copy corpus file");

    let data_dir = base.path().join("data");
    let mut cfg = test_config(&data_dir);
    cfg.db_dsn = data_dir.join("moss.db").to_string_lossy().into_owned();
    mutate(&mut cfg);
    let app = App::new(cfg, Deps::default())
        .await
        .unwrap_or_else(|e| panic!("app: {e}"));
    let mut library = moss_catalog::Library {
        name: "Films".to_string(),
        kind: moss_catalog::KIND_MOVIES.to_string(),
        root_path: root.to_string_lossy().into_owned(),
        ..moss_catalog::Library::default()
    };
    app.store
        .create_library(&mut library)
        .await
        .expect("create library");
    Some((app, library, path, base))
}

/// Scans the library through the app's scheduler and waits for the job.
async fn scan_once(app: &Arc<App>, library_id: &str) -> moss_scan::Result {
    let (job, _) = app.scans.start(library_id, "").await.expect("start scan");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        let job = app.tasks.store().get_job(&job.id).await.expect("job");
        if !job.state.active() {
            assert_eq!(
                job.state,
                JobState::Completed,
                "scan job {}: {}",
                job.state.as_str(),
                job.error
            );
            return moss_scan::job_result(app.tasks.store(), &job)
                .await
                .expect("job result");
        }
        assert!(
            std::time::Instant::now() < deadline,
            "scan job still {} after 30s",
            job.state.as_str()
        );
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
}

/// A GET through the engine, as the `/video/` mount would issue it.
async fn get(engine: &Arc<dyn moss_vodengine::Engine>, path: &str) -> (u16, Vec<u8>) {
    let response = engine
        .serve(VodRequest {
            method: "GET".to_string(),
            path: path.to_string(),
            ..VodRequest::default()
        })
        .await;
    (response.status, response.body)
}

/// The first non-comment, non-blank line of an HLS playlist.
fn first_uri(playlist: &[u8]) -> String {
    String::from_utf8_lossy(playlist)
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with('#'))
        .unwrap_or_default()
        .to_string()
}

/// The `#EXT-X-MAP` URI, when a media playlist carries one.
fn map_uri(playlist: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(playlist);
    let start = text.find("#EXT-X-MAP:")?;
    let rest = &text[start..];
    let uri = rest.find("URI=\"")? + "URI=\"".len();
    let tail = &rest[uri..];
    let end = tail.find('"')?;
    Some(tail[..end].to_string())
}

/// Resolves `reference` against `base`, both engine-relative paths.
fn resolve(base: &str, reference: &str) -> String {
    if reference.starts_with('/') {
        return reference.trim_start_matches('/').to_string();
    }
    let parent = match base.rfind('/') {
        Some(index) => &base[..index],
        None => "",
    };
    if parent.is_empty() {
        reference.to_string()
    } else {
        format!("{parent}/{reference}")
    }
}

/// `TestRealEngineServesScannedFiles`.
#[tokio::test]
async fn real_engine_serves_scanned_files() {
    if corpus_dir().is_none() {
        skip("real_engine_serves_scanned_files");
        return;
    }
    for file in [
        "avc_aac.mp4",
        "avc_aac_2audio.mp4",
        "tiny_3s.mp4",
        "avc_aac.mkv",
        "vp9_opus.mkv",
    ] {
        let Some((app, library, path, _base)) = real_app(file).await else {
            continue;
        };
        check_real_engine_serves(&app, &library, &path, file).await;
        app.close().await.expect("close");
    }
}

async fn check_real_engine_serves(
    app: &Arc<App>,
    library: &moss_catalog::Library,
    path: &Path,
    file: &str,
) {
    let result = scan_once(app, &library.id).await;
    assert_eq!(result.added, 1, "{file}: scan result {result:?}");
    assert!(result.failed.is_empty(), "{file}: {result:?}");

    let files = app
        .store
        .list_video_files(&library.id)
        .await
        .expect("video files");
    assert_eq!(files.len(), 1, "{file}: video files");
    let video = &files[0];
    assert!(
        !video.probed_at.is_zero() && !video.container.is_empty() && video.duration_ms > 0,
        "{file}: probe result not stored: {video:?}"
    );
    let info: moss_vodengine::MediaInfo =
        serde_json::from_str(&video.media_info).expect("stored MediaInfo");
    assert_eq!(
        info.id.as_str(),
        Some(video.id.as_str()),
        "{file}: stored MediaInfo id"
    );
    let tracks = app.store.list_tracks(&video.id).await.expect("tracks");
    assert_eq!(
        tracks.len(),
        info.tracks.len(),
        "{file}: stored tracks against MediaInfo"
    );

    let mut chosen: Option<Target> = None;
    for target in targets() {
        if let Ok(verdict) = app.engine.can_serve(&info, &target).await {
            if verdict.ok {
                chosen = Some(target);
                break;
            }
        }
    }
    let target = chosen.unwrap_or_else(|| panic!("{file}: no candidate target can serve"));
    let location = app
        .engine
        .location(&video.id, &target)
        .await
        .expect("location");

    let (status, body) = get(&app.engine, &location).await;
    assert_eq!(status, 200, "{file}: GET {location}");
    assert!(!body.is_empty(), "{file}: GET {location} answered no body");
    match target.protocol.as_str() {
        moss_vodengine::PROTOCOL_HLS => {
            assert!(
                String::from_utf8_lossy(&body).starts_with("#EXTM3U"),
                "{file}: master is not an HLS playlist"
            );
            let variant = resolve(&location, &first_uri(&body));
            let (status, media) = get(&app.engine, &variant).await;
            assert_eq!(status, 200, "{file}: variant playlist");
            assert!(
                String::from_utf8_lossy(&media).starts_with("#EXTM3U"),
                "{file}: variant playlist is not HLS"
            );
            if let Some(init) = map_uri(&media) {
                let init = resolve(&variant, &init);
                let (status, init_body) = get(&app.engine, &init).await;
                assert_eq!(status, 200, "{file}: init segment");
                assert!(!init_body.is_empty(), "{file}: init segment");
            }
            let segment = first_uri(&media);
            assert!(!segment.is_empty(), "{file}: no segments in the playlist");
            let segment = resolve(&variant, &segment);
            let (status, data) = get(&app.engine, &segment).await;
            assert_eq!(status, 200, "{file}: first segment");
            assert!(!data.is_empty(), "{file}: first segment");
        }
        moss_vodengine::PROTOCOL_DASH => {
            assert!(
                String::from_utf8_lossy(&body).contains("<MPD"),
                "{file}: manifest is not a DASH MPD"
            );
        }
        _ => {}
    }

    // Unchanged on disk: a rescan does nothing.
    let again = scan_once(app, &library.id).await;
    assert_eq!(again.unchanged, 1, "{file}: rescan {again:?}");

    // Removed from disk: the rescan flags it and invalidates vod's cache, so
    // the stream stops being served at once.
    std::fs::remove_file(path).expect("remove");
    let gone = scan_once(app, &library.id).await;
    assert_eq!(gone.removed, 1, "{file}: rescan after removal {gone:?}");
    let (status, _) = get(&app.engine, &location).await;
    assert_eq!(status, 404, "{file}: GET after removal");
}

/// `TestTranscodingOffByDefault`.
#[tokio::test]
async fn transcoding_off_by_default() {
    let dir = tempfile::tempdir().expect("temp dir");
    let data_dir = dir.path().join("data");
    let mut cfg = test_config(&data_dir);
    cfg.db_dsn = data_dir.join("moss.db").to_string_lossy().into_owned();
    let app = App::new(cfg, Deps::default()).await.expect("new");
    assert!(
        app.config.ffmpeg_path.is_empty(),
        "FFmpegPath = {:?}, want empty",
        app.config.ffmpeg_path
    );
    assert!(
        app.engine.capabilities().await.transcode.is_none(),
        "Capabilities().Transcode is set without ffmpeg"
    );

    let info = probe_info("avc_aac.mp4");
    let transcode = Target {
        protocol: moss_vodengine::PROTOCOL_HLS.to_string(),
        packager: moss_vodengine::PACKAGER_MPEGTS.to_string(),
        video: 1,
        audio: 1,
        transcode: Some(moss_vodengine::TranscodeSpec {
            video_codec: "h264".to_string(),
            max_height: 720,
            ..moss_vodengine::TranscodeSpec::default()
        }),
        ..Target::default()
    };
    let verdict = app
        .engine
        .can_serve(&info, &transcode)
        .await
        .expect("can_serve");
    assert!(
        !verdict.ok,
        "transcode verdict {verdict:?} without ffmpeg, want refused"
    );
    for track in &verdict.tracks {
        assert_eq!(
            track.reason,
            moss_vodengine::REASON_TRANSCODE_UNAVAILABLE,
            "track {} reason",
            track.index
        );
    }

    let remux = Target {
        protocol: moss_vodengine::PROTOCOL_HLS.to_string(),
        packager: moss_vodengine::PACKAGER_MPEGTS.to_string(),
        ..Target::default()
    };
    let verdict = app
        .engine
        .can_serve(&info, &remux)
        .await
        .expect("can_serve");
    assert!(
        verdict.ok && verdict.mode == moss_vodengine::MODE_REMUX,
        "remux verdict {verdict:?}, want OK in remux mode"
    );
    app.close().await.expect("close");
}

/// `TestNewFailsOnMissingFFmpeg`: an ffmpeg the admin named with
/// KOWNIP_TRANSCODE_FFMPEG_PATH must work, or moss refuses to start.
#[tokio::test]
async fn new_fails_on_missing_ffmpeg() {
    let dir = tempfile::tempdir().expect("temp dir");
    let data_dir = dir.path().join("data");
    let mut cfg = test_config(&data_dir);
    cfg.db_dsn = data_dir.join("moss.db").to_string_lossy().into_owned();
    cfg.ffmpeg_explicit = true;
    cfg.ffmpeg_path = dir
        .path()
        .join("no-such-ffmpeg")
        .to_string_lossy()
        .into_owned();
    let error = App::new(cfg, Deps::default())
        .await
        .err()
        .expect("New accepted a missing ffmpeg binary");
    assert!(
        error.to_string().to_lowercase().contains("ffmpeg"),
        "error = {error}, want it to name ffmpeg"
    );
}

/// An ffmpeg moss found on its own that vod cannot use (here: missing) must
/// not stop the server: it starts with transcoding off and serves remuxes.
#[tokio::test]
async fn new_falls_back_to_remux_when_discovered_ffmpeg_is_missing() {
    let dir = tempfile::tempdir().expect("temp dir");
    let data_dir = dir.path().join("data");
    let mut cfg = test_config(&data_dir);
    cfg.db_dsn = data_dir.join("moss.db").to_string_lossy().into_owned();
    cfg.ffmpeg_explicit = false;
    cfg.ffmpeg_path = dir
        .path()
        .join("no-such-ffmpeg")
        .to_string_lossy()
        .into_owned();
    let app = App::new(cfg, Deps::default())
        .await
        .expect("a discovered ffmpeg vod cannot use stopped kownip from starting");
    assert!(
        app.engine.capabilities().await.transcode.is_none(),
        "transcoding stayed on with an unusable ffmpeg"
    );
    app.close().await.expect("close");
}

/// The same for an ffmpeg that exists but is not one vod can run (a stand-in
/// for a build missing a decoder or a filter): moss starts, transcoding is
/// off, and a remux is still playable.
#[cfg(unix)]
#[tokio::test]
async fn new_falls_back_to_remux_when_discovered_ffmpeg_is_unusable() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().expect("temp dir");
    let fake = dir.path().join("ffmpeg");
    std::fs::write(&fake, "#!/bin/sh\necho 'not a real ffmpeg' >&2\nexit 1\n").expect("write");
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).expect("chmod");

    let data_dir = dir.path().join("data");
    let mut cfg = test_config(&data_dir);
    cfg.db_dsn = data_dir.join("moss.db").to_string_lossy().into_owned();
    cfg.ffmpeg_explicit = false;
    cfg.ffmpeg_path = fake.to_string_lossy().into_owned();
    let app = App::new(cfg, Deps::default())
        .await
        .expect("a discovered ffmpeg vod cannot use stopped kownip from starting");
    assert!(
        app.engine.capabilities().await.transcode.is_none(),
        "transcoding stayed on with an unusable ffmpeg"
    );

    let remux = Target {
        protocol: moss_vodengine::PROTOCOL_HLS.to_string(),
        packager: moss_vodengine::PACKAGER_MPEGTS.to_string(),
        ..Target::default()
    };
    let verdict = app
        .engine
        .can_serve(&probe_info("avc_aac.mp4"), &remux)
        .await
        .expect("can_serve");
    assert!(
        verdict.ok && verdict.mode == moss_vodengine::MODE_REMUX,
        "remux verdict {verdict:?}, want OK in remux mode"
    );
    app.close().await.expect("close");
}

/// The same unusable ffmpeg, named by the admin, still stops the start: only
/// a guess moss made on its own is softened.
#[cfg(unix)]
#[tokio::test]
async fn new_fails_when_named_ffmpeg_is_unusable() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().expect("temp dir");
    let fake = dir.path().join("ffmpeg");
    std::fs::write(&fake, "#!/bin/sh\nexit 1\n").expect("write");
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).expect("chmod");

    let data_dir = dir.path().join("data");
    let mut cfg = test_config(&data_dir);
    cfg.db_dsn = data_dir.join("moss.db").to_string_lossy().into_owned();
    cfg.ffmpeg_explicit = true;
    cfg.ffmpeg_path = fake.to_string_lossy().into_owned();
    assert!(
        App::new(cfg, Deps::default()).await.is_err(),
        "New accepted an unusable ffmpeg the admin named"
    );
}

/// `TestNewBuildsAndClosesTheRealEngine`.
#[tokio::test]
async fn new_builds_and_closes_the_real_engine() {
    let Some((app, _library, _path, _base)) = real_app("avc_aac.mp4").await else {
        skip("new_builds_and_closes_the_real_engine");
        return;
    };
    assert!(app.owns_engine, "the app does not own the engine it built");
    assert!(
        !app.engine.capabilities().await.entries.is_empty(),
        "the real engine advertises no capabilities"
    );
    app.close().await.expect("close");
}

/// The canned MediaInfo fixture the stub tests use.
fn probe_info(id: &str) -> moss_vodengine::MediaInfo {
    let dir = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/testdata/probe"));
    let probes = stub::load_probe_dir(dir).expect("probe fixtures");
    probes
        .get(id)
        .unwrap_or_else(|| panic!("no probe fixture {id:?}"))
        .clone()
}

/// `TestTranscodeContract`: the stub and the real engine answer the same.
#[tokio::test]
async fn transcode_contract() {
    let info = probe_info("avc_aac.mp4");
    check_transcode_contract(
        &(Arc::new(stub::new(BTreeMap::new()).build()) as Arc<dyn moss_vodengine::Engine>),
        &info,
    )
    .await;

    let ffmpeg = which("ffmpeg");
    let Some(ffmpeg) = ffmpeg else {
        eprintln!("skipping the real transcode contract: ffmpeg is not installed");
        return;
    };
    let dir = tempfile::tempdir().expect("temp dir");
    let data_dir = dir.path().join("data");
    let mut cfg = test_config(&data_dir);
    cfg.db_dsn = data_dir.join("moss.db").to_string_lossy().into_owned();
    cfg.ffmpeg_path = ffmpeg;
    cfg.transcode_work_dir = dir.path().join("transcode").to_string_lossy().into_owned();
    cfg.transcode_max_concurrent = 2;
    let Ok(app) = App::new(cfg, Deps::default()).await else {
        eprintln!("skipping the real transcode contract: ffmpeg cannot run vod transcoding");
        return;
    };
    check_transcode_contract(&app.engine, &info).await;
    app.close().await.expect("close");
}

async fn check_transcode_contract(
    engine: &Arc<dyn moss_vodengine::Engine>,
    info: &moss_vodengine::MediaInfo,
) {
    let caps = engine.capabilities().await;
    let transcode = caps
        .transcode
        .as_ref()
        .expect("Capabilities().Transcode is nil");
    assert!(
        !transcode.targets.is_empty(),
        "Capabilities().Transcode advertises no targets"
    );
    assert!(
        transcode.video_codecs.iter().any(|codec| codec == "h264"),
        "VideoCodecs {:?}, want h264",
        transcode.video_codecs
    );
    assert!(
        caps.entries
            .iter()
            .any(|entry| entry.mode == moss_vodengine::MODE_TRANSCODE),
        "Capabilities().Entries has no transcode rows"
    );

    let video = first_track_number(info, moss_vodengine::TRACK_VIDEO);
    let audio = first_track_number(info, moss_vodengine::TRACK_AUDIO);
    for advertised in &transcode.targets {
        let mut target = advertised.clone();
        target.video = video;
        target.audio = audio;
        target.transcode = Some(moss_vodengine::TranscodeSpec {
            video_codec: "h264".to_string(),
            max_height: 720,
            ..moss_vodengine::TranscodeSpec::default()
        });

        let verdict = match engine.can_serve(info, &target).await {
            Ok(verdict) => verdict,
            Err(e) => panic!("{}/{}: CanServe: {e}", target.protocol, target.packager),
        };
        assert!(
            verdict.ok && verdict.mode == moss_vodengine::MODE_TRANSCODE,
            "{}/{}: verdict {verdict:?}, want OK in transcode mode",
            target.protocol,
            target.packager
        );
        assert!(
            verdict
                .tracks
                .iter()
                .any(|track| track.served && track.mode == moss_vodengine::MODE_TRANSCODE),
            "{}/{}: no track verdict is a transcode",
            target.protocol,
            target.packager
        );

        let id = info.id.as_str().unwrap_or_default();
        let location = match engine.location(id, &target).await {
            Ok(location) => location,
            Err(e) => panic!("{}/{}: Location: {e}", target.protocol, target.packager),
        };
        assert!(
            location.contains("-q") && location.ends_with(".m3u8"),
            "{}/{}: Location = {location:?}, want an HLS path with a -q token",
            target.protocol,
            target.packager
        );
    }
}

fn first_track_number(info: &moss_vodengine::MediaInfo, kind: &str) -> i64 {
    info.tracks
        .iter()
        .find(|track| track.track_type == kind)
        .map(|track| track.number)
        .unwrap_or(0)
}

/// Finds a binary on PATH, as `exec.LookPath` did.
fn which(name: &str) -> Option<String> {
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate.to_string_lossy().into_owned());
        }
    }
    None
}
