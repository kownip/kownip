//! The probe handler and the immediate probe. Port of
//! `internal/catalog/scan/probe.go`.

use serde::{Deserialize, Serialize};

use super::Scanner;
use crate::catalog::{self, VideoFile};
use crate::platform::tasks::{NewTask, Task, TaskFailure};

/// A probe task's payload. `path` is for the admin's failed list; the handler
/// works from the file id and version.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct ProbePayload {
    pub file_id: String,
    pub version: String,
    pub path: String,
}

/// The task that probes `file` at its current version. Its key is
/// `<file id>@<version>`, so a changed file gets a new task and the old one
/// finds itself superseded.
pub(crate) fn probe_task(file: &VideoFile) -> NewTask {
    let payload = ProbePayload {
        file_id: file.id.clone(),
        version: file.version.clone(),
        path: file.rel_path.clone(),
    };
    let json = serde_json::to_value(&payload).unwrap_or(serde_json::Value::Null);
    NewTask {
        kind: super::KIND_PROBE.to_string(),
        key: format!("{}@{}", file.id, file.version),
        payload: Some(json),
        skip_if_failed: true,
        ..NewTask::default()
    }
}

/// The probe handler. It first checks its work is still needed and returns
/// `Ok(())` when it is not. `cancel` is the attempt's token, as Go's handler
/// received the task's context.
pub(crate) async fn probe(
    scanner: &Scanner,
    task: Task,
    cancel: &tokio_util::sync::CancellationToken,
) -> Result<(), TaskFailure> {
    let payload: ProbePayload = match task.payload.as_ref() {
        Some(value) => serde_json::from_value(value.clone())
            .map_err(|e| TaskFailure::permanent(format!("probe: bad payload: {e}")))?,
        None => {
            return Err(TaskFailure::permanent(
                "probe: bad payload: EOF".to_string(),
            ))
        }
    };
    let file = match scanner.store.get_video_file(&payload.file_id).await {
        Ok(file) => file,
        Err(catalog::Error::NotFound) => return Ok(()),
        Err(e) => return Err(TaskFailure::plain(format!("probe: {e}"))),
    };
    if file.removed()
        || file.version != payload.version
        || (!file.probed_at.is_zero() && !file.media_info.is_empty())
    {
        return Ok(());
    }
    match probe_and_save(scanner, file, cancel.clone()).await {
        Ok(_) => Ok(()),
        Err(ProbeError::UnsupportedFormat(message)) => Err(TaskFailure::permanent(message)),
        Err(ProbeError::BadMediaInfo(message)) => Err(TaskFailure::permanent(message)),
        Err(ProbeError::Other(message)) => Err(TaskFailure::plain(message)),
    }
}

/// Why a probe failed, in the shape the handler steers on.
#[derive(Debug)]
pub(crate) enum ProbeError {
    UnsupportedFormat(String),
    BadMediaInfo(String),
    Other(String),
}

/// Probes one file right away and returns the saved row. It skips the queue,
/// for a person who asked to play a file the scan has not reached yet.
pub async fn probe_now(scanner: &Scanner, file_id: &str) -> catalog::Result<VideoFile> {
    let file = scanner
        .store
        .get_video_file(file_id)
        .await
        .map_err(|e| match e {
            catalog::Error::NotFound => catalog::Error::NotFound,
            other => catalog::Error::Message(format!("probe: {other}")),
        })?;
    if file.removed() {
        return Err(catalog::Error::Message(
            "probe: catalog: not found".to_string(),
        ));
    }
    if !file.probed_at.is_zero() && !file.media_info.is_empty() {
        return Ok(file);
    }
    probe_and_save(scanner, file, tokio_util::sync::CancellationToken::new())
        .await
        .map_err(|e| match e {
            ProbeError::UnsupportedFormat(m)
            | ProbeError::BadMediaInfo(m)
            | ProbeError::Other(m) => catalog::Error::Message(m),
        })
}

/// Asks the engine about `file` and saves the media info and tracks. The file
/// may have changed while the engine worked; the row is saved over only if it
/// is still the version `file` had.
async fn probe_and_save(
    scanner: &Scanner,
    file: VideoFile,
    cancel: tokio_util::sync::CancellationToken,
) -> Result<VideoFile, ProbeError> {
    let info = scanner.engine.probe(&file.id, &cancel).await.map_err(|e| {
        if e.is(&crate::vodengine::ERR_UNSUPPORTED_FORMAT) {
            ProbeError::UnsupportedFormat(e.message().to_string())
        } else {
            ProbeError::Other(e.message().to_string())
        }
    })?;
    let raw = crate::json::marshal(&info)
        .map_err(|e| ProbeError::BadMediaInfo(format!("probe: media info does not encode: {e}")))?;
    let current = match scanner.store.get_video_file(&file.id).await {
        Ok(current) => current,
        Err(catalog::Error::NotFound) => return Ok(VideoFile::default()),
        Err(e) => return Err(ProbeError::Other(format!("probe: {e}"))),
    };
    if current.version != file.version {
        return Ok(current);
    }
    let mut current = current;
    current.container = info.container.clone();
    current.duration_ms = info.duration_ms as i64;
    current.media_info = String::from_utf8_lossy(&raw).into_owned();
    current.probed_at = scanner.now();
    let mut tracks = super::tracks_from(&info);
    scanner
        .store
        .save_video_file(&mut current, &mut tracks)
        .await
        .map_err(|e| ProbeError::Other(format!("probe: {e}")))?;
    Ok(current)
}
