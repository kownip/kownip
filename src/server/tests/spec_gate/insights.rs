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
    db.query("UPDATE movies SET genres = ? WHERE id = ?")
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

    for path in PATHS {
        let answer = g.send(get(path), 200).await;
        assert_ne!(answer.json["range"]["history_since"], Value::Null, "{path}");
        g.send(get(path).q("from=yesterday"), 400).await;
        g.send(get(path).q("tz=Europe/Berlin&library_id=none"), 200)
            .await;
    }
    let titles = g.send(get(PATHS[1]).q("sort=watch"), 200).await;
    assert_eq!(titles.json["unfinished"][0]["title"]["id"], json!(w.batman));
    g.send(get(PATHS[1]).q("sort=rating"), 400).await;
    let people = g.send(get(PATHS[3]).q(&format!("user_id={a}")), 200).await;
    assert_eq!(people.json["users"].as_array().map(Vec::len), Some(1));
    w.g.report()
}
