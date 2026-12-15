//! The admin insights: a playback start writes its history row through the
//! real route, a recorder pass follows it, and made-up closed sessions, daily
//! records and issues fill every list of every answer.

use serde_json::{json, Value};

use super::playback::{link, profile};
use super::world::World;
use super::{get, post, Gate, Report};
use moss_platform::timestamp::Timestamp;
use moss_playback::history::{self, Row};

const MIN: i64 = 60_000;
const HOUR: i64 = 60 * MIN;

const PATHS: [&str; 7] = [
    "/api/v1/admin/insights/playback",
    "/api/v1/admin/insights/titles",
    "/api/v1/admin/insights/library",
    "/api/v1/admin/insights/people",
    "/api/v1/admin/insights/devices",
    "/api/v1/admin/insights/bandwidth",
    "/api/v1/admin/insights/problems",
];

/// A closed session `hours_ago` long ago.
#[allow(clippy::too_many_arguments)]
fn closed(
    id: &str,
    user: &str,
    owner: (&str, &str, &str),
    library: &str,
    hours_ago: i64,
    watch_min: i64,
    completed: bool,
    mode: &str,
) -> Row {
    let started = Timestamp(Timestamp::now().0 - hours_ago * HOUR);
    let (kind, owner_id, series_id) = owner;
    let last_seen = Timestamp(started.0 + watch_min * MIN);
    Row {
        session_id: id.to_string(),
        user_id: user.to_string(),
        owner_kind: kind.to_string(),
        owner_id: owner_id.to_string(),
        series_id: series_id.to_string(),
        library_id: library.to_string(),
        file_id: "file".to_string(),
        client_name: "Living room TV".to_string(),
        mode: mode.to_string(),
        transcode_reason: if mode == "transcode" {
            "video_codec".to_string()
        } else {
            String::new()
        },
        video_codec: "hevc".to_string(),
        video_width: 3840,
        video_height: 2160,
        duration_ms: 100 * MIN,
        started_at: started,
        last_seen_at: last_seen,
        ended_at: Some(last_seen),
        watch_ms: watch_min * MIN,
        completed,
        bytes: 1_000_000,
        end_reason: "idle".to_string(),
        play_method: if mode == "transcode" {
            "transcode"
        } else {
            "direct_play"
        }
        .to_string(),
        client_version: "2.4".to_string(),
        remote: mode == "transcode",
        encoder_kind: if mode == "transcode" { "hardware" } else { "" }.to_string(),
        encoder: if mode == "transcode" {
            "h264_videotoolbox"
        } else {
            ""
        }
        .to_string(),
        tone_mapped: mode == "transcode",
        subtitle_delivery: if mode == "transcode" {
            "burned"
        } else {
            "none"
        }
        .to_string(),
        burned_subtitle_format: if mode == "transcode" { "pgs" } else { "" }.to_string(),
        out_video_codec: "h264".to_string(),
        out_width: 1920,
        out_height: 1080,
        audio_language: "eng".to_string(),
        audio_action: "copy".to_string(),
        audio_channels: 6,
        ..Row::default()
    }
}

async fn user_ids(g: &Gate) -> Vec<String> {
    let db = &g.env.app.db;
    db.query("SELECT id FROM users ORDER BY username")
        .fetch_all(db)
        .await
        .expect("users")
        .iter()
        .map(|row| row.get_index::<String>(0).expect("id"))
        .collect()
}

pub(super) async fn run() -> Report {
    let w = World::build().await;
    let g = &w.g;
    let db = &g.env.app.db;

    // A start through the route records its row at once; a pass after a
    // media request stores the bytes.
    let start = g
        .send(
            post("/api/v1/items/{id}/playback").p("id", &w.batman).json(
                json!({"profile": profile(), "file_id": w.batman_file, "client_name": "gate"}),
            ),
            200,
        )
        .await;
    g.send(link(&start.s("url")), 200).await;
    g.env.app.playback_history.tick().await;
    let recorded = history::Store::new(db.clone())
        .range(Timestamp(0), Timestamp(i64::MAX), None)
        .await
        .expect("history");
    assert_eq!(recorded.len(), 1, "the start wrote one row");
    assert_eq!(recorded[0].owner_id, w.batman);
    assert_eq!(recorded[0].library_id, w.films);
    assert_eq!(recorded[0].client_name, "gate");
    assert!(recorded[0].bytes > 0, "the pass stored the bytes");

    // Closed sessions: Batman three times (one completed), an episode, a
    // transcode, and a start that never got a byte.
    let users = user_ids(g).await;
    let (a, b) = (&users[0], &users[users.len() - 1]);
    let movie = ("movie", w.batman.as_str(), "");
    let episode = ("episode", w.episode.as_str(), w.series.as_str());
    let mut failed = closed("x6", b, movie, &w.films, 30, 0, false, "remux");
    failed.bytes = 0;
    let rows = [
        closed("x1", a, movie, &w.films, 120, 40, true, "remux"),
        closed("x2", b, movie, &w.films, 96, 20, false, "transcode"),
        closed("x3", a, movie, &w.films, 48, 10, false, "remux"),
        closed("x4", b, episode, &w.shows, 72, 25, false, "remux"),
        closed("x5", a, episode, &w.shows, 10, 5, false, "transcode"),
        failed,
    ];
    let store = history::Store::new(db.clone());
    for row in &rows {
        store.save(row).await.expect("history row");
    }
    db.query("UPDATE movies SET genres = ?, content_rating = 'PG-13' WHERE id = ?")
        .bind(r#"["Action","Crime"]"#)
        .bind(w.batman.as_str())
        .execute(db)
        .await
        .expect("genres");
    let daily = moss_admin::metricshistory::Daily::new(db.clone());
    daily.record(&moss_admin::metricshistory::Sample {
        time: Timestamp(Timestamp::now().0 - 2 * HOUR),
        out_bytes_per_s: 1_200_000.0,
        bytes: Some(12_000_000),
        streams: Some(2),
        transcodes: Some(1),
        ..Default::default()
    });
    daily.flush().await.expect("daily");
    db.query(
        "INSERT INTO issues (id, created_at, updated_at, reporter_id, reporter_name, code, \
         status, title, note, report) VALUES (?, ?, ?, ?, 'Gate', 'probe_failed', 'open', \
         'Batman did not start', '', '')",
    )
    .bind("01ISSUE")
    .bind(Timestamp::now().0 - HOUR)
    .bind(Timestamp::now().0 - HOUR)
    .bind(a.as_str())
    .execute(db)
    .await
    .expect("issue");

    history::refusals::Store::new(db.clone())
        .add(&history::refusals::Refusal {
            user_id: a.clone(),
            title_id: w.batman.clone(),
            reason: "cannot_play".to_string(),
            client_name: "Living room TV".to_string(),
            refused_at: Timestamp(Timestamp::now().0 - HOUR),
        })
        .await
        .expect("refusal");
    history::reports::Store::new(db.clone())
        .save(&history::reports::Report {
            session_id: "x5".to_string(),
            user_id: a.clone(),
            reported_at: Timestamp(Timestamp::now().0 - HOUR),
            first_frame: false,
            first_frame_ms: None,
            error_code: "decode_error".to_string(),
            error_message: "the decoder gave up".to_string(),
            stall_count: 1,
            stall_ms: 800,
            played_ms: 5_000,
        })
        .await
        .expect("report");

    for path in PATHS {
        let answer = g.send(get(path), 200).await;
        assert_ne!(answer.json["range"]["history_since"], Value::Null, "{path}");
        g.send(get(path).q("from=yesterday"), 400).await;
        g.send(get(path).q("tz=Europe/Berlin&library_id=none"), 200)
            .await;
    }
    // The filters of the new lists.
    for path in &PATHS[4..] {
        g.send(get(path).q("min_sessions=1"), 200).await;
        g.send(get(path).q("min_sessions=-1"), 400).await;
    }
    let by_user = g.send(get(PATHS[6]).q("group_by=user"), 200).await;
    assert_eq!(by_user.json["refusals"]["group_by"], json!("user"));
    g.send(get(PATHS[6]).q("group_by=title"), 400).await;
    g.send(
        get("/api/v1/admin/insights/history").q("play_method=transcode"),
        200,
    )
    .await;
    g.send(
        get("/api/v1/admin/insights/history").q("play_method=remux"),
        400,
    )
    .await;
    // The new lists: every one holds something.
    let playback = g.send(get(PATHS[0]), 200).await;
    assert_eq!(playback.json["by_hour"].as_array().map(Vec::len), Some(24));
    assert_eq!(
        playback.json["by_weekday"].as_array().map(Vec::len),
        Some(7)
    );
    let library = g.send(get(PATHS[2]), 200).await;
    assert_eq!(library.json["first_play"].as_array().map(Vec::len), Some(5));
    assert_eq!(library.json["ratings"][0]["name"], json!("PG-13"));
    let history = g
        .send(get("/api/v1/admin/insights/history").q("limit=2"), 200)
        .await;
    assert_eq!(history.json["items"].as_array().map(Vec::len), Some(2));
    let cursor = history.s("next_cursor");
    g.send(
        get("/api/v1/admin/insights/history").q(&format!("cursor={cursor}&failed_start=false")),
        200,
    )
    .await;
    let failed = g
        .send(
            get("/api/v1/admin/insights/history")
                .q("failed_start=true&mode=remux&client_name=Living%20room%20TV"),
            200,
        )
        .await;
    assert_eq!(failed.json["items"].as_array().map(Vec::len), Some(1));
    g.send(
        get("/api/v1/admin/insights/history").q("title_kind=movie"),
        400,
    )
    .await;
    let movie = g
        .send(
            get("/api/v1/admin/insights/titles/{kind}/{id}")
                .p("kind", "movie")
                .p("id", &w.batman),
            200,
        )
        .await;
    assert!(!movie.json["viewers"].as_array().unwrap().is_empty());
    let show = g
        .send(
            get("/api/v1/admin/insights/titles/{kind}/{id}")
                .p("kind", "series")
                .p("id", &w.series)
                .q(&format!("user_id={a}")),
            200,
        )
        .await;
    assert!(!show.json["episodes"].as_array().unwrap().is_empty());
    g.send(
        get("/api/v1/admin/insights/titles/{kind}/{id}")
            .p("kind", "movie")
            .p("id", "none"),
        404,
    )
    .await;
    g.send(
        get("/api/v1/admin/insights/titles/{kind}/{id}")
            .p("kind", "episode")
            .p("id", &w.episode),
        400,
    )
    .await;
    let person = g
        .send(
            get("/api/v1/admin/insights/people/{user_id}").p("user_id", a),
            200,
        )
        .await;
    assert!(!person.json["top_titles"].as_array().unwrap().is_empty());
    assert!(!person.json["clients"].as_array().unwrap().is_empty());
    g.send(
        get("/api/v1/admin/insights/people/{user_id}").p("user_id", "nobody"),
        404,
    )
    .await;
    g.send(
        get("/api/v1/admin/insights/people/{user_id}")
            .p("user_id", a)
            .q("tz=Mars/Olympus"),
        400,
    )
    .await;
    let found = g
        .send(get(PATHS[3]).q("sort=name&limit=1&offset=0&q="), 200)
        .await;
    assert_eq!(found.json["users"].as_array().map(Vec::len), Some(1));
    g.send(get(PATHS[3]).q("sort=age"), 400).await;
    let titles = g.send(get(PATHS[1]).q("sort=watch"), 200).await;
    assert_eq!(titles.json["unfinished"][0]["title"]["id"], json!(w.batman));
    g.send(get(PATHS[1]).q("sort=rating"), 400).await;
    let people = g.send(get(PATHS[3]).q(&format!("user_id={a}")), 200).await;
    assert_eq!(people.json["users"].as_array().map(Vec::len), Some(1));
    w.g.report()
}
