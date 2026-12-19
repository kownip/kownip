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
    // Every key of the user's preferences: a document it accepts, one it refuses.
    let keys: Vec<(&str, serde_json::Value, serde_json::Value)> = vec![
        (
            "appearance",
            json!({"version": 1, "scheme": "moss", "cardSize": "large", "keyboardHelpButton": true, "keyboardTipsDisabled": false}),
            json!({"version": 1, "scheme": "amber"}),
        ),
        (
            "subtitle-style",
            json!({"version": 1, "preset": "default", "account": {"size": 5, "font": "serif", "color": "#ffffff", "background": {"color": "#000000", "opacity": 0.5, "padding": 0.2}}}),
            json!({"version": 1, "account": {"size": 99}}),
        ),
        (
            "playback",
            json!({"version": 1, "audio": {"language": "ja"}, "subtitles": {"mode": "always", "language": "none"}, "autoplay_next_episode": true, "seek_seconds": 15}),
            json!({"version": 1, "subtitles": {"mode": "forced"}}),
        ),
        (
            "audio-language",
            json!({"version": 1, "language": "fr"}),
            json!({"version": 1, "language": "French"}),
        ),
        (
            "subtitle-language",
            json!({"version": 1, "language": "original"}),
            json!({"version": 1, "language": 4}),
        ),
        (
            "item-subtitle-ep_1",
            json!({"version": 1, "pick": {"track": 2}, "fileId": "f-1", "audioLanguage": "en"}),
            json!({"version": 1, "pick": {"track": 0}}),
        ),
        (
            "series-playback-s_1",
            json!({"version": 1, "audioLanguage": "ja", "subtitleLanguage": "en"}),
            json!({"version": 1, "audioLanguage": ""}),
        ),
        (
            "browse",
            json!({"version": 1, "pinnedLibraries": ["lib_1"], "searchView": "cards"}),
            json!({"version": 1, "searchView": "grid"}),
        ),
        (
            "swipe-actions",
            json!({"version": 1, "leftShort": "watched", "leftLong": "search", "rightShort": "play", "rightLong": "restart"}),
            json!({"version": 1, "leftShort": "delete"}),
        ),
        (
            "recent-searches",
            json!({"version": 1, "items": ["dune", "alien"]}),
            json!({"version": 1, "items": [""]}),
        ),
        (
            "admin-portal",
            json!({"version": 1, "refreshSeconds": 15, "showAdvancedSettings": true, "dashboard": [{"id": "playback", "size": "large", "option": "24h"}]}),
            json!({"version": 1, "refreshSeconds": 7}),
        ),
    ];
    for (key, good, bad) in keys {
        g.send(
            put("/api/v1/me/preferences/{key}")
                .p("key", key)
                .json(json!({"value": good})),
            200,
        )
        .await;
        g.send(get("/api/v1/me/preferences/{key}").p("key", key), 200)
            .await;
        g.send(
            put("/api/v1/me/preferences/{key}")
                .p("key", key)
                .json(json!({"value": bad})),
            400,
        )
        .await;
        g.send(delete("/api/v1/me/preferences/{key}").p("key", key), 204)
            .await;
        g.send(get("/api/v1/me/preferences/{key}").p("key", key), 404)
            .await;
    }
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
