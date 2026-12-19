//! Administration: settings, dashboard, file browser,
//! naming and renaming, and the other read-only admin views.

use serde_json::json;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use super::world::World;
use super::{get, patch, post, put, Gate, Report};
use crate::app::Deps;
use crate::tls::{self, testing::TestCert};
use moss_platform::background::Background;

/// The HTTPS status while it is off, on, and on with files that do not fit.
async fn tls(g: &super::Gate) {
    let status = || get("/api/v1/admin/server/tls");
    let off = g.send(status(), 200).await;
    assert_eq!(off.json["enabled"], false);
    let dir = g.env.scratch_dir("tls");
    let files = TestCert::write(&dir, &["media.test"]);
    let running = tls::Settings {
        on: true,
        http_addr: "127.0.0.1:0".into(),
        port: 0,
        cert: files.cert.clone(),
        key: files.key.clone(),
    };
    let background = Background::new();
    let started = g.env.app.tls.start(&running, &background).await;
    let (_listener, certificate) = started.expect("start").expect("on");
    let on = g.send(status(), 200).await;
    assert_eq!(on.json["certificate"]["names"], json!(["media.test"]));
    std::fs::write(&files.cert, "").expect("write");
    certificate.reload();
    let stale = g.send(status(), 200).await;
    assert!(
        stale
            .s("load_error")
            .starts_with(moss_platform::config::tls::CERT),
        "{}",
        stale.json
    );
    background.close(std::time::Duration::ZERO).await;
}

/// A process that can restart itself: the route calls the hook once for an
/// admin and never for anyone else.
pub(super) async fn restart() -> Report {
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&calls);
    let deps = Deps {
        restart: Some(Arc::new(move || {
            counted.fetch_add(1, Ordering::SeqCst);
        })),
        ..Deps::default()
    };
    let g = Gate::with(deps, |_| {}).await;
    let config = g.send(get("/api/v1/admin/config"), 200).await;
    assert_eq!(config.json["can_restart"], true);
    g.send(post("/api/v1/admin/server/restart").anon(), 401)
        .await;
    g.send(post("/api/v1/admin/server/restart").viewer(), 403)
        .await;
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    g.send(post("/api/v1/admin/server/restart"), 202).await;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    g.report()
}

pub(super) async fn run() -> Report {
    let w = World::build().await;
    let g = &w.g;
    let config = g.send(get("/api/v1/admin/config"), 200).await;
    assert!(config.json["settings"].is_array() || config.json.is_object());
    // This process cannot restart itself: the route is not there.
    assert_eq!(config.json["can_restart"], false);
    g.send(post("/api/v1/admin/server/restart"), 404).await;
    g.send(
        patch("/api/v1/admin/config").json(json!({"KOWNIP_SEARCH_ONLINE_PER_MINUTE": 7})),
        200,
    )
    .await;
    g.send(
        patch("/api/v1/admin/config").json(json!({"KOWNIP_SEARCH_ONLINE_PER_MINUTE": -4})),
        400,
    )
    .await;
    g.send(
        patch("/api/v1/admin/config").json(json!({"no.such.key": 1})),
        400,
    )
    .await;
    let stale = g.stale_admin("stale").await;
    let refused = g
        .send(
            patch("/api/v1/admin/config")
                .token(&stale)
                .json(json!({"KOWNIP_ACCOUNTS_SIGNIN_METHODS": "password"})),
            403,
        )
        .await;
    assert_eq!(refused.json["error"]["code"], "recent_sign_in_required");
    // The only admin here has no passkey: passwords cannot go off.
    let refused = g
        .send(
            patch("/api/v1/admin/config")
                .json(json!({"KOWNIP_ACCOUNTS_SIGNIN_METHODS": "passkey"})),
            409,
        )
        .await;
    assert_eq!(refused.json["error"]["code"], "sign_in_lockout");
    g.send(get("/api/v1/admin/dashboard").q("jobs=3&activity=3"), 200)
        .await;
    g.send(get("/api/v1/admin/dashboard").q("jobs=99"), 400)
        .await;
    g.send(get("/api/v1/activity").q("limit=5"), 200).await;
    g.send(get("/api/v1/activity").q("limit=0"), 400).await;
    g.send(get("/api/v1/admin/fs"), 200).await;
    g.send(
        get("/api/v1/admin/fs").q(&format!("path={}", w.films_dir.display())),
        200,
    )
    .await;
    g.send(get("/api/v1/admin/fs").q("path=/no/such/dir"), 404)
        .await;
    g.send(get("/api/v1/admin/fs").q("path=relative"), 400)
        .await;
    g.send(get("/api/v1/admin/metrics").q("window=1h&step=1m"), 200)
        .await;
    g.send(get("/api/v1/admin/metrics").q("step=2s"), 400).await;
    g.send(get("/api/v1/admin/streams"), 200).await;
    g.send(get("/api/v1/admin/images/usage"), 200).await;
    g.send(
        get("/api/v1/admin/search").q("q=batman&kind=file&limit=3"),
        200,
    )
    .await;
    g.send(get("/api/v1/admin/search").q("q=seconds"), 200)
        .await;
    g.send(get("/api/v1/admin/search"), 400).await;
    g.send(get("/api/v1/admin/transcode/hardware"), 200).await;
    tls(g).await;
    g.send(get("/api/v1/admin/tags"), 200).await;
    g.send(get("/api/v1/admin/library-profiles"), 200).await;

    g.send(get("/api/v1/admin/naming"), 200).await;
    let naming = json!({"movie_file": "{Movie Title} ({Release Year})", "replace_illegal": true,
                        "colon": "dash", "multi_episode": "range"});
    g.send(put("/api/v1/admin/naming").json(naming.clone()), 200)
        .await;
    g.send(
        put("/api/v1/admin/naming").json(json!({"colon": "sideways"})),
        400,
    )
    .await;
    g.send(
        post("/api/v1/admin/naming/test").json(json!({"config": naming, "movie_id": w.batman})),
        200,
    )
    .await;
    g.send(
        post("/api/v1/admin/naming/test").json(json!({"episode_id": w.episode})),
        200,
    )
    .await;
    g.send(
        post("/api/v1/admin/naming/test").json(json!({"movie_id": "ghost"})),
        404,
    )
    .await;
    g.send(
        post("/api/v1/admin/naming/test").json(json!({"config": {"colon": 4}})),
        400,
    )
    .await;
    // A film with another name, and the subtitle beside it.
    let folder = w.films_dir.join("Batman Returns (1992)");
    std::fs::write(folder.join("Batman Returns (1992).en.srt"), "1").expect("write");
    let names = json!({"movie_file": "{Movie Title} - {Release Year}"});
    g.send(put("/api/v1/admin/naming").json(names), 200).await;
    let preview = g
        .send(
            post("/api/v1/admin/libraries/{id}/rename-preview")
                .p("id", &w.films)
                .json(json!({"folders": true})),
            200,
        )
        .await;
    g.send(
        post("/api/v1/admin/libraries/{id}/rename-preview").p("id", &w.shows),
        200,
    )
    .await;
    g.send(
        post("/api/v1/admin/libraries/{id}/rename")
            .p("id", &w.films)
            .json(json!({"plan_id": preview.s("plan_id")})),
        200,
    )
    .await;
    g.send(
        post("/api/v1/admin/libraries/{id}/rename")
            .p("id", &w.films)
            .json(json!({"plan_id": "stale"})),
        404,
    )
    .await;
    // A part that cannot be read does not take the dashboard down.
    let db = &g.env.app.db;
    db.query("ALTER TABLE jobs RENAME TO no_jobs")
        .execute(db)
        .await
        .expect("rename");
    g.send(get("/api/v1/admin/dashboard"), 200).await;
    w.g.report()
}
