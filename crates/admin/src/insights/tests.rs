//! The insights endpoints over a real database: a week of made-up history,
//! each answer checked, the filters, and the 400s.

use std::collections::HashSet;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::Request;
use http::{Method, StatusCode};
use http_body_util::BodyExt as _;
use serde_json::{json, Value};
use tower::ServiceExt as _;

use moss_platform::api;
use moss_platform::db::{dbtest, Db};
use moss_platform::timestamp::Timestamp;
use moss_playback::history::{self, Row};

use super::Handler;
use crate::metricshistory::{daily::Daily, Sample};

const MIN: i64 = 60_000;

fn at(text: &str) -> Timestamp {
    Timestamp(
        chrono::DateTime::parse_from_rfc3339(text)
            .expect("time")
            .timestamp_millis(),
    )
}

struct Env {
    router: axum::routing::Router,
    _db: dbtest::TestDb,
}

async fn exec(db: &Db, sql: &str) {
    db.execute(sql)
        .await
        .unwrap_or_else(|e| panic!("{sql}: {e}"));
}

/// A session: `started` and its length in minutes; watch time and
/// completion as a close left them.
#[allow(clippy::too_many_arguments)]
fn session(
    id: &str,
    user: &str,
    owner: (&str, &str),
    started: &str,
    minutes: i64,
    watch_min: i64,
    completed: bool,
    mode: &str,
) -> Row {
    let started = at(started);
    let (kind, owner_id) = owner;
    Row {
        session_id: id.to_string(),
        user_id: user.to_string(),
        owner_kind: kind.to_string(),
        owner_id: owner_id.to_string(),
        series_id: if kind == "episode" { "s1" } else { "" }.to_string(),
        library_id: if kind == "episode" { "l2" } else { "l1" }.to_string(),
        file_id: "f".to_string(),
        client_name: "TV".to_string(),
        mode: mode.to_string(),
        transcode_reason: String::new(),
        video_codec: "h264".to_string(),
        video_width: 1920,
        video_height: 1080,
        duration_ms: 100 * MIN,
        started_at: started,
        last_seen_at: Timestamp(started.0 + minutes * MIN),
        ended_at: Some(Timestamp(started.0 + minutes * MIN)),
        watch_ms: watch_min * MIN,
        completed,
        bytes: 100,
        ..Row::default()
    }
}

async fn env() -> Env {
    let db = dbtest::open_test_db().await;
    let d = db.db();
    let ms = |text: &str| at(text).0;
    exec(
        d,
        "INSERT INTO users (id, username, display_name, created_at, updated_at) VALUES \
             ('u1', 'ann', 'Ann', 0, 0), ('u2', 'bob', 'Bob', 0, 0)",
    )
    .await;
    exec(
        d,
        "INSERT INTO libraries (id, name, kind, root_path, created_at) VALUES \
             ('l1', 'Films', 'movies', '/films', 0), ('l2', 'Shows', 'shows', '/shows', 0)",
    )
    .await;
    exec(d, &format!(
        "INSERT INTO movies (id, library_id, title, sort_title, year, genres, added_at, updated_at) VALUES \
         ('m1', 'l1', 'Alien', 'alien', 1979, '[\"Horror\",\"Science Fiction\"]', {}, 0), \
         ('m2', 'l1', 'Brazil', 'brazil', 1985, '[\"Comedy\"]', {}, 0), \
         ('m3', 'l1', 'Casablanca', 'casablanca', 1942, '[\"Drama\"]', {}, 0)",
        ms("2026-02-01T00:00:00Z"), ms("2026-03-02T10:00:00Z"), ms("2026-03-03T10:00:00Z"))).await;
    exec(d, &format!(
        "INSERT INTO series (id, library_id, title, sort_title, year, genres, added_at, updated_at) VALUES \
         ('s1', 'l2', 'Dark', 'dark', 2017, '[\"Drama\",\"Mystery\"]', {}, 0)",
        ms("2026-01-01T00:00:00Z"))).await;
    exec(
        d,
        "INSERT INTO seasons (id, series_id, number, added_at, updated_at) VALUES \
             ('se1', 's1', 1, 0, 0)",
    )
    .await;
    exec(d, &format!(
        "INSERT INTO episodes (id, season_id, series_id, number, title, added_at, updated_at) VALUES \
         ('e1', 'se1', 's1', 1, 'Secrets', {0}, 0), ('e2', 'se1', 's1', 2, 'Lies', {0}, 0)",
        ms("2026-03-04T10:00:00Z"))).await;
    exec(d, &format!(
        "INSERT INTO video_files (id, owner_kind, owner_id, library_id, rel_path, size, mtime_ms, version, added_at) VALUES \
         ('f2', 'movie', 'm2', 'l1', 'b.mkv', 1000, 0, 'v', {}), \
         ('fe1', 'episode', 'e1', 'l2', 'e1.mkv', 500, 0, 'v', {})",
        ms("2026-03-02T10:00:00Z"), ms("2026-03-04T10:00:00Z"))).await;
    exec(d, &format!(
        "INSERT INTO issues (id, created_at, updated_at, reporter_id, reporter_name, code, status, title, note, report) VALUES \
         ('i0', {}, 0, 'u1', 'Ann', 'probe_failed', 'open', 'Old', '', ''), \
         ('i1', {}, 0, 'u1', 'Ann', 'probe_failed', 'open', 'Alien did not start', '', ''), \
         ('i2', {}, 0, 'u2', 'Bob', 'probe_failed', 'resolved', 'Brazil did not start', '', ''), \
         ('i3', {}, 0, 'u1', 'Ann', 'source_unavailable', 'open', 'Dark is gone', '', '')",
        ms("2026-02-20T00:00:00Z"), ms("2026-03-02T12:00:00Z"),
        ms("2026-03-05T12:00:00Z"), ms("2026-03-06T12:00:00Z"))).await;

    let store = history::Store::new(d.clone());
    let mut rows = vec![
        // Ann watches Alien over two evenings: one viewing, completed.
        session(
            "h1",
            "u1",
            ("movie", "m1"),
            "2026-03-01T20:00:00Z",
            50,
            45,
            false,
            "remux",
        ),
        session(
            "h2",
            "u1",
            ("movie", "m1"),
            "2026-03-02T10:00:00Z",
            45,
            40,
            true,
            "transcode",
        ),
        // Bob opens Alien and gets nothing.
        session(
            "h3",
            "u2",
            ("movie", "m1"),
            "2026-03-03T09:00:00Z",
            0,
            0,
            false,
            "remux",
        ),
        session(
            "h4",
            "u2",
            ("episode", "e1"),
            "2026-03-04T21:00:00Z",
            25,
            20,
            false,
            "remux",
        ),
        session(
            "h5",
            "u1",
            ("movie", "m2"),
            "2026-03-05T08:00:00Z",
            5,
            5,
            false,
            "transcode",
        ),
        session(
            "h6",
            "u2",
            ("movie", "m2"),
            "2026-03-05T09:00:00Z",
            3,
            3,
            true,
            "remux",
        ),
        session(
            "h7",
            "u1",
            ("movie", "m2"),
            "2026-03-06T09:00:00Z",
            1,
            1,
            false,
            "remux",
        ),
    ];
    rows[1].client_name = "Phone".to_string();
    rows[1].transcode_reason = "video_codec".to_string();
    rows[1].video_codec = "hevc".to_string();
    rows[1].video_width = 3840;
    rows[1].video_height = 2160;
    rows[1].bytes = 300;
    rows[2].client_name = String::new();
    rows[2].video_codec = String::new();
    rows[2].video_width = 0;
    rows[2].video_height = 0;
    rows[2].bytes = 0;
    rows[4].client_name = "Phone".to_string();
    for row in &rows {
        store.save(row).await.expect("history row");
    }

    let daily = Daily::new(d.clone());
    for (time, streams, rate) in [
        ("2026-03-01T20:10:00Z", 2, 500.0),
        ("2026-03-02T10:05:00Z", 3, 800.0),
        ("2026-03-02T10:15:00Z", 3, 100.0),
    ] {
        daily.record(&Sample {
            time: at(time),
            out_bytes_per_s: rate,
            bytes: Some(1_000),
            streams: Some(streams),
            transcodes: Some(1),
            ..Sample::default()
        });
    }
    daily.flush().await.expect("daily");

    let mut mux = api::Mux::new();
    let live = Arc::new(|_now: Timestamp| HashSet::from(["u2".to_string()])) as super::LiveFn;
    Handler::new(d.clone(), live)
        .with_now(|| at("2026-03-08T00:00:00Z"))
        .routes(&mut mux);
    Env {
        router: moss_catalog::testing::with_users(mux.router()),
        _db: db,
    }
}

const RANGE: &str = "from=2026-03-01T00:00:00Z&to=2026-03-08T00:00:00Z";

impl Env {
    async fn get(&self, path: &str, query: &str) -> (StatusCode, Value) {
        let request = Request::builder()
            .method(Method::GET)
            .uri(format!("/api/v1/admin/insights/{path}?{query}"))
            .header("X-User", "root")
            .header("X-Admin", "1")
            .body(Body::empty())
            .expect("request");
        let response = self
            .router
            .clone()
            .oneshot(request)
            .await
            .expect("response");
        let status = response.status();
        let bytes = response
            .into_body()
            .collect()
            .await
            .expect("body")
            .to_bytes();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    async fn ok(&self, path: &str, query: &str) -> Value {
        let (status, body) = self.get(path, query).await;
        assert_eq!(status, StatusCode::OK, "{path}?{query}: {body}");
        body
    }
}

#[tokio::test]
async fn playback() {
    let env = env().await;
    let body = env.ok("playback", RANGE).await;
    assert_eq!(
        body["range"],
        json!({"from": "2026-03-01T00:00:00Z", "to": "2026-03-08T00:00:00Z", "tz": "UTC",
               "bucket": "day", "history_since": "2026-03-01T20:00:00Z"})
    );
    assert_eq!(
        body["summary"],
        json!({"plays": 5, "movie_plays": 4, "episode_plays": 1, "watch_ms": 114 * MIN,
               "completed": 2, "peak_streams": 3, "peak_at": "2026-03-02T10:05:00Z"})
    );
    let series = body["series"].as_array().expect("series");
    assert_eq!(series.len(), 7);
    // Alien's viewing counts on the 1st, the day it began, with all its time,
    // as a direct play (the longer session was the remux).
    assert_eq!(
        series[0],
        json!({"start": "2026-03-01T00:00:00Z", "movie_plays": 1, "episode_plays": 0,
               "movie_watch_ms": 85 * MIN, "episode_watch_ms": 0, "direct_plays": 1,
               "transcode_plays": 0, "direct_watch_ms": 85 * MIN, "transcode_watch_ms": 0,
               "people": 1})
    );
    // The 5th: Ann's transcode and Bob's direct play of Brazil.
    assert_eq!(series[4]["movie_plays"], 2);
    assert_eq!(series[4]["people"], 2);
    assert_eq!(series[4]["transcode_plays"], 1);
    // The 2nd and 3rd hold no play (a continued viewing, a failed start).
    assert_eq!(series[1]["movie_plays"], 0);
    assert_eq!(series[2]["movie_plays"], 0);
    let hours = body["hours"].as_array().expect("hours");
    assert_eq!(hours.len(), 168);
    // 2026-03-01 is a Sunday: 20:00 is hour 6 * 24 + 20.
    assert_eq!(hours[164], 1);
    assert_eq!(hours.iter().map(|h| h.as_i64().unwrap()).sum::<i64>(), 5);
    assert_eq!(
        body["peaks"],
        json!([
            {"day": "2026-03-01", "peak_streams": 2, "peak_transcodes": 1, "peak_bytes_per_s": 500, "bytes": 1000},
            {"day": "2026-03-02", "peak_streams": 3, "peak_transcodes": 1, "peak_bytes_per_s": 800, "bytes": 2000}
        ])
    );
}

#[tokio::test]
async fn playback_in_a_zone_and_filtered() {
    let env = env().await;
    let body = env
        .ok("playback", &format!("{RANGE}&tz=Europe/Berlin"))
        .await;
    assert_eq!(body["range"]["tz"], "Europe/Berlin");
    let series = body["series"].as_array().expect("series");
    // 00:00 UTC is 01:00 in Berlin: the first bucket starts before from, and
    // the last one holds the final hour.
    assert_eq!(series.len(), 8);
    assert_eq!(series[0]["start"], "2026-03-01T00:00:00+01:00");
    assert_eq!(series[7]["start"], "2026-03-08T00:00:00+01:00");
    // 20:00 UTC on Sunday is 21:00 in Berlin.
    assert_eq!(body["hours"][6 * 24 + 21], 1);

    let shows = env.ok("playback", &format!("{RANGE}&library_id=l2")).await;
    assert_eq!(shows["summary"]["plays"], 1);
    assert_eq!(shows["summary"]["episode_plays"], 1);
    // The daily peaks are whole-server.
    assert_eq!(shows["peaks"].as_array().unwrap().len(), 2);
    let bob = env.ok("playback", &format!("{RANGE}&user_id=u2")).await;
    assert_eq!(bob["summary"]["plays"], 2);
    let nobody = env
        .ok("playback", &format!("{RANGE}&library_id=nope"))
        .await;
    assert_eq!(nobody["summary"]["plays"], 0);
    assert_eq!(nobody["series"].as_array().unwrap().len(), 7);
}

#[tokio::test]
async fn titles() {
    let env = env().await;
    let body = env.ok("titles", RANGE).await;
    assert_eq!(body["sort"], "plays");
    assert_eq!(
        body["movies"],
        json!([
            {"title": {"kind": "movie", "id": "m2", "title": "Brazil", "year": 1985},
             "plays": 3, "watch_ms": 9 * MIN, "viewers": 2, "completed": 1},
            {"title": {"kind": "movie", "id": "m1", "title": "Alien", "year": 1979},
             "plays": 1, "watch_ms": 85 * MIN, "viewers": 1, "completed": 1}
        ])
    );
    assert_eq!(
        body["shows"],
        json!([{"title": {"kind": "series", "id": "s1", "title": "Dark", "year": 2017},
                "plays": 1, "watch_ms": 20 * MIN, "viewers": 1, "completed": 0}])
    );
    assert_eq!(
        body["libraries"],
        json!([
            {"id": "l1", "name": "Films", "plays": 4, "watch_ms": 94 * MIN, "viewers": 2},
            {"id": "l2", "name": "Shows", "plays": 1, "watch_ms": 20 * MIN, "viewers": 1}
        ])
    );
    // Only Brazil has three plays; two did not complete.
    assert_eq!(body["unfinished"].as_array().unwrap().len(), 1);
    assert_eq!(body["unfinished"][0]["title"]["id"], "m2");

    let by_watch = env.ok("titles", &format!("{RANGE}&sort=watch")).await;
    assert_eq!(by_watch["sort"], "watch");
    assert_eq!(by_watch["movies"][0]["title"]["id"], "m1");
}

#[tokio::test]
async fn library() {
    let env = env().await;
    let body = env.ok("library", RANGE).await;
    // Brazil was added on the 2nd at 10:00 and first played on the 5th at
    // 08:00: 2 days and 22 hours.
    assert_eq!(
        body["summary"],
        json!({"titles_played": 3, "added": 2, "added_played": 1,
               "median_first_play_ms": (2 * 24 + 22) * 60 * MIN, "never_started": 1})
    );
    let added = body["added"].as_array().expect("added");
    assert_eq!(added.len(), 7);
    assert_eq!(
        added[1],
        json!({"start": "2026-03-02T00:00:00Z", "movies": 1, "shows": 0, "episodes": 0, "bytes": 1000})
    );
    assert_eq!(added[3]["episodes"], 2);
    assert_eq!(added[3]["bytes"], 500);
    assert_eq!(
        body["coverage"],
        json!([
            {"id": "l1", "name": "Films", "titles": 3, "played": 2},
            {"id": "l2", "name": "Shows", "titles": 1, "played": 1}
        ])
    );
    assert_eq!(
        body["unplayed"],
        json!([{"title": {"kind": "movie", "id": "m3", "title": "Casablanca", "year": 1942},
                "added_at": "2026-03-03T10:00:00Z"}])
    );
    assert_eq!(
        body["genres"],
        json!([
            {"name": "Comedy", "count": 3}, {"name": "Drama", "count": 1},
            {"name": "Horror", "count": 1}, {"name": "Mystery", "count": 1},
            {"name": "Science Fiction", "count": 1}
        ])
    );
    // Bob started Alien, Brazil and Dark: only Casablanca is left for him.
    let bob = env.ok("library", &format!("{RANGE}&user_id=u2")).await;
    assert_eq!(bob["summary"]["never_started"], 1);
    let shows = env.ok("library", &format!("{RANGE}&library_id=l2")).await;
    assert_eq!(shows["coverage"].as_array().unwrap().len(), 1);
    assert_eq!(shows["summary"]["added"], 0);
    assert_eq!(shows["added"][3]["episodes"], 2);
}

#[tokio::test]
async fn people() {
    let env = env().await;
    let body = env.ok("people", RANGE).await;
    assert_eq!(
        body["summary"],
        json!({"active_users": 2, "plays": 5, "watch_ms": 114 * MIN})
    );
    let users = body["users"].as_array().expect("users");
    assert_eq!(users[0]["name"], "Ann");
    assert_eq!(users[0]["plays"], 3);
    assert_eq!(users[0]["watch_ms"], 91 * MIN);
    assert_eq!(users[0]["live"], false);
    assert_eq!(users[0]["top_title"]["id"], "m1");
    assert_eq!(users[0]["last_seen_at"], "2026-03-06T09:01:00Z");
    let direct = users[0]["direct_pct"].as_f64().unwrap();
    assert!((direct - 200.0 / 3.0).abs() < 1e-9, "{direct}");
    assert_eq!(users[1]["name"], "Bob");
    assert_eq!(users[1]["live"], true);
    assert_eq!(users[1]["completed_pct"], 50.0);
    let bob = env.ok("people", &format!("{RANGE}&user_id=u2")).await;
    assert_eq!(bob["users"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn devices() {
    let env = env().await;
    let body = env.ok("devices", RANGE).await;
    assert_eq!(
        body["summary"],
        json!({"sessions": 7, "direct": 5, "transcode": 2})
    );
    assert_eq!(
        body["clients"],
        json!([
            {"name": "TV", "sessions": 4, "transcode": 0, "last_seen_at": "2026-03-06T09:01:00Z"},
            {"name": "Phone", "sessions": 2, "transcode": 2, "last_seen_at": "2026-03-05T08:05:00Z"},
            {"name": "Unknown client", "sessions": 1, "transcode": 0, "last_seen_at": "2026-03-03T09:00:00Z"}
        ])
    );
    assert_eq!(
        body["reasons"],
        json!([{"name": "Unknown", "count": 1}, {"name": "video_codec", "count": 1}])
    );
    assert_eq!(
        body["resolutions"],
        json!([
            {"name": "2160p", "sessions": 1, "transcode": 1},
            {"name": "1080p", "sessions": 5, "transcode": 1},
            {"name": "Unknown", "sessions": 1, "transcode": 0}
        ])
    );
    assert_eq!(
        body["codecs"],
        json!([
            {"name": "h264", "sessions": 5, "transcode": 1},
            {"name": "Unknown", "sessions": 1, "transcode": 0},
            {"name": "hevc", "sessions": 1, "transcode": 1}
        ])
    );
}

#[tokio::test]
async fn bandwidth() {
    let env = env().await;
    let body = env.ok("bandwidth", RANGE).await;
    assert_eq!(
        body["summary"],
        json!({"bytes": 3000, "daily_avg_bytes": 1500, "peak_bytes_per_s": 800, "peak_day": "2026-03-02"})
    );
    assert_eq!(body["days"].as_array().unwrap().len(), 2);
    assert_eq!(
        body["users"],
        json!([{"id": "u1", "name": "Ann", "bytes": 600}, {"id": "u2", "name": "Bob", "bytes": 200}])
    );
    // A range with no daily record.
    let empty = env
        .ok(
            "bandwidth",
            "from=2026-02-01T00:00:00Z&to=2026-02-02T00:00:00Z",
        )
        .await;
    assert_eq!(
        empty["summary"],
        json!({"bytes": 0, "daily_avg_bytes": 0, "peak_bytes_per_s": 0, "peak_day": null})
    );
}

#[tokio::test]
async fn problems() {
    let env = env().await;
    let body = env.ok("problems", RANGE).await;
    assert_eq!(
        body["summary"],
        json!({"reported": 3, "open": 2, "failed_starts": 1, "sessions": 7})
    );
    let series = body["series"].as_array().expect("series");
    assert_eq!(series.len(), 7);
    assert_eq!(
        series[1],
        json!({"start": "2026-03-02T00:00:00Z", "reported": 1, "failed_starts": 0})
    );
    assert_eq!(series[2]["failed_starts"], 1);
    assert_eq!(
        body["codes"],
        json!([{"name": "probe_failed", "count": 2}, {"name": "source_unavailable", "count": 1}])
    );
    let recent: Vec<&str> = body["recent"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].as_str().unwrap())
        .collect();
    assert_eq!(recent, ["i3", "i2", "i1"]);
    assert_eq!(
        body["failed_starts"],
        json!([{"user": "Bob", "title": "Alien (1979)", "client_name": "", "mode": "remux",
                "started_at": "2026-03-03T09:00:00Z"}])
    );
    // Issues follow the user filter, not the library filter.
    let shows = env.ok("problems", &format!("{RANGE}&library_id=l2")).await;
    assert_eq!(shows["summary"]["reported"], 3);
    assert_eq!(shows["summary"]["sessions"], 1);
    let ann = env.ok("problems", &format!("{RANGE}&user_id=u1")).await;
    assert_eq!(ann["summary"]["reported"], 2);
}

#[tokio::test]
async fn defaults_and_buckets() {
    let env = env().await;
    // No range: the 30 days before now, in days.
    let body = env.ok("playback", "").await;
    assert_eq!(body["range"]["to"], "2026-03-08T00:00:00Z");
    assert_eq!(body["range"]["from"], "2026-02-06T00:00:00Z");
    assert_eq!(body["range"]["bucket"], "day");
    assert_eq!(body["series"].as_array().unwrap().len(), 30);
    // A to past now is cut to now.
    let cut = env
        .ok(
            "playback",
            "from=2026-03-01T00:00:00Z&to=2027-01-01T00:00:00Z",
        )
        .await;
    assert_eq!(cut["range"]["to"], "2026-03-08T00:00:00Z");
    // Ninety days are weeks; a year is months.
    let weeks = env.ok("playback", "from=2025-12-08T00:00:00Z").await;
    assert_eq!(weeks["range"]["bucket"], "week");
    assert_eq!(weeks["series"][0]["start"], "2025-12-08T00:00:00Z");
    let months = env.ok("playback", "from=2025-03-08T00:00:00Z").await;
    assert_eq!(months["range"]["bucket"], "month");
    assert_eq!(months["series"][0]["start"], "2025-03-01T00:00:00Z");
    assert_eq!(months["series"].as_array().unwrap().len(), 13);
    // An offset is read as the instant it names.
    let offset = env
        .ok(
            "playback",
            "from=2026-03-01T01:00:00%2B01:00&to=2026-03-02T00:00:00Z",
        )
        .await;
    assert_eq!(offset["range"]["from"], "2026-03-01T00:00:00Z");
}

#[tokio::test]
async fn bad_parameters_are_400() {
    let env = env().await;
    for path in [
        "playback",
        "titles",
        "library",
        "people",
        "devices",
        "bandwidth",
        "problems",
    ] {
        for (query, code) in [
            ("from=yesterday", "invalid_time"),
            ("to=2026-13-01T00:00:00Z", "invalid_time"),
            ("tz=Mars/Olympus", "invalid_time"),
            (
                "from=2026-03-05T00:00:00Z&to=2026-03-05T00:00:00Z",
                "invalid_window",
            ),
            ("from=2000-01-01T00:00:00Z", "invalid_window"),
        ] {
            let (status, body) = env.get(path, query).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{path}?{query}: {body}");
            assert_eq!(body["error"]["code"], code, "{path}?{query}: {body}");
        }
    }
    let (status, body) = env.get("titles", "sort=rating").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["code"], "invalid_sort");
}

#[tokio::test]
async fn an_empty_history() {
    let db = dbtest::open_test_db().await;
    let mut mux = api::Mux::new();
    Handler::new(db.db().clone(), Arc::new(|_| HashSet::new()))
        .with_now(|| at("2026-03-08T00:00:00Z"))
        .routes(&mut mux);
    let env = Env {
        router: moss_catalog::testing::with_users(mux.router()),
        _db: db,
    };
    let body = env.ok("playback", RANGE).await;
    assert_eq!(body["range"]["history_since"], Value::Null);
    assert_eq!(body["summary"]["peak_at"], Value::Null);
    assert_eq!(body["series"].as_array().unwrap().len(), 7);
    let library = env.ok("library", RANGE).await;
    assert_eq!(library["summary"]["median_first_play_ms"], Value::Null);
    let people = env.ok("people", RANGE).await;
    assert_eq!(people["users"], json!([]));
}

/// The arithmetic on generated inputs.
mod props;
