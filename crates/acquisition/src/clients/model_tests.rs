//! What a download client body may hold: the accounts of a built-in Usenet
//! client and their passwords, the mode fixed at creation, the fields of
//! each mode, and the path mappings of an outside client.

use serde_json::{json, Value};

use super::*;
use moss_platform::timestamp::Timestamp;

/// The body as the API takes it.
fn input(body: Value) -> ClientInput {
    serde_json::from_value(body).expect("a client body")
}

/// Checks `body` as a create.
fn create(body: Value) -> Result<(ClientSettings, Option<Secret>), api::Error> {
    input(body).check(None)
}

/// Checks `body` as a replace of `stored`.
fn replace(
    stored: &Stored<ClientSettings>,
    body: Value,
) -> Result<(ClientSettings, Option<Secret>), api::Error> {
    input(body).check(Some(stored))
}

/// The client `create` makes of `body`, as stored.
fn stored(body: Value) -> Stored<ClientSettings> {
    let (settings, secret) = create(body).expect("a valid client");
    Stored {
        id: "c1".into(),
        settings,
        secret: secret.expect("a Usenet client seals its passwords"),
        secret_unreadable: false,
        created_at: Timestamp(0),
        updated_at: Timestamp(0),
    }
}

/// The id the server gave the account on `host`.
fn id_of(saved: &Stored<ClientSettings>, host: &str) -> String {
    saved
        .settings
        .accounts
        .iter()
        .find(|a| a.host == host)
        .expect("the account")
        .id
        .clone()
}

/// An account body on `host` with `password`.
fn account(host: &str, password: &str) -> Value {
    json!({"name": host, "host": host, "port": 563, "password": password})
}

/// A Usenet client body in `mode` with `accounts`.
fn usenet(mode: &str, accounts: Vec<Value>) -> Value {
    json!({"name": "Usenet", "kind": "usenet", "mode": mode, "accounts": accounts})
}

/// The code and the `details.field` of `err`.
fn refused(err: api::Error) -> (String, Option<String>) {
    let field = err.details.as_ref().and_then(|d| {
        serde_json::from_str::<Value>(d.get()).ok()?["field"]
            .as_str()
            .map(str::to_string)
    });
    (err.code.to_string(), field)
}

#[test]
fn a_usenet_client_without_an_account_is_refused() {
    let (code, field) = refused(create(usenet("download", vec![])).unwrap_err());
    assert_eq!(code, "invalid_download_client");
    assert_eq!(field.as_deref(), Some("accounts"));

    let body = json!({"name": "Usenet", "kind": "usenet", "mode": "download"});
    let (code, field) = refused(create(body).unwrap_err());
    assert_eq!(code, "invalid_download_client");
    assert_eq!(field.as_deref(), Some("accounts"));
}

#[test]
fn a_usenet_client_without_an_enabled_account_is_refused() {
    let mut off = account("news.example", "p");
    off["enabled"] = json!(false);
    let err = create(usenet("download", vec![off])).unwrap_err();
    assert_eq!(err.status, http::StatusCode::BAD_REQUEST);
    let (code, field) = refused(err);
    assert_eq!(code, "invalid_download_client");
    assert_eq!(field.as_deref(), Some("accounts"));
}

#[test]
fn changing_the_mode_on_replace_is_422_mode_fixed() {
    let saved = stored(usenet("download", vec![account("news.example", "p")]));
    let id = saved.settings.accounts[0].id.clone();
    let mut kept = account("news.example", "p");
    kept["id"] = json!(id);
    let err = replace(&saved, usenet("on_demand", vec![kept.clone()])).unwrap_err();
    assert_eq!(err.status, http::StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(err.code.to_string(), "mode_fixed");

    // The same mode, or none sent, keeps it.
    let (same, _) = replace(&saved, usenet("download", vec![kept.clone()])).unwrap();
    assert_eq!(same.mode, Some(Mode::Download));
    let mut no_mode = usenet("download", vec![kept]);
    no_mode.as_object_mut().unwrap().remove("mode");
    let (unsent, _) = replace(&saved, no_mode).unwrap();
    assert_eq!(unsent.mode, Some(Mode::Download));
}

#[test]
fn a_field_of_the_other_mode_is_422_field_not_for_mode() {
    let cases = [
        ("download", "repair", json!("on")),
        ("download", "on_unhealthy", json!("remove")),
        (
            "on_demand",
            "speed_limit_bytes_per_second",
            json!(1_000_000),
        ),
    ];
    for (mode, field, value) in cases {
        let mut body = usenet(mode, vec![account("news.example", "p")]);
        body[field] = value;
        let err = create(body).unwrap_err();
        assert_eq!(
            err.status,
            http::StatusCode::UNPROCESSABLE_ENTITY,
            "{field}"
        );
        assert_eq!(
            refused(err),
            ("field_not_for_mode".to_string(), Some(field.to_string()))
        );
    }

    let mut idle = account("news.example", "p");
    idle["idle_connections"] = json!(1);
    let err = create(usenet("download", vec![idle])).unwrap_err();
    assert_eq!(err.status, http::StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        refused(err),
        (
            "field_not_for_mode".to_string(),
            Some("accounts.0.idle_connections".to_string())
        )
    );
}

#[test]
fn a_left_out_account_password_keeps_the_stored_one_per_account_id() {
    let saved = stored(usenet(
        "download",
        vec![account("a.example", "pa"), account("b.example", "pb")],
    ));
    let (a, b) = (id_of(&saved, "a.example"), id_of(&saved, "b.example"));

    // A keeps its password; B gets a new one.
    let body = usenet(
        "download",
        vec![
            json!({"id": a, "name": "A", "host": "a.example", "port": 563}),
            json!({"id": b, "name": "B", "host": "b.example", "port": 563, "password": "new"}),
        ],
    );
    let (settings, secret) = replace(&saved, body).unwrap();
    let secret = secret.expect("the passwords are sealed again");
    let mut by_id: Vec<(String, String)> = settings
        .servers(&secret)
        .into_iter()
        .map(|s| (s.id, s.password))
        .collect();
    by_id.sort();
    let mut expected = vec![(a, "pa".to_string()), (b, "new".to_string())];
    expected.sort();
    assert_eq!(by_id, expected);
}

#[test]
fn an_unknown_account_id_is_refused() {
    let saved = stored(usenet("download", vec![account("a.example", "pa")]));
    let mut stranger = account("a.example", "pa");
    stranger["id"] = json!("not-an-account-of-this-client");
    let (code, field) = refused(replace(&saved, usenet("download", vec![stranger])).unwrap_err());
    assert_eq!(code, "invalid_download_client");
    assert_eq!(field.as_deref(), Some("accounts.0.id"));
}

#[test]
fn any_account_id_on_create_is_refused() {
    let mut named = account("a.example", "pa");
    named["id"] = json!("chosen-by-the-caller");
    let (code, field) = refused(create(usenet("download", vec![named])).unwrap_err());
    assert_eq!(code, "invalid_download_client");
    assert_eq!(field.as_deref(), Some("accounts.0.id"));
}

#[test]
fn an_account_left_out_on_replace_is_removed() {
    let saved = stored(usenet(
        "download",
        vec![account("a.example", "pa"), account("b.example", "pb")],
    ));
    let a = id_of(&saved, "a.example");
    let body = usenet(
        "download",
        vec![json!({"id": a, "name": "A", "host": "a.example", "port": 563})],
    );
    let (settings, secret) = replace(&saved, body).unwrap();
    let hosts: Vec<&str> = settings.accounts.iter().map(|x| x.host.as_str()).collect();
    assert_eq!(hosts, ["a.example"]);
    let map = AccountPasswords::parse(&secret.unwrap()).expect("a password map");
    assert_eq!(map.ids().collect::<Vec<_>>(), [a.as_str()]);
}

#[test]
fn on_demand_mode_is_accepted_for_the_built_in_torrent_client() {
    let (settings, _) =
        create(json!({"name": "Torrent", "kind": "torrent", "mode": "on_demand"})).unwrap();
    assert_eq!(settings.mode, Some(Mode::OnDemand));
    assert!(settings.on_demand());
    assert!(!settings.pausable());
}

/// A SABnzbd body with `mappings`.
fn sab_with(mappings: Value) -> Value {
    json!({"name": "SAB", "kind": "sabnzbd", "host": "nas.lan", "path_mappings": mappings})
}

#[test]
fn an_outside_client_keeps_its_path_mappings_trimmed_and_in_order() {
    let (settings, _) = create(sab_with(json!([
        {"remote_path": " /downloads/tv/ ", "local_path": "/mnt/tv"},
        {"remote_path": "/downloads", "local_path": " /mnt/dl "},
    ])))
    .unwrap();
    assert_eq!(
        settings.path_mappings,
        [
            PathMapping {
                remote_path: "/downloads/tv/".into(),
                local_path: "/mnt/tv".into()
            },
            PathMapping {
                remote_path: "/downloads".into(),
                local_path: "/mnt/dl".into()
            },
        ]
    );
    let (none, _) = create(json!({"name": "SAB", "kind": "sabnzbd", "host": "nas.lan"})).unwrap();
    assert!(none.path_mappings.is_empty());
    let stored = serde_json::to_value(&none).unwrap();
    assert!(
        stored.get("path_mappings").is_none(),
        "an empty list is not stored"
    );
}

#[test]
fn a_bad_path_mapping_is_refused_with_its_field() {
    let cases = [
        (
            json!([{"remote_path": " ", "local_path": "/mnt/dl"}]),
            "path_mappings.0.remote_path",
        ),
        (
            json!([{"remote_path": "/downloads", "local_path": "mnt/dl"}]),
            "path_mappings.0.local_path",
        ),
        (
            json!([{"remote_path": "/downloads", "local_path": ""}]),
            "path_mappings.0.local_path",
        ),
        (
            json!([
                {"remote_path": "/downloads", "local_path": "/mnt/a"},
                {"remote_path": "/downloads/", "local_path": "/mnt/b"},
            ]),
            "path_mappings.1.remote_path",
        ),
        (
            json!([
                {"remote_path": "D:\\done", "local_path": "/mnt/a"},
                {"remote_path": "D:\\done\\", "local_path": "/mnt/b"},
            ]),
            "path_mappings.1.remote_path",
        ),
        (
            Value::Array(
                (0..=MAX_PATH_MAPPINGS)
                    .map(|n| json!({"remote_path": format!("/d{n}"), "local_path": "/mnt"}))
                    .collect(),
            ),
            "path_mappings",
        ),
    ];
    for (mappings, want) in cases {
        let (code, field) = refused(create(sab_with(mappings.clone())).unwrap_err());
        assert_eq!(code, "invalid_path_mapping", "{mappings}");
        assert_eq!(field.as_deref(), Some(want), "{mappings}");
    }
    let unknown = json!([{"remote_path": "/d", "local_path": "/mnt", "host": "nas.lan"}]);
    assert!(
        serde_json::from_value::<ClientInput>(sab_with(unknown)).is_err(),
        "a mapping has no host"
    );
}

#[test]
fn a_built_in_client_or_a_blackhole_takes_no_path_mappings() {
    let one = json!([{"remote_path": "/downloads", "local_path": "/mnt/dl"}]);
    let bodies = [
        json!({"name": "Torrents", "kind": "torrent", "path_mappings": one}),
        json!({"name": "Hole", "kind": "usenet_blackhole", "watch_folder": "/w",
               "completed_folder": "/c", "path_mappings": one}),
    ];
    for body in bodies {
        let (code, field) = refused(create(body.clone()).unwrap_err());
        assert_eq!(code, "invalid_download_client", "{body}");
        assert_eq!(field.as_deref(), Some("path_mappings"), "{body}");
    }
    let empty = json!({"name": "Torrents", "kind": "torrent", "path_mappings": []});
    assert!(create(empty).is_ok(), "an empty list is no mapping");
}
