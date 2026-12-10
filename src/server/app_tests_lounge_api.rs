//! The Lounge Rooms HTTP API over a real app.

use http::Method;
use serde_json::{json, Value};

use moss_playback::lounge::room::{Access, Command, SettingsPatch};

use super::app_tests::{new_env, Env};
use super::app_tests_lounge::{connect, movie};

const ROOMS: &str = "/api/v1/lounges";

/// Signs in `names` and grants them (and only them) the library.
async fn viewers(env: &mut Env, names: &[&str], lib: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for name in names {
        let token = env.sign_in(name, false).await;
        out.push((token, env.user_id(name).await));
    }
    let ids: Vec<String> = out.iter().map(|(_, id)| id.clone()).collect();
    env.app
        .access
        .set_library_access(lib, &[], &ids)
        .await
        .expect("grant");
    out
}

async fn create(env: &Env, token: &str, body: Value) -> (u16, Value) {
    let (status, body, _) = env
        .call_with(Some(token), Method::POST, ROOMS, Some(body))
        .await;
    (status, body)
}

async fn get(env: &Env, token: &str, path: &str) -> (u16, Value) {
    let (status, body, _) = env.call_with(Some(token), Method::GET, path, None).await;
    (status, body)
}

/// Connects the host's device and sets the room's access, waiting for it.
async fn set_access(
    env: &Env,
    room: &str,
    host: &str,
    access: Access,
) -> moss_playback::lounge::actor::Connection {
    let handle = env.app.lounges.by_id(room).expect("room");
    let conn = handle.connect(connect("h", host)).await.expect("host");
    conn.send(Command::SetSettings(SettingsPatch {
        access: Some(access),
        ..SettingsPatch::default()
    }))
    .await;
    for _ in 0..100 {
        if handle.snapshot_now().settings.access == access {
            return conn;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("access did not change");
}

#[tokio::test]
async fn create_checks_visibility_name_and_one_room() {
    let mut env = new_env().await;
    let lib = env.create_library("Films", moss_catalog::KIND_MOVIES).await;
    let heat = movie(&env, &lib, "Heat").await;
    let (outsider, _) = {
        let token = env.sign_in("outsider", false).await;
        (token, env.user_id("outsider").await)
    };

    // No access to the library: the same 404 as playback.
    let (status, body) = create(&env, &outsider, json!({"item_id": heat})).await;
    assert_eq!(status, 404, "{body}");
    assert_eq!(body["error"]["code"], "not_found");
    let (status, _) = create(&env, &env.token.clone(), json!({"item_id": "nope"})).await;
    assert_eq!(status, 404);

    let admin = env.token.clone();
    let (status, body) = create(&env, &admin, json!({"item_id": heat, "name": " "})).await;
    assert_eq!(
        (status, body["error"]["code"].as_str()),
        (422, Some("bad_name"))
    );

    let (status, body) = create(
        &env,
        &admin,
        json!({"item_id": heat, "name": "Movie night"}),
    )
    .await;
    assert_eq!(status, 201, "{body}");
    assert_eq!(body["name"], "Movie night");
    assert_eq!(body["code"].as_str().map(str::len), Some(10));
    assert!(body["id"].as_str().is_some());

    let (status, body) = create(&env, &admin, json!({"item_id": heat})).await;
    assert_eq!(
        (status, body["error"]["code"].as_str()),
        (409, Some("user_in_room"))
    );

    // An item with no file.
    let store = &env.app.store;
    let mut bare = moss_catalog::Movie {
        library_id: lib.clone(),
        title: "Bare".into(),
        sort_title: "bare".into(),
        ..moss_catalog::Movie::default()
    };
    store.create_movie(&mut bare).await.expect("movie");
    let [(other_token, _)] = viewers(&mut env, &["other"], &lib)
        .await
        .try_into()
        .unwrap();
    let (status, body) = create(&env, &other_token, json!({"item_id": bare.id})).await;
    assert_eq!(
        (status, body["error"]["code"].as_str()),
        (422, Some("no_file"))
    );
}

#[tokio::test]
async fn the_list_shows_what_each_user_may_see_in_order() {
    let mut env = new_env().await;
    let lib = env.create_library("Films", moss_catalog::KIND_MOVIES).await;
    let heat = movie(&env, &lib, "Heat").await;
    let [(t_open, id_open), (t_closed, id_closed), (t_hidden, id_hidden), (t_watcher, _)] =
        <[_; 4]>::try_from(viewers(&mut env, &["ann", "bob", "cat", "watcher"], &lib).await)
            .unwrap();

    let mut rooms = Vec::new();
    let mut conns = Vec::new();
    for (token, id, name, access) in [
        (&t_open, &id_open, "Zed room", Access::Open),
        (&t_closed, &id_closed, "Alpha room", Access::Closed),
        (&t_hidden, &id_hidden, "Hidden room", Access::Hidden),
    ] {
        let (status, body) = create(&env, token, json!({"item_id": heat, "name": name})).await;
        assert_eq!(status, 201, "{body}");
        let room = body["id"].as_str().expect("id").to_string();
        conns.push(set_access(&env, &room, id, access).await);
        rooms.push(room);
    }

    // Two more people in the open room: the host's second device does not count, and is not named.
    let open = env.app.lounges.by_id(&rooms[0]).expect("room");
    conns.push(
        open.connect(connect("h2", &id_open))
            .await
            .expect("host again"),
    );
    conns.push(open.connect(connect("Bob", &id_closed)).await.expect("bob"));
    conns.push(open.connect(connect("Cat", &id_hidden)).await.expect("cat"));

    let (status, body) = get(&env, &t_watcher, ROOMS).await;
    assert_eq!(status, 200, "{body}");
    let items = body["items"].as_array().expect("items");
    let names: Vec<&str> = items.iter().map(|i| i["name"].as_str().unwrap()).collect();
    // Open first, then locked; the hidden room does not exist for them.
    assert_eq!(names, ["Zed room", "Alpha room"], "{body}");
    assert_eq!(items[0]["join"], "open");
    assert_eq!(items[0]["item"]["title"], "Heat");
    assert_eq!(items[0]["item"]["kind"], "movie");
    assert_eq!(items[0]["host"]["id"], id_open);
    assert_eq!(items[0]["member_count"], 3);
    assert_eq!(
        items[0]["members"],
        json!([{"id": id_closed, "name": "Bob"}, {"id": id_hidden, "name": "Cat"}])
    );
    assert_eq!(items[0]["full"], false);
    assert_eq!(items[1]["join"], "locked");
    assert!(
        items[1].get("item").is_none(),
        "a locked entry has no title"
    );

    // A member of the hidden room sees it, as invited, first.
    let (_, body) = get(&env, &t_hidden, ROOMS).await;
    let joins: Vec<(&str, &str)> = body["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| (i["name"].as_str().unwrap(), i["join"].as_str().unwrap()))
        .collect();
    assert_eq!(
        joins,
        [
            ("Hidden room", "invited"),
            ("Zed room", "open"),
            ("Alpha room", "locked")
        ]
    );
    drop(conns);
}

#[tokio::test]
async fn current_and_by_code() {
    let mut env = new_env().await;
    let lib = env.create_library("Films", moss_catalog::KIND_MOVIES).await;
    let heat = movie(&env, &lib, "Heat").await;
    let admin = env.token.clone();
    let [(t_other, _)] = viewers(&mut env, &["other"], &lib)
        .await
        .try_into()
        .unwrap();

    let (status, _) = get(&env, &admin, "/api/v1/lounges/current").await;
    assert_eq!(status, 404);
    let (_, made) = create(&env, &admin, json!({"item_id": heat})).await;
    let (status, current) = get(&env, &admin, "/api/v1/lounges/current").await;
    assert_eq!(status, 200, "{current}");
    assert_eq!(current["id"], made["id"]);
    assert_eq!(current["code"], made["code"]);
    assert_eq!(current["item"]["title"], "Heat");
    assert_eq!(get(&env, &t_other, "/api/v1/lounges/current").await.0, 404);

    // The preview takes the code in any case and with dashes.
    let code = made["code"].as_str().unwrap().to_lowercase();
    let dashed = format!("{}-{}", &code[..5], &code[5..]);
    let (status, preview) = get(&env, &t_other, &format!("/api/v1/lounges/by-code/{dashed}")).await;
    assert_eq!(status, 200, "{preview}");
    assert_eq!(preview["id"], made["id"]);
    assert_eq!(preview["item"]["title"], "Heat");
    assert_eq!(preview["member_count"], 1);
    assert!(preview["host"]["id"].is_string());

    // Unknown codes all look the same.
    let (s1, b1) = get(&env, &t_other, "/api/v1/lounges/by-code/NOSUCHCODE").await;
    let (s2, b2) = get(&env, &t_other, "/api/v1/lounges/by-code/OTHERWRONG").await;
    assert_eq!((s1, s2), (404, 404));
    // Each answer has its own request id; the rest is the same.
    let same = |mut body: serde_json::Value| {
        body["error"].as_object_mut().unwrap().remove("request_id");
        body
    };
    assert_eq!(same(b1), same(b2));
}

#[tokio::test]
async fn wrong_codes_are_rate_limited_per_user() {
    let mut env = new_env().await;
    let lib = env.create_library("Films", moss_catalog::KIND_MOVIES).await;
    let heat = movie(&env, &lib, "Heat").await;
    let admin = env.token.clone();
    let (_, made) = create(&env, &admin, json!({"item_id": heat})).await;
    let [(t_a, _), (t_b, _)] =
        <[_; 2]>::try_from(viewers(&mut env, &["user_a", "user_b"], &lib).await).unwrap();

    for i in 0..5 {
        let (status, _) = get(&env, &t_a, &format!("/api/v1/lounges/by-code/WRONG{i}")).await;
        assert_eq!(status, 404);
    }
    let right = format!("/api/v1/lounges/by-code/{}", made["code"].as_str().unwrap());
    let (status, body, headers) = env.call_with(Some(&t_a), Method::GET, &right, None).await;
    assert_eq!(status, 429, "{body}");
    assert_eq!(body["error"]["code"], "rate_limited");
    assert!(headers.contains_key("retry-after"));
    // Another user is not affected.
    assert_eq!(get(&env, &t_b, &right).await.0, 200);
}

#[tokio::test]
async fn the_admin_list_shows_hidden_rooms_and_needs_an_admin() {
    let mut env = new_env().await;
    let lib = env.create_library("Films", moss_catalog::KIND_MOVIES).await;
    let heat = movie(&env, &lib, "Heat").await;
    let [(t_host, id_host)] = viewers(&mut env, &["hosty"], &lib)
        .await
        .try_into()
        .unwrap();
    let (_, made) = create(&env, &t_host, json!({"item_id": heat, "name": "Secret"})).await;
    let room = made["id"].as_str().unwrap().to_string();
    let _conn = set_access(&env, &room, &id_host, Access::Hidden).await;

    let (status, body) = get(&env, &env.token.clone(), "/api/v1/admin/lounges").await;
    assert_eq!(status, 200, "{body}");
    let entry = &body["items"][0];
    assert_eq!(entry["id"], room);
    assert_eq!(entry["name"], "Secret");
    assert_eq!(entry["code"], made["code"]);
    assert_eq!(entry["item_id"], heat);
    assert_eq!(entry["access"], "hidden");
    assert_eq!(entry["phase"], "paused");
    assert_eq!(entry["host"]["id"], id_host);
    assert_eq!(entry["members"][0]["user_id"], id_host);
    assert_eq!(entry["members"][0]["connected"], true);

    assert_eq!(get(&env, &t_host, "/api/v1/admin/lounges").await.0, 403);
}

#[tokio::test]
async fn invitable_lists_other_enabled_users_for_a_host() {
    let mut env = new_env().await;
    let lib = env.create_library("Films", moss_catalog::KIND_MOVIES).await;
    let heat = movie(&env, &lib, "Heat").await;
    let seen = viewers(&mut env, &["zed", "amy", "bob"], &lib).await;
    let nolib = env.sign_in("carl", false).await;
    let carl = env.user_id("carl").await;
    let gone = env.sign_in("dora", false).await;
    let _ = gone;
    let dora = env.user_id("dora").await;
    env.app.users.set_disabled(&dora, true).await.expect("off");

    let admin = env.token.clone();
    let (_, made) = create(&env, &admin, json!({"item_id": heat})).await;
    let room = made["id"].as_str().unwrap().to_string();
    let path = format!("{ROOMS}/{room}/invitable");

    // The host is a member from the start, connected or not.
    let (status, body) = get(&env, &admin, &path).await;
    assert_eq!(status, 200, "{body}");
    let names: Vec<&str> = body["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["name"].as_str().unwrap())
        .collect();
    // No caller, no disabled user; sorted by name.
    assert_eq!(names, ["amy", "bob", "carl", "zed"], "{body}");
    let access: Vec<(&str, bool)> = body["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| {
            (
                i["name"].as_str().unwrap(),
                i["own_access"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        access,
        [("amy", true), ("bob", true), ("carl", false), ("zed", true)]
    );
    assert_eq!(body["items"][2]["id"], carl);

    // A member of the room is no longer invitable; a guest cannot ask.
    let amy = &seen[1];
    let handle = env.app.lounges.by_id(&room).expect("room");
    let _amy = handle.connect(connect("a", &amy.1)).await.expect("amy");
    let (_, body) = get(&env, &admin, &path).await;
    assert_eq!(body["items"].as_array().unwrap().len(), 3, "{body}");
    let (status, _) = get(&env, &amy.0, &path).await;
    assert_eq!(status, 404);
    let (status, _) = get(&env, &nolib, &path).await;
    assert_eq!(status, 404);
    let (status, _) = get(&env, &admin, &format!("{ROOMS}/nope/invitable")).await;
    assert_eq!(status, 404);
}

#[tokio::test]
async fn a_room_created_without_an_item_has_no_title_and_needs_no_access_to_join() {
    let mut env = new_env().await;
    let lib = env.create_library("Films", moss_catalog::KIND_MOVIES).await;
    let _heat = movie(&env, &lib, "Heat").await;
    let admin = env.token.clone();
    // The outsider has no library access at all.
    let outsider = env.sign_in("outsider", false).await;
    let outsider_id = env.user_id("outsider").await;

    let (status, made) = create(&env, &admin, json!({"name": "Anything goes"})).await;
    assert_eq!(status, 201, "{made}");
    assert_eq!(made["name"], "Anything goes");
    assert_eq!(made["code"].as_str().map(str::len), Some(10));
    let room = made["id"].as_str().expect("id").to_string();
    let handle = env.app.lounges.by_id(&room).expect("room");
    let snap = handle.snapshot_now();
    assert_eq!(snap.item_id, None);
    assert_eq!(snap.file_id, None);
    assert_eq!(snap.phase, moss_playback::lounge::room::Phase::Idle);

    // Listed to a user without access, with no title.
    let (status, body) = get(&env, &outsider, ROOMS).await;
    assert_eq!(status, 200, "{body}");
    let items = body["items"].as_array().expect("items");
    assert_eq!(items.len(), 1, "{body}");
    assert_eq!(items[0]["join"], "open");
    assert!(items[0].get("item").is_none(), "{body}");

    // The preview has no title either.
    let code = made["code"].as_str().unwrap();
    let (status, preview) = get(&env, &outsider, &format!("{ROOMS}/by-code/{code}")).await;
    assert_eq!(status, 200, "{preview}");
    assert_eq!(preview["id"], made["id"]);
    assert!(preview.get("item").is_none(), "{preview}");

    // So does the current room, and the admin list shows a null item.
    let (status, current) = get(&env, &admin, &format!("{ROOMS}/current")).await;
    assert_eq!(status, 200, "{current}");
    assert!(current.get("item").is_none(), "{current}");
    let (_, admin_list) = get(&env, &admin, "/api/v1/admin/lounges").await;
    assert!(admin_list["items"][0]["item_id"].is_null(), "{admin_list}");
    assert_eq!(admin_list["items"][0]["phase"], "idle");

    // Joining needs no access check: nothing to watch yet.
    let joined = handle.connect(connect("o", &outsider_id)).await;
    assert!(joined.is_ok(), "{:?}", joined.err());
}

#[tokio::test]
async fn a_closed_room_without_a_title_is_listed_as_locked_to_other_users() {
    let mut env = new_env().await;
    let lib = env.create_library("Films", moss_catalog::KIND_MOVIES).await;
    let _heat = movie(&env, &lib, "Heat").await;
    let [(t_host, id_host)] = viewers(&mut env, &["hosty"], &lib)
        .await
        .try_into()
        .unwrap();
    let outsider = env.sign_in("outsider", false).await;
    let (_, made) = create(&env, &t_host, json!({})).await;
    let room = made["id"].as_str().expect("id").to_string();
    let _conn = set_access(&env, &room, &id_host, Access::Closed).await;
    let (_, body) = get(&env, &outsider, ROOMS).await;
    assert_eq!(body["items"][0]["join"], "locked", "{body}");
    assert!(body["items"][0].get("item").is_none());
}
