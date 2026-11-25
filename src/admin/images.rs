//! Administrative image storage usage.
use crate::{
    catalog,
    platform::api,
    server::{add, Level},
};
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
    add(
        mux,
        "GET /api/v1/admin/images/usage",
        Level::Admin,
        move |_| {
            let store = Arc::clone(&store);
            async move {
                match store.image_usage().await {
                    Ok(rows) => {
                        let kinds: Vec<Kind> = rows
                            .into_iter()
                            .map(|(kind, files, bytes)| Kind { kind, files, bytes })
                            .collect();
                        let total_bytes = kinds.iter().map(|k| k.bytes).sum();
                        api::write_json(http::StatusCode::OK, &Usage { kinds, total_bytes })
                    }
                    Err(error) => api::write_error(api::Failure::internal(error)),
                }
            }
        },
    );
}
