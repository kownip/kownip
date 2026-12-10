//! Signing in to other apps with a kownip account (OpenID Connect).

use base64::Engine as _;
use serde_json::{json, Value};

use super::{delete, get, post, put, req, Answer, Gate, Report, Req, UNKNOWN};
use crate::platform::secrets::Secret;

const CALLBACK: &str = "https://app.example.com/cb";
const BYE: &str = "https://app.example.com/bye";
const CLIENT: &str = "/api/v1/admin/oidc/clients/{id}";
const SECRETS: &str = "/api/v1/admin/oidc/clients/{id}/secrets";

fn query(pairs: &[(&str, &str)]) -> String {
    let mut out = url::form_urlencoded::Serializer::new(String::new());
    out.extend_pairs(pairs);
    out.finish()
}

/// The last path segment of where `answer` redirects to.
fn target(answer: &Answer) -> String {
    let to = answer.header("location");
    to.rsplit('/').next().unwrap_or_default().to_string()
}

/// The app `client` with one secret.
struct App<'a> {
    g: &'a Gate,
    client: String,
    auth: String,
}

impl App<'_> {
    fn ask<'a>(&'a self, extra: &[(&'a str, &'a str)]) -> Vec<(&'a str, &'a str)> {
        let mut pairs = vec![
            ("client_id", self.client.as_str()),
            ("redirect_uri", CALLBACK),
            ("response_type", "code"),
            ("scope", "openid profile offline_access"),
            ("state", "s"),
            ("nonce", "n"),
        ];
        pairs.extend_from_slice(extra);
        pairs
    }

    /// A code for the user, who has agreed before.
    async fn code(&self) -> String {
        let answer = self
            .g
            .send(
                get("/oidc/authorize").q(&query(&self.ask(&[]))).viewer(),
                302,
            )
            .await;
        code_in(&answer.header("location"))
    }

    fn token(&self, pairs: &[(&str, &str)]) -> Req {
        post("/oidc/token")
            .anon()
            .header("authorization", &self.auth)
            .form(pairs)
    }

    async fn tokens(&self, code: &str) -> Value {
        let grant = [
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", CALLBACK),
        ];
        self.g.send(self.token(&grant), 200).await.json
    }
}

fn code_in(redirect: &str) -> String {
    let url = url::Url::parse(redirect).unwrap_or_else(|e| panic!("{redirect}: {e}"));
    let code = url
        .query_pairs()
        .find(|(key, _)| key == "code")
        .map(|(_, code)| code.into_owned());
    code.unwrap_or_else(|| panic!("no code in {redirect}"))
}

pub(super) async fn run() -> Report {
    let g = Gate::with(crate::app::Deps::default(), |cfg| {
        cfg.public_url = "https://media.example.com".into();
        cfg.metrics_token = Secret::new("metrics");
    })
    .await;
    for template in [
        "/.well-known/openid-configuration",
        "/.well-known/oauth-authorization-server",
        "/.well-known/jwks.json",
    ] {
        g.send(get(template).anon(), 200).await;
    }
    let app = administration(&g).await;
    sign_in(&app).await;
    sign_out(&app).await;
    g.send(post("/api/v1/admin/oidc/keys/rotate"), 200).await;
    g.send(delete(CLIENT).p("id", &app.client), 204).await;
    g.report()
}

async fn administration(g: &Gate) -> App<'_> {
    let clients = "/api/v1/admin/oidc/clients";
    let grafana = json!({"name": "Grafana", "redirect_uris": [CALLBACK],
                         "post_logout_redirect_uris": [BYE]});
    let made = g.send(post(clients).json(grafana.clone()), 201).await;
    g.send(
        post(clients).json(json!({"name": "", "redirect_uris": []})),
        400,
    )
    .await;
    let phone = json!({"name": "Phone", "redirect_uris": [CALLBACK], "is_public": true});
    let phone = g.send(post(clients).json(phone), 201).await;
    let id = made.json["client"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("{}", made.json))
        .to_string();
    let phone = phone.json["client"]["id"].as_str().expect("id").to_string();
    g.send(get(clients), 200).await;
    g.send(get(CLIENT).p("id", &id), 200).await;
    let stale = g.stale_admin("stale").await;
    for req in [
        post(clients).json(grafana.clone()),
        put(CLIENT).p("id", &id).json(grafana.clone()),
        post(SECRETS).p("id", &id),
    ] {
        let refused = g.send(req.token(&stale), 403).await;
        assert_eq!(refused.json["error"]["code"], "recent_sign_in_required");
    }
    g.send(put(CLIENT).p("id", &id).json(grafana), 200).await;
    g.send(
        put(CLIENT)
            .p("id", &id)
            .json(json!({"name": "", "redirect_uris": []})),
        400,
    )
    .await;
    let preview = get("/api/v1/admin/oidc/clients/{id}/preview/{user_id}").p("id", &id);
    g.send(preview.p("user_id", g.env.user_id("viewer").await), 200)
        .await;

    let secret = g.send(post(SECRETS).p("id", &id), 201).await.s("secret");
    g.send(post(SECRETS).p("id", &phone), 409).await;
    let spare = g.send(post(SECRETS).p("id", &id), 201).await;
    g.send(get(SECRETS).p("id", &id), 200).await;
    let one = delete("/api/v1/admin/oidc/clients/{id}/secrets/{secret_id}").p("id", &id);
    g.send(one.p("secret_id", spare.s("id")), 204).await;
    let basic = base64::engine::general_purpose::STANDARD.encode(format!("{id}:{secret}"));
    App {
        g,
        client: id,
        auth: format!("Basic {basic}"),
    }
}

async fn sign_in(app: &App<'_>) {
    let g = app.g;
    // The first time the user is asked.
    let asked = g
        .send(
            get("/oidc/authorize").q(&query(&app.ask(&[]))).viewer(),
            302,
        )
        .await;
    let one = "/api/v1/oidc/interactions/{id}";
    let complete = "/api/v1/oidc/interactions/{id}/complete";
    g.send(get(one).p("id", target(&asked)).anon(), 200).await;
    let yes = json!({"approve": true});
    let agreed = g
        .send(
            post(complete)
                .p("id", target(&asked))
                .viewer()
                .json(yes.clone()),
            200,
        )
        .await;
    let tokens = app.tokens(&code_in(&agreed.s("redirect_to"))).await;
    // An app can ask for a new sign-in.
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    let again = g
        .send(
            post("/oidc/authorize")
                .form(&app.ask(&[("prompt", "login")]))
                .viewer(),
            302,
        )
        .await;
    g.send(
        post(complete).p("id", target(&again)).viewer().json(yes),
        409,
    )
    .await;
    let posted = app.ask(&[("response_mode", "form_post")]);
    g.send(get("/oidc/authorize").q(&query(&posted)).viewer(), 200)
        .await;
    g.send(post("/oidc/authorize").form(&posted).viewer(), 200)
        .await;

    let field = |name: &str| {
        tokens[name]
            .as_str()
            .unwrap_or_else(|| panic!("{name}: {tokens}"))
    };
    let refresh = [
        ("grant_type", "refresh_token"),
        ("refresh_token", field("refresh_token")),
    ];
    let fresh = g.send(app.token(&refresh), 200).await;
    let access = fresh.s("access_token");
    g.send(app.token(&[("grant_type", "password")]), 400).await;
    g.send(
        post("/oidc/token")
            .anon()
            .header("authorization", "Basic eDp5")
            .form(&refresh),
        401,
    )
    .await;

    g.send(get("/oidc/userinfo").token(&access), 200).await;
    g.send(get("/oidc/userinfo").anon(), 401).await;
    let sent = [("access_token", access.as_str())];
    g.send(post("/oidc/userinfo").anon().form(&sent), 200).await;
    g.send(post("/oidc/userinfo").anon().form(&[]), 401).await;
    g.send(post("/oidc/userinfo").token(&access).form(&sent), 400)
        .await;

    for template in ["/oidc/introspect", "/oidc/revoke"] {
        let call = |auth: &str| post(template).anon().header("authorization", auth);
        g.send(call(&app.auth).form(&[("token", &access)]), 200)
            .await;
        g.send(call(&app.auth).form(&[]), 400).await;
        g.send(call("Basic eDp5").form(&[("token", &access)]), 401)
            .await;
    }
    g.send(
        post("/oidc/introspect")
            .anon()
            .header("authorization", &app.auth)
            .form(&[("token", "gone")]),
        200,
    )
    .await;

    g.send(get("/api/v1/me/oidc/apps").viewer(), 200).await;
}

async fn sign_out(app: &App<'_>) {
    let g = app.g;
    let there = [
        ("client_id", app.client.as_str()),
        ("post_logout_redirect_uri", BYE),
        ("state", "s"),
    ];
    // Without a hint the user is asked.
    let asked = g
        .send(get("/oidc/end-session").q(&query(&there)).viewer(), 303)
        .await;
    g.send(
        get("/api/v1/oidc/logouts/{id}")
            .p("id", target(&asked))
            .viewer(),
        200,
    )
    .await;
    let complete = post("/api/v1/oidc/logouts/{id}/complete")
        .p("id", target(&asked))
        .viewer();
    g.send(complete.json(json!({"confirm": false})), 200).await;
    let hint = app.tokens(&app.code().await).await["id_token"]
        .as_str()
        .expect("id_token")
        .to_string();
    let apps = delete("/api/v1/me/oidc/apps/{client_id}")
        .p("client_id", &app.client)
        .viewer();
    g.send(apps, 204).await;
    g.send(
        post("/oidc/end-session")
            .form(&[("id_token_hint", &hint)])
            .viewer(),
        303,
    )
    .await;
}

/// Without a public address the server is no provider.
pub(super) async fn provider_off() -> Report {
    let g = Gate::new().await;
    for (method, template) in g.spec.operations() {
        let ours = template.contains("oidc") || template.starts_with("/.well-known/");
        if !ours || template.starts_with("/api/v1/admin/") {
            continue;
        }
        let method = http::Method::from_bytes(method.as_bytes()).expect("method");
        let mut request = req(method.clone(), template);
        for name in ["id", "client_id"] {
            if template.contains(&format!("{{{name}}}")) {
                request = request.p(name, UNKNOWN);
            }
        }
        if method == http::Method::POST {
            request = match template.rsplit('/').next() {
                Some("complete") if template.contains("logouts") => {
                    request.json(json!({"confirm": true}))
                }
                Some("complete") => request.json(json!({"approve": true})),
                _ => request.form(&[("token", "t")]),
            };
        }
        g.exec(&request, 404).await;
    }
    g.send(post("/api/v1/admin/oidc/keys/rotate"), 409).await;
    g.report()
}
