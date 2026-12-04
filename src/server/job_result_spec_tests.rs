//! Every job kind's stored `result` against its schema in `api/openapi.yaml`.
//!
//! The checker here is small and reusable: [`check`] tests a serialized value
//! against a schema of the spec (objects, required and declared properties,
//! basic types, string enums, nested objects, arrays and `$ref`s).

use serde_json::{json, Value};
use serde_yaml::Value as Yaml;

use super::tests::SPEC_PATH;
use crate::acquisition::client_redownload::{self, Report};
use crate::acquisition::fast_start::{self, Outcome as FastOutcome};
use crate::acquisition::requests;
use crate::acquisition::titles::{self, JobResult, OutcomeKind, SearchRecord, TitleKind};
use crate::acquisition::usenet_health::{self, TickResult};
use crate::acquisition::wanted::{RssIndexer, RssResult, WantedGrab, WantedResult};
use crate::admin::jobsapi::collaborators::MetadataResultJson;
use crate::admin::titles::moving::{self, FileOutcome, MoveResult};
use crate::export::strm;

/// The spec, parsed.
pub(crate) fn spec() -> Yaml {
    let raw = std::fs::read_to_string(SPEC_PATH).expect("read the spec");
    serde_yaml::from_str(&raw).expect("parse the spec")
}

fn get<'a>(value: &'a Yaml, key: &str) -> Option<&'a Yaml> {
    value.as_mapping()?.get(Yaml::String(key.to_string()))
}

/// The schema `#/components/schemas/<name>`.
pub(crate) fn schema<'a>(doc: &'a Yaml, name: &str) -> &'a Yaml {
    get(doc, "components")
        .and_then(|c| get(c, "schemas"))
        .and_then(|s| get(s, name))
        .unwrap_or_else(|| panic!("the spec has no schema {name}"))
}

/// Follows a local `$ref` (`#/a/b/c`).
fn resolve<'a>(doc: &'a Yaml, reference: &str) -> &'a Yaml {
    let path = reference
        .strip_prefix("#/")
        .unwrap_or_else(|| panic!("not a local $ref: {reference}"));
    path.split('/').fold(doc, |node, part| {
        get(node, part).unwrap_or_else(|| panic!("$ref {reference} does not resolve"))
    })
}

/// The `$ref` names (the last path part) of the schemas in a `oneOf` list.
pub(crate) fn one_of_names(schema: &Yaml) -> Vec<String> {
    get(schema, "oneOf")
        .and_then(Yaml::as_sequence)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| get(item, "$ref").and_then(Yaml::as_str))
                .map(|r| r.rsplit('/').next().unwrap_or(r).to_string())
                .collect()
        })
        .unwrap_or_default()
}

/// The types a schema allows: `type` as a string or a list, plus `null` for
/// `nullable: true`. Empty when the schema names no type.
fn types(schema: &Yaml) -> Vec<String> {
    let mut out: Vec<String> = match get(schema, "type") {
        Some(Yaml::String(t)) => vec![t.clone()],
        Some(Yaml::Sequence(list)) => list
            .iter()
            .filter_map(Yaml::as_str)
            .map(str::to_string)
            .collect(),
        _ => Vec::new(),
    };
    if get(schema, "nullable").and_then(Yaml::as_bool) == Some(true) {
        out.push("null".to_string());
    }
    out
}

fn type_matches(name: &str, value: &Value) -> bool {
    match name {
        "null" => value.is_null(),
        "boolean" => value.is_boolean(),
        "integer" => value.is_i64() || value.is_u64(),
        "number" => value.is_number(),
        "string" => value.is_string(),
        "array" => value.is_array(),
        "object" => value.is_object(),
        other => panic!("unknown schema type {other}"),
    }
}

/// Checks `value` against `schema` (from `doc`), returning every mismatch,
/// each prefixed with its JSON path from `at`.
pub(crate) fn check(doc: &Yaml, schema: &Yaml, value: &Value, at: &str) -> Vec<String> {
    let mut errors = Vec::new();
    check_into(doc, schema, value, at, &mut errors);
    errors
}

fn check_into(doc: &Yaml, schema: &Yaml, value: &Value, at: &str, errors: &mut Vec<String>) {
    if let Some(reference) = get(schema, "$ref").and_then(Yaml::as_str) {
        check_into(doc, resolve(doc, reference), value, at, errors);
        return;
    }
    if let Some(all) = get(schema, "allOf").and_then(Yaml::as_sequence) {
        for part in all {
            check_into(doc, part, value, at, errors);
        }
    }
    for key in ["oneOf", "anyOf"] {
        if let Some(options) = get(schema, key).and_then(Yaml::as_sequence) {
            if !options.iter().any(|o| check(doc, o, value, at).is_empty()) {
                errors.push(format!("{at}: matches none of its {key} schemas"));
            }
        }
    }
    let allowed = types(schema);
    if !allowed.is_empty() && !allowed.iter().any(|t| type_matches(t, value)) {
        errors.push(format!(
            "{at}: {value} is not of type {}",
            allowed.join(" or ")
        ));
        return;
    }
    if let (Some(choices), Some(text)) = (
        get(schema, "enum").and_then(Yaml::as_sequence),
        value.as_str(),
    ) {
        if !choices.iter().any(|c| c.as_str() == Some(text)) {
            errors.push(format!("{at}: {text:?} is not in the enum"));
        }
    }
    if let Some(object) = value.as_object() {
        let properties = get(schema, "properties").and_then(Yaml::as_mapping);
        if let Some(required) = get(schema, "required").and_then(Yaml::as_sequence) {
            for name in required.iter().filter_map(Yaml::as_str) {
                if !object.contains_key(name) {
                    errors.push(format!("{at}: required property {name} is missing"));
                }
            }
        }
        for (name, child) in object {
            let declared = properties.and_then(|p| p.get(Yaml::String(name.clone())));
            match declared {
                Some(child_schema) => {
                    check_into(doc, child_schema, child, &format!("{at}.{name}"), errors)
                }
                None => errors.push(format!("{at}: property {name} is not in the schema")),
            }
        }
    }
    if let (Some(items), Some(list)) = (get(schema, "items"), value.as_array()) {
        for (i, item) in list.iter().enumerate() {
            check_into(doc, items, item, &format!("{at}[{i}]"), errors);
        }
    }
}

// --- representative results --------------------------------------------------

fn scan_results() -> Vec<Value> {
    let mut result = crate::scan::Result {
        found: 3,
        added: 1,
        updated: 1,
        unchanged: 1,
        failed_total: 1,
        outcome: "partial".to_string(),
        ..Default::default()
    };
    result.failed.push(crate::scan::FileError {
        rel_path: "a/b.mkv".to_string(),
        message: "cannot probe".to_string(),
    });
    // A result that never ran has no outcome.
    vec![
        serde_json::to_value(&result).unwrap(),
        serde_json::to_value(crate::scan::Result::default()).unwrap(),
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
    vec![serde_json::to_value(crate::search::tasks::Progress { done: 5, total: 9 }).unwrap()]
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
        yielded: true,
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

/// Each job kind that has a result: the kind, its schema and representative
/// results of the real Rust type the job stores (or, for `scan` and
/// `metadata`, the one the API renders from it).
fn kinds() -> Vec<(&'static str, &'static str, Vec<Value>)> {
    vec![
        (crate::scan::JOB_KIND, "ScanResult", scan_results()),
        (
            crate::metadata::JOB_KIND,
            "MetadataResult",
            metadata_results(),
        ),
        (
            crate::search::tasks::JOB_KIND,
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
    ]
}

/// Job kinds that never set a result.
const NO_RESULT: [&str; 3] = [
    crate::segments::tasks::JOB_KIND,
    crate::segments::tasks::JOB_KIND_NOW,
    crate::segments::community::JOB_KIND,
];

#[test]
fn every_job_result_matches_its_schema() {
    let doc = spec();
    let job = schema(&doc, "Job");
    let result = get(job, "properties")
        .and_then(|p| get(p, "result"))
        .expect("Job.result");
    let listed = one_of_names(result);
    let enum_kinds: Vec<String> = get(job, "properties")
        .and_then(|p| get(p, "kind"))
        .and_then(|k| get(k, "enum"))
        .and_then(Yaml::as_sequence)
        .expect("Job.kind enum")
        .iter()
        .filter_map(Yaml::as_str)
        .map(str::to_string)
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
        let target = schema(&doc, name);
        assert!(!values.is_empty(), "{kind}: no representative result");
        for (i, value) in values.iter().enumerate() {
            errors.extend(check(&doc, target, value, &format!("{kind}[{i}]")));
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

/// The checker itself catches what it is meant to catch.
#[test]
fn the_checker_reports_mismatches() {
    let doc = spec();
    let target = schema(&doc, "FastStartJobResult");
    assert!(check(&doc, target, &json!({"outcome": "full"}), "$").is_empty());
    assert!(
        !check(&doc, target, &json!("full"), "$").is_empty(),
        "not an object"
    );
    assert!(
        !check(&doc, target, &json!({}), "$").is_empty(),
        "missing required"
    );
    assert!(
        !check(&doc, target, &json!({"outcome": "nope"}), "$").is_empty(),
        "not in the enum"
    );
    assert!(
        !check(
            &doc,
            target,
            &json!({"outcome": "filled", "bytes": "5"}),
            "$"
        )
        .is_empty(),
        "wrong type"
    );
    assert!(
        !check(&doc, target, &json!({"filled": {"bytes": 5}}), "$").is_empty(),
        "undeclared property"
    );
    let moved = schema(&doc, "TitleMoveJobResult");
    let mut bad = serde_json::to_value(MoveResult {
        kind: "movie",
        ..MoveResult::default()
    })
    .unwrap();
    assert!(check(&doc, moved, &bad, "$").is_empty());
    bad["files"] = json!([{"file_id": "f", "from": "a", "to": "b", "result": "lost"}]);
    assert!(!check(&doc, moved, &bad, "$").is_empty(), "nested enum");
}
