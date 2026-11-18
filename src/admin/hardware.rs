//! `GET /api/v1/admin/transcode/hardware`: what vod's startup probe found
//! about the host's hardware encoders. moss never probes itself; vod owns the
//! encoder. Port of `internal/admin/hardware`.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use axum::extract::Request;
use axum::response::Response;
use http::StatusCode;
use serde::Serialize;

use crate::platform::api;
use crate::server::{add, Level};
use crate::vodengine::Capabilities;

/// The engine's capabilities, read per request because the probe finishes
/// after startup.
pub trait Source: Send + Sync {
    /// The engine's capabilities now.
    fn capabilities(&self) -> Pin<Box<dyn Future<Output = Capabilities> + Send + '_>>;
}

/// One probed backend. Software is listed last when it was probed.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Backend {
    /// The backend's name.
    pub name: String,
    /// Whether the probe found it usable.
    pub usable: bool,
    /// Why it is not usable; omitted when it is.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub reason: String,
    /// A longer explanation; omitted when there is none.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub detail: String,
    /// Whether the backend is marked experimental.
    pub experimental: bool,
    /// The codecs it encodes.
    pub codecs: Vec<String>,
    /// The measured encode speed, in multiples of real time.
    pub speed: f64,
    /// The first segment's latency, in seconds.
    pub first_segment: f64,
}

/// The response.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Body {
    /// True when transcoding is on (ffmpeg configured).
    pub enabled: bool,
    /// The backend new streams use; empty means software.
    pub active: String,
    /// The probe report; empty until the probe has finished or when hardware
    /// encoding is off.
    pub backends: Vec<Backend>,
}

/// Serves the endpoint.
pub struct Handler {
    source: Arc<dyn Source>,
}

impl Handler {
    /// Builds the handler over `source`.
    pub fn new(source: Arc<dyn Source>) -> Handler {
        Handler { source }
    }

    /// Registers the endpoint on `mux`.
    pub fn routes(self, mux: &mut api::Mux) {
        let handler = Arc::new(self);
        let h = Arc::clone(&handler);
        add(
            mux,
            "GET /api/v1/admin/transcode/hardware",
            Level::Admin,
            move |request| {
                let h = Arc::clone(&h);
                async move { h.get(request).await }
            },
        );
    }

    /// The response from the engine's current capabilities.
    pub async fn body(&self) -> Body {
        let capabilities = self.source.capabilities().await;
        let mut body = Body {
            backends: Vec::new(),
            ..Body::default()
        };
        let Some(transcode) = &capabilities.transcode else {
            return body;
        };
        body.enabled = true;
        body.active = transcode.hwaccel.clone();
        for backend in &transcode.hw_backends {
            body.backends.push(backend_of(backend));
        }
        body
    }

    pub(crate) async fn get(&self, _request: Request) -> Response {
        api::write_json(StatusCode::OK, &self.body().await)
    }
}

fn backend_of(status: &crate::vodengine::HWBackendStatus) -> Backend {
    Backend {
        name: status.name.clone(),
        usable: status.usable,
        reason: status.reason.clone(),
        detail: status.detail.clone(),
        experimental: status.experimental,
        codecs: status.codecs.clone(),
        speed: status.speed,
        first_segment: status.first_segment,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vodengine::{HWBackendStatus, TranscodeCapabilities};

    struct FakeSource(Capabilities);

    impl Source for FakeSource {
        fn capabilities(&self) -> Pin<Box<dyn Future<Output = Capabilities> + Send + '_>> {
            let out = self.0.clone();
            Box::pin(async move { out })
        }
    }

    async fn get(capabilities: Capabilities) -> Body {
        let handler = Handler::new(Arc::new(FakeSource(capabilities)));
        handler.body().await
    }

    #[tokio::test]
    async fn report() {
        let transcode = TranscodeCapabilities {
            hwaccel: "qsv".to_string(),
            hw_backends: vec![
                HWBackendStatus {
                    name: "qsv".to_string(),
                    usable: true,
                    codecs: vec!["h264".to_string()],
                    speed: 6.5,
                    first_segment: 1.1,
                    ..HWBackendStatus::default()
                },
                HWBackendStatus {
                    name: "vaapi".to_string(),
                    reason: "device_missing".to_string(),
                    detail: "no render node".to_string(),
                    ..HWBackendStatus::default()
                },
            ],
            ..TranscodeCapabilities::default()
        };
        let body = get(Capabilities {
            transcode: Some(transcode),
            ..Capabilities::default()
        })
        .await;
        assert!(body.enabled);
        assert_eq!(body.active, "qsv");
        assert_eq!(body.backends.len(), 2);
        assert_eq!(body.backends[1].reason, "device_missing");
        assert!(!body.backends[1].usable);
        let first = &body.backends[0];
        assert_eq!(first.codecs, vec!["h264".to_string()]);
        assert_eq!(first.speed, 6.5);
        assert_eq!(first.first_segment, 1.1);
    }

    #[tokio::test]
    async fn empty_is_an_array() {
        let body = get(Capabilities::default()).await;
        assert!(body.backends.is_empty());
        assert!(!body.enabled);
    }
}
