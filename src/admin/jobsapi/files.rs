//! A library's files that have no probe result: waiting for their probe, or
//! failed. Port of `internal/admin/jobsapi/files.go`.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::Request;
use axum::response::Response;
use http::StatusCode;
use serde::Serialize;

use crate::catalog::{self, VideoFile};
use crate::timestamp::Timestamp;

fn is_zero(value: &Timestamp) -> bool {
    value.is_zero()
}
use crate::platform::api::{self, Failure};

use super::{internal, path_param, query_of, Handler};

/// A failed probe, as the scan step records it in a failed task.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FailedProbe {
    /// The file version the probe failed on.
    pub version: String,
    /// Why it failed.
    pub error: String,
    /// The failed task; a retry route can name it.
    pub task_id: String,
    /// How many attempts it took.
    pub attempts: i64,
    /// When it failed.
    pub at: Timestamp,
}

/// Reads the failed probe tasks the file list marks. The scan step owns the
/// payload shape, so it supplies this.
pub trait Probes: Send + Sync {
    /// Failed probes by file id, latest first.
    fn failed_probes<'a>(
        &'a self,
    ) -> super::JobFuture<'a, Result<BTreeMap<String, FailedProbe>, crate::catalog::Error>>;
}

/// A file that has not been probed: waiting for its probe, or failed.
#[derive(Debug, Clone, Default, Serialize)]
pub struct FileJson {
    /// The file id.
    pub id: String,
    /// Its path relative to the library root.
    pub path: String,
    /// Its size.
    #[serde(rename = "size_bytes")]
    pub size: i64,
    /// `"unprobed"` or `"failed"`.
    pub state: String,
    /// Why the probe failed; omitted unless it did.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub error: String,
    /// The failed task; omitted unless there is one.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub task_id: String,
    /// How many attempts it took; omitted when none.
    #[serde(skip_serializing_if = "is_zero_i64")]
    pub attempts: i64,
    /// When it failed; omitted unless it did.
    #[serde(skip_serializing_if = "is_zero")]
    pub failed_at: Timestamp,
}

fn failed_file(file: &VideoFile, probe: &FailedProbe) -> FileJson {
    FileJson {
        id: file.id.clone(),
        path: file.rel_path.clone(),
        size: file.size,
        state: "failed".to_string(),
        error: probe.error.clone(),
        task_id: probe.task_id.clone(),
        attempts: probe.attempts,
        failed_at: probe.at,
    }
}

fn is_zero_i64(value: &i64) -> bool {
    *value == 0
}

impl Handler {
    pub(super) async fn library_files(&self, request: Request) -> Response {
        api::finish(self.library_files_inner(request).await)
    }

    async fn library_files_inner(&self, request: Request) -> Result<Response, Failure> {
        let Some(libraries) = self.libraries_public() else {
            return Err(api::no_endpoint().into());
        };
        let query = query_of(&request)?;
        let mut state = query.get("state").unwrap_or("").to_string();
        if state.is_empty() {
            state = "unprobed".to_string();
        }
        if state != "unprobed" && state != "failed" {
            return Err(
                api::Invalid::new("state", api::Expected::OneOf, api::Got::Unknown)
                    .allowed(["unprobed", "failed"])
                    .error(
                        api::ErrorCode::InvalidState,
                        "state must be unprobed or failed",
                    )
                    .into(),
            );
        }
        let limit = super::parse_limit(&query, 100, 500)?;
        let after = query.get("after").unwrap_or("").to_string();
        let id = path_param(&request, "id");
        match libraries.get_library(&id).await {
            Ok(_) => {}
            Err(catalog::Error::NotFound) => {
                return Err(api::not_found("library", &id, "library not found").into())
            }
            Err(e) => return Err(internal(e)),
        }
        let Some(probes) = self.probes_public() else {
            return Err(api::no_endpoint().into());
        };
        let probes = probes.failed_probes().await.map_err(internal)?;
        let mut out = FileList {
            items: Vec::new(),
            total: 0,
            next_after: String::new(),
        };

        if state == "unprobed" {
            let (files, total) = libraries
                .unprobed_files(&id, &after, limit)
                .await
                .map_err(internal)?;
            out.total = total;
            for file in &files {
                let mut item = FileJson {
                    id: file.id.clone(),
                    path: file.rel_path.clone(),
                    size: file.size,
                    state: "unprobed".to_string(),
                    ..FileJson::default()
                };
                if let Some(probe) = probes.get(&file.id) {
                    if probe.version == file.version {
                        item = failed_file(file, probe);
                    }
                }
                out.items.push(item);
            }
            if files.len() as i64 == limit && (files.len() as i64) < total {
                if let Some(last) = files.last() {
                    out.next_after = last.rel_path.clone();
                }
            }
            return Ok(api::write_json(StatusCode::OK, &out));
        }

        let mut failed: Vec<FileJson> = Vec::new();
        for (file_id, probe) in &probes {
            let file = match libraries.get_video_file(file_id).await {
                Ok(file) => file,
                Err(catalog::Error::NotFound) => continue,
                Err(e) => return Err(internal(e)),
            };
            if file.library_id != id
                || file.removed()
                || !file.probed_at.is_zero()
                || probe.version != file.version
            {
                continue;
            }
            failed.push(failed_file(&file, probe));
        }
        failed.sort_by(|a, b| a.path.cmp(&b.path));
        out.total = failed.len() as i64;
        for file in failed {
            if file.path <= after {
                continue;
            }
            if out.items.len() as i64 == limit {
                if let Some(last) = out.items.last() {
                    out.next_after = last.path.clone();
                }
                break;
            }
            out.items.push(file);
        }
        Ok(api::write_json(StatusCode::OK, &out))
    }
}

#[derive(Debug, Clone, Default, Serialize)]
struct FileList {
    items: Vec<FileJson>,
    total: i64,
    #[serde(skip_serializing_if = "String::is_empty")]
    next_after: String,
}

/// The handler's library reader, when the route is registered.
impl Handler {
    pub(super) fn libraries_public(&self) -> Option<Arc<dyn super::Libraries>> {
        self.libraries_handle()
    }

    pub(super) fn probes_public(&self) -> Option<Arc<dyn Probes>> {
        self.probes_handle()
    }
}
