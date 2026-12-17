//! Indexers, download clients, path mappings, release searches, grabs, the
//! download queue and the blocklist.

use serde_json::{json, Value};

use super::market::{self, Shop};
use super::{delete, get, post, put, Report};
use moss_acquisition::health::Health;
use moss_download::engine_usenet::{Pause, Server};
use moss_download::indexer::client::FetchError;
use moss_download::usenet_testkit::{mkv, nzb_of, posted};
use moss_download::Verify;
use moss_platform::timestamp::Timestamp;

fn without(mut body: Value, field: &str) -> Value {
    body.as_object_mut().expect("an object").remove(field);
    body
}

pub(super) async fn indexers() -> Report {
    let s = Shop::open().await;
    let g = &s.w.g;
    let template = "/api/v1/admin/indexers/{id}";
    let mut full = market::indexer("Full", &s.market);
    full["download_client_id"] = json!(s.client);
    let id = g
        .send(post("/api/v1/admin/indexers").json(full.clone()), 201)
        .await
        .s("id");
    g.send(post("/api/v1/admin/indexers").json(full.clone()), 409)
        .await;
    g.send(
        post("/api/v1/admin/indexers").json(without(full.clone(), "kind")),
        400,
    )
    .await;
    g.send(post("/api/v1/admin/indexer-tests").json(full.clone()), 200)
        .await;
    let mut saved = without(full.clone(), "api_key");
    saved["id"] = json!(id);
    g.send(post("/api/v1/admin/indexer-tests").json(saved.clone()), 200)
        .await;
    saved["id"] = json!("nope");
    g.send(post("/api/v1/admin/indexer-tests").json(saved), 404)
        .await;
    let mut dead = full.clone();
    dead["base_url"] = json!(format!(
        "http://127.0.0.1:{}",
        moss_mock::http::closed_port().await
    ));
    g.send(post("/api/v1/admin/indexer-tests").json(dead), 200)
        .await;
    g.send(
        post("/api/v1/admin/indexer-tests").json(json!({"name": "x"})),
        400,
    )
    .await;
    Health::new(g.env.app.db.clone())
        .failed(&id, &FetchError::Http(503), Timestamp::now())
        .await
        .expect("a failure");
    // With its capabilities and a pause.
    g.send(get("/api/v1/admin/indexers"), 200).await;
    g.send(get(template).p("id", &id), 200).await;
    g.send(post("/api/v1/admin/indexers/{id}/resume").p("id", &id), 200)
        .await;
    full["priority"] = json!(3);
    g.send(put(template).p("id", &id).json(full.clone()), 200)
        .await;
    g.send(
        put(template)
            .p("id", &id)
            .json(market::indexer("Feed", &s.market)),
        409,
    )
    .await;
    g.send(put(template).p("id", &id).json(json!({"name": "x"})), 400)
        .await;
    g.send(delete(template).p("id", &id), 204).await;

    let search = post("/api/v1/admin/release-searches");
    let movie = json!({"kind": "movie", "title": "Batman", "year": 1989, "imdb_id": "tt0096895",
                       "tmdb_id": 268, "runtime_minutes": 126, "profile_id": s.profile});
    // One indexer answers from its cache, one is paused after a failure, and
    // one has no requests left. Each release has a custom format.
    let closed = moss_mock::http::closed_port().await;
    let mut cache = market::indexer("Cache", &s.market);
    cache["cache_minutes"] = json!(30);
    let mut used_up = market::indexer("Used up", &s.market);
    used_up["query_limit"] = json!(1);
    let mut dead = market::indexer("Dead", &s.market);
    dead["base_url"] = json!(format!("http://127.0.0.1:{closed}"));
    for indexer in [cache, used_up, dead] {
        let made = post("/api/v1/admin/indexers").json(indexer);
        g.send(made, 201).await;
    }
    let format = json!({"name": "Web", "conditions": [{"type": "source", "value": "web-dl"}]});
    let format = post("/api/v1/admin/custom-formats").json(format);
    g.send(format, 201).await;
    g.send(search.clone().json(movie.clone()), 200).await;
    let found = g.send(search.clone().json(movie.clone()), 200).await;
    assert!(
        found.json["releases"]
            .as_array()
            .is_some_and(|r| r.len() > 1),
        "{}",
        found.json
    );
    g.send(
        search.clone().json(
            json!({"kind": "episode", "title": "Breaking Bad", "season": 1,
            "episode": 1, "tvdb_id": 81189, "refresh": true, "profile_id": s.profile}),
        ),
        200,
    )
    .await;
    let mut unknown = movie.clone();
    unknown["profile_id"] = json!("nope");
    g.send(search.clone().json(unknown), 404).await;
    g.send(search.json(json!({"kind": "song"})), 400).await;
    s.w.g.report()
}

pub(super) async fn download_clients() -> Report {
    let s = Shop::open().await;
    let g = &s.w.g;
    let template = "/api/v1/admin/download-clients/{id}";
    // A built-in Usenet client that nothing answers for.
    let port = moss_mock::http::closed_port().await;
    let usenet = json!({"name": "News", "kind": "usenet", "host": "127.0.0.1", "port": port,
        "username": "u", "secret": "p", "priority": 50, "connections": 2, "on_demand": true, "tags": ["fast"],
        "idle_connections": 1});
    let news = g
        .send(
            post("/api/v1/admin/download-clients").json(usenet.clone()),
            201,
        )
        .await
        .s("id");
    g.send(
        post("/api/v1/admin/download-clients").json(usenet.clone()),
        409,
    )
    .await;
    g.send(
        post("/api/v1/admin/download-clients").json(json!({"name": "x"})),
        400,
    )
    .await;

    // The Downloader page: one Usenet server that nothing answers, and a job that fails
    // for it at once (no wait between tries). No built-in torrent client is on.
    let runtime = &g.env.app.usenet_runtime;
    let provider = Server {
        host: "127.0.0.1".into(),
        port,
        tls: false,
        username: "u".into(),
        password: "p".into(),
        connections: 2,
        fast_start: Default::default(),
    };
    let settled = std::sync::Arc::new(tokio::sync::Notify::new());
    let hook = std::sync::Arc::clone(&settled);
    runtime.on_settled(move || hook.notify_one());
    let engine = runtime.engine(&provider).await.expect("the engine");
    engine.set_retry_delays(Vec::new());
    let nzb = nzb_of(&[posted("gate", "movie.mkv", &mkv(20_000), 1_700_000_000)]);
    engine
        .add(&nzb, "Gate.Movie", "kownip", false, Verify::Header)
        .expect("a job");
    settled.notified().await;
    let downloader = g.send(get("/api/v1/admin/downloader"), 200).await;
    let queue = &downloader.json["usenet"];
    assert_eq!(downloader.json["torrent"], Value::Null);
    assert_eq!(queue["servers"][0]["client_ids"], json!([news]));
    assert_eq!(queue["jobs"][0]["state"], "failed", "{queue}");
    assert_eq!(queue["warnings"][0]["level"], "error", "{queue}");
    runtime.set_pause(Some(Pause::Until(
        std::time::SystemTime::now() + std::time::Duration::from_secs(3600),
    )));
    let paused = g.send(get("/api/v1/admin/downloader"), 200).await;
    assert_eq!(paused.json["usenet"]["paused"], true);
    assert!(
        paused.json["usenet"]["resume_at"].is_string(),
        "{}",
        paused.json
    );
    runtime.set_pause(None);

    let torrent = json!({"name": "Q", "kind": "qbittorrent", "host": "127.0.0.1", "port": port,
                         "seed_ratio": 1.5, "seed_minutes": 60});
    let qbit = g
        .send(
            post("/api/v1/admin/download-clients").json(torrent.clone()),
            201,
        )
        .await
        .s("id");
    g.send(get("/api/v1/admin/download-clients"), 200).await;
    g.send(get(template).p("id", &news), 200).await;
    g.send(put(template).p("id", &qbit).json(torrent.clone()), 200)
        .await;
    g.send(put(template).p("id", &qbit).json(usenet.clone()), 409)
        .await;
    g.send(put(template).p("id", &qbit).json(json!({"name": "x"})), 400)
        .await;

    let sab = market::sabnzbd("SAB", s.market.port);
    let folder = g.env.scratch_dir("downloads");
    let mapping = json!({"host": "127.0.0.1", "remote_path": "/downloads", "local_path": folder});
    let mappings = "/api/v1/admin/remote-path-mappings";
    let id = g
        .send(post(mappings).json(mapping.clone()), 201)
        .await
        .s("id");
    g.send(post(mappings).json(mapping.clone()), 409).await;
    g.send(
        post(mappings).json(json!({"host": "", "remote_path": "", "local_path": ""})),
        400,
    )
    .await;
    let mut other = mapping.clone();
    other["remote_path"] = json!("/other");
    let spare = g
        .send(post(mappings).json(other.clone()), 201)
        .await
        .s("id");
    g.send(get(mappings), 200).await;
    let change = put("/api/v1/admin/remote-path-mappings/{id}").p("id", &spare);
    g.send(change.clone().json(other), 200).await;
    g.send(change.clone().json(mapping), 409).await;
    g.send(
        change.json(json!({"host": "", "remote_path": "", "local_path": ""})),
        400,
    )
    .await;
    g.send(
        delete("/api/v1/admin/remote-path-mappings/{id}").p("id", &spare),
        204,
    )
    .await;

    let test = post("/api/v1/admin/download-client-tests");
    let ok = g.send(test.clone().json(sab.clone()), 200).await;
    assert_eq!(ok.json["ok"], json!(true), "{}", ok.json);
    let failed = g.send(test.clone().json(torrent), 200).await;
    assert_eq!(failed.json["ok"], json!(false), "{}", failed.json);
    g.send(test.clone().json(json!({"name": "x"})), 400).await;
    let mut gone = without(sab, "secret");
    gone["id"] = json!("nope");
    g.send(test.json(gone), 404).await;
    g.send(
        delete("/api/v1/admin/remote-path-mappings/{id}").p("id", &id),
        204,
    )
    .await;

    g.send(
        post("/api/v1/admin/grabs").json(s.release("batman", "Batman.1989.1080p.WEB-DL")),
        201,
    )
    .await;
    let items = g
        .send(
            get("/api/v1/admin/download-clients/{id}/items").p("id", &s.client),
            200,
        )
        .await;
    assert!(
        items.json["items"].as_array().is_some_and(|i| i.len() > 1),
        "{}",
        items.json
    );
    g.send(
        get("/api/v1/admin/download-clients/{id}/items").p("id", &qbit),
        502,
    )
    .await;

    let store = "/api/v1/admin/download-clients/{id}/fast-start";
    g.send(get(store).p("id", &news), 200).await;
    g.send(get(store).p("id", &s.client), 409).await;
    g.send(delete(store).p("id", &news), 204).await;
    g.send(delete(store).p("id", &s.client), 409).await;

    // Dune from World::boot streams from the built-in Usenet source, so deleting the sole
    // Usenet client leaves it without a provider.
    let lost = g
        .send(
            get("/api/v1/admin/download-clients/{id}/dependents").p("id", &news),
            200,
        )
        .await;
    assert_eq!(lost.json["files"], json!(1), "{}", lost.json);
    g.send(delete(template).p("id", &news), 409).await;
    g.send(delete(template).p("id", &news).q("dependents=later"), 400)
        .await;
    g.send(delete(template).p("id", &news).q("dependents=keep"), 204)
        .await;
    s.w.g.report()
}

pub(super) async fn downloader() -> Report {
    let s = Shop::open().await;
    let g = &s.w.g;
    let settings = "/api/v1/admin/downloader/settings";
    let pause = "/api/v1/admin/downloader/pause";
    let defaults = g.send(get(settings), 200).await;
    assert_eq!(
        defaults.json["verify"],
        json!("header"),
        "{}",
        defaults.json
    );
    let body = json!({"speed_limit_bytes_per_second": 5_000_000, "verify": "full", "repair": "off",
        "on_unhealthy": "nothing", "fast_start": {"fast_start": false},
        "prefetch": {"prefetch_hover": false, "prefetch_connections": 3}});
    let saved = g.send(put(settings).json(body), 200).await;
    assert_eq!(saved.json["verify"], json!("full"), "{}", saved.json);
    let read = g.send(get(settings), 200).await;
    assert_eq!(read.json, saved.json);
    g.send(
        put(settings).json(json!({"speed_limit_bytes_per_second": 1})),
        400,
    )
    .await;
    g.send(put(settings).json(json!({"verify": "never"})), 400)
        .await;

    let paused = g.send(put(pause).json(json!({"minutes": 15})), 200).await;
    assert_eq!(paused.json["paused"], json!(true), "{}", paused.json);
    assert!(paused.json["resume_at"].is_string(), "{}", paused.json);
    let held = g.send(put(pause).json(json!({"minutes": null})), 200).await;
    assert_eq!(held.json["resume_at"], json!(null), "{}", held.json);
    g.send(put(pause).json(json!({"minutes": 0})), 400).await;
    g.send(put(pause).json(json!({"minutes": 1441})), 400).await;
    let resumed = g.send(delete(pause), 200).await;
    assert_eq!(resumed.json, json!({"paused": false, "resume_at": null}));
    s.w.g.report()
}

pub(super) async fn grabs() -> Report {
    let s = Shop::open().await;
    let (w, g) = (&s.w, &s.w.g);
    let grabs = "/api/v1/admin/grabs";
    let grab = "/api/v1/admin/grabs/{id}";
    let mut release = s.release("pilot", "Breaking.Bad.S01E01.1080p.WEB-DL-GRP");
    release["target"] = json!({"kind": "episode", "library_id": w.shows, "title": "Breaking Bad",
        "year": 2008, "tmdb_id": 1396, "tvdb_id": 81189, "imdb_id": "tt0903747", "title_id": w.series,
        "season": 1, "episodes": [{"number": 1, "id": w.episode, "title": "Pilot", "absolute": 1}]});
    let first = g.send(post(grabs).json(release.clone()), 201).await.s("id");
    g.send(post(grabs).json(release), 409).await;
    g.send(
        post(grabs).json(json!({"title": "x", "protocol": "usenet"})),
        400,
    )
    .await;
    g.send(
        post(grabs).json(s.release("broken", "Broken.2020.1080p.WEB-DL")),
        502,
    )
    .await;
    let film = s.release("batman", "Batman.1989.1080p.WEB-DL-GRP");
    let second = g.send(post(grabs).json(film), 201).await.s("id");

    let page = g.send(get(grabs).q("limit=1"), 200).await;
    g.send(
        get(grabs).q(&format!("limit=1&cursor={}", page.s("next_cursor"))),
        200,
    )
    .await;
    g.send(get(grabs).q("state=grabbed"), 200).await;
    g.send(get(grabs).q("limit=0"), 400).await;
    g.send(get(grab).p("id", &first), 200).await;
    let title = get("/api/v1/titles/{id}/acquisition").p("id", &w.series);
    g.send(title, 200).await;
    let queue = g.send(get("/api/v1/admin/download-queue"), 200).await;
    assert!(
        queue.json["items"].as_array().is_some_and(|i| i.len() == 2),
        "{}",
        queue.json
    );
    for verb in [
        "/api/v1/admin/grabs/{id}/pause",
        "/api/v1/admin/grabs/{id}/resume",
    ] {
        g.send(post(verb).p("id", &first), 204).await;
    }

    // A failed import can be tried again; a removed grab is closed.
    let set = async |id: &str, state: &str| {
        moss_acquisition::grab::GrabStore::new(g.env.app.db.clone())
            .put_state(id, state, Some("no video file"), Timestamp::now())
            .await
            .expect("state");
    };
    set(&second, "import_failed").await;
    g.send(get(grab).p("id", &second), 200).await;
    g.send(
        post("/api/v1/admin/grabs/{id}/import").p("id", &second),
        202,
    )
    .await;
    g.send(delete(grab).p("id", &first).q("blocklist=true"), 400)
        .await;
    g.send(
        delete(grab)
            .p("id", &first)
            .q("blocklist=search&removal=remove"),
        204,
    )
    .await;
    g.send(delete(grab).p("id", &first), 409).await;
    for verb in [
        "/api/v1/admin/grabs/{id}/import",
        "/api/v1/admin/grabs/{id}/pause",
        "/api/v1/admin/grabs/{id}/resume",
    ] {
        g.send(post(verb).p("id", &first), 409).await;
    }
    let blocked = g.send(get("/api/v1/admin/blocklist"), 200).await;
    let entry = blocked.json["items"][0]["id"]
        .as_str()
        .expect("a blocked release")
        .to_string();
    g.send(delete("/api/v1/admin/blocklist/{id}").p("id", &entry), 204)
        .await;
    s.w.g.report()
}
