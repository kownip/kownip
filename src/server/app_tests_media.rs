//! Real media through the whole app with the real vod engine: a scan writes the
//! rows, a playback start and its links play them.
//!
//! The two files are 4 s of a test picture, made with ffmpeg (`testsrc2` and
//! `sine`): `subtitles.mkv` (H.264, AAC, three subtitle tracks) and
//! `two-audio.mp4` (H.264, two AAC tracks).

use http::{header, Method, Request};
use http_body_util::BodyExt as _;
use serde_json::{json, Value};
use tower::ServiceExt as _;

use super::app_tests::{new_env_from, str_at, Env};
use crate::app::Deps;
use crate::vodengine::VodRequest;

const FILES: [(&str, &[u8]); 2] = [
    (
        "Subtitled Movie (2021).mkv",
        include_bytes!("../../tests/fixtures/media/subtitles.mkv"),
    ),
    (
        "Two Audio (2018).mp4",
        include_bytes!("../../tests/fixtures/media/two-audio.mp4"),
    ),
];

/// An app with the real engine and a scanned library with [`FILES`].
pub(super) async fn scanned() -> (Env, String) {
    let env = new_env_from(Deps::default(), |_| {}).await;
    let (library, root) = env.new_library(&[]).await;
    for (name, bytes) in FILES {
        std::fs::write(std::path::Path::new(&root).join(name), bytes).expect("write");
    }
    let path = format!("/api/v1/libraries/{library}/scan");
    let (status, job, _) = env.call(Method::POST, &path, None).await;
    assert_eq!(status, 202, "{job}");
    let job = format!("/api/v1/jobs/{}", str_at(&job, &["id"]));
    let job = env.wait_state(&job, "completed").await;
    assert_eq!(job["result"]["found"], 2, "{job}");
    assert_eq!(job["result"]["added"], 2, "{job}");
    assert_eq!(job["result"]["failed_total"], 0, "{job}");
    (env, library)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_scan_stores_what_the_files_hold() {
    let (env, library) = scanned().await;
    let store = &env.app.store;
    let mut movies = store.list_movies(&library).await.expect("movies");
    movies.sort_by(|a, b| a.title.cmp(&b.title));
    let got: Vec<_> = movies
        .iter()
        .map(|m| (m.title.as_str(), m.sort_title.as_str(), m.year))
        .collect();
    assert_eq!(
        got,
        [
            ("Subtitled Movie", "subtitled movie", 2021),
            ("Two Audio", "two audio", 2018)
        ]
    );

    let db = &env.app.db;
    let row = db
        .query("SELECT storage_type, scan_interval_s, auto_metadata FROM libraries WHERE id = ?")
        .bind(library.clone())
        .fetch_one(db)
        .await
        .expect("library");
    let defaults = (
        row.get::<String>("storage_type").expect("storage_type"),
        row.get::<i64>("scan_interval_s").expect("scan_interval_s"),
        row.get::<i64>("auto_metadata").expect("auto_metadata"),
    );
    assert_eq!(defaults, ("local".to_string(), 0, 1));
    // A film that no provider matched has nothing but its name.
    let empty = "original_title, original_language, release_date, status, overview, tagline, \
        homepage, content_rating, ratings, genres, keywords, production_companies, \
        production_countries, spoken_languages, collection_name, locked_fields, runtime_s";
    for movie in &movies {
        let sql = format!("SELECT match_status, adult, {empty} FROM movies WHERE id = ?");
        let row = db.query(&sql).bind(movie.id.clone()).fetch_one(db).await;
        let row = row.expect("movie");
        assert_eq!(
            row.get::<String>("match_status").expect("status"),
            "unmatched"
        );
        assert_eq!(row.get::<i64>("adult").expect("adult"), 0);
        for column in empty.split(", ") {
            let value = row.get::<Option<String>>(column.trim());
            assert!(matches!(value, Ok(None)), "{column}: {value:?}");
        }
    }

    let files = store.list_video_files(&library).await.expect("files");
    assert_eq!(files.len(), 2);
    for (name, bytes) in FILES {
        let file = files.iter().find(|f| f.rel_path == name).expect(name);
        let mkv = name.ends_with(".mkv");
        let owner = &movies[usize::from(!mkv)];
        assert_eq!(
            (file.owner_kind.as_str(), &file.owner_id),
            ("movie", &owner.id)
        );
        assert_eq!(file.size, bytes.len() as i64, "{name}");
        assert_eq!(file.container, if mkv { "matroska" } else { "mp4" });
        assert!(
            (3900..4200).contains(&file.duration_ms),
            "{}",
            file.duration_ms
        );
        assert!(file.edition.is_empty() && !file.removed() && !file.probed_at.is_zero());
        assert!(!file.media_info.is_empty());

        let mut tracks: Vec<String> = store
            .list_tracks(&file.id)
            .await
            .expect("tracks")
            .iter()
            .map(|t| {
                format!(
                    "{} {} {} {} {:?} default={} forced={} {}ch {}x{} {:?}",
                    t.r#type,
                    t.number,
                    t.codec,
                    t.language,
                    t.title,
                    t.default,
                    t.forced,
                    t.channels,
                    t.width,
                    t.height,
                    t.hdr_format
                )
            })
            .collect();
        tracks.sort();
        let want: &[&str] = if mkv {
            &[
                r#"audio 1 aac und "" default=false forced=false 1ch 0x0 """#,
                r#"subtitle 1 subrip eng "" default=true forced=false 0ch 0x0 """#,
                r#"subtitle 2 subrip jpn "" default=false forced=true 0ch 0x0 """#,
                r#"subtitle 3 ass eng "SDH" default=false forced=false 0ch 0x0 """#,
                r#"video 1 h264 und "" default=false forced=false 0ch 64x36 """#,
            ]
        } else {
            &[
                r#"audio 1 aac eng "" default=true forced=false 1ch 0x0 """#,
                r#"audio 2 aac deu "" default=false forced=false 1ch 0x0 """#,
                r#"video 1 h264 und "" default=true forced=false 0ch 64x36 """#,
            ]
        };
        assert_eq!(tracks, want, "{name}");
    }
}

/// GETs a signed link and returns the content type and the body. The body is
/// what the engine answers for the path.
async fn fetch(env: &Env, url: &str) -> (String, Vec<u8>) {
    let request = Request::get(url).body(axum::body::Body::empty());
    let answer = env.router().oneshot(request.expect("request")).await;
    let (head, body) = answer.expect("answer").into_parts();
    let body = body.collect().await.expect("body").to_bytes().to_vec();
    assert_eq!(
        head.status,
        200,
        "{url}: {}",
        String::from_utf8_lossy(&body)
    );
    let path = url.splitn(4, '/').nth(3).expect("path").to_string();
    let engine = env.app.engine.serve(VodRequest {
        method: "GET".to_string(),
        path,
        ..VodRequest::default()
    });
    assert!(engine.await.body == body, "{url}: not the engine's bytes");
    let content_type = head.headers[header::CONTENT_TYPE].to_str().expect("text");
    (content_type.to_string(), body)
}

/// The URL that `reference` in the document at `from` means.
fn join(from: &str, reference: &str) -> String {
    let dir = from.rsplit_once('/').expect("a path").0;
    format!("{dir}/{reference}")
}

/// The text after `start` and before the next `end`.
fn between(text: &str, start: &str, end: &str) -> String {
    let rest = text.split_once(start);
    let (_, rest) = rest.unwrap_or_else(|| panic!("no {start} in {text}"));
    rest.split(end).next().unwrap_or_default().to_string()
}

fn first_uri(playlist: &str) -> &str {
    let mut lines = playlist.lines();
    lines
        .find(|l| !l.is_empty() && !l.starts_with('#'))
        .unwrap_or_else(|| panic!("no URI in {playlist}"))
}

fn text(body: Vec<u8>) -> String {
    String::from_utf8(body).expect("text")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_scanned_file_plays_through_its_links() {
    const PLAYLIST: &str = "application/vnd.apple.mpegurl";
    let (env, library) = scanned().await;
    let movies = env.app.store.list_movies(&library).await.expect("movies");
    let movie = movies.iter().find(|m| m.year == 2021).expect("movie");
    let start = async |protocol: &str, packager: &str, subtitles: &str| -> Value {
        let body = json!({
            "profile": {"protocols": [protocol], "packagers": [packager],
                        "video_codecs": ["h264"], "audio_codecs": ["aac"]},
            "preferences": {"subtitle_mode": subtitles, "subtitle_languages": ["eng"]},
        });
        let path = format!("/api/v1/items/{}/playback", movie.id);
        let (status, started, _) = env.call(Method::POST, &path, Some(body)).await;
        assert_eq!(status, 200, "{started}");
        started
    };

    for (packager, segment_type) in [("fmp4", "video/mp4"), ("mpegts", "video/MP2T")] {
        let started = start("hls", packager, "off").await;
        let master = str_at(&started, &["url"]);
        let (kind, body) = fetch(&env, master).await;
        assert_eq!(kind, PLAYLIST);
        let media = join(master, first_uri(&text(body)));
        let (kind, body) = fetch(&env, &media).await;
        assert_eq!(kind, PLAYLIST);
        let playlist = text(body);
        if packager == "fmp4" {
            let init = between(&playlist, "#EXT-X-MAP:URI=\"", "\"");
            let (kind, init) = fetch(&env, &join(&media, &init)).await;
            assert_eq!((kind.as_str(), &init[4..8]), ("video/mp4", &b"ftyp"[..]));
        }
        let (kind, segment) = fetch(&env, &join(&media, first_uri(&playlist))).await;
        assert_eq!(kind, segment_type);
        assert!(segment.len() > 188, "{packager}");
    }

    let started = start("dash", "fmp4", "off").await;
    let manifest = str_at(&started, &["url"]);
    let (kind, body) = fetch(&env, manifest).await;
    assert_eq!(kind, "application/dash+xml");
    let mpd = text(body);
    let representation = between(&mpd, "<Representation", ">");
    let id = between(&representation, " id=\"", "\"");
    let number = between(&mpd, "startNumber=\"", "\"");
    for name in ["initialization", "media"] {
        let template = between(&mpd, &format!("{name}=\""), "\"");
        let path = template
            .replace("$RepresentationID$", &id)
            .replace("$Number$", &number);
        let (kind, body) = fetch(&env, &join(manifest, &path)).await;
        assert_eq!(kind, "video/mp4", "{path}");
        assert!(!body.is_empty(), "{path}");
    }

    // A text track is served in segments.
    let started = start("hls", "fmp4", "on").await;
    let subtitle = &started["subtitle"];
    assert_eq!(subtitle["format"], "vtt", "{subtitle}");
    let (kind, _) = fetch(&env, str_at(subtitle, &["segments", "playlist_url"])).await;
    assert_eq!(kind, PLAYLIST);
    let index = subtitle["segments"]["first_index"].to_string();
    let cues = str_at(subtitle, &["segments", "segment_url"]).replace("{index}", &index);
    let (kind, cues) = fetch(&env, &cues).await;
    assert_eq!(kind, "text/vtt");
    assert!(text(cues).contains("Hello there."));

    // The administrator sees what was played.
    let (events, _) = env.app.activity.snapshot(64);
    let segment = |e: &crate::playback::activity::Event| {
        e.event_type == "request" && e.kind == "segment" && e.status == 200
    };
    assert!(events.iter().any(segment), "{events:?}");
}
