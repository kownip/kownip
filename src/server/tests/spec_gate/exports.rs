//! Files for other apps: access keys, the `/x/` URLs, the WebDAV share and the
//! `.strm` export.

use base64::Engine as _;
use serde_json::{json, Value};

use super::world::World;
use super::{delete, get, patch, post, Gate, Report, Req};
use moss_files::{core::keys, jobs::strm};
use moss_platform::secrets::Secret;

async fn set(g: &Gate, settings: Value) {
    g.send(patch("/api/v1/admin/config").json(settings), 200)
        .await;
}

pub(super) async fn run() -> Report {
    let w = World::build().await;
    let g = &w.g;
    let keys = "/api/v1/admin/access-keys";
    let admin = g.env.user_id("admin").await;
    let key = g
        .send(
            post(keys).json(json!({"name": "Infuse", "user_id": admin})),
            201,
        )
        .await;
    g.send(post(keys).json(json!({"name": "", "user_id": admin})), 400)
        .await;
    let stale = g.stale_admin("stale").await;
    let refused = g
        .send(
            post(keys)
                .token(&stale)
                .json(json!({"name": "Infuse", "user_id": admin})),
            403,
        )
        .await;
    assert_eq!(refused.json["error"]["code"], "recent_sign_in_required");
    let (id, secret) = (key.s("id"), key.s("secret"));

    let mac_key = keys::MacKey::of(&Secret::new(secret.clone()));
    let x = |file: &str| {
        let mac = keys::mac(&mac_key, file);
        get("/x/{key}/{mac}/{file}/{name}")
            .anon()
            .p("key", &id)
            .p("mac", mac)
            .p("file", file)
            .p("name", "a.mkv")
    };
    let whole = g.send(x(&w.batman_file), 200).await;
    g.send(x(&w.batman_file).header("range", "bytes=0-3"), 206)
        .await;
    g.send(x(&w.batman_file).header("range", "bytes=999999-"), 416)
        .await;
    g.send(
        x(&w.batman_file).header("if-none-match", &whole.header("etag")),
        304,
    )
    .await;
    g.send(x(super::UNKNOWN), 404).await;
    g.send(x(&w.dune_file), 503).await;
    let wrong = get("/x/{key}/{mac}/{file}/{name}")
        .anon()
        .p("key", &id)
        .p("mac", "wrong");
    g.send(wrong.p("file", &w.batman_file).p("name", "a.mkv"), 401)
        .await;
    g.send(get(keys), 200).await;

    let basic = base64::engine::general_purpose::STANDARD.encode(format!("infuse:{secret}"));
    let dav = |path: &str| -> Req {
        get("/dav/library/{path}")
            .anon()
            .p("path", path)
            .header("authorization", &format!("Basic {basic}"))
    };
    let film = "Films/Batman (1989)/Batman (1989).mkv";
    g.send(dav(film), 404).await;
    set(g, json!({"KOWNIP_EXPORT_WEBDAV_ENABLED": "true"})).await;
    let whole = g.send(dav(film), 200).await;
    g.send(dav(film).header("range", "bytes=0-3"), 206).await;
    g.send(dav(film).header("range", "bytes=999999-"), 416)
        .await;
    g.send(
        dav(film).header("if-none-match", &whole.header("etag")),
        304,
    )
    .await;
    g.send(dav("Films/nothing.mkv"), 404).await;
    g.send(dav("Films"), 405).await;
    g.send(dav("Films").wire("DELETE"), 405).await;
    g.send(dav("Films").wire("PROPFIND").header("depth", "1"), 207)
        .await;
    g.send(dav("Films").wire("PROPFIND"), 403).await;
    g.send(dav("Films").wire("PROPFIND").header("depth", "two"), 400)
        .await;
    g.send(get("/dav/library/{path}").anon().p("path", film), 401)
        .await;

    let rebuild = post("/api/v1/admin/exports/strm/rebuild");
    g.send(rebuild.clone(), 409).await;
    let run = post("/api/v1/admin/schedules/{id}/run").p("id", "export.strm");
    g.send(run.clone(), 409).await;
    let folder = g.env.scratch_dir("strm");
    let on = [
        (strm::DIR_KEY, folder.display().to_string()),
        (strm::KEY_KEY, id.clone()),
        (strm::BASE_URL_KEY, "http://127.0.0.1:8080".to_string()),
        (strm::ENABLED_KEY, "true".to_string()),
    ];
    set(
        g,
        on.into_iter()
            .map(|(k, v)| (k.to_string(), v.into()))
            .collect::<serde_json::Map<_, _>>()
            .into(),
    )
    .await;
    g.send(rebuild, 202).await;
    g.send(run, 202).await;
    g.send(get("/api/v1/admin/schedules"), 200).await;
    set(g, json!({strm::ENABLED_KEY: "false"})).await;
    g.send(delete("/api/v1/admin/access-keys/{id}").p("id", &id), 204)
        .await;
    g.send(get(keys), 200).await;
    w.g.report()
}
