//! The Go tests of `internal/admin/streams`, ported.

use std::sync::Arc;

use ::http::{Method, Request, StatusCode};
use axum::body::Body as HttpBody;
use axum::handler::Handler as _;
use http_body_util::BodyExt as _;
use serde_json::Value;

use super::http::Handler;
use super::*;
use moss_platform::timestamp::Timestamp;

/// 2026-10-29 12:00 UTC.
fn now() -> Timestamp {
    Timestamp(1_793_275_200_000)
}

/// A source that returns a fixed list of sessions.
struct FakeSource(Vec<Session>);

impl Source for FakeSource {
    fn sessions(&self, _now: Timestamp) -> BoxFuture<'_, Vec<Session>> {
        let out = self.0.clone();
        Box::pin(async move { out })
    }
}

fn session(id: &str, mode: &str) -> Session {
    Session {
        id: id.to_string(),
        user: User {
            id: "local".to_string(),
            name: "local".to_string(),
        },
        item: Item {
            id: format!("m-{id}"),
            kind: "movie".to_string(),
            title: "Alien".to_string(),
            ..Item::default()
        },
        started_at: now(),
        last_seen_at: now(),
        mode: mode.to_string(),
        ..Session::default()
    }
}

fn handler(sessions: Vec<Session>) -> Handler {
    Handler::new(Arc::new(FakeSource(sessions))).with_now(now)
}

async fn get(handler: Handler) -> (StatusCode, Value, String) {
    let request = Request::builder()
        .method(Method::GET)
        .uri("/api/v1/admin/streams")
        .body(HttpBody::empty())
        .unwrap();
    let response = super::http::get.call(request, Arc::new(handler)).await;
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, value, text)
}

#[tokio::test]
async fn body_counts_and_items() {
    let mut idle = session("c", "transcode");
    idle.idle = true;
    idle.transcode_reason = "quality".to_string();
    let body = handler(vec![session("a", "remux"), session("b", "transcode"), idle])
        .body(now())
        .await;
    assert_eq!((body.active, body.transcodes), (3, 2));
    assert_eq!(body.items.len(), 3);
    assert_eq!(body.items[0].id, "a");
    assert!(body.items[2].idle);
    assert_eq!(body.items[2].transcode_reason, "quality");
}

#[tokio::test]
async fn body_caps_items_but_counts_all() {
    let mut sessions = Vec::new();
    for i in 0..MAX_ITEMS + 7 {
        sessions.push(session(&i.to_string(), "transcode"));
    }
    let body = handler(sessions).body(now()).await;
    assert_eq!(body.active as usize, MAX_ITEMS + 7);
    assert_eq!(body.transcodes as usize, MAX_ITEMS + 7);
    assert_eq!(body.items.len(), MAX_ITEMS);
}

#[tokio::test]
async fn body_empty_is_not_nil() {
    let body = handler(Vec::new()).body(now()).await;
    assert!(body.items.is_empty());
    assert_eq!(body.active, 0);
}

#[tokio::test]
async fn endpoint_json() {
    let episode = Session {
        id: "ep".to_string(),
        user: User {
            id: "local".to_string(),
            name: "local".to_string(),
        },
        item: Item {
            id: "e1".to_string(),
            kind: "episode".to_string(),
            title: "Pilot".to_string(),
            series_title: "The Show".to_string(),
            season: Some(1),
            episode: Some(0),
            year: Some(2008),
        },
        started_at: now(),
        last_seen_at: now(),
        idle: true,
        mode: "transcode".to_string(),
        transcode_reason: "burn_subtitle".to_string(),
        ..Session::default()
    };
    let (status, body, _) = get(handler(vec![episode])).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["active"], 1);
    assert_eq!(body["transcodes"], 1);
    let items = body["items"].as_array().expect("items");
    assert_eq!(items.len(), 1);
    let item = &items[0];
    assert_eq!(item["item"]["kind"], "episode");
    assert_eq!(item["item"]["series_title"], "The Show");
    assert_eq!(item["idle"], true);
    assert_eq!(item["item"]["season"], 1);
    // Season 0 is specials, so an episode number of 0 is sent.
    assert_eq!(item["item"]["episode"], 0);
    assert_eq!(item["item"]["year"], 2008);
    assert_eq!(item["transcode_reason"], "burn_subtitle");
    assert_eq!(item["mode"], "transcode");
}

#[tokio::test]
async fn endpoint_omits_unknown_fields() {
    let (_, _, raw) = get(handler(vec![session("a", "remux")])).await;
    for key in [
        r#""season""#,
        r#""episode""#,
        r#""year""#,
        r#""transcode_reason""#,
        r#""series_title""#,
    ] {
        assert!(
            !raw.contains(key),
            "movie without {key} still sends it: {raw}"
        );
    }
    assert!(
        !raw.contains(r#""address""#),
        "streams must not carry a client address"
    );
}

#[tokio::test]
async fn empty_endpoint_lists_nothing() {
    let (_, _, raw) = get(handler(Vec::new())).await;
    assert!(
        raw.contains(r#""items":[]"#),
        "empty items must be [], got {raw}"
    );
}

struct FakePositions {
    ms: i64,
    updated: Timestamp,
    ok: bool,
}

impl Positions for FakePositions {
    fn position(
        &self,
        _user: &str,
        _kind: &str,
        _item: &str,
    ) -> BoxFuture<'_, Option<(i64, Timestamp)>> {
        let answer = if self.ok {
            Some((self.ms, self.updated))
        } else {
            None
        };
        Box::pin(async move { answer })
    }
}

#[tokio::test]
async fn position_only_when_saved_after_start() {
    let cases: &[(&str, FakePositions, Option<i64>)] = &[
        (
            "no saved position",
            FakePositions {
                ms: 0,
                updated: Timestamp::ZERO,
                ok: false,
            },
            None,
        ),
        (
            "saved before the session started",
            FakePositions {
                ms: 90_000,
                updated: Timestamp(now().0 - 1000),
                ok: true,
            },
            None,
        ),
        (
            "saved at the start instant",
            FakePositions {
                ms: 90_000,
                updated: now(),
                ok: true,
            },
            None,
        ),
        (
            "saved after the session started",
            FakePositions {
                ms: 90_000,
                updated: Timestamp(now().0 + 1000),
                ok: true,
            },
            Some(90_000),
        ),
    ];
    for (name, positions, want) in cases {
        let handler = handler_with_positions(
            vec![session("a", "remux")],
            Arc::new(FakePositions {
                ms: positions.ms,
                updated: positions.updated,
                ok: positions.ok,
            }),
        );
        let body = handler.body(now()).await;
        assert_eq!(body.items[0].position_ms, *want, "{name}");
    }
}

fn handler_with_positions(sessions: Vec<Session>, positions: Arc<dyn Positions>) -> Handler {
    Handler::new(Arc::new(FakeSource(sessions)))
        .with_positions(Some(positions))
        .with_now(now)
}

#[tokio::test]
async fn stream_facts_json() {
    let bare = session("a", "remux");
    let mut full = session("b", "transcode");
    full.protocol = "hls".to_string();
    full.packager = "fmp4".to_string();
    full.duration_ms = 5_400_000;
    full.video = Some(Video {
        codec: "hevc".to_string(),
        width: 3840,
        height: 2160,
    });
    full.audio = Some(Audio {
        codec: "ac3".to_string(),
        channels: 6,
        language: "eng".to_string(),
    });
    full.output = Some(Output {
        video_codec: "h264".to_string(),
        max_height: 720,
        bitrate_bps: 4_000_000,
    });
    full.bitrate_bps = Some(3_500_000);

    let (_, body, _) = get(handler(vec![bare, full])).await;
    let items = body["items"].as_array().expect("items");
    for key in [
        "protocol",
        "packager",
        "duration_ms",
        "video",
        "audio",
        "output",
        "position_ms",
        "bitrate_bps",
    ] {
        assert!(items[0].get(key).is_none(), "bare session sends {key}");
    }
    assert_eq!(items[1]["protocol"], "hls");
    assert_eq!(items[1]["bitrate_bps"], 3_500_000);
    assert_eq!(items[1]["video"]["width"], 3840);
    assert_eq!(items[1]["output"]["max_height"], 720);
}

#[tokio::test]
async fn bitrate_zero_is_sent_when_active() {
    let mut active = session("a", "remux");
    active.bitrate_bps = Some(0);
    let value = serde_json::to_string(&active).expect("json");
    assert!(value.contains(r#""bitrate_bps":0"#), "{value}");
}

#[tokio::test]
async fn client_omitted_when_absent() {
    let mut named = session("a", "remux");
    named.client = Some(Client {
        name: "Living room TV".to_string(),
    });
    let bare = session("b", "remux");
    let (_, body, _) = get(handler(vec![named, bare])).await;
    let items = body["items"].as_array().expect("items");
    assert!(items[1].get("client").is_none());
    let client = &items[0]["client"];
    assert_eq!(client["name"], "Living room TV");
    assert_eq!(client.as_object().map(|o| o.len()), Some(1));
}
