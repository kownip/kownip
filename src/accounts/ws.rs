//! What every moss WebSocket shares: the Origin check before the upgrade,
//! keep-alive timings, the close handshake, and the watch on the sign-in
//! session a socket opened with. The Lounge Room socket and the event stream
//! use it. Both are routed as `GET|CONNECT`, so they open over an HTTP/1.1
//! Upgrade and over HTTP/2 extended CONNECT alike.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::ws::{CloseFrame, Message, WebSocket};
use tokio::time::timeout;

use crate::accounts::users;
use crate::platform::http::idle::WRITE_STALL;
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

pub use crate::platform::http::origin::origin_allowed;

/// Sends one message, giving the peer [`WRITE_STALL`] to take it. A peer that
/// stops reading (over HTTP/2 its window stays shut, and nothing errors) would
/// otherwise block the task in its send for good, and the pong timeout, which
/// is another arm of the same loop, could not fire. False when the message was
/// not sent.
pub async fn send_within<S>(sink: &mut S, message: Message) -> bool
where
    S: futures_util::Sink<Message> + Unpin,
{
    matches!(
        timeout(WRITE_STALL, futures_util::SinkExt::send(sink, message)).await,
        Ok(Ok(()))
    )
}

/// Sends a Close frame and waits briefly for the peer's.
pub async fn close(mut socket: WebSocket, code: u16) {
    let frame = CloseFrame {
        code,
        reason: "".into(),
    };
    if !send_within(&mut socket, Message::Close(Some(frame))).await {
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

#[cfg(test)]
mod tests {
    use std::pin::Pin;
    use std::task::{Context, Poll};

    use super::*;

    /// A sink that takes `room` messages and then never takes another.
    struct Stuck {
        room: usize,
    }

    impl futures_util::Sink<Message> for Stuck {
        type Error = std::convert::Infallible;
        fn poll_ready(
            mut self: Pin<&mut Self>,
            _: &mut Context<'_>,
        ) -> Poll<Result<(), Self::Error>> {
            if self.room == 0 {
                Poll::Pending
            } else {
                self.room -= 1;
                Poll::Ready(Ok(()))
            }
        }
        fn start_send(self: Pin<&mut Self>, _: Message) -> Result<(), Self::Error> {
            Ok(())
        }
        fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
            Poll::Ready(Ok(()))
        }
        fn poll_close(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
            Poll::Ready(Ok(()))
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_peer_that_takes_nothing_is_given_up_after_the_stall_limit() {
        let mut sink = Stuck { room: 1 };
        assert!(send_within(&mut sink, Message::Text("a".into())).await);
        let begun = tokio::time::Instant::now();
        assert!(!send_within(&mut sink, Message::Text("b".into())).await);
        assert_eq!(begun.elapsed(), WRITE_STALL);
    }
}
