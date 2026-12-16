//! Libraries: create, change, import, delete, scan and metadata refresh.

use serde_json::json;

use super::world::World;
use super::{delete, get, patch, post, Report};

pub(super) async fn run() -> Report {
    let w = World::build().await;
    let g = &w.g;
    let list = g.send(get("/api/v1/libraries"), 200).await;
    assert!(list.json["items"].as_array().is_some_and(|i| i.len() >= 3));
    g.send(get("/api/v1/libraries/{id}").p("id", &w.films), 200)
        .await;

    // Create: a bad kind, a path in use, a second root, then change and delete.
    let root = g.env.scratch_dir("extra");
    g.send(
        post("/api/v1/libraries")
            .json(json!({"name": "Extra", "kind": "movies", "root_path": root, "scan_schedule": "0 3 * * *"})),
        201,
    )
    .await;
    g.send(
        post("/api/v1/libraries").json(json!({"name": "Bad", "kind": "music", "root_path": root})),
        400,
    )
    .await;
    g.send(
        post("/api/v1/libraries")
            .json(json!({"name": "Twice", "kind": "movies", "root_path": root})),
        409,
    )
    .await;
    g.send(
        patch("/api/v1/libraries/{id}").p("id", &w.spare).json(
            json!({"name": "Spare films", "auto_metadata": false, "watch_together_sharing": true,
                         "scan_schedule": "6h"}),
        ),
        200,
    )
    .await;
    g.send(
        patch("/api/v1/libraries/{id}")
            .p("id", &w.spare)
            .json(json!({})),
        400,
    )
    .await;

    let found = g
        .send(
            get("/api/v1/libraries/import/preview").q(&format!("path={}", w.films_dir.display())),
            200,
        )
        .await;
    assert!(found.json.get("items").is_some());
    let parent = w.films_dir.parent().expect("parent").display().to_string();
    g.send(
        get("/api/v1/libraries/import/preview").q(&format!("path={parent}")),
        200,
    )
    .await;
    // A disk with several libraries.
    let disk = g.env.scratch_dir("disk");
    for file in [
        "Movies/Heat (1995)/Heat (1995).mkv",
        "Movies/Ran (1985)/Ran (1985).mkv",
        "TV Shows/Dark/Season 01/Dark - S01E01.mkv",
        "TV Shows/Lost/Season 01/Lost - S01E01.mkv",
        "_old/a.mkv",
    ] {
        let path = disk.join(file);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        std::fs::write(path, "x").expect("write");
    }
    g.send(
        get("/api/v1/libraries/import/preview").q(&format!("path={}", disk.display())),
        200,
    )
    .await;
    g.send(
        get("/api/v1/libraries/import/preview").q("path=/no/such/folder"),
        404,
    )
    .await;
    g.send(get("/api/v1/libraries/import/preview"), 400).await;
    let more = g.env.scratch_dir("more");
    g.send(
        post("/api/v1/libraries/import").json(json!({"items": [
            {"name": "More", "kind": "shows", "root_path": more},
            {"name": "Again", "kind": "movies", "root_path": w.films_dir},
            {"name": "Nowhere", "kind": "movies", "root_path": "/no/such/folder"}
        ]})),
        200,
    )
    .await;
    g.send(
        post("/api/v1/libraries/import").json(json!({"items": []})),
        400,
    )
    .await;

    g.send(get("/api/v1/libraries/{id}/files").p("id", &w.films), 200)
        .await;
    g.send(
        get("/api/v1/libraries/{id}/files")
            .p("id", &w.films)
            .q("state=failed&limit=10&after=a"),
        200,
    )
    .await;
    g.send(
        get("/api/v1/libraries/{id}/files")
            .p("id", &w.films)
            .q("state=odd"),
        400,
    )
    .await;

    g.send(post("/api/v1/libraries/{id}/scan").p("id", &w.spare), 202)
        .await;
    g.send(get("/api/v1/libraries/{id}/scan").p("id", &w.spare), 200)
        .await;
    g.send(get("/api/v1/libraries/{id}/scan").p("id", &w.films), 200)
        .await;
    g.send(
        post("/api/v1/libraries/{id}/metadata/refresh").p("id", &w.spare),
        202,
    )
    .await;
    g.send(
        get("/api/v1/libraries/{id}/metadata/refresh").p("id", &w.films),
        200,
    )
    .await;

    // Files are not deleted below a root that is no full path.
    let mut odd = moss_catalog::Library {
        name: "Odd".to_string(),
        kind: "movies".to_string(),
        root_path: "no-such-folder".to_string(),
        ..moss_catalog::Library::default()
    };
    let store = &g.env.app.store;
    store.create_library(&mut odd).await.expect("library");
    g.send(
        delete("/api/v1/libraries/{id}")
            .p("id", &odd.id)
            .q("delete_files=true"),
        400,
    )
    .await;

    // Deleting needs no running job; the library "more" never scanned.
    let removable = g.send(get("/api/v1/libraries").q(""), 200).await.json["items"]
        .as_array()
        .and_then(|items| items.iter().find(|l| l["name"] == "More"))
        .and_then(|l| l["id"].as_str())
        .expect("imported library")
        .to_string();
    g.send(delete("/api/v1/libraries/{id}").p("id", &removable), 204)
        .await;
    let doomed = g.env.scratch_dir("doomed");
    std::fs::write(doomed.join("A (2000).mkv"), "x").expect("file");
    let made = g
        .send(
            post("/api/v1/libraries")
                .json(json!({"name": "Doomed", "kind": "movies", "root_path": doomed})),
            201,
        )
        .await;
    let id = made.s("id");
    // Without the refresh that follows a scan.
    let quiet = patch("/api/v1/libraries/{id}").p("id", &id);
    g.send(quiet.json(json!({"auto_metadata": false})), 200)
        .await;
    World::job(g, &format!("/api/v1/libraries/{id}/scan")).await;
    g.send(
        delete("/api/v1/libraries/{id}")
            .p("id", &id)
            .q("delete_files=true"),
        200,
    )
    .await;
    w.g.report()
}
