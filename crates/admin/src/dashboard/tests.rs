//! The Go tests of `internal/admin/dashboard`, ported.

use std::sync::Arc;

use axum::body::Body;
use axum::handler::Handler as _;
use http::{Method, Request, StatusCode};
use http_body_util::BodyExt as _;
use serde_json::{json, Value};

use super::http::{BoxFuture, Handler, JobsSummary, MetadataProvider, ServerInfo, Sources};
use super::resources::{
    dir_readable, disk_space, resources_source as resources_source_fn, DataDirSpace, LibraryRoot,
    Memory, NoMemory, Resources,
};
use crate::jobsapi::{JobJson, TaskCounts};
use moss_catalog::{Library, LibraryCounts};
use moss_jobs::tasks::to_raw;
use moss_platform::timestamp::Timestamp;

fn library(id: &str, name: &str, kind: &str, root: &str) -> Library {
    Library {
        id: id.to_string(),
        name: name.to_string(),
        kind: kind.to_string(),
        storage_type: "local".to_string(),
        root_path: root.to_string(),
        scan_interval_s: 0,
        scan_schedule: String::new(),
        lounge_sharing: true,
        auto_metadata: false,
        last_scan_at: Timestamp::ZERO,
        created_at: Timestamp(1_700_000_000_000),
    }
}

fn jobs_json(id: &str, state: &str) -> JobJson {
    JobJson {
        id: id.to_string(),
        kind: "reindex".to_string(),
        state: state.to_string(),
        priority: "normal".to_string(),
        created_at: Timestamp(1_700_000_000_000),
        tasks: TaskCounts {
            total: 1,
            ..TaskCounts::default()
        },
        ..JobJson::default()
    }
}

fn sources() -> Sources {
    Sources {
        ping: Arc::new(|| Box::pin(async { Ok(()) }) as BoxFuture<'static, _>),
        libraries: Arc::new(|| {
            Box::pin(async {
                Ok(vec![
                    library("l1", "Films", "movies", "/films"),
                    library("l2", "Shows", "shows", "/shows"),
                ])
            }) as BoxFuture<'static, _>
        }),
        library_counts: Some(Arc::new(|| {
            Box::pin(async {
                Ok(vec![
                    LibraryCounts {
                        library_id: "l1".to_string(),
                        movies: 3,
                        files: 4,
                        unprobed: 1,
                        unmatched: 2,
                        size_bytes: 400,
                        ..LibraryCounts::default()
                    },
                    LibraryCounts {
                        library_id: "l2".to_string(),
                        series: 2,
                        seasons: 5,
                        episodes: 10,
                        files: 9,
                        unmatched: 1,
                        size_bytes: 900,
                        ..LibraryCounts::default()
                    },
                ])
            }) as BoxFuture<'static, _>
        })),
        server: Some(Arc::new(|| ServerInfo {
            name: String::new(),
            version: "1.2.3".to_string(),
            spec_version: "0.5.0".to_string(),
            started_at: Timestamp(1_792_753_200_000),
        })),
        jobs: Some(Arc::new(|recent| {
            Box::pin(async move {
                let all = [
                    jobs_json("j4", "queued"),
                    jobs_json("j3", "running"),
                    jobs_json("j2", "paused"),
                    jobs_json("j1", "running"),
                ];
                Ok(JobsSummary {
                    running: 2,
                    paused: 1,
                    queued: 1,
                    recent: all[..recent.min(all.len())].to_vec(),
                })
            }) as BoxFuture<'static, _>
        })),
        activity: Arc::new(|_limit| (Vec::new(), 4)),
        resources: Some(Arc::new(|| {
            Box::pin(async {
                Ok(Resources {
                    memory: Some(Memory {
                        alloc_bytes: 1000,
                        sys_bytes: 2000,
                    }),
                    data_dir: Some(DataDirSpace {
                        free_bytes: 3000,
                        total_bytes: 4000,
                    }),
                    library_roots: Some(vec![
                        LibraryRoot {
                            library_id: "l1".to_string(),
                            readable: true,
                        },
                        LibraryRoot {
                            library_id: "l2".to_string(),
                            readable: false,
                        },
                    ]),
                })
            }) as BoxFuture<'static, _>
        })),
        metadata_providers: Some(Arc::new(|| {
            Ok(vec![MetadataProvider {
                name: "tmdb".to_string(),
                configured: true,
            }])
        })),
        streams: Some(Arc::new(|| {
            Box::pin(async { Ok(to_raw(&json!({"active": 2}))) }) as BoxFuture<'static, _>
        })),
    }
}

async fn body_json(response: axum::response::Response) -> (StatusCode, Value, Vec<u8>) {
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, value, bytes.to_vec())
}

async fn get_raw(sources: Sources, query: &str) -> (StatusCode, Value, Vec<u8>) {
    // 2026-10-23 12:00 UTC.
    let handler = Handler::new(sources).with_now(|| Timestamp(1_792_756_800_000));
    let request = Request::builder()
        .method(Method::GET)
        .uri(format!("/api/v1/admin/dashboard{query}"))
        .body(Body::empty())
        .unwrap();
    body_json(super::http::get.call(request, Arc::new(handler)).await).await
}

#[tokio::test]
async fn dashboard_resources_partial() {
    let mut src = sources();
    src.resources = Some(Arc::new(|| {
        Box::pin(async { Ok(Resources::default()) }) as BoxFuture<'static, _>
    }));
    let (status, _body, raw) = get_raw(src, "").await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        String::from_utf8_lossy(&raw).contains(r#""resources":{}"#),
        "empty resources is not an empty object: {}",
        String::from_utf8_lossy(&raw)
    );
}

// --- resources --------------------------------------------------------

#[tokio::test]
async fn resources_source_omits_unreadable_parts() {
    let libraries: super::http::LibrariesFn =
        Arc::new(|| Box::pin(async { Err("boom".to_string()) }) as BoxFuture<'static, _>);
    let source = resources_source_fn(String::new(), Some(libraries), Arc::new(NoMemory));
    let resources = source().await.expect("resources");
    assert!(resources.memory.is_none());
    assert!(resources.data_dir.is_none());
    assert!(resources.library_roots.is_none());

    // A missing directory is not readable, and an empty path never is.
    assert!(!dir_readable(""));
    assert!(!dir_readable("/definitely/not/here"));
    assert!(disk_space("/").is_ok());
}
