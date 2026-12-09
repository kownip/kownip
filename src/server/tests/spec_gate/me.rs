//! The signed-in user's own data: preferences, settings and shortcuts.

use serde_json::json;

use super::world::World;
use super::{delete, get, patch, post, put, Report};

pub(super) async fn run() -> Report {
    let w = World::build().await;
    let g = &w.g;
    g.send(
        get("/api/v1/me/preferences/{key}").p("key", "appearance"),
        404,
    )
    .await;
    g.send(
        put("/api/v1/me/preferences/{key}")
            .p("key", "appearance")
            .json(json!({"value": {"version": 1, "scheme": "ocean"}})),
        200,
    )
    .await;
    g.send(
        put("/api/v1/me/preferences/{key}")
            .p("key", "playback")
            .json(json!({"value": {"version": 1, "audio": {"language": "ja"},
                "subtitles": {"mode": "foreign_only", "language": "en"}}})),
        200,
    )
    .await;
    g.send(
        get("/api/v1/me/preferences/{key}").p("key", "appearance"),
        200,
    )
    .await;
    g.send(
        put("/api/v1/me/preferences/{key}")
            .p("key", "appearance")
            .json(json!({"value": 3})),
        400,
    )
    .await;
    g.send(
        put("/api/v1/me/preferences/{key}")
            .p("key", "nonsense")
            .json(json!({"value": {"version": 1}})),
        404,
    )
    .await;
    g.send(
        delete("/api/v1/me/preferences/{key}").p("key", "appearance"),
        204,
    )
    .await;
    g.send(
        delete("/api/v1/me/preferences/{key}").p("key", "nonsense"),
        404,
    )
    .await;
    g.send(get("/api/v1/me/settings"), 200).await;

    let made = g
        .send(
            post("/api/v1/me/shortcuts").json(json!({
                "name": "Batman", "pinned": true, "position": 2,
                "filter": {"kind": "movie", "library_id": [w.films], "genre": "Action", "tag": "dc",
                           "year": 1989, "collection_id": w.collection}})),
            201,
        )
        .await;
    g.send(
        post("/api/v1/me/shortcuts").json(json!({"filter": {}})),
        400,
    )
    .await;
    g.send(get("/api/v1/me/shortcuts"), 200).await;
    let id = made.s("id");
    g.send(
        patch("/api/v1/me/shortcuts/{id}")
            .p("id", &id)
            .json(json!({"name": "Bats", "pinned": false})),
        200,
    )
    .await;
    g.send(
        patch("/api/v1/me/shortcuts/{id}")
            .p("id", &id)
            .json(json!({"position": -1})),
        400,
    )
    .await;
    g.send(delete("/api/v1/me/shortcuts/{id}").p("id", &id), 204)
        .await;
    w.g.report()
}
