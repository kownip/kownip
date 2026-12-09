//! Administrative image storage usage.
use crate::{
    catalog,
    platform::api::{self, Failure},
    server::{self, Level},
};
use axum::{extract::State, response::Response};
use serde::Serialize;
use std::sync::Arc;

#[derive(Serialize)]
struct Kind {
    kind: String,
    files: i64,
    bytes: i64,
}
#[derive(Serialize)]
struct Usage {
    kinds: Vec<Kind>,
    total_bytes: i64,
}

/// Registers the image usage endpoint.
pub fn routes(mux: &mut api::Mux, store: Arc<catalog::Store>) {
    server::routes(mux, store).add("GET /api/v1/admin/images/usage", Level::Admin, usage);
}

async fn usage(State(store): State<Arc<catalog::Store>>) -> Result<Response, Failure> {
    let kinds: Vec<Kind> = store
        .image_usage()
        .await
        .map_err(Failure::internal)?
        .into_iter()
        .map(|(kind, files, bytes)| Kind { kind, files, bytes })
        .collect();
    let total_bytes = kinds.iter().map(|k| k.bytes).sum();
    Ok(api::write_json(
        http::StatusCode::OK,
        &Usage { kinds, total_bytes },
    ))
}
