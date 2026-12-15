//! Guards that are not about one sign-in: the headers a browser gets, where
//! a library's files are, and how many sign-ins an address may start. The
//! skill `.agents/skills/verify-sign-in` runs these.

use http::{header, Method, Request};
use serde_json::json;
use tower::ServiceExt as _;

use super::app_tests::{new_env, sign_in, str_at};
use super::oidc_token_tests::{fixture, ISSUER};

#[tokio::test]
async fn answers_carry_the_browser_headers() {
    let env = new_env().await;
    for path in [
        "/healthz",
        "/api/v1/server",
        "/api/v1/no-such-route",
        "/app/",
    ] {
        let (_, _, headers) = env.call_with(None, Method::GET, path, None).await;
        let got = |name: header::HeaderName| {
            headers
                .get(&name)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .to_string()
        };
        assert_eq!(got(header::X_CONTENT_TYPE_OPTIONS), "nosniff", "{path}");
        assert_eq!(got(header::X_FRAME_OPTIONS), "SAMEORIGIN", "{path}");
        assert_eq!(got(header::REFERRER_POLICY), "same-origin", "{path}");
        assert!(
            got(header::CONTENT_SECURITY_POLICY).contains("frame-ancestors"),
            "{path}"
        );
    }
    // The byte mounts answer players and other programs, not pages.
    let (_, _, headers) = env
        .call_with(None, Method::GET, "/video/none/hls/x/master.m3u8", None)
        .await;
    assert!(!headers.contains_key(header::X_FRAME_OPTIONS));
}

#[tokio::test]
async fn only_an_administrator_reads_where_a_library_is() {
    let env = new_env().await;
    let (library, root) = env.new_library(&[]).await;
    let viewer = sign_in(&env, "carol", false).await;
    let viewer_id = env.user_id("carol").await;
    let path = format!("/api/v1/admin/users/{viewer_id}/libraries");
    let body = json!({"library_ids": [&library]});
    let (status, answer, _) = env.call(Method::PUT, &path, Some(body)).await;
    assert_eq!(status, 200, "{answer}");

    let one = format!("/api/v1/libraries/{library}");
    let (_, as_admin, _) = env.call(Method::GET, &one, None).await;
    assert_eq!(str_at(&as_admin, &["root_path"]), root);
    let (status, as_viewer, _) = env.call_with(Some(&viewer), Method::GET, &one, None).await;
    assert_eq!(status, 200, "{as_viewer}");
    assert_eq!(str_at(&as_viewer, &["root_path"]), "");
    let (_, list, _) = env
        .call_with(Some(&viewer), Method::GET, "/api/v1/libraries", None)
        .await;
    assert_eq!(list["items"][0]["id"], library.as_str(), "{list}");
    assert_eq!(list["items"][0]["root_path"], "", "{list}");
}

/// An `/oidc/authorize` from `address`, with the bearer token when given:
/// where the answer sends the browser.
async fn start(
    f: &super::oidc_token_tests::Fixture,
    address: &str,
    bearer: Option<&str>,
) -> String {
    let path = format!(
        "/oidc/authorize?client_id={}&redirect_uri=https%3A%2F%2Fapp.example.com%2Fcb\
         &response_type=code&scope=openid&state=s1",
        f.confidential
    );
    let mut builder = Request::get(path);
    if let Some(bearer) = bearer {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {bearer}"));
    }
    let mut request = builder.body(axum::body::Body::empty()).expect("request");
    request
        .extensions_mut()
        .insert(axum::extract::connect_info::ConnectInfo(
            format!("{address}:4000")
                .parse::<std::net::SocketAddr>()
                .expect("address"),
        ));
    let answer = f
        .server
        .router
        .clone()
        .oneshot(request)
        .await
        .expect("answer");
    assert_eq!(answer.status(), 302);
    answer.headers()[header::LOCATION]
        .to_str()
        .expect("location")
        .to_string()
}

/// Each sign-in started without a session stores a row for ten minutes, so
/// one address may start only so many a minute. Another address, and a
/// browser that is signed in, are not held back by it.
#[tokio::test]
async fn one_address_starts_only_so_many_sign_ins_without_a_session() {
    let f = fixture().await;
    let refused = format!("{ISSUER}/app/#/authorize-error");
    let mut started = 0;
    while !start(&f, "203.0.113.7", None).await.starts_with(&refused) {
        started += 1;
        assert!(started <= 1000, "no limit");
    }
    assert_eq!(started, 30);
    assert!(start(&f, "203.0.113.7", None).await.contains("too%20many"));
    assert!(!start(&f, "203.0.113.8", None).await.starts_with(&refused));
    let signed_in = start(&f, "203.0.113.7", Some(&f.bearer)).await;
    assert!(!signed_in.starts_with(&refused), "{signed_in}");
}
