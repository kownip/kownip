//! Playback: start, the signed links, progress, warm-up and downloads.

use serde_json::{json, Value};

use super::world::World;
use super::{delete, get, post, put, Gate, Report, Req};

pub(super) fn profile() -> Value {
    json!({"protocols": ["hls"], "packagers": ["fmp4", "mpegts"],
           "video_codecs": ["h264"], "audio_codecs": ["aac", "eac3"],
           "subtitle_formats": ["vtt"], "max_width": 3840, "max_height": 2160})
}

/// The request for a signed link `/video/<token>/<path>`.
pub(super) fn link(url: &str) -> Req {
    let rest = url
        .strip_prefix("/video/")
        .unwrap_or_else(|| panic!("link {url}"));
    let (token, path) = rest.split_once('/').expect("token and path");
    get("/video/{token}/{path}")
        .anon()
        .p("token", token)
        .p("path", path)
}

async fn started(g: &Gate, item: &str, body: Value, status: u16) -> super::Answer {
    g.send(
        post("/api/v1/items/{id}/playback").p("id", item).json(body),
        status,
    )
    .await
}

pub(super) async fn run() -> Report {
    let w = World::build().await;
    let g = &w.g;
    let start = started(
        g,
        &w.batman,
        json!({"profile": profile(), "file_id": w.batman_file, "client_name": "gate",
               "client_version": "1.2.3",
               "preferences": {"audio_languages": ["ger"], "subtitle_languages": ["eng"], "subtitle_mode": "on"}}),
        200,
    )
    .await;
    let url = start.s("url");
    g.send(link(&url), 200).await;
    started(
        g,
        &w.episode,
        json!({"profile": profile(), "quality": "original"}),
        200,
    )
    .await;
    started(
        g,
        &w.batman,
        json!({"profile": profile(), "client_version": "v".repeat(65)}),
        400,
    )
    .await;
    session_calls(&w).await;
    // Burning in needs ffmpeg.
    started(
        g,
        &w.episode,
        json!({"profile": profile(), "burn_subtitle": 2}),
        422,
    )
    .await;
    started(g, &w.batman, json!({"profile": {"protocols": []}}), 400).await;
    started(
        g,
        &w.batman,
        json!({"profile": profile(), "burn_subtitle": 9}),
        400,
    )
    .await;

    g.send(get("/api/v1/items/{id}/segments").p("id", &w.batman), 200)
        .await;
    let put_progress = |item: &str, item_file: &str, position: i64, watched: bool| {
        put("/api/v1/items/{id}/progress").p("id", item).json(
            json!({"position_ms": position, "duration_ms": 600_000, "watched": watched,
                   "file_id": item_file, "player": {"id": "gate-player", "seq": 1}}),
        )
    };
    g.send(put_progress(&w.batman, &w.batman_file, 120_000, false), 200)
        .await;
    g.send(get("/api/v1/items/{id}/progress").p("id", &w.batman), 200)
        .await;
    g.send(
        put_progress(&w.episode, &w.episode_file, 600_000, true),
        200,
    )
    .await;
    // The dashboard's recently watched names both: a film part-way, an episode finished.
    let dash = g
        .send(get("/api/v1/admin/dashboard").q("watching=5"), 200)
        .await;
    let watching = dash.json["watching"]["items"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert_eq!(watching.len(), 2, "{}", dash.json["watching"]);
    assert_eq!(
        watching[0]["item"]["kind"], "episode",
        "newest first: {}",
        dash.json["watching"]
    );
    assert_eq!(watching[0]["watched"], true);
    assert_eq!(watching[1]["item"]["id"], json!(w.batman));
    assert_eq!(watching[1]["position_ms"], 120_000);
    g.send(
        put("/api/v1/items/{id}/progress")
            .p("id", &w.batman)
            .json(json!({"position_ms": -1, "duration_ms": 0})),
        400,
    )
    .await;
    // The next episode has no file, then one after it has.
    let play = json!({"profile": profile()});
    let next = started(g, &w.episode2, play.clone(), 200).await;
    assert!(next.json["next_missing"].is_object(), "{}", next.json);
    let half = put("/api/v1/items/{id}/progress").p("id", &w.episode2);
    let half = half.json(json!({"position_ms": 600_000, "duration_ms": 600_000, "watched": true}));
    g.send(half, 200).await;
    let overview = async || {
        g.send(get("/api/v1/continue-watching"), 200).await;
        g.send(get("/api/v1/series/{id}/progress").p("id", &w.series), 200)
            .await;
    };
    overview().await;
    let fourth = "Breaking Bad (2008)/Season 01/Breaking Bad - S01E04.mkv";
    std::fs::write(w.shows_dir.join(fourth), "x").expect("write");
    World::job(g, &format!("/api/v1/libraries/{}/scan", w.shows)).await;
    let next = started(g, &w.episode2, play, 200).await;
    assert!(
        next.json["next_episode"]["skipped"][0].is_object(),
        "{}",
        next.json
    );
    overview().await;
    g.send(
        delete("/api/v1/items/{id}/progress").p("id", &w.episode),
        204,
    )
    .await;
    g.send(
        post("/api/v1/items/{id}/warm")
            .p("id", &w.batman)
            .q("reason=title_open"),
        202,
    )
    .await;
    g.send(
        post("/api/v1/items/{id}/warm")
            .p("id", &w.batman)
            .q("reason=never"),
        400,
    )
    .await;
    g.send(get("/api/v1/fast-start"), 200).await;

    let download = g
        .send(
            post("/api/v1/files/{id}/download").p("id", &w.batman_file),
            200,
        )
        .await;
    let file = download.s("url");
    g.send(link(&file), 200).await;
    g.send(link(&file).header("range", "bytes=0-3"), 206).await;
    g.send(link(&file).header("range", "bytes=999999-"), 416)
        .await;
    // The answers without JSON: no such path, a bad token, another file's.
    let (token, path) = url["/video/".len()..]
        .split_once('/')
        .expect("token and path");
    g.send(link(&url.replace("master.m3u8", "nothing")), 404)
        .await;
    g.send(link(&format!("/video/x{token}/{path}")), 401).await;
    g.send(link(&url.replace(&w.batman_file, &w.episode_file)), 403)
        .await;
    // An on-demand file whose source is gone.
    let gone = g
        .send(
            post("/api/v1/files/{id}/download").p("id", &w.dune_file),
            200,
        )
        .await;
    g.send(link(&gone.s("url")), 503).await;
    w.g.report()
}

/// The answers of `/video/` that only the real engine gives.
pub(super) async fn real_engine() -> Report {
    let (env, library) = crate::server::app_tests_media::scanned().await;
    let g = Gate::over(env).await;
    let movies = g.env.app.store.list_movies(&library).await.expect("movies");
    let start = started(&g, &movies[0].id, json!({"profile": profile()}), 200).await;
    let url = start.s("url");
    g.send(link(&url), 200).await;
    for path in [
        "/api/v1/activity",
        "/api/v1/admin/streams",
        "/api/v1/admin/dashboard",
    ] {
        g.send(get(path), 200).await;
    }
    // The file has no ninth video track.
    let (folder, _) = url.rsplit_once('/').expect("a path");
    g.send(link(&format!("{folder}/index-v9.m3u8")), 400).await;
    g.report()
}

/// The calls a player makes about its own session: a report, and stop.
async fn session_calls(w: &World) {
    let g = &w.g;
    let views = g
        .env
        .app
        .sessions
        .snapshot(moss_platform::timestamp::Timestamp::now());
    let id = views.first().expect("a session").session.id.clone();
    let report = |id: &str, body: Value| {
        post("/api/v1/playback/sessions/{id}/report")
            .p("id", id)
            .json(body)
    };
    g.send(
        report(
            &id,
            json!({"first_frame": true, "first_frame_ms": 640, "stall_count": 1,
                   "stall_ms": 900, "played_ms": 120_000,
                   "error": {"code": "MEDIA_ERR_NETWORK", "message": "segment failed"}}),
        ),
        204,
    )
    .await;
    g.send(report(&id, json!({"first_frame": false})), 204)
        .await;
    g.send(report(&id, json!({"first_frame_ms": 5})), 400).await;
    g.send(
        report(&id, json!({"first_frame": true, "stall_count": -1})),
        400,
    )
    .await;
    g.send(report("no-such-session", json!({"first_frame": true})), 404)
        .await;
    g.send(
        delete("/api/v1/playback/sessions/{id}").p("id", "no-such-session"),
        404,
    )
    .await;
    g.send(delete("/api/v1/playback/sessions/{id}").p("id", &id), 204)
        .await;
    g.send(delete("/api/v1/playback/sessions/{id}").p("id", &id), 204)
        .await;
}
