//! Qualities, quality profiles, custom formats and the profile of a library.

use serde_json::{json, Value};

use super::world::World;
use super::{delete, get, post, put, Report};

pub(super) fn profile(name: &str) -> Value {
    json!({
        "name": name,
        "items": [
            {"qualities": ["webdl-720p"], "allowed": false},
            {"name": "WEB 1080p", "qualities": ["webrip-1080p", "webdl-1080p"], "allowed": true}
        ],
        "cutoff": 1,
        "upgrade_allowed": true,
        "formats": {"min": -100, "cutoff": 10, "min_upgrade": 1},
    })
}

fn formats() -> Value {
    json!({"name": "Everything", "include_in_name": true, "conditions": [
        {"type": "title", "name": "x265", "pattern": "x265", "required": true},
        {"type": "group", "name": "grp", "pattern": "^GRP$"},
        {"type": "edition", "name": "cut", "pattern": "director"},
        {"type": "language", "name": "german", "value": "German", "negate": true},
        {"type": "source", "name": "web", "value": "web-dl"},
        {"type": "resolution", "name": "hd", "value": 1080},
        {"type": "modifier", "name": "remux", "value": "remux"},
        {"type": "size", "name": "big", "min_gb": 1.0, "max_gb": 50.0},
        {"type": "year", "name": "old", "min": 1980, "max": 1999},
        {"type": "indexer_flag", "name": "free", "value": "freeleech"},
        {"type": "release_type", "name": "pack", "value": "season_pack"}
    ]})
}

pub(super) async fn run() -> Report {
    let w = World::build().await;
    let g = &w.g;

    let qualities = g.send(get("/api/v1/admin/qualities"), 200).await;
    assert!(qualities.json["items"]
        .as_array()
        .is_some_and(|q| !q.is_empty()));
    let size = put("/api/v1/admin/qualities/{key}").p("key", "webdl-1080p");
    let limits = json!({"min": 5.0, "preferred": 20.0, "max": null});
    g.send(size.clone().json(limits.clone()), 200).await;
    g.send(
        size.json(json!({"min": -1, "preferred": null, "max": null})),
        400,
    )
    .await;
    g.send(
        put("/api/v1/admin/qualities/{key}")
            .p("key", "vhs")
            .json(limits),
        404,
    )
    .await;
    let title = put("/api/v1/admin/qualities/{key}/title").p("key", "webdl-1080p");
    g.send(title.clone().json(json!({"title": "Web 1080"})), 200)
        .await;
    g.send(title.json(json!({"title": "x".repeat(500)})), 400)
        .await;
    g.send(
        put("/api/v1/admin/qualities/{key}/title")
            .p("key", "vhs")
            .json(json!({"title": "VHS"})),
        404,
    )
    .await;
    g.send(get("/api/v1/admin/qualities"), 200).await;
    g.send(
        delete("/api/v1/admin/qualities/{key}").p("key", "webdl-1080p"),
        204,
    )
    .await;
    g.send(delete("/api/v1/admin/qualities/{key}").p("key", "vhs"), 404)
        .await;

    let format = g
        .send(post("/api/v1/admin/custom-formats").json(formats()), 201)
        .await
        .s("id");
    g.send(post("/api/v1/admin/custom-formats").json(formats()), 409)
        .await;
    g.send(
        post("/api/v1/admin/custom-formats").json(json!({"name": "x", "conditions": []})),
        400,
    )
    .await;
    g.send(get("/api/v1/admin/custom-formats"), 200).await;
    g.send(
        get("/api/v1/admin/custom-formats/{id}").p("id", &format),
        200,
    )
    .await;
    let spare = json!({"name": "Spare", "conditions": [{"type": "resolution", "value": 720}]});
    let spare_id = g
        .send(
            post("/api/v1/admin/custom-formats").json(spare.clone()),
            201,
        )
        .await
        .s("id");
    let change = put("/api/v1/admin/custom-formats/{id}").p("id", &spare_id);
    g.send(change.clone().json(spare), 200).await;
    g.send(change.clone().json(formats()), 409).await;
    g.send(change.json(json!({"name": "", "conditions": []})), 400)
        .await;
    let test = post("/api/v1/admin/custom-format-tests");
    g.send(
        test.clone().json(json!({
            "name": "Batman.1989.Directors.Cut.German.1080p.WEB-DL.x265-GRP",
            "size_bytes": 4_000_000_000_i64, "flags": ["freeleech"], "format": formats()})),
        200,
    )
    .await;
    g.send(
        test.clone()
            .json(json!({"name": "Breaking.Bad.S01E01.720p.WEB-DL-GRP"})),
        200,
    )
    .await;
    g.send(test.json(json!({"name": ""})), 400).await;

    let mut hd = profile("HD");
    hd["scores"] = json!([{"format": format, "score": 25}]);
    hd["sizes"] = json!([{"quality": "webdl-1080p", "min": 1.0, "preferred": null, "max": 90.0}]);
    let made = g
        .send(post("/api/v1/admin/quality-profiles").json(hd.clone()), 201)
        .await;
    let id = made.s("id");
    let scored = json!({"name": "Batman.1989.1080p.WEB-DL.x265-GRP"});
    g.send(post("/api/v1/admin/custom-format-tests").json(scored), 200)
        .await;
    g.send(post("/api/v1/admin/quality-profiles").json(hd.clone()), 409)
        .await;
    g.send(
        post("/api/v1/admin/quality-profiles").json(json!({"name": "Empty", "items": []})),
        400,
    )
    .await;
    g.send(get("/api/v1/admin/quality-profiles"), 200).await;
    g.send(get("/api/v1/admin/quality-profiles/{id}").p("id", &id), 200)
        .await;
    let other = g
        .send(
            post("/api/v1/admin/quality-profiles").json(profile("SD")),
            201,
        )
        .await
        .s("id");
    let change = put("/api/v1/admin/quality-profiles/{id}").p("id", &other);
    g.send(change.clone().json(profile("Other")), 200).await;
    g.send(change.clone().json(hd), 409).await;
    g.send(change.json(json!({"name": "Empty", "items": []})), 400)
        .await;

    let library = "/api/v1/admin/libraries/{id}/quality-profile";
    g.send(get(library).p("id", &w.films), 200).await;
    g.send(
        put(library)
            .p("id", &w.films)
            .json(json!({"profile_id": id})),
        200,
    )
    .await;
    g.send(
        put(library)
            .p("id", &w.films)
            .json(json!({"profile_id": "nope"})),
        404,
    )
    .await;
    g.send(put(library).p("id", &w.films).json(json!({})), 400)
        .await;
    g.send(get(library).p("id", &w.films), 200).await;
    g.send(get("/api/v1/admin/library-profiles"), 200).await;

    // A profile a library uses needs a replacement to be deleted.
    let usage = "/api/v1/admin/quality-profiles/{id}/usage";
    g.send(get(usage).p("id", &id), 200).await;
    g.send(get(usage).p("id", "nope"), 404).await;
    let drop_hd = "/api/v1/admin/quality-profiles/{id}";
    g.send(delete(drop_hd).p("id", &id), 409).await;
    g.send(
        delete(drop_hd).p("id", &id).q(&format!("replacement={id}")),
        400,
    )
    .await;
    g.send(delete(library).p("id", &w.films), 204).await;

    // The stored defaults: ids, a library of its own kind.
    let defaults = "/api/v1/admin/acquisition-defaults";
    g.send(get(defaults), 200).await;
    g.send(
        put(defaults).json(
            json!({"profile_id": id, "movies_library_id": w.films, "shows_library_id": w.shows}),
        ),
        200,
    )
    .await;
    g.send(
        put(defaults).json(json!({"movies_library_id": w.shows})),
        400,
    )
    .await;
    g.send(put(defaults).json(json!({"profile_id": "nope"})), 404)
        .await;

    g.send(
        delete("/api/v1/admin/quality-profiles/{id}").p("id", &other),
        204,
    )
    .await;
    // A format a naming pattern names is not deleted.
    let mut naming = g.send(get("/api/v1/admin/naming"), 200).await.json;
    naming.as_object_mut().unwrap().remove("tokens");
    let mut named = naming.clone();
    named["movie_file"] = json!("{Movie Title} ({Release Year}) {Custom Format:Everything}");
    g.send(put("/api/v1/admin/naming").json(named), 200).await;
    g.send(
        delete("/api/v1/admin/custom-formats/{id}").p("id", &format),
        409,
    )
    .await;
    g.send(put("/api/v1/admin/naming").json(naming), 200).await;
    g.send(
        delete("/api/v1/admin/custom-formats/{id}").p("id", &format),
        204,
    )
    .await;
    w.g.report()
}
