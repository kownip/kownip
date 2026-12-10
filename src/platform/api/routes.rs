//! How a feature registers its routes, and the access level each one needs.

use std::future::Future;
use std::io;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::middleware::Next;
use axum::response::Response;

use super::{Failure, Mux};
use crate::platform::identity;

/// How much access a route needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    /// No session check: the health check and the sign-in endpoints.
    /// `/metrics` checks its own rule in its handler.
    Public,
    /// A signed-in user.
    User,
    /// An administrator.
    Admin,
}

impl Level {
    /// The level's name in the route table dump.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Level::Public => "public",
            Level::User => "user",
            Level::Admin => "admin",
        }
    }
}

/// Registers routes whose handlers share `state`.
pub(crate) fn routes<S>(mux: &mut Mux, state: S) -> Routes<'_, S> {
    Routes { mux, state }
}

/// Registers the routes of one feature. See [`routes`].
pub(crate) struct Routes<'a, S> {
    mux: &'a mut Mux,
    state: S,
}

impl<S> Routes<'_, S>
where
    S: Clone + Send + Sync + 'static,
{
    /// Registers `handler` for `pattern`, gated at `level`. The handler takes
    /// axum extractors and reads the shared state with `State`.
    pub(crate) fn add<H, T>(&mut self, pattern: &str, level: Level, handler: H) -> &mut Self
    where
        H: axum::handler::Handler<T, S>,
        T: 'static,
    {
        let gate = axum::middleware::from_fn_with_state(level, require);
        self.mux
            .handle_gated(pattern, level.name(), gate, self.state.clone(), handler);
        self
    }
}

/// Answers 401 or 403 unless the request carries the identity `level` needs.
async fn require(State(level): State<Level>, request: Request, next: Next) -> Response {
    let user = identity::user_from(request.extensions());
    let failure = match (level, user) {
        (Level::Public, _) | (Level::User, Some(_)) => None,
        (Level::User | Level::Admin, None) => Some(identity::sign_in_required()),
        (Level::Admin, Some(user)) if !user.is_admin => Some(Failure::Api(super::error(
            super::ErrorCode::Forbidden,
            "administrator access required",
        ))),
        (Level::Admin, Some(_)) => None,
    };
    match failure {
        Some(failure) => super::write_error(failure),
        // Nobody is signed in on a public route and its body is small (sign-in,
        // setup, codes): a body that trickles gets no more than a few seconds.
        None if level == Level::Public => {
            let request = request.map(|body| Body::new(Total::new(Body::new(body))));
            next.run(request).await
        }
        None => next.run(request).await,
    }
}

/// The longest the body of a public request (sign-in, setup, codes) may take
/// in all. It is small, and nobody is signed in, so a trickle gets no time.
pub(crate) const PUBLIC_BODY: Duration = Duration::from_secs(10);

/// A request body that must be complete [`PUBLIC_BODY`] after it is first read.
struct Total {
    body: Body,
    deadline: Option<Pin<Box<tokio::time::Sleep>>>,
}

impl Total {
    fn new(body: Body) -> Self {
        Total {
            body,
            deadline: None,
        }
    }
}

impl http_body::Body for Total {
    type Data = bytes::Bytes;
    type Error = axum::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<http_body::Frame<Self::Data>, Self::Error>>> {
        let this = &mut *self;
        let deadline = this
            .deadline
            .get_or_insert_with(|| Box::pin(tokio::time::sleep(PUBLIC_BODY)));
        if deadline.as_mut().poll(cx).is_ready() {
            let late = io::Error::new(io::ErrorKind::TimedOut, "the request body took too long");
            return Poll::Ready(Some(Err(axum::Error::new(late))));
        }
        Pin::new(&mut this.body).poll_frame(cx)
    }

    fn is_end_stream(&self) -> bool {
        http_body::Body::is_end_stream(&self.body)
    }

    fn size_hint(&self) -> http_body::SizeHint {
        http_body::Body::size_hint(&self.body)
    }
}
