//! The built-in downloader's own settings and its pause:
//! `GET`, `PUT /api/v1/admin/downloader/settings` and
//! `PUT`, `DELETE /api/v1/admin/downloader/pause`.
//!
//! Both are kept in the database (`clients::downloader`), which is the one
//! place that says what the downloader is held to. A change reaches the
//! running engine in the same request, after the write: `sync_usenet` reads
//! the pause and the speed limit back and tells the engine, as the start does.
//! A timed pause ends in the engine by itself; the stored one reads as over
//! from its end ([`Pause::at`]) and is cleared at the next sync.

use std::sync::Arc;

use axum::extract::{Request, State};
use axum::response::Response;
use http::StatusCode;
use serde_json::json;

use super::Handler;
use moss_acquisition::clients::downloader::{DownloaderSettingsInput, Pause, PauseInput};
use moss_download::fast_start;
use moss_platform::api::{self, Failure};
use moss_platform::timestamp::Timestamp;

pub(super) async fn get_settings(State(h): State<Arc<Handler>>) -> Result<Response, Failure> {
    let settings = h
        .store
        .downloader()
        .get()
        .await
        .map_err(Failure::internal)?;
    Ok(api::write_json(StatusCode::OK, &settings))
}

pub(super) async fn put_settings(
    State(h): State<Arc<Handler>>,
    request: Request,
) -> Result<Response, Failure> {
    let input: DownloaderSettingsInput = api::decode_json(request).await?;
    // The largest budget the data volume allows, asked only when one is sent.
    // The stores of every server sit under one folder.
    let stores = h.usenet.as_ref().map(|u| u.folder().join("fast-start"));
    let ceiling = match &stores {
        Some(dir) => {
            let dir = dir.clone();
            Some(
                tokio::task::spawn_blocking(move || fast_start::ceiling(&dir))
                    .await
                    .map_err(Failure::internal)?,
            )
        }
        None => None,
    };
    let settings = input.check(|| ceiling.flatten())?;
    let store = h.store.downloader();
    store.put(&settings).await.map_err(Failure::internal)?;
    h.sync_usenet().await;
    Ok(api::write_json(StatusCode::OK, &settings))
}

/// The body of a pause answer.
fn pause_body(pause: Pause) -> serde_json::Value {
    json!({ "paused": pause.paused(), "resume_at": pause.resume_at() })
}

pub(super) async fn put_pause(
    State(h): State<Arc<Handler>>,
    request: Request,
) -> Result<Response, Failure> {
    let input: PauseInput = api::decode_json(request).await?;
    let minutes = input.check()?;
    let pause = Pause::for_minutes(minutes, Timestamp::now());
    h.store
        .downloader()
        .set_pause(pause)
        .await
        .map_err(Failure::internal)?;
    h.sync_usenet().await;
    Ok(api::write_json(StatusCode::OK, &pause_body(pause)))
}

pub(super) async fn delete_pause(State(h): State<Arc<Handler>>) -> Result<Response, Failure> {
    h.store
        .downloader()
        .set_pause(Pause::Running)
        .await
        .map_err(Failure::internal)?;
    h.sync_usenet().await;
    Ok(api::write_json(StatusCode::OK, &pause_body(Pause::Running)))
}
