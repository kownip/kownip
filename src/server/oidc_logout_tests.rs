//! RP-Initiated Logout and connected apps over HTTP.

use http::{header, Method};

use super::oidc_token_tests::{fixture, send_on, Fixture, Resp, ISSUER};
use moss_accounts::oidc::clients::Input;

const LOGGED_OUT: &str = "https://app.example.com/bye";

fn bearer(token: &str) -> (&'static str, String) {
    ("authorization", format!("Bearer {token}"))
}

fn json_header() -> (&'static str, String) {
    ("content-type", "application/json".to_string())
}

impl Fixture {
    /// Registers a post-logout redirect URI on the confidential client.
    async fn register_logout_uri(&self) {
        let client = self.clients.get(&self.confidential).await.unwrap();
        self.clients
            .update(
                &self.confidential,
                Input {
                    name: client.name,
                    redirect_uris: client.redirect_uris,
                    post_logout_redirect_uris: vec![LOGGED_OUT.to_string()],
                    ..Input::default()
                },
            )
            .await
            .unwrap();
    }

    async fn end_session(&self, token: Option<&str>, query: &str) -> Resp {
        let headers: Vec<(&str, String)> = token.map(bearer).into_iter().collect();
        send_on(
            &self.server.router,
            Method::GET,
            &format!("/oidc/end-session?{query}"),
            &headers,
            "",
        )
        .await
    }

    async fn api(&self, method: Method, path: &str, token: &str, body: &str) -> Resp {
        send_on(
            &self.server.router,
            method,
            path,
            &[bearer(token), json_header()],
            body,
        )
        .await
    }

    async fn session_works(&self, token: &str) -> bool {
        self.api(Method::GET, "/api/v1/auth/me", token, "")
            .await
            .status
            == 200
    }
}

fn location(r: &Resp) -> String {
    r.header(header::LOCATION)
}

#[tokio::test]
async fn bad_redirects_go_to_the_error_page_not_the_uri() {
    let f = fixture().await;
    f.register_logout_uri().await;
    let tokens = f.confidential_tokens("openid").await;
    let hint = tokens["id_token"].as_str().unwrap();
    for query in [
        // Not registered.
        format!("id_token_hint={hint}&post_logout_redirect_uri=https%3A%2F%2Fevil.example.com"),
        // No client at all.
        "post_logout_redirect_uri=https%3A%2F%2Fapp.example.com%2Fbye".to_string(),
        // client_id and the hint disagree.
        format!("id_token_hint={hint}&client_id={}", f.public),
    ] {
        let response = f.end_session(Some(&f.bearer), &query).await;
        assert_eq!(response.status, 303, "{query}");
        assert!(
            location(&response).starts_with(&format!(
                "{ISSUER}/app/#/authorize-error?error=invalid_request"
            )) && location(&response).ends_with("&during=logout"),
            "{}",
            location(&response)
        );
    }
    assert!(f.session_works(&f.bearer).await);
}
