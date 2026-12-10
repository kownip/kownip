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
    Memory, MemoryStats, NoMemory, Resources,
};
use crate::admin::jobsapi::{JobJson, TaskCounts};
use crate::catalog::{Library, LibraryCounts};
use moss_platform::tasks::to_raw;
use moss_platform::timestamp::Timestamp;

/// A fake allocator: the values are the test's, not the process's.
struct FakeMemory(Memory);

impl MemoryStats for FakeMemory {
    fn memory(&self) -> Option<Memory> {
        Some(self.0)
    }
}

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

async fn get(sources: Sources, query: &str) -> (StatusCode, Value) {
    let (status, value, _) = get_raw(sources, query).await;
    (status, value)
}

#[tokio::test]
async fn dashboard() {
    let (status, body) = get(sources(), "?jobs=2").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["health"]["status"], "ok");
    assert_eq!(body["unavailable"], json!([]));
    assert_eq!(body["libraries"].as_array().unwrap().len(), 2);
    let film = &body["libraries"][0];
    let film_counts = &film["counts"];
    assert_eq!(film_counts["movies"], 3);
    assert_eq!(film_counts["files"], 4);
    assert_eq!(film_counts["unprobed"], 1);
    assert_eq!(film_counts["unmatched"], 2);
    assert!(
        film_counts.get("series").is_none(),
        "movies counts carry series"
    );
    assert_eq!(film["size_bytes"], 400);
    let show = &body["libraries"][1];
    let show_counts = &show["counts"];
    assert_eq!(show_counts["series"], 2);
    assert_eq!(show_counts["seasons"], 5);
    assert_eq!(show_counts["episodes"], 10);
    assert_eq!(show_counts["files"], 9);
    assert!(
        show_counts.get("movies").is_none(),
        "shows counts carry movies"
    );
    let j = &body["jobs"];
    assert_eq!(j["running"], 2);
    assert_eq!(j["queued"], 1);
    assert_eq!(j["paused"], 1);
    assert_eq!(j["recent"].as_array().unwrap().len(), 2);
    let a = &body["activity"];
    assert_eq!(a["dropped"], 4);
    assert_eq!(a["recent"], json!([]));
    let res = &body["resources"];
    assert_eq!(res["memory"]["alloc_bytes"], 1000);
    assert_eq!(res["memory"]["sys_bytes"], 2000);
    assert_eq!(res["data_dir"]["free_bytes"], 3000);
    assert_eq!(res["data_dir"]["total_bytes"], 4000);
    let roots = res["library_roots"].as_array().unwrap();
    assert_eq!(roots.len(), 2);
    assert_eq!(roots[0]["library_id"], "l1");
    assert_eq!(roots[0]["readable"], true);
    assert_eq!(roots[1]["library_id"], "l2");
    assert_eq!(roots[1]["readable"], false);
    let providers = body["metadata_providers"].as_array().unwrap();
    assert_eq!(providers.len(), 1);
    assert_eq!(providers[0]["name"], "tmdb");
    assert_eq!(providers[0]["configured"], true);
    assert!(providers[0].get("last_success_at").is_none());
    assert!(providers[0].get("last_error").is_none());
    assert_eq!(body["streams"]["active"], 2);
    let counts = body["library_counts"].as_array().unwrap();
    assert_eq!(counts.len(), 2);
    assert_eq!(counts[0]["library_id"], "l1");
    assert_eq!(counts[0]["movies"], 3);
    assert_eq!(counts[0]["size_bytes"], 400);
    assert_eq!(counts[1]["library_id"], "l2");
    assert_eq!(counts[1]["series"], 2);
    assert_eq!(counts[1]["episodes"], 10);
    assert_eq!(counts[1]["size_bytes"], 900);
    let s = &body["server"];
    assert_eq!(s["version"], "1.2.3");
    assert_eq!(s["spec_version"], "0.5.0");
    assert_eq!(s["uptime_s"], 3600);
    assert_eq!(s["started_at"], "2026-10-23T11:00:00Z");
}

#[tokio::test]
async fn dashboard_library_counts_fail() {
    let mut src = sources();
    src.library_counts = Some(Arc::new(|| {
        Box::pin(async { Err("boom".to_string()) }) as BoxFuture<'static, _>
    }));
    let (status, body) = get(src, "").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["unavailable"], json!(["library_counts"]));
    assert!(body.get("library_counts").is_none());
    for key in ["libraries", "jobs", "activity", "server"] {
        assert!(body.get(key).is_some(), "{key} missing");
    }
}

#[tokio::test]
async fn dashboard_empty_library_counts() {
    let mut src = sources();
    src.library_counts = Some(Arc::new(|| {
        Box::pin(async { Ok(Vec::new()) }) as BoxFuture<'static, _>
    }));
    let (status, _body, raw) = get_raw(src, "").await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        String::from_utf8_lossy(&raw).contains(r#""library_counts":[]"#),
        "empty library_counts is not []: {}",
        String::from_utf8_lossy(&raw)
    );
}

#[tokio::test]
async fn dashboard_nil_optional_sources() {
    let mut src = sources();
    src.library_counts = None;
    src.server = None;
    src.resources = None;
    src.metadata_providers = None;
    src.streams = None;
    let (status, body) = get(src, "").await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.get("server").is_none());
    for key in [
        "library_counts",
        "resources",
        "metadata_providers",
        "streams",
    ] {
        assert!(body.get(key).is_none(), "{key} present without a source");
    }
    assert_eq!(body["unavailable"], json!([]));
}

#[tokio::test]
async fn dashboard_partial_failure() {
    let mut src = sources();
    src.ping = Arc::new(|| Box::pin(async { Err("down".to_string()) }) as BoxFuture<'static, _>);
    src.libraries =
        Arc::new(|| Box::pin(async { Err("boom".to_string()) }) as BoxFuture<'static, _>);
    let (status, body) = get(src, "").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["health"]["status"], "unhealthy");
    assert_eq!(body["unavailable"], json!(["libraries"]));
    assert!(body.get("libraries").is_none());
}

#[tokio::test]
async fn dashboard_bad_counts() {
    for q in ["?jobs=-1", "?jobs=51", "?activity=x"] {
        let (status, body) = get(sources(), q).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{q}");
        assert_eq!(body["error"]["code"], "invalid_limit", "{q}");
    }
}

#[tokio::test]
async fn dashboard_new_sections_fail() {
    let mut src = sources();
    src.resources = Some(Arc::new(|| {
        Box::pin(async { Err("boom".to_string()) }) as BoxFuture<'static, _>
    }));
    src.metadata_providers = Some(Arc::new(|| Err("boom".to_string())));
    src.streams = Some(Arc::new(|| {
        Box::pin(async { Err("boom".to_string()) }) as BoxFuture<'static, _>
    }));

    let (status, body) = get(src, "").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["unavailable"],
        json!(["resources", "metadata_providers", "streams"])
    );
    for key in ["resources", "metadata_providers", "streams"] {
        assert!(
            body.get(key).is_none(),
            "{key} present although unavailable"
        );
    }
    for key in ["libraries", "library_counts", "jobs", "activity", "server"] {
        assert!(body.get(key).is_some(), "{key} missing");
    }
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

#[tokio::test]
async fn dashboard_queued_zero_is_sent() {
    let mut src = sources();
    src.jobs = Some(Arc::new(|_recent| {
        Box::pin(async {
            Ok(JobsSummary {
                running: 1,
                ..JobsSummary::default()
            })
        }) as BoxFuture<'static, _>
    }));
    let (status, _body, raw) = get_raw(src, "").await;
    assert_eq!(status, StatusCode::OK);
    let text = String::from_utf8_lossy(&raw);
    for want in [r#""queued":0"#, r#""paused":0"#, r#""recent":[]"#] {
        assert!(text.contains(want), "{want} is not sent: {text}");
    }
}

#[tokio::test]
async fn dashboard_jobs_fail_lists_the_section_unavailable() {
    let mut src = sources();
    src.jobs = Some(Arc::new(|_recent| {
        Box::pin(async { Err("db down".to_string()) }) as BoxFuture<'static, _>
    }));
    let (status, body) = get(src, "").await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.get("jobs").is_none());
    assert_eq!(body["unavailable"], json!(["jobs"]));
    assert!(
        body.get("libraries").is_some(),
        "a failing jobs source took the rest down"
    );
}

#[tokio::test]
async fn dashboard_without_jobs_source_omits_the_section() {
    let mut src = sources();
    src.jobs = None;
    let (_status, body) = get(src, "").await;
    assert!(body.get("jobs").is_none());
}

// --- resources --------------------------------------------------------

static TEMP_SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

struct TempDir {
    path: std::path::PathBuf,
}

impl TempDir {
    fn new() -> TempDir {
        let path = std::env::temp_dir().join(format!(
            "moss-dashboard-{}-{}",
            std::process::id(),
            TEMP_SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        TempDir {
            path: std::fs::canonicalize(&path).unwrap(),
        }
    }

    fn path(&self) -> String {
        self.path.to_string_lossy().into_owned()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

#[tokio::test]
async fn resources_source() {
    let data_dir = TempDir::new();
    let readable = TempDir::new();
    let file = format!("{}/not-a-directory", data_dir.path());
    std::fs::write(&file, b"x").unwrap();

    let data_dir_path = data_dir.path();
    let readable_path = readable.path();
    let missing = format!("{}/missing", data_dir.path());
    let file_path = file.clone();
    let libraries: super::http::LibrariesFn = Arc::new(move || {
        let readable = readable_path.clone();
        let missing = missing.clone();
        let file = file_path.clone();
        Box::pin(async move {
            Ok(vec![
                library("l1", "A", "movies", &readable),
                library("l2", "B", "movies", &missing),
                library("l3", "C", "movies", &file),
            ])
        }) as BoxFuture<'static, _>
    });

    let source = resources_source_fn(
        data_dir_path,
        Some(libraries),
        Arc::new(FakeMemory(Memory {
            alloc_bytes: 1000,
            sys_bytes: 2000,
        })),
    );
    let resources = source().await.expect("resources");
    let memory = resources.memory.expect("memory");
    assert!(memory.sys_bytes > 0);
    let space = resources.data_dir.expect("data_dir");
    assert!(space.free_bytes > 0 && space.total_bytes > 0);
    let roots = resources.library_roots.expect("library_roots");
    assert_eq!(roots.len(), 3);
    assert_eq!(
        roots
            .iter()
            .map(|r| (r.library_id.as_str(), r.readable))
            .collect::<Vec<_>>(),
        vec![("l1", true), ("l2", false), ("l3", false)]
    );
}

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
