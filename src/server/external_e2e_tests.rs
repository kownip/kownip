//! End to end: one moss signs people in with another moss as its outside
//! provider. The provider moss serves on a real loopback socket, so the
//! relying moss reaches it through its guarded client (discovery, keys,
//! token request) exactly as it would reach Pocket ID or Authelia.

use std::net::SocketAddr;
use std::sync::Arc;

use http::{header, Method, Request};
use serde_json::{json, Value};

use super::tests::{test_server_on, TestResponse, TestServer};
use crate::accounts::oidc::clients::{Clients, Input};
use crate::accounts::oidc::Provider;
use moss_platform::config::publicurl::PublicUrl;
use moss_platform::db::dbtest::open_test_db;
use moss_platform::timestamp::Timestamp;

/// The relying moss's public URL. It is only a name: the test calls its
/// router directly.
const PUBLIC: &str = "https://media.example.com";

/// The provider moss, served at `issuer`.
struct ProviderMoss {
    server: TestServer,
    issuer: String,
    _dir: tempfile::TempDir,
}

async fn provider_moss() -> ProviderMoss {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let issuer = format!("http://{addr}");
    let url = PublicUrl::parse(&issuer).expect("public url");
    let dir = tempfile::tempdir().expect("tempdir");
    let db = open_test_db().await;
    let oidc = Provider::open(db.db().clone(), dir.path(), &url, Arc::new(Timestamp::now))
        .await
        .expect("provider");
    let server = test_server_on(db, false, Some(url), Some(Arc::new(oidc))).await;
    let router = server
        .router
        .clone()
        .into_make_service_with_connect_info::<SocketAddr>();
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    ProviderMoss {
        server,
        issuer,
        _dir: dir,
    }
}

fn cookie_named(response: &TestResponse, name: &str) -> Option<String> {
    response
        .headers
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .filter_map(|c| c.split(';').next())
        .find(|pair| {
            pair.split_once('=')
                .is_some_and(|(n, v)| n == name && !v.is_empty())
        })
        .map(str::to_string)
}

fn path_and_query(url: &str) -> String {
    let url = url::Url::parse(url).expect("url");
    match url.query() {
        Some(q) => format!("{}?{q}", url.path()),
        None => url.path().to_string(),
    }
}

#[tokio::test]
async fn a_second_moss_signs_people_in() {
    let provider = provider_moss().await;
    provider.server.create_user("pat", false).await;
    let pat = provider.server.token("pat").await;

    let rp = test_server_on(
        open_test_db().await,
        false,
        Some(PublicUrl::parse(PUBLIC).unwrap()),
        None,
    )
    .await;
    rp.create_user("admin", true).await;
    let admin = rp.token("admin").await;
    let input = |client_id: &str, secret: &str, enabled: bool| -> String {
        json!({
            "label": "Other moss",
            "issuer": provider.issuer,
            "client_id": client_id,
            "client_secret": secret,
            "allow_http": true,
            "enabled": enabled,
            "unknown_users": "create",
            "role_ids": [],
        })
        .to_string()
    };
    // The callback URL names the provider id, so the provider moss learns
    // it after the relying moss has made the provider.
    let made = rp
        .call(
            Method::POST,
            "/api/v1/admin/sign-in-providers",
            Some(&input("pending", "pending", false)),
            Some(&admin),
            None,
        )
        .await;
    assert_eq!(made.status, 201, "{}", made.json());
    let id = made.json()["id"].as_str().expect("id").to_string();
    let callback = format!("{PUBLIC}/auth/external/{id}/callback");
    let (client, secret) = Clients::new(provider.server._db.db().clone(), Arc::new(Timestamp::now))
        .create(Input {
            name: "kownip at home".into(),
            redirect_uris: vec![callback.clone()],
            skip_consent: true,
            ..Input::default()
        })
        .await
        .expect("client");
    let secret = secret.expect("a confidential client").secret;
    let on = rp
        .call(
            Method::PUT,
            &format!("/api/v1/admin/sign-in-providers/{id}"),
            Some(&input(&client.id, &secret, true)),
            Some(&admin),
            None,
        )
        .await;
    assert_eq!(on.status, 200, "{}", on.json());

    // The button starts a flow; the browser goes to the provider moss.
    let start = rp
        .send(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/auth/external/{id}/start"))
                .header(header::ORIGIN, PUBLIC)
                .header(header::CONTENT_TYPE, "application/json")
                .body(axum::body::Body::from(r#"{"next":"/library"}"#))
                .unwrap(),
        )
        .await;
    assert_eq!(start.status, 200, "{}", start.json());
    let binding = cookie_named(&start, "moss_signin_flow").expect("flow cookie");
    let to = start.json()["redirect_to"]
        .as_str()
        .expect("redirect_to")
        .to_string();
    assert!(
        to.starts_with(&format!("{}/oidc/authorize?", provider.issuer)),
        "{to}"
    );

    // Pat is signed in at the provider moss, and the app skips consent.
    let at_provider = provider
        .server
        .call(Method::GET, &path_and_query(&to), None, Some(&pat), None)
        .await;
    let back = at_provider.header(header::LOCATION);
    assert!(back.starts_with(&callback), "{} {back}", at_provider.status);

    // The callback checks the answer with the provider moss over HTTP.
    let done = rp
        .send(
            Request::builder()
                .uri(path_and_query(&back))
                .header(header::COOKIE, &binding)
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(done.status, 303);
    assert_eq!(
        done.header(header::LOCATION),
        format!("{PUBLIC}/app/#/library")
    );
    let session = cookie_named(&done, "moss_session").expect("a session");
    let token = session.split_once('=').unwrap().1;
    let me = rp
        .call(Method::GET, "/api/v1/auth/me", None, None, Some(token))
        .await;
    let me: Value = me.json();
    assert_eq!(me["username"], "pat", "{me}");
    assert_eq!(me["is_admin"], false);

    // The next sign-in finds the link, not a new account.
    let links = rp
        .call(
            Method::GET,
            "/api/v1/me/sign-in-links",
            None,
            None,
            Some(token),
        )
        .await;
    assert_eq!(links.json()["items"][0]["provider_id"], json!(id));
}
