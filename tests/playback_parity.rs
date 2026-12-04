//! The playback parity check: the same corpus files, started through the
//! playback endpoint and served through `/video/` by the Go oracle and by the
//! Rust port, must answer the same status, content type and body bytes.
//!
//! The Go answers live in `tests/fixtures/playback_go.json`, produced by
//! `go-final:parity/gotools/playbackdump` from the Go server (see
//! `scripts/playback-parity.md`). Only statuses, content types and hashes are
//! recorded: ids, tokens and timestamps never are.
//!
//! Run with `KOWNIP_TEST_CORPUS` pointing at the vod corpus's `files` directory;
//! without it the test says so and passes.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use moss::catalog::Store;
use moss::platform::db;
use moss::platform::tasks::{self, Options, Scheduler};
use moss::playback::admission;
use moss::playback::mediabytes;
use moss::playback::progress::{self, items::CatalogItems, ResumeLookup, Thresholds};
use moss::playback::selection::{Defaults, DefaultsHolder};
use moss::playback::sessions::Registry;
use moss::playback::signedlink;
use moss::playback::start::{self, StoredPreferences};
use moss::scan::{job_result, register, Scanner};
use moss::server::playback::StartSessions;
use moss::server::video::VideoMount;
use moss::storage::local;
use moss::vodengine;

const CORPUS_ENV: &str = "KOWNIP_TEST_CORPUS";

/// The two corpus files the Go dump used, and the names they were copied to.
const FILES: [(&str, &str); 2] = [
    ("avc_aac.mkv", "Example Movie.mkv"),
    ("avc_aac_subs.mkv", "Subtitle Movie.mkv"),
];
const MAIN_TITLE: &str = "Example Movie";
const SUBS_TITLE: &str = "Subtitle Movie";

const PROFILE_HLS_FMP4: &str =
    r#"{"protocols":["hls"],"packagers":["fmp4"],"video_codecs":["h264"],"audio_codecs":["aac"]}"#;
const PROFILE_HLS_MPEGTS: &str = r#"{"protocols":["hls"],"packagers":["mpegts"],"video_codecs":["h264"],"audio_codecs":["aac"]}"#;
const PROFILE_DASH_FMP4: &str =
    r#"{"protocols":["dash"],"packagers":["fmp4"],"video_codecs":["h264"],"audio_codecs":["aac"]}"#;

#[derive(Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
struct Step {
    role: String,
    status: u16,
    content_type: String,
    sha256: String,
}

#[derive(Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
struct PlaybackCase {
    name: String,
    requests: Vec<Step>,
}

#[derive(Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
struct Fixture {
    note: String,
    cases: Vec<PlaybackCase>,
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn playback_answers_match_go() {
    let corpus = match std::env::var(CORPUS_ENV) {
        Ok(value) if !value.is_empty() => std::path::PathBuf::from(value),
        _ => {
            eprintln!("{CORPUS_ENV} is not set: skipping the Go-vs-Rust /video/ comparison");
            return;
        }
    };

    let work = tempfile::tempdir().expect("temp dir");
    let library_dir = work.path().join("lib");
    let data_dir = work.path().join("data");
    std::fs::create_dir_all(&library_dir).expect("library dir");
    std::fs::create_dir_all(&data_dir).expect("data dir");
    for (from, to) in FILES {
        let source = corpus.join(from);
        std::fs::copy(&source, library_dir.join(to))
            .unwrap_or_else(|e| panic!("copy {}: {e}", source.display()));
    }

    // --- the catalog and the real vod engine ------------------------------
    let dsn = data_dir.join("moss.db").to_string_lossy().into_owned();
    let database = db::open_sqlite(&dsn).await.expect("open database");
    database.migrate().await.expect("migrate");
    let store = Arc::new(Store::new(database.clone()));
    let mut library = moss::catalog::Library {
        name: "Films".to_string(),
        kind: moss::catalog::KIND_MOVIES.to_string(),
        storage_type: "local".to_string(),
        root_path: library_dir.to_string_lossy().into_owned(),
        ..moss::catalog::Library::default()
    };
    store.create_library(&mut library).await.expect("library");

    let locator: Arc<dyn local::Locator> =
        Arc::new(local::DbLocator::new("sqlite", &dsn).expect("locator"));
    let source: Arc<dyn vodengine::Source> = Arc::new(local::new(locator));
    // The activity recorder is the engine's hook, as the app composition wires
    // it: every /video/ request vod serves must reach it.
    let activity =
        moss::playback::activity::new(None, moss::playback::activity::Options::default());
    let adapter = Arc::new(
        vodengine::adapter::open_engine(vodengine::adapter::EngineOptions {
            source,
            hooks: activity.hooks(),
            segment_duration_ms: 4000,
            transcode: moss::vodengine::TranscodeOptions::default(),
            ..Default::default()
        })
        .expect("vod engine"),
    );

    let scanner = Arc::new(Scanner::new(
        Arc::clone(&store),
        Arc::clone(&adapter) as Arc<dyn vodengine::Engine>,
        moss::platform::background::Background::new(),
    ));
    let scheduler = Arc::new(Scheduler::new(
        Arc::new(tasks::Store::new(database.clone())),
        Options::default(),
    ));
    register(&scheduler, &scanner).expect("register");
    let starter = moss::scan::Starter::new(Arc::clone(&scheduler), Arc::clone(&store));
    let cancel = tokio_util::sync::CancellationToken::new();
    {
        let scheduler = Arc::clone(&scheduler);
        let cancel = cancel.clone();
        tokio::spawn(async move {
            let _ = scheduler.run(cancel).await;
        });
    }
    let (job, _) = starter.start(&library.id, "").await.expect("start scan");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    let finished = loop {
        let job = scheduler.store().get_job(&job.id).await.expect("job");
        if !job.state.active() {
            break job;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "scan job still {:?}",
            job.state
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    };
    assert_eq!(
        finished.state,
        tasks::JobState::Completed,
        "scan job: {}",
        finished.error
    );
    let result = job_result(scheduler.store(), &finished)
        .await
        .expect("result");
    assert_eq!(result.added, 2, "{result:?}");

    let mut by_title = BTreeMap::new();
    for movie in store.list_movies(&library.id).await.expect("movies") {
        by_title.insert(movie.title.clone(), movie.id.clone());
    }
    let main_id = by_title
        .get(MAIN_TITLE)
        .unwrap_or_else(|| panic!("no movie {MAIN_TITLE:?}: {by_title:?}"))
        .clone();
    let subs_id = by_title
        .get(SUBS_TITLE)
        .unwrap_or_else(|| panic!("no movie {SUBS_TITLE:?}: {by_title:?}"))
        .clone();

    // --- the playback stack, as the app composition mounts it --------------
    let signer = Arc::new(
        signedlink::Signer::new(&moss::platform::secrets::Secret::new(
            "playback-parity-signing-key",
        ))
        .expect("signer"),
    );
    let sessions = Arc::new(Registry::new(
        moss::platform::config::DEFAULT_SESSION_IDLE,
        moss::platform::config::DEFAULT_SESSION_DROP,
    ));
    let thresholds = Thresholds::new(0, progress::DEFAULT_RESUME_MAX_PERCENT);
    let progress_store = Arc::new(progress::Store::new(database.clone(), None));
    let progress_handler = Arc::new(
        progress::http::Handler::new(
            Arc::clone(&progress_store),
            Arc::new(CatalogItems::new(Arc::clone(&store))),
        )
        .with_thresholds(Some(Arc::clone(&thresholds))),
    );
    let playback_start = Arc::new(
        start::Handler::new(
            Arc::clone(&store) as Arc<dyn start::Items>,
            Arc::clone(&adapter) as Arc<dyn start::Engine>,
            Arc::clone(&signer) as Arc<dyn start::Signer>,
            moss::platform::config::DEFAULT_PLAYBACK_LINK_TTL,
        )
        .with_progress(Arc::new(
            ResumeLookup::new(Arc::clone(&progress_store)).with_thresholds(Some(thresholds)),
        ))
        .with_defaults(Arc::new(DefaultsHolder::new(Defaults::default())))
        .with_user_preferences(Arc::new(StoredPreferences::new(Arc::new(
            moss::accounts::preferences::Store::new(database.clone(), None),
        ))))
        .with_admission(Arc::new(admission::Limiter::new(
            0,
            0,
            moss::platform::config::DEFAULT_PLAYBACK_LINK_TTL,
        )))
        .with_sessions(Arc::new(StartSessions::new(Arc::clone(&sessions)))),
    );
    let media_bytes = mediabytes::Counter::new(None);
    let video = Arc::new(VideoMount::new(
        Arc::clone(&signer),
        Arc::clone(&adapter) as Arc<dyn vodengine::Engine>,
        media_bytes,
        Some(Arc::clone(&sessions)),
    ));

    let mut mux = moss::platform::api::Mux::new();
    playback_start.routes(&mut mux);
    progress_handler.routes(&mut mux);
    video.routes(&mut mux);
    // The server's auth middleware puts the signed-in user in the request; the
    // parity check stands in for it, so the start endpoint answers.
    let app = mux.router().layer(axum::middleware::from_fn(
        |mut request: axum::extract::Request, next: axum::middleware::Next| async move {
            moss::platform::identity::with_user(
                request.extensions_mut(),
                moss::platform::identity::User {
                    id: "local".to_string(),
                    ..moss::platform::identity::User::default()
                },
            );
            next.run(request).await
        },
    ));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let address = listener.local_addr().expect("address");
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let base = format!("http://{address}");

    // --- the same cases the Go dump recorded ------------------------------
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("client");
    let cases: [(&str, &str, &str, bool); 4] = [
        ("hls-fmp4", &main_id, PROFILE_HLS_FMP4, false),
        // The corpus's fMP4 half; the mpegts profile below is its own case.
        ("hls-mpegts", &main_id, PROFILE_HLS_MPEGTS, false),
        ("dash-fmp4", &main_id, PROFILE_DASH_FMP4, false),
        ("subtitle", &subs_id, PROFILE_HLS_FMP4, true),
    ];
    let mut got = Fixture {
        note: "Rust".to_string(),
        cases: Vec::new(),
    };
    for (name, movie_id, profile, want_subtitle) in cases {
        let body = format!(
            r#"{{"profile":{profile},"preferences":{{"subtitle_mode":"{}","subtitle_languages":["eng"]}}}}"#,
            if want_subtitle { "on" } else { "off" }
        );
        let started = start_playback(&client, &base, movie_id, &body).await;
        let steps = follow(&client, &base, &started, want_subtitle).await;
        got.cases.push(PlaybackCase {
            name: name.to_string(),
            requests: steps,
        });
    }
    if let Ok(path) = std::env::var("KOWNIP_PLAYBACK_DUMP") {
        std::fs::write(&path, serde_json::to_string_pretty(&got).expect("dump"))
            .expect("write dump");
    }

    let want: Fixture =
        serde_json::from_str(include_str!("fixtures/playback_go.json")).expect("Go fixture");
    if got.cases != want.cases {
        panic!(
            "/video/ answers differ from Go:\nRust: {}\nGo:   {}",
            serde_json::to_string_pretty(&got.cases).unwrap_or_default(),
            serde_json::to_string_pretty(&want.cases).unwrap_or_default()
        );
    }

    // The hooks fired through the mount: one request event per artifact vod
    // served (four cases, 4+3+3+5 requests).
    let closed = Arc::clone(&activity);
    closed.close().await;
    let (events, _) = activity.snapshot(64);
    assert!(
        events.len() >= 15,
        "the activity hook saw {} events, want one per served artifact",
        events.len()
    );
    assert!(
        events.iter().any(|event| event.event_type == "request"
            && event.kind == "segment"
            && event.status == 200),
        "no successful segment request reached the activity hook: {events:?}"
    );

    cancel.cancel();
    let _ = scheduler.close().await;
    server.abort();
}

#[derive(Debug, Default, Deserialize)]
struct Started {
    url: String,
    protocol: String,
    #[serde(default)]
    subtitle: Option<StartedSubtitle>,
}

#[derive(Debug, Default, Deserialize)]
struct StartedSubtitle {
    url: String,
}

async fn start_playback(
    client: &reqwest::Client,
    base: &str,
    movie_id: &str,
    body: &str,
) -> Started {
    let response = client
        .post(format!("{base}/api/v1/items/{movie_id}/playback"))
        .header("content-type", "application/json")
        .body(body.to_string())
        .send()
        .await
        .expect("playback");
    let status = response.status().as_u16();
    let raw = response.bytes().await.expect("body");
    assert_eq!(
        status,
        200,
        "playback = {status}: {}",
        String::from_utf8_lossy(&raw)
    );
    serde_json::from_slice(&raw).expect("start response")
}

async fn fetch(client: &reqwest::Client, base: &str, target: &str) -> (Step, Vec<u8>) {
    let response = client
        .get(format!("{base}{target}"))
        .send()
        .await
        .unwrap_or_else(|e| panic!("GET {target}: {e}"));
    let status = response.status().as_u16();
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let body = response.bytes().await.expect("body").to_vec();
    let sum = {
        use sha2::{Digest as _, Sha256};
        hex::encode(Sha256::digest(&body))
    };
    (
        Step {
            role: role_of(target).to_string(),
            status,
            content_type,
            sha256: sum,
        },
        body,
    )
}

/// Names the artifact a URL asks for, without the ids.
fn role_of(target: &str) -> &'static str {
    let name = target.rsplit('/').next().unwrap_or(target);
    if name.ends_with(".m3u8") {
        if name.contains("master") {
            return "master";
        }
        return "media";
    }
    if name.ends_with(".mpd") {
        return "manifest";
    }
    if name.ends_with(".sup") || name.ends_with(".ass") || name.ends_with(".vtt") {
        return "subtitle";
    }
    if name.contains("init") {
        return "init";
    }
    "segment"
}

/// Resolves `reference` against the directory of `from`.
fn resolve(from: &str, reference: &str) -> String {
    if reference.starts_with("http://") || reference.starts_with("https://") {
        return reference.to_string();
    }
    let directory = match from.rfind('/') {
        Some(index) => &from[..index],
        None => "",
    };
    format!("{directory}/{reference}")
}

/// Fetches the master (or manifest), the media playlist, the init, one segment
/// and, when asked, the subtitle document.
async fn follow(
    client: &reqwest::Client,
    base: &str,
    started: &Started,
    want_subtitle: bool,
) -> Vec<Step> {
    let mut steps = Vec::new();
    let (master, master_body) = fetch(client, base, &started.url).await;
    steps.push(master);
    let mut text = String::from_utf8_lossy(&master_body).into_owned();
    let mut list_url = started.url.clone();

    match started.protocol.as_str() {
        "hls" => {
            if let Some(media) = hls_media(&text) {
                let media_url = resolve(&started.url, &media);
                let (step, body) = fetch(client, base, &media_url).await;
                steps.push(step);
                text = String::from_utf8_lossy(&body).into_owned();
                list_url = media_url;
            }
            if let Some(init) = hls_init(&text) {
                let (step, _) = fetch(client, base, &resolve(&list_url, &init)).await;
                steps.push(step);
            }
            if let Some(segment) = hls_segment(&text) {
                let (step, _) = fetch(client, base, &resolve(&list_url, &segment)).await;
                steps.push(step);
            }
        }
        "dash" => {
            let (init, segment) = dash_artifacts(&text);
            if let Some(init) = init {
                let (step, _) = fetch(client, base, &resolve(&started.url, &init)).await;
                steps.push(step);
            }
            if let Some(segment) = segment {
                let (step, _) = fetch(client, base, &resolve(&started.url, &segment)).await;
                steps.push(step);
            }
        }
        other => panic!("unknown protocol {other:?}"),
    }

    if want_subtitle {
        let subtitle = started
            .subtitle
            .as_ref()
            .unwrap_or_else(|| panic!("no subtitle document in the start answer"));
        let (step, _) = fetch(client, base, &subtitle.url).await;
        steps.push(step);
    }
    steps
}

/// The first media playlist a master names.
fn hls_media(text: &str) -> Option<String> {
    let mut seen = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with("#EXT-X-STREAM-INF") {
            seen = true;
            continue;
        }
        if seen && !line.is_empty() && !line.starts_with('#') {
            return Some(line.to_string());
        }
    }
    None
}

/// The init segment a media playlist names.
fn hls_init(text: &str) -> Option<String> {
    let marker = "#EXT-X-MAP:URI=\"";
    let start = text.find(marker)? + marker.len();
    let rest = &text[start..];
    let end = rest.find('"')?;
    Some(rest[..end].to_string())
}

/// The first segment a media playlist lists.
fn hls_segment(text: &str) -> Option<String> {
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        return Some(line.to_string());
    }
    None
}

/// The init and first segment a DASH manifest names.
fn dash_artifacts(text: &str) -> (Option<String>, Option<String>) {
    let Some(representation) = text.find("<Representation") else {
        return (None, None);
    };
    let rest = &text[representation..];
    let attributes = match rest.find('>') {
        Some(end) => &rest[..end],
        None => rest,
    };
    let id = attribute(attributes, "id").unwrap_or_default();
    let bandwidth = attribute(attributes, "bandwidth").unwrap_or_default();
    let number = attribute(text, "startNumber").unwrap_or_else(|| "1".to_string());
    let time = first_timeline_time(text).unwrap_or_else(|| "0".to_string());

    let expand = |template: &str| {
        template
            .replace("$RepresentationID$", &id)
            .replace("$Bandwidth$", &bandwidth)
            .replace("$Number$", &number)
            .replace("$Time$", &time)
    };
    (
        attribute(text, "initialization").map(|value| expand(&value)),
        attribute(text, "media").map(|value| expand(&value)),
    )
}

/// The first attribute `name="value"` anywhere in `text`.
fn attribute(text: &str, name: &str) -> Option<String> {
    let needle = format!("{name}=\"");
    let start = text.find(&needle)? + needle.len();
    let rest = &text[start..];
    let end = rest.find('"')?;
    Some(rest[..end].to_string())
}

/// The first `t="…"` of a SegmentTimeline.
fn first_timeline_time(text: &str) -> Option<String> {
    let needle = "<S ";
    let start = text.find(needle)?;
    attribute(&text[start..], "t")
}
