//! Signing in to kownip with an outside provider: the admin's provider and
//! approval routes, the start and the callback, against the mock provider.

use serde_json::{json, Value};

use super::{delete, get, post, put, Gate, Report};
use crate::mock::oidc::Provider as MockProvider;

const PUBLIC: &str = "https://media.example.com";
const PROVIDERS: &str = "/api/v1/admin/sign-in-providers";
const PROVIDER: &str = "/api/v1/admin/sign-in-providers/{id}";
const START: &str = "/api/v1/auth/external/{id}/start";
const CALLBACK: &str = "/auth/external/{provider}/callback";

fn provider(label: &str, issuer: &str, enabled: bool, unknown: &str, role: &str) -> Value {
    json!({
        "role_ids": [role],
        "label": label,
        "issuer": issuer,
        "client_id": "moss",
        "client_secret": "s3cret",
        "allow_http": true,
        "enabled": enabled,
        "unknown_users": unknown,
    })
}

/// A whole sign-in of `sub` at `mock` through provider `id`; answers where
/// the callback sends the browser.
async fn sign_in(g: &Gate, mock: &MockProvider, id: &str, sub: &str) -> String {
    let started = g
        .send(
            post(START)
                .p("id", id)
                .anon()
                .header("origin", PUBLIC)
                .json(json!({"next": "/"})),
            200,
        )
        .await;
    let cookie = started.header("set-cookie");
    let binding = cookie.split(';').next().expect("cookie pair").to_string();
    let back = mock.authorize(&started.s("redirect_to"), sub, json!({}));
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("code", &back.code)
        .append_pair("state", &back.state)
        .append_pair("iss", &mock.issuer)
        .finish();
    let answer = g
        .send(
            get(CALLBACK)
                .p("provider", id)
                .q(&query)
                .anon()
                .header("cookie", &binding),
            303,
        )
        .await;
    answer.header("location")
}

pub(super) async fn run() -> Report {
    let mock = MockProvider::start("moss", "s3cret").await;
    let other = MockProvider::start("moss", "s3cret").await;
    let g = Gate::with(crate::app::Deps::default(), |cfg| {
        cfg.public_url = PUBLIC.into();
    })
    .await;

    let role = g
        .send(
            post("/api/v1/admin/roles").json(json!({"name": "family"})),
            201,
        )
        .await
        .s("id");

    // Administration.
    g.send(
        post(PROVIDERS).json(provider("", &mock.issuer, false, "create", &role)),
        400,
    )
    .await;
    let id = g
        .send(
            post(PROVIDERS).json(provider("Home ID", &mock.issuer, false, "create", &role)),
            201,
        )
        .await
        .s("id");
    g.send(
        post(PROVIDERS).json(provider("Home ID", &other.issuer, false, "create", &role)),
        409,
    )
    .await;
    other.faults(|f| f.discovery_status = Some(503));
    g.send(
        post(PROVIDERS).json(provider("Other", &other.issuer, true, "create", &role)),
        502,
    )
    .await;
    let other_id = g
        .send(
            post(PROVIDERS).json(provider("Other", &other.issuer, false, "refuse", &role)),
            201,
        )
        .await
        .s("id");
    g.send(
        post("/api/v1/admin/sign-in-providers/{id}/test").p("id", &other_id),
        502,
    )
    .await;
    other.faults(|f| f.discovery_status = None);
    g.send(
        post("/api/v1/admin/sign-in-providers/{id}/test").p("id", &id),
        200,
    )
    .await;
    g.send(get(PROVIDERS), 200).await;
    g.send(get(PROVIDER).p("id", &id), 200).await;
    g.send(
        put(PROVIDER)
            .p("id", &id)
            .json(provider("Home ID", &mock.issuer, true, "create", &role)),
        200,
    )
    .await;
    g.send(
        put(PROVIDER)
            .p("id", &id)
            .json(provider("Home ID", "not a url", true, "create", &role)),
        400,
    )
    .await;
    g.send(
        put(PROVIDER).p("id", &other_id).json(provider(
            "Other",
            &mock.issuer,
            false,
            "refuse",
            &role,
        )),
        409,
    )
    .await;

    // The button shows, and starts are checked.
    let info = g.send(get("/api/v1/server").anon(), 200).await;
    assert_eq!(
        info.json["signin"]["providers"][0]["id"],
        json!(id),
        "{}",
        info.json
    );
    g.send(
        post(START)
            .p("id", &id)
            .anon()
            .header("origin", "https://evil.example.com")
            .json(json!({})),
        403,
    )
    .await;
    g.send(
        post(START)
            .p("id", &other_id)
            .anon()
            .header("origin", PUBLIC)
            .json(json!({})),
        409,
    )
    .await;

    // A first sign-in makes an account; one with the wrong cookie fails.
    let to = sign_in(&g, &mock, &id, "sub-1").await;
    assert_eq!(to, format!("{PUBLIC}/app/#/"));
    let refused = g
        .send(
            get(CALLBACK).p("provider", &id).q("state=made-up").anon(),
            303,
        )
        .await;
    assert_eq!(
        refused.header("location"),
        format!("{PUBLIC}/app/#/login?signin_error=signin_expired")
    );

    // Approvals.
    g.send(
        put(PROVIDER)
            .p("id", &id)
            .json(provider("Home ID", &mock.issuer, true, "pending", &role)),
        200,
    )
    .await;
    for sub in ["sub-2", "sub-3"] {
        let to = sign_in(&g, &mock, &id, sub).await;
        assert!(to.ends_with("signin_error=signin_pending_approval"), "{to}");
    }
    let waiting = g.send(get("/api/v1/admin/sign-in-approvals"), 200).await;
    let user = |n: usize| {
        waiting.json["items"][n]["user_id"]
            .as_str()
            .expect("user id")
            .to_string()
    };
    g.send(
        post("/api/v1/admin/sign-in-approvals/{user_id}/approve").p("user_id", user(0)),
        204,
    )
    .await;
    g.send(
        delete("/api/v1/admin/sign-in-approvals/{user_id}").p("user_id", user(1)),
        204,
    )
    .await;

    // Deleting a provider people depend on.
    g.send(delete(PROVIDER).p("id", &id), 409).await;
    g.send(delete(PROVIDER).p("id", &id).q("dependents=keep"), 400)
        .await;
    g.send(delete(PROVIDER).p("id", &id).q("dependents=remove"), 204)
        .await;
    g.send(delete(PROVIDER).p("id", &other_id), 204).await;
    g.report()
}
