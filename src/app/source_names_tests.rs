//! Every `KOWNIP_*` name in the workspace's source against the settings
//! registry (moss_platform::config). It reads every crate's source, so it lives
//! in the top crate.

use moss_platform::config::settings;

/// Every `KOWNIP_*` name written in the source is a registry name (or its
/// `_FILE` form) or one of the few variables that are not settings, so a
/// hand-written name cannot drift from the registry, and none is left under
/// the old prefix.
#[test]
fn source_names_match_the_registry() {
    const OTHER: &[&str] = &[
        "KOWNIP",
        "KOWNIP_ACCOUNTS_SESSION_DROP",
        "KOWNIP_ACCOUNTS_SESSION_IDLE",
        "KOWNIP_BENCH_ROUNDS",
        "KOWNIP_BOGUS",
        "KOWNIP_BUILD_VERSION",
        "KOWNIP_BUNDLED_TMDB_KEY",
        // The prefix the .strm export settings share.
        "KOWNIP_EXPORT_STRM",
        // The prefix the NFS export settings share.
        "KOWNIP_EXPORT_NFS",
        "KOWNIP_METADATA_TMDB_BASE_URL",
        "KOWNIP_METADATA_TVDB_BASE_URL",
        "KOWNIP_SEARCH",
        "KOWNIP_SEARCH_LATENCY",
        "KOWNIP_LOGS",
        "KOWNIP_TEST_CORPUS",
        "KOWNIP_TEST_GO_MIGRATED_DB",
        "KOWNIP_TEST_GO_OPENAPI_JSON",
        "KOWNIP_TEST_MOUNT_CHILD",
        "KOWNIP_TEST_NFS_BIG",
        "KOWNIP_TEST_NFS_PROBE",
        "KOWNIP_TEST_POSTGRES_DSN",
        "KOWNIP_TEST_TMDB_KEY",
    ];
    let known: std::collections::HashSet<String> = settings().into_iter().map(|s| s.key).collect();
    let old_prefix = ["MOSS", "_"].concat();
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut stack = vec![root.join("src"), root.join("crates")];
    let mut bad = Vec::new();
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir)
            .expect("read a source folder")
            .flatten()
        {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            if path.extension().and_then(|e| e.to_str()) != Some("rs") {
                continue;
            }
            let text = std::fs::read_to_string(&path).expect("read source");
            // The one-time import of the old table names the old keys.
            let legacy = path.ends_with("admin/settings/file.rs")
                || path.ends_with("admin/settings/file/tests.rs");
            if !legacy && text.contains(&old_prefix) {
                bad.push(format!("{}: old prefix", path.display()));
            }
            let mut rest = text.as_str();
            while let Some(at) = rest.find("KOWNIP_") {
                let tail = &rest[at..];
                let len = tail
                    .find(|c: char| !(c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_'))
                    .unwrap_or(tail.len());
                let name = tail[..len].trim_end_matches('_');
                let base = name.strip_suffix("_FILE").unwrap_or(name);
                if !known.contains(name) && !known.contains(base) && !OTHER.contains(&name) {
                    bad.push(format!("{}: {name}", path.display()));
                }
                rest = &tail[len.max(1)..];
            }
        }
    }
    assert!(bad.is_empty(), "names not in the registry: {bad:#?}");
}
