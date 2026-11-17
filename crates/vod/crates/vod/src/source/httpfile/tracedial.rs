//! Test-only dial trace for the ordinary (reqwest) route.
//!
//! A test double listens on a loopback port, which is a machine-wide resource:
//! any local process can dial it, and a local tool that probes newly opened
//! localhost ports sends a request that looks like the client's own. Only the
//! client under test can say which sockets are its, so it says so: the raw
//! transport reports every completed dial, and this connector layer does the
//! same for the `reqwest` route.
//!
//! The report happens when the connection is *made*, not when a response
//! arrives, so a hop that fails before answering (a refused `CONNECT`, a TLS
//! handshake that never completes) is still attributed to the client that
//! opened it. The local address comes from hyper's connection info, which is
//! what `reqwest::Response::remote_addr` reads; there is no other hook.
//!
//! A shipped build never installs the layer: the builder call is `#[cfg(test)]`
//! and nothing outside a test reads `$VOD_PROXY_CHILD_DIAL_TRACE`.

use std::future::Future;
use std::marker::PhantomData;
use std::pin::Pin;
use std::task::{Context, Poll};

use hyper::http::Extensions;
use hyper_util::client::legacy::connect::{Connection, HttpInfo};
use tower::{Layer, Service};

/// The layer a test build adds to the `reqwest` client.
#[derive(Clone, Copy, Default)]
pub(super) struct DialTrace;

impl<S> Layer<S> for DialTrace {
    type Service = DialTraceService<S>;

    fn layer(&self, inner: S) -> Self::Service {
        DialTraceService { inner }
    }
}

#[derive(Clone)]
pub(super) struct DialTraceService<S> {
    inner: S,
}

impl<S, R> Service<R> for DialTraceService<S>
where
    S: Service<R>,
    S::Response: Connection,
    S::Future: Send + 'static,
    S::Error: 'static,
    R: 'static,
{
    type Response = S::Response;
    type Error = S::Error;
    type Future = DialTraceFuture<S::Future, S::Response, S::Error>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, req: R) -> Self::Future {
        DialTraceFuture {
            inner: Box::pin(self.inner.call(req)),
            reported: false,
            marker: PhantomData,
        }
    }
}

/// The connector's future, reporting the local address of the connection it
/// produced.
pub(super) struct DialTraceFuture<F, T, E> {
    inner: Pin<Box<F>>,
    reported: bool,
    marker: PhantomData<fn() -> (T, E)>,
}

impl<F, T, E> Future for DialTraceFuture<F, T, E>
where
    F: Future<Output = Result<T, E>>,
    T: Connection,
{
    type Output = Result<T, E>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        let poll = this.inner.as_mut().poll(cx);
        if let Poll::Ready(Ok(conn)) = &poll {
            if !this.reported {
                this.reported = true;
                let mut extras = Extensions::new();
                conn.connected().get_extras(&mut extras);
                if let Some(info) = extras.get::<HttpInfo>() {
                    super::raw::trace_local_addr(info.local_addr());
                }
            }
        }
        poll
    }
}
