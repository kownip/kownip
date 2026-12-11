//! The event stream: `GET /api/v1/events`, a WebSocket that says which rows
//! changed, so a client refetches what it shows instead of polling.
//!
//! Frames go one way, server to client, as JSON text with the Lounge
//! envelope `{"t": "<type>", ...}`:
//!
//! - `reset {reason}`: refetch everything you show. The first frame of every
//!   socket (`reason: "connected"`, so a client that reconnects catches up),
//!   and again when this socket fell more than [`moss_platform::changes::BACKLOG`] commits
//!   behind and lost changes (`reason: "overflow"`).
//! - `change {kind, ids}`: rows of `kind` changed (made, updated or deleted).
//!   Ids only; the client refetches. Changes that arrive while a frame is
//!   written are merged into the next frames, one per kind.
//! - `error {code: "unauthenticated"}`, then a close with 1008: the sign-in
//!   session ended (sign-out, revoked, password change, user disabled or
//!   demoted, expired).
//!
//! What a user hears is decided here, per change ([`moss_platform::changes::Audience`]):
//! an administrator hears every change, anyone else only the changes of rows
//! they own (their own requests) and of the libraries they may see. The admin
//! flag is read once, at the upgrade; a demotion ends the session, and so the
//! socket. The visible libraries are read again after they may have changed.
//!
//! The client sends nothing but Pong and Close; any data frame closes the
//! socket with 1003.

use std::collections::{BTreeMap, HashSet};
use std::panic::AssertUnwindSafe;
use std::sync::Arc;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{FromRequestParts, Request, State};
use axum::response::{IntoResponse, Response};
use futures_util::FutureExt as _;
use serde::Serialize;
use tokio::sync::broadcast::{self, error::RecvError, error::TryRecvError};
use tokio::time::{interval_at, sleep_until, Instant, MissedTickBehavior};

use moss_accounts::users;
use moss_accounts::ws::{
    close, send_within, Session, GOING_AWAY, NORMAL, PING_EVERY, POLICY, PONG_TIMEOUT,
    SESSION_RECHECK, TOO_BIG, UNSUPPORTED,
};
use moss_platform::api::{self, Failure, Level};
use moss_platform::changes::{Audience, Batch, Bus, Change, Kind};
use moss_platform::http::origin::origin_allowed;
use moss_platform::identity::{self, CurrentUser, LibraryFilter, User};

/// The largest frame a client may send (it sends none but control frames).
const MAX_MESSAGE: usize = 1024;

/// A frame of the stream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Frame {
    /// Refetch everything.
    Reset {
        /// `connected` or `overflow`.
        reason: &'static str,
    },
    /// Rows of one kind changed.
    Change {
        /// What changed.
        kind: Kind,
        /// Their ids, each once.
        ids: Vec<String>,
    },
    /// The socket is about to close.
    Error {
        /// `unauthenticated`.
        code: &'static str,
    },
}

impl Frame {
    fn to_json(&self) -> String {
        serde_json::to_string(self).expect("a frame is JSON")
    }
}

/// What the next read of a [`Feed`] gives.
#[derive(Debug, PartialEq, Eq)]
pub enum Next {
    /// Frames to send, one per kind.
    Frames(Vec<Frame>),
    /// Changes were lost: send `reset`.
    Overflow,
    /// The bus is gone (the server stops).
    Closed,
}

/// One recipient's view of the bus: the changes they may hear, merged.
pub struct Feed {
    rx: broadcast::Receiver<Batch>,
    user: User,
    access: Option<Arc<dyn identity::Access>>,
    /// Batches taken from the bus and not handed on yet.
    waiting: Vec<Batch>,
    /// Which libraries the user may see; `None` until it is needed, and after
    /// it may have changed.
    sees: Option<LibraryFilter>,
}

impl Feed {
    /// Hears what `user` may hear of `bus`, from now on.
    pub fn new(bus: &Bus, user: User, access: Option<Arc<dyn identity::Access>>) -> Feed {
        Feed {
            rx: bus.subscribe(),
            user,
            access,
            waiting: Vec::new(),
            sees: None,
        }
    }

    /// Waits for changes this recipient may hear and returns them with
    /// every other batch already waiting, merged per kind. A call that is
    /// dropped before it returns loses nothing: the next one goes on.
    pub async fn next(&mut self) -> Next {
        loop {
            if self.waiting.is_empty() {
                match self.rx.recv().await {
                    Ok(batch) => self.take(batch),
                    Err(RecvError::Lagged(_)) => return self.overflow(),
                    Err(RecvError::Closed) => return Next::Closed,
                }
            }
            loop {
                match self.rx.try_recv() {
                    Ok(batch) => self.take(batch),
                    Err(TryRecvError::Lagged(_)) => return self.overflow(),
                    Err(TryRecvError::Empty | TryRecvError::Closed) => break,
                }
            }
            if self.sees.is_none() && self.waiting.iter().any(|b| b.iter().any(names_library)) {
                let access = self.access.as_deref();
                match identity::visible(Some(&self.user), access).await {
                    Ok(sees) => self.sees = Some(sees),
                    Err(error) => {
                        tracing::warn!(%error, "event stream: cannot read the visible libraries");
                        return self.overflow();
                    }
                }
            }
            let mut merged = Merged::default();
            for change in self.waiting.drain(..).flat_map(|b| b.to_vec()) {
                let sees = |id: &str| self.sees.as_ref().is_some_and(|sees| sees(id));
                if change
                    .audience
                    .reaches(&self.user.id, self.user.is_admin, sees)
                {
                    merged.add(change);
                }
            }
            if !merged.kinds.is_empty() {
                return Next::Frames(merged.frames());
            }
        }
    }

    fn take(&mut self, batch: Batch) {
        if batch.iter().any(|c| c.kind == Kind::Access) {
            self.sees = None;
        }
        self.waiting.push(batch);
    }

    /// Changes were lost: what waits is covered by the `reset`, and a change
    /// of access may be among the lost ones.
    fn overflow(&mut self) -> Next {
        self.waiting.clear();
        self.sees = None;
        Next::Overflow
    }
}

fn names_library(change: &Change) -> bool {
    matches!(change.audience, Audience::Library(_))
}

/// Ids per kind, each once, in the order first seen.
#[derive(Default)]
struct Merged {
    kinds: BTreeMap<Kind, (Vec<String>, HashSet<String>)>,
}

impl Merged {
    fn add(&mut self, change: Change) {
        let (ids, seen) = self.kinds.entry(change.kind).or_default();
        if seen.insert(change.id.clone()) {
            ids.push(change.id);
        }
    }

    fn frames(self) -> Vec<Frame> {
        self.kinds
            .into_iter()
            .map(|(kind, (ids, _))| Frame::Change { kind, ids })
            .collect()
    }
}

/// Serves the stream.
#[derive(Clone)]
pub struct Handler {
    bus: Bus,
    users: Arc<users::Service>,
    access: Option<Arc<dyn identity::Access>>,
}

impl Handler {
    /// The stream of `bus`, for sessions of `users`, who see the libraries
    /// `access` allows.
    pub fn new(
        bus: Bus,
        users: Arc<users::Service>,
        access: Option<Arc<dyn identity::Access>>,
    ) -> Handler {
        Handler { bus, users, access }
    }

    /// Registers the route.
    pub fn routes(self, mux: &mut api::Mux) {
        api::routes(mux, self).add("GET|CONNECT /api/v1/events", Level::User, open);
    }
}

/// Checks the request, then upgrades. The upgrade is read by hand, after the
/// checks: as an argument it would answer before them.
async fn open(
    State(h): State<Handler>,
    CurrentUser(user): CurrentUser,
    request: Request,
) -> Result<Response, Failure> {
    if !origin_allowed(request.headers()) {
        return Err(Failure::Api(api::error(
            moss_playback::codes::FORBIDDEN_ORIGIN,
            "this origin may not open the event stream",
        )));
    }
    let session_id = identity::session_from(request.extensions())
        .map(str::to_string)
        .ok_or_else(identity::sign_in_required)?;
    // Subscribe to the session's end and to the bus before the check, so
    // neither a sign-out nor a change in between is missed.
    let session = Session::watch(&h.users, session_id, user.id.clone());
    let feed = Feed::new(&h.bus, user, h.access.clone());
    if !session.open().await {
        return Err(identity::sign_in_required());
    }
    let tunnel = request
        .extensions()
        .get::<moss_platform::http::idle::Tunnel>()
        .cloned();
    let (mut parts, _body) = request.into_parts();
    let upgrade = match WebSocketUpgrade::from_request_parts(&mut parts, &()).await {
        Ok(upgrade) => upgrade,
        Err(rejection) => return Ok(rejection.into_response()),
    };
    Ok(upgrade
        .max_message_size(MAX_MESSAGE)
        .max_frame_size(MAX_MESSAGE)
        .on_upgrade(move |mut socket| async move {
            // The stream is a request in flight until the tunnel ends.
            let _tunnel = tunnel;
            let task = async move {
                let code = serve(&mut socket, feed, session).await;
                close(socket, code).await;
            };
            if let Err(panic) = AssertUnwindSafe(task).catch_unwind().await {
                let message = panic
                    .downcast_ref::<&str>()
                    .map(|s| (*s).to_string())
                    .or_else(|| panic.downcast_ref::<String>().cloned())
                    .unwrap_or_else(|| "panic".to_string());
                tracing::error!(panic = %message, "event stream task panicked");
            }
        }))
}

async fn send(socket: &mut WebSocket, frame: &Frame) -> bool {
    send_within(socket, Message::Text(frame.to_json().into())).await
}

/// Runs the socket until it ends; returns the close code.
async fn serve(socket: &mut WebSocket, mut feed: Feed, mut session: Session) -> u16 {
    if !send(
        socket,
        &Frame::Reset {
            reason: "connected",
        },
    )
    .await
    {
        return NORMAL;
    }
    let mut ping = interval_at(Instant::now() + PING_EVERY, PING_EVERY);
    ping.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut last_alive = Instant::now();
    let mut recheck = interval_at(Instant::now() + SESSION_RECHECK, SESSION_RECHECK);
    recheck.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let unauthenticated = Frame::Error {
        code: "unauthenticated",
    };
    loop {
        tokio::select! {
            _ = sleep_until(last_alive + PONG_TIMEOUT) => return GOING_AWAY,
            _ = session.ended() => {
                send(socket, &unauthenticated).await;
                return POLICY;
            }
            _ = recheck.tick() => {
                if !session.open().await {
                    send(socket, &unauthenticated).await;
                    return POLICY;
                }
            }
            _ = ping.tick() => {
                if !send_within(socket, Message::Ping(Vec::new().into())).await {
                    return NORMAL;
                }
            }
            next = feed.next() => match next {
                Next::Frames(frames) => {
                    for frame in &frames {
                        if !send(socket, frame).await {
                            return NORMAL;
                        }
                    }
                }
                Next::Overflow => {
                    if !send(socket, &Frame::Reset { reason: "overflow" }).await {
                        return NORMAL;
                    }
                }
                Next::Closed => return GOING_AWAY,
            },
            frame = socket.recv() => match frame {
                None | Some(Ok(Message::Close(_))) => return NORMAL,
                Some(Err(e)) => {
                    let text = e.to_string().to_ascii_lowercase();
                    return if text.contains("limit") || text.contains("capacity") {
                        TOO_BIG
                    } else {
                        NORMAL
                    };
                }
                Some(Ok(Message::Pong(_) | Message::Ping(_))) => last_alive = Instant::now(),
                Some(Ok(Message::Text(_) | Message::Binary(_))) => return UNSUPPORTED,
            },
        }
    }
}

#[cfg(test)]
mod tests;
