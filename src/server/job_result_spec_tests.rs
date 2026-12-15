//! Every job kind's stored `result` against its schema in `api/openapi.yaml`.

use serde_json::Value;

use super::spec_check::Spec;
use moss_acquisition::client_redownload::{self, Report};
use moss_acquisition::fast_start::{self, Outcome as FastOutcome};
use moss_acquisition::requests;
use moss_acquisition::titles::{self, JobResult, OutcomeKind, SearchRecord, TitleKind};
use moss_acquisition::usenet_health::{self, TickResult};
use moss_acquisition::wanted::{RssIndexer, RssResult, WantedGrab, WantedResult};
use moss_admin::jobsapi::collaborators::MetadataResultJson;
use moss_admin::titles::moving::{self, FileOutcome, MoveResult};
use moss_files::jobs::strm;
use moss_metadata::segments::{community, tasks as segments, tasks::FoundCounts};

// --- representative results --------------------------------------------------

fn scan_results() -> Vec<Value> {
    let mut result = moss_scan::Result {
        found: 3,
        added: 1,
        updated: 1,
        unchanged: 1,
        failed_total: 1,
        outcome: "partial".to_string(),
        ..Default::default()
    };
    result.failed.push(moss_scan::FileError {
        rel_path: "a/b.mkv".to_string(),
        message: "cannot probe".to_string(),
    });
    // A result that never ran has no outcome.
    vec![
        serde_json::to_value(&result).unwrap(),
        serde_json::to_value(moss_scan::Result::default()).unwrap(),
    ]
}

fn metadata_results() -> Vec<Value> {
    vec![
        serde_json::to_value(MetadataResultJson {
            matched: 4,
            unmatched: 1,
            skipped: 2,
            changed: 3,
            failed: 1,
            errors: vec!["provider down".to_string()],
            errors_total: 1,
        })
        .unwrap(),
        serde_json::to_value(MetadataResultJson::default()).unwrap(),
    ]
}

fn reindex_results() -> Vec<Value> {
    vec![serde_json::to_value(moss_search::tasks::Progress { done: 5, total: 9 }).unwrap()]
}

fn title_search_results() -> Vec<Value> {
    let grabbed = SearchRecord {
        kind: "season",
        id: None,
        season: Some(2),
        episode: None,
        episode_ids: vec!["e1".to_string(), "e2".to_string()],
        outcome: OutcomeKind::Grabbed,
        grab_id: Some("g1".to_string()),
        release_title: Some("Show.S02.1080p".to_string()),
        message: None,
    };
    let failed = SearchRecord {
        kind: "episode",
        id: Some("e3".to_string()),
        season: Some(2),
        episode: Some(3),
        episode_ids: vec!["e3".to_string()],
        outcome: OutcomeKind::GrabFailed,
        grab_id: None,
        release_title: None,
        message: Some("the client refused it".to_string()),
    };
    let movie = SearchRecord {
        kind: "movie",
        id: Some("m1".to_string()),
        season: None,
        episode: None,
        episode_ids: Vec::new(),
        outcome: OutcomeKind::NothingAccepted,
        grab_id: None,
        release_title: None,
        message: None,
    };
    vec![
        serde_json::to_value(JobResult {
            wanted: 4,
            searched: 4,
            grabbed: 2,
            nothing_found: 1,
            failed: 1,
            searches: vec![grabbed, failed, movie],
        })
        .unwrap(),
        serde_json::to_value(JobResult::default()).unwrap(),
    ]
}

fn title_move_results() -> Vec<Value> {
    let moved = MoveResult {
        kind: "series",
        title_id: "s1".to_string(),
        from_library_id: "l1".to_string(),
        to_library_id: "l2".to_string(),
        from_path: Some("Show".to_string()),
        to_path: Some("Show (2020)".to_string()),
        total: 2,
        moved: 1,
        unchanged: 0,
        failed: 1,
        sidecars_moved: 3,
        folder_removed: false,
        files: vec![
            FileOutcome {
                file_id: "f1".to_string(),
                from: "Show/a.mkv".to_string(),
                to: "Show (2020)/a.mkv".to_string(),
                result: "moved",
                error: None,
            },
            FileOutcome {
                file_id: "f2".to_string(),
                from: "Show/b.mkv".to_string(),
                to: "Show (2020)/b.mkv".to_string(),
                result: "failed",
                error: Some("permission denied".to_string()),
            },
        ],
    };
    // A title with no live file has no folders.
    let empty = MoveResult {
        kind: "movie",
        from_path: None,
        to_path: None,
        ..MoveResult::default()
    };
    vec![
        serde_json::to_value(moved).unwrap(),
        serde_json::to_value(empty).unwrap(),
    ]
}

fn wanted_grabs() -> Vec<WantedGrab> {
    vec![
        WantedGrab {
            title_kind: TitleKind::Series,
            title_id: "s1".to_string(),
            title: "Show".to_string(),
            kind: "season".to_string(),
            season: Some(1),
            episode_ids: vec!["e1".to_string()],
            grab_id: "g1".to_string(),
            release_title: "Show.S01".to_string(),
        },
        WantedGrab {
            title_kind: TitleKind::Movie,
            title_id: "m1".to_string(),
            title: "Film".to_string(),
            kind: "movie".to_string(),
            season: None,
            episode_ids: Vec::new(),
            grab_id: "g2".to_string(),
            release_title: "Film.2020".to_string(),
        },
    ]
}

fn wanted_results() -> Vec<Value> {
    vec![
        serde_json::to_value(WantedResult {
            titles: 2,
            wanted: 3,
            searched: 3,
            grabbed: 2,
            nothing_found: 1,
            failed: 0,
            skipped_recent: 1,
            skipped_in_flight: 1,
            titles_failed: 0,
            grabs: wanted_grabs(),
        })
        .unwrap(),
        serde_json::to_value(WantedResult::default()).unwrap(),
    ]
}

fn rss_results() -> Vec<Value> {
    vec![
        serde_json::to_value(RssResult {
            indexers: vec![
                RssIndexer {
                    indexer_id: "i1".to_string(),
                    name: "One".to_string(),
                    outcome: "read".to_string(),
                    items: 10,
                    new_items: 4,
                    message: None,
                },
                RssIndexer {
                    indexer_id: "i2".to_string(),
                    name: "Two".to_string(),
                    outcome: "skipped".to_string(),
                    items: 0,
                    new_items: 0,
                    message: Some("backing off".to_string()),
                },
            ],
            items: 10,
            new_items: 4,
            skipped_read: 6,
            unmatched: 1,
            not_wanted: 1,
            matched: 2,
            searched: 2,
            grabbed: 2,
            nothing_accepted: 0,
            failed: 0,
            skipped_in_flight: 0,
            grabs: wanted_grabs(),
        })
        .unwrap(),
        serde_json::to_value(RssResult::default()).unwrap(),
    ]
}

fn fast_start_results() -> Vec<Value> {
    [
        FastOutcome::Gone,
        FastOutcome::NotUsenet,
        FastOutcome::NoProvider,
        FastOutcome::Off,
        FastOutcome::Poisoned,
        FastOutcome::Full,
        FastOutcome::NoRoom,
        FastOutcome::Filled { bytes: 1 << 20 },
        FastOutcome::Cancelled,
        FastOutcome::InProgress,
    ]
    .iter()
    .map(|o| serde_json::to_value(o).unwrap())
    .collect()
}

fn usenet_health_results() -> Vec<Value> {
    vec![serde_json::to_value(TickResult {
        checked: 5,
        healthy: 3,
        missing: 1,
        inconclusive: 1,
        left: 2,
    })
    .unwrap()]
}

fn redownload_results() -> Vec<Value> {
    vec![serde_json::to_value(Report {
        files: 3,
        removed: 2,
        failed: 1,
        searched: 1,
    })
    .unwrap()]
}

fn strm_results() -> Vec<Value> {
    ["ok", "error", "off"]
        .into_iter()
        .map(|state| {
            serde_json::to_value(strm::Outcome {
                state,
                message: "done".to_string(),
                written: 2,
                removed: 1,
                errors: vec!["a.strm: cannot write".to_string()],
            })
            .unwrap()
        })
        .collect()
}

fn segments_results() -> Vec<Value> {
    vec![
        serde_json::to_value(FoundCounts::default()).unwrap(),
        serde_json::to_value(FoundCounts {
            files: 4,
            with_segments: 3,
            segments: 7,
        })
        .unwrap(),
    ]
}

/// Each job kind that has a result: the kind, its schema and representative
/// results of the real Rust type the job stores (or, for `scan` and
/// `metadata`, the one the API renders from it).
fn kinds() -> Vec<(&'static str, &'static str, Vec<Value>)> {
    vec![
        (moss_scan::JOB_KIND, "ScanResult", scan_results()),
        (
            moss_metadata::JOB_KIND,
            "MetadataResult",
            metadata_results(),
        ),
        (
            moss_search::tasks::JOB_KIND,
            "MetadataProgress",
            reindex_results(),
        ),
        (
            titles::JOB_KIND,
            "TitleSearchJobResult",
            title_search_results(),
        ),
        (
            requests::JOB_KIND,
            "TitleSearchJobResult",
            title_search_results(),
        ),
        (moving::JOB_KIND, "TitleMoveJobResult", title_move_results()),
        ("wanted-missing", "WantedJobResult", wanted_results()),
        ("wanted-cutoff", "WantedJobResult", wanted_results()),
        ("rss-sync", "RssSyncJobResult", rss_results()),
        (fast_start::JOB, "FastStartJobResult", fast_start_results()),
        (
            usenet_health::JOB,
            "UsenetHealthJobResult",
            usenet_health_results(),
        ),
        (
            client_redownload::JOB,
            "DownloadClientRedownloadJobResult",
            redownload_results(),
        ),
        (strm::JOB, "StrmExportJobResult", strm_results()),
        (segments::JOB_KIND, "SegmentsJobResult", segments_results()),
        (
            segments::JOB_KIND_NOW,
            "SegmentsJobResult",
            segments_results(),
        ),
        (community::JOB_KIND, "SegmentsJobResult", segments_results()),
    ]
}

/// Job kinds that never set a result.
const NO_RESULT: [&str; 8] = [
    moss_metadata::frameposter::tasks::JOB_KIND,
    "tasks.prune",
    "metadata.sweep",
    "logs.purge",
    "db.backup",
    "usenet.layouts",
    "downloads.refresh",
    "requests.sweep",
];

#[test]
fn every_job_result_matches_its_schema() {
    let doc: Value =
        serde_json::from_slice(super::openapi::json().expect("the spec")).expect("JSON");
    let strings = |pointer: &str, key: &str| -> Vec<String> {
        let list = doc.pointer(pointer).and_then(Value::as_array);
        let list = list.unwrap_or_else(|| panic!("the spec has no {pointer}"));
        let text = |v: &Value| v.pointer(key).and_then(Value::as_str).map(str::to_string);
        list.iter().filter_map(text).collect()
    };
    let enum_kinds = strings("/components/schemas/Job/properties/kind/enum", "");
    let listed: Vec<String> = strings("/components/schemas/Job/properties/result/oneOf", "/$ref")
        .iter()
        .map(|r| r.trim_start_matches("#/components/schemas/").to_string())
        .collect();

    let mut errors = Vec::new();
    let kinds = kinds();
    for (kind, name, values) in &kinds {
        if !enum_kinds.iter().any(|k| k == kind) {
            errors.push(format!("{kind}: not in Job.kind's enum"));
        }
        if !listed.iter().any(|l| l == name) {
            errors.push(format!("{kind}: {name} is not in Job.result's oneOf"));
        }
        assert!(!values.is_empty(), "{kind}: no representative result");
        for (i, value) in values.iter().enumerate() {
            let found = Spec::embedded().check_schema(name, value);
            errors.extend(found.iter().map(|p| format!("{kind}[{i}]{p}")));
        }
    }
    for kind in &enum_kinds {
        let covered = kinds.iter().any(|(k, _, _)| k == kind) || NO_RESULT.contains(&kind.as_str());
        if !covered {
            errors.push(format!(
                "{kind}: in Job.kind's enum but neither checked nor without a result"
            ));
        }
    }
    for name in &listed {
        if !kinds.iter().any(|(_, n, _)| n == name) {
            errors.push(format!(
                "{name}: in Job.result's oneOf but no job kind gives it"
            ));
        }
    }
    assert!(
        errors.is_empty(),
        "job results do not match the spec:\n{}",
        errors.join("\n")
    );
}
