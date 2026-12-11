//! The TVDB client's tests, against a small in-process server.

use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::extract::State;
use axum::response::{IntoResponse, Response};
use axum::Router;
use http::Request;

/// One request the server saw.
#[derive(Debug, Clone)]
pub(super) struct Seen {
    pub path: String,
}

type Handler = Arc<dyn Fn(&Seen) -> (u16, String) + Send + Sync>;

struct Shared {
    seen: Mutex<Vec<Seen>>,
    handler: Handler,
}

/// A TVDB stand-in: `handler` answers each request with a status and a JSON
/// body, and every request is recorded.
pub(super) struct Server {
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
        Server { url, task }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn serve(State(shared): State<Arc<Shared>>, request: Request<Body>) -> Response {
    let (parts, _) = request.into_parts();
    let seen = Seen {
        path: parts
            .uri
            .path_and_query()
            .map(|p| p.as_str().to_string())
            .unwrap_or_default(),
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
