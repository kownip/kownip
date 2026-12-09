//! What every moss WebSocket shares: the Origin check before the upgrade,
//! keep-alive timings, the close handshake, and the watch on the sign-in
//! session a socket opened with. The Lounge Room socket and the event stream
//! use it. Both are routed as `GET|CONNECT`, so they open over an HTTP/1.1
//! Upgrade and over HTTP/2 extended CONNECT alike.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::ws::{CloseFrame, Message, WebSocket};
use http::{header, HeaderMap};
use tokio::time::timeout;

use crate::accounts::users;
use crate::platform::identity::SessionEnd;

/// How often moss sends a WebSocket Ping frame.
pub const PING_EVERY: Duration = Duration::from_secs(20);
/// How long a connection may stay silent before it is closed.
pub const PONG_TIMEOUT: Duration = Duration::from_secs(45);
/// The longest a closing socket waits for the peer's Close.
const CLOSE_GRACE: Duration = Duration::from_secs(1);
/// How often a socket checks that its session is still open, as a fallback
/// for a sign-out the notification missed.
pub const SESSION_RECHECK: Duration = Duration::from_secs(60);

/// Close codes.
pub const NORMAL: u16 = 1000;
pub const GOING_AWAY: u16 = 1001;
pub const UNSUPPORTED: u16 = 1003;
pub const POLICY: u16 = 1008;
pub const TOO_BIG: u16 = 1009;
pub const TRY_AGAIN: u16 = 1013;

/// `host[:port]` in lower case, with a default port (80, 443) dropped.
fn normal_authority(authority: &str) -> String {
    let lower = authority.to_ascii_lowercase();
    for default in [":80", ":443"] {
        if let Some(host) = lower.strip_suffix(default) {
            return host.to_string();
        }
    }
    lower
}

/// Whether the request's `Origin` may open a socket: no header (not a
/// browser), or an origin whose host and port equal the request's `Host`
/// (case-insensitive, default ports ignored, scheme ignored).
pub fn origin_allowed(headers: &HeaderMap) -> bool {
    let Some(origin) = headers.get(header::ORIGIN) else {
        return true;
    };
    let Ok(origin) = origin.to_str() else {
        return false;
    };
    let Some(host) = headers.get(header::HOST).and_then(|h| h.to_str().ok()) else {
        return false;
    };
    let Some((scheme, rest)) = origin.split_once("://") else {
        return false;
    };
    if scheme != "http" && scheme != "https" {
        return false;
    }
    let authority = rest.split('/').next().unwrap_or("");
    !authority.is_empty() && normal_authority(authority) == normal_authority(host)
}

/// Sends a Close frame and waits briefly for the peer's.
pub async fn close(mut socket: WebSocket, code: u16) {
    let frame = CloseFrame {
        code,
        reason: "".into(),
    };
    if socket.send(Message::Close(Some(frame))).await.is_err() {
        return;
    }
    let _ = timeout(CLOSE_GRACE, async {
        while let Some(Ok(message)) = socket.recv().await {
            if matches!(message, Message::Close(_)) {
                break;
            }
        }
    })
    .await;
}

/// The sign-in session a socket opened with. Make it before the session
/// check that precedes the upgrade, so a sign-out in between is not missed.
pub struct Session {
    id: String,
    user_id: String,
    users: Arc<users::Service>,
    ended: tokio::sync::broadcast::Receiver<SessionEnd>,
}

impl Session {
    /// Watches session `id` of `user_id`.
    pub fn watch(users: &Arc<users::Service>, id: String, user_id: String) -> Session {
        Session {
            id,
            user_id,
            ended: users.subscribe_ended(),
            users: Arc::clone(users),
        }
    }

    /// Waits until the session has ended.
    pub async fn ended(&mut self) {
        use tokio::sync::broadcast::error::RecvError;
        loop {
            match self.ended.recv().await {
                Ok(end) if end.covers(&self.user_id, &self.id) => return,
                Ok(_) => {}
                // Events were lost: look at the session itself.
                Err(RecvError::Lagged(_)) => {
                    if !self.open().await {
                        return;
                    }
                }
                Err(RecvError::Closed) => return std::future::pending().await,
            }
        }
    }

    /// Whether the session is still open. A failed lookup counts as open: the
    /// next check or notification decides.
    pub async fn open(&self) -> bool {
        self.users.session_open(&self.id).await.unwrap_or(true)
    }
}
