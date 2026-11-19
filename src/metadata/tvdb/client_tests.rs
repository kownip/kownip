//! The TVDB client's tests, against a small in-process server.

use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::extract::State;
use axum::response::{IntoResponse, Response};
use axum::Router;
use http::Request;

use super::{Client, Config};
use crate::metadata::GuideProvider;
use crate::platform::secrets::Secret;

/// One request the server saw.
#[derive(Debug, Clone)]
pub(super) struct Seen {
    pub path: String,
    pub authorization: String,
    pub body: String,
}

type Handler = Arc<dyn Fn(&Seen) -> (u16, String) + Send + Sync>;

struct Shared {
    seen: Mutex<Vec<Seen>>,
    handler: Handler,
}

/// A TVDB stand-in: `handler` answers each request with a status and a JSON
/// body, and every request is recorded.
pub(super) struct Server {
    shared: Arc<Shared>,
    pub url: String,
    task: tokio::task::JoinHandle<()>,
}

impl Server {
    pub async fn start(handler: impl Fn(&Seen) -> (u16, String) + Send + Sync + 'static) -> Server {
        let shared = Arc::new(Shared {
            seen: Mutex::new(Vec::new()),
            handler: Arc::new(handler),
        });
        let app = Router::new()
            .fallback(serve)
            .with_state(Arc::clone(&shared));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let url = format!("http://{}", listener.local_addr().expect("addr"));
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Server { shared, url, task }
    }

    pub fn seen(&self) -> Vec<Seen> {
        self.shared.seen.lock().unwrap().clone()
    }

    pub fn client(&self, key: &str) -> Client {
        Client::new(Config {
            api_key: Secret::new(key),
            base_url: self.url.clone(),
            ..Config::default()
        })
        .expect("client")
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn serve(State(shared): State<Arc<Shared>>, request: Request<Body>) -> Response {
    let (parts, body) = request.into_parts();
    let bytes = axum::body::to_bytes(body, 1 << 20)
        .await
        .unwrap_or_default();
    let seen = Seen {
        path: parts
            .uri
            .path_and_query()
            .map(|p| p.as_str().to_string())
            .unwrap_or_default(),
        authorization: parts
            .headers
            .get(http::header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_string(),
        body: String::from_utf8_lossy(&bytes).into_owned(),
    };
    shared.seen.lock().unwrap().push(seen.clone());
    let (status, body) = (shared.handler)(&seen);
    (
        http::StatusCode::from_u16(status).unwrap(),
        [(http::header::CONTENT_TYPE, "application/json")],
        body,
    )
        .into_response()
}

/// Logs in with any key, issuing a token named after it, and answers an empty
/// episode list.
fn plain(seen: &Seen) -> (u16, String) {
    if seen.path == "/login" {
        let key = serde_json::from_str::<serde_json::Value>(&seen.body)
            .ok()
            .and_then(|v| v["apikey"].as_str().map(str::to_string))
            .unwrap_or_default();
        return (200, format!(r#"{{"data":{{"token":"token-{key}"}}}}"#));
    }
    (
        200,
        r#"{"data":{"episodes":[]},"links":{"next":null}}"#.into(),
    )
}

#[tokio::test]
async fn without_a_key_nothing_is_sent() {
    let server = Server::start(plain).await;
    let client = server.client("");
    assert!(!client.is_configured());
    let error = client.guide("1").await.expect_err("no key");
    assert!(error.is_not_configured());
    assert!(server.seen().is_empty());
}

#[tokio::test]
async fn a_new_key_signs_in_again() {
    let server = Server::start(plain).await;
    let client = server.client("old");
    client.guide("1").await.expect("old key");
    client.guide("2").await.expect("token reused");
    let logins = |s: &Server| s.seen().iter().filter(|r| r.path == "/login").count();
    assert_eq!(logins(&server), 1, "one sign-in serves both calls");

    client.set_api_key(Secret::new("new"));
    client.guide("3").await.expect("new key");
    assert_eq!(logins(&server), 2, "the old token must not be reused");
    let last = server.seen().pop().unwrap();
    assert_eq!(last.authorization, "Bearer token-new");

    // Removing the key stops requests.
    client.set_api_key(Secret::default());
    let error = client.guide("4").await.expect_err("removed");
    assert!(error.is_not_configured());
}

#[tokio::test]
async fn a_refused_login_is_unavailable_and_never_echoes_the_key() {
    let server = Server::start(|seen| {
        if seen.path == "/login" {
            (401, r#"{"status":"failure"}"#.into())
        } else {
            (200, "{}".into())
        }
    })
    .await;
    let client = server.client("super-secret-key");
    let error = client.guide("1").await.expect_err("refused");
    assert!(error.is_unavailable(), "{error}");
    assert!(!error.to_string().contains("super-secret-key"));
}

fn page_body(episodes: &str, next: bool) -> String {
    let next = if next { r#""/next""# } else { "null" };
    format!(r#"{{"data":{{"episodes":[{episodes}]}},"links":{{"next":{next}}}}}"#)
}

#[tokio::test]
async fn the_guide_follows_every_page_and_groups_by_season() {
    let server = Server::start(|seen| {
        if seen.path == "/login" {
            return plain(seen);
        }
        if seen.path.ends_with("page=0") {
            let ep = r#"{"id":1,"name":"B","seasonNumber":2,"number":1,"runtime":24,"aired":"2021-01-01","image":"/banners/b.jpg"}"#;
            (200, page_body(ep, true))
        } else if seen.path.ends_with("page=1") {
            let ep = r#"{"id":2,"name":"A","seasonNumber":1,"number":1,"absoluteNumber":1,"image":null}"#;
            (200, page_body(ep, false))
        } else {
            (404, "{}".into())
        }
    })
    .await;
    let seasons = server.client("k").guide("77").await.expect("guide");

    let paths: Vec<String> = server
        .seen()
        .into_iter()
        .map(|s| s.path)
        .filter(|p| p != "/login")
        .collect();
    assert_eq!(paths.len(), 2, "two pages, then it stops: {paths:?}");
    assert!(paths[0].starts_with("/series/77/episodes/official/"));
    let shape: Vec<(i64, &str)> = seasons
        .iter()
        .map(|s| (s.number, s.episodes[0].title.as_str()))
        .collect();
    assert_eq!(
        shape,
        [(1, "A"), (2, "B")],
        "seasons from both pages, in order"
    );
    assert_eq!(seasons[1].episodes[0].runtime_s, 24 * 60);
    assert!(seasons[1].episodes[0].still_url.ends_with("/banners/b.jpg"));
    assert!(seasons[0].episodes[0].still_url.is_empty());
}

#[tokio::test]
async fn a_refused_token_signs_in_once_more_then_gives_up() {
    // The first token is refused, the second one works.
    let logins = Arc::new(Mutex::new(0));
    let counted = Arc::clone(&logins);
    let server = Server::start(move |seen| {
        if seen.path == "/login" {
            let mut n = counted.lock().unwrap();
            *n += 1;
            return (200, format!(r#"{{"data":{{"token":"t{n}"}}}}"#));
        }
        if seen.authorization == "Bearer t1" {
            (401, "{}".into())
        } else {
            (200, page_body("", false))
        }
    })
    .await;
    server
        .client("k")
        .guide("1")
        .await
        .expect("second token works");
    assert_eq!(*logins.lock().unwrap(), 2);

    // Every token is refused: one retry, then an error, not a loop.
    let server = Server::start(|seen| {
        if seen.path == "/login" {
            plain(seen)
        } else {
            (401, "{}".into())
        }
    })
    .await;
    let error = server.client("k").guide("1").await.expect_err("refused");
    assert!(error.is_unavailable(), "{error}");
    let logins = server.seen().iter().filter(|s| s.path == "/login").count();
    assert_eq!(logins, 2, "one sign-in plus one retry");
}
