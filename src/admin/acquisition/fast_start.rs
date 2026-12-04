//! `GET` and `DELETE /api/v1/admin/download-clients/{id}/fast-start`: the
//! fast start store of a built-in Usenet client, and clearing it.
//!
//! The store belongs to the client's provider (host, port and user), so
//! clients of one provider share it. Without a running engine the numbers
//! come from the store's files on disk; the engine is not started.

use axum::extract::Request;
use axum::response::Response;
use http::StatusCode;
use serde::Serialize;

use super::store::Stored;
use super::{id_param, lookup_error, no_content, ClientSettings, Handler, CLIENT_TAKEN};
use crate::download::engine_usenet::{self, provider_key};
use crate::download::{fast_start, ClientKind};
use crate::platform::api::{self, ErrorCode, Failure};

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
    /// The client `id` and its provider key; 409 `not_usenet_client` for
    /// any other kind.
    async fn usenet_client(&self, id: &str) -> Result<(Stored<ClientSettings>, String), Failure> {
        let stored = self.store.get_client(id).await.map_err(lookup_error(
            "download client",
            id,
            CLIENT_TAKEN,
        ))?;
        if stored.settings.client_kind() != ClientKind::BuiltinUsenet {
            return Err(api::conflict(
                ErrorCode::NotUsenetClient,
                "fast start is only for the built-in Usenet client",
            )
            .into());
        }
        let s = &stored.settings;
        let key = provider_key(&s.host, s.port, &s.username);
        Ok((stored, key))
    }

    pub(super) async fn get_fast_start(&self, request: Request) -> Result<Response, Failure> {
        let (stored, key) = self.usenet_client(&id_param(&request)).await?;
        let settings = stored.settings.fast_start_settings();
        let (stats, running) = engine_usenet::fast_start_stats(&key, settings)
            .await
            .unwrap_or_default();
        let ceiling_bytes = match engine_usenet::folder() {
            Some(folder) => {
                let dir = fast_start::store_dir(folder, &key);
                tokio::task::spawn_blocking(move || fast_start::ceiling(&dir))
                    .await
                    .map_err(Failure::internal)?
            }
            None => None,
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

    pub(super) async fn clear_fast_start(&self, request: Request) -> Result<Response, Failure> {
        let (_, key) = self.usenet_client(&id_param(&request)).await?;
        engine_usenet::clear_fast_start(&key)
            .await
            .map_err(Failure::internal)?;
        Ok(no_content())
    }
}
