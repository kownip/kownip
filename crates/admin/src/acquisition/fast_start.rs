//! `GET` and `DELETE /api/v1/admin/download-clients/{id}/fast-start`: the
//! fast start store of an on-demand Usenet client, and clearing it.
//!
//! Each on-demand Usenet client has a store of its own. Without a running
//! downloader the numbers come from the store's files on disk; the downloader
//! is not started.

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::response::Response;
use http::StatusCode;
use serde::Serialize;

use super::{lookup_error, no_content, ClientSettings, Handler, CLIENT_TAKEN};
use moss_acquisition::clients::store::Stored;
use moss_download::fast_start;
use moss_platform::api::{self, Failure};

/// The store of a client, as the stats route returns it.
#[derive(Debug, Serialize)]
struct FastStartStats {
    enabled: bool,
    bytes_used: u64,
    bytes_limit: u64,
    entries: u64,
    full_entries: u64,
    ahead_entries: u64,
    hits_bytes: u64,
    miss_bytes: u64,
    skipped_bytes: u64,
    /// `None` when the data volume cannot be read.
    ceiling_bytes: Option<u64>,
    running: bool,
}

impl Handler {
    /// The client `id`; 409 `not_usenet_client` for any but an on-demand
    /// Usenet client.
    async fn usenet_client(&self, id: &str) -> Result<Stored<ClientSettings>, Failure> {
        let stored = self.store.get_client(id).await.map_err(lookup_error(
            "download client",
            id,
            CLIENT_TAKEN,
        ))?;
        if !stored.settings.usenet_on_demand() {
            return Err(api::conflict(
                crate::codes::NOT_USENET_CLIENT,
                "fast start is only for an on-demand built-in Usenet client",
            )
            .into());
        }
        Ok(stored)
    }
}

pub(super) async fn get_fast_start(
    State(h): State<Arc<Handler>>,
    Path(id): Path<String>,
) -> Result<Response, Failure> {
    let stored = h.usenet_client(&id).await?;
    let settings = stored.settings.engine_settings().unwrap_or_default();
    let (stats, running, ceiling_bytes) = match &h.usenet {
        Some(usenet) => {
            let (stats, running) = usenet.fast_start_stats(&id, settings).await;
            let dir = fast_start::store_dir(usenet.folder(), &id);
            let ceiling_bytes = tokio::task::spawn_blocking(move || fast_start::ceiling(&dir))
                .await
                .map_err(Failure::internal)?;
            (stats, running, ceiling_bytes)
        }
        None => (Default::default(), false, None),
    };
    let body = FastStartStats {
        enabled: settings.fast_start,
        bytes_used: stats.bytes,
        bytes_limit: settings.fast_start_bytes,
        entries: stats.files,
        full_entries: stats.full_files,
        ahead_entries: stats.ahead_files,
        hits_bytes: stats.hit_bytes,
        miss_bytes: stats.miss_bytes,
        skipped_bytes: stats.skipped_bytes,
        ceiling_bytes,
        running,
    };
    Ok(api::write_json(StatusCode::OK, &body))
}

pub(super) async fn clear_fast_start(
    State(h): State<Arc<Handler>>,
    Path(id): Path<String>,
) -> Result<Response, Failure> {
    h.usenet_client(&id).await?;
    if let Some(usenet) = &h.usenet {
        usenet
            .clear_fast_start(&id)
            .await
            .map_err(Failure::internal)?;
    }
    Ok(no_content())
}
