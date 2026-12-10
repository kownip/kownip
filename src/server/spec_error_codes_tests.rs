//! The error codes of every crate (each crate's `codes` module), joined: the
//! rules they keep, and the spec's `ErrorCode` enum, which is generated from
//! them. The spec belongs to this crate, so the tests do too.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use moss_platform::api::ErrorCode;

/// Every crate that declares error codes: the file that does, and its list.
const CRATES: &[(&str, &[ErrorCode])] = &[
    (PLATFORM_CODES, moss_platform::api::codes::ALL),
    ("crates/accounts/src/codes.rs", moss_accounts::codes::ALL),
    (
        "crates/acquisition/src/codes.rs",
        moss_acquisition::codes::ALL,
    ),
    ("crates/admin/src/codes.rs", moss_admin::codes::ALL),
    ("crates/catalog/src/codes.rs", moss_catalog::codes::ALL),
    ("crates/metadata/src/codes.rs", moss_metadata::codes::ALL),
    ("crates/playback/src/codes.rs", moss_playback::codes::ALL),
    ("crates/search/src/codes.rs", moss_search::codes::ALL),
    ("src/codes.rs", crate::codes::ALL),
];

/// Where `ErrorCode` and `error_codes!` are defined.
const PLATFORM_CODES: &str = "crates/platform/src/api/codes.rs";

/// Every code, by status and then slug.
fn all_codes() -> Vec<ErrorCode> {
    let mut codes: Vec<ErrorCode> = CRATES
        .iter()
        .flat_map(|(_, codes)| codes.iter().copied())
        .collect();
    codes.sort_by_key(|code| (code.status().as_u16(), code.as_str()));
    codes
}

/// The workspace's Rust files, as paths from its root, and their text
/// without comment lines.
fn workspace_sources() -> Vec<(String, String)> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).expect("read a source folder") {
            let path = entry.expect("read a source folder").path();
            if path.is_dir() {
                walk(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs") {
                out.push(path);
            }
        }
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut paths = Vec::new();
    for dir in ["src", "crates", "tests", "benches", "examples"] {
        walk(&root.join(dir), &mut paths);
    }
    paths
        .into_iter()
        .map(|path| {
            let text = std::fs::read_to_string(&path).expect("read a source file");
            let code: Vec<&str> = text
                .lines()
                .filter(|line| !line.trim_start().starts_with("//"))
                .collect();
            let name = path.strip_prefix(root).expect("a path in the root");
            (name.to_string_lossy().replace('\\', "/"), code.join("\n"))
        })
        .collect()
}

/// How often `word` stands alone in `text`.
fn count_word(text: &str, word: &str) -> usize {
    let part = |c: char| c.is_alphanumeric() || c == '_';
    text.match_indices(word)
        .filter(|(at, _)| {
            !text[..*at].ends_with(part) && !text[at + word.len()..].starts_with(part)
        })
        .count()
}

/// Every use of the macro is in [`CRATES`], so no crate's codes are missing
/// from the joined list. Within a crate none can be: the macro makes the
/// constants and `ALL` from the same lines. The macro's name is counted, not
/// only its calls, so an import under another name is found too.
#[test]
fn every_declaring_crate_is_listed() {
    let mut declared = Vec::new();
    for (file, text) in workspace_sources() {
        let mut uses = count_word(&text, concat!("error", "_codes"));
        if file == PLATFORM_CODES {
            uses -= 1; // its definition
        }
        declared.extend(std::iter::repeat_n(file, uses));
    }
    declared.sort();
    let mut listed: Vec<&str> = CRATES.iter().map(|(file, _)| *file).collect();
    listed.sort();
    assert_eq!(
        declared, listed,
        "declaring files (left) and CRATES (right)"
    );
}

/// No code is made without the macro: it would be in no list. A code needs a
/// `Def`, and outside the file that defines it also `from_macro`, because
/// `ErrorCode`'s field is private there. That file names both only to define
/// them and in the macro.
#[test]
fn every_code_is_made_by_the_macro() {
    for (file, text) in workspace_sources() {
        // Split, so this file does not name them itself.
        let (maker, codes_def) = (concat!("from", "_macro"), concat!("codes", "::Def"));
        let allowed = if file == PLATFORM_CODES {
            // The struct, `ErrorCode`'s field, `from_macro`'s argument and
            // the macro; the function and the macro.
            vec![("Def", 4), (codes_def, 1), (maker, 2)]
        } else {
            vec![(codes_def, 0), (maker, 0)]
        };
        for (word, times) in allowed {
            assert_eq!(count_word(&text, word), times, "{file} names {word}");
        }
    }
}

/// `error_codes!` checks each constant's name against its slug with this when
/// it compiles, so a client's `error.code` finds the constant and back.
#[test]
fn a_code_name_is_its_slug_in_upper_case() {
    use moss_platform::api::codes::is_upper_case_of;
    assert!(is_upper_case_of("INVALID_YEAR", "invalid_year"));
    for (name, slug) in [
        ("INVALID_YEAR", "invalid_name"),
        ("INVALID_YEAR", "invalid_years"),
        ("INVALID_YEAR", "INVALID_YEAR"),
        ("invalid_year", "invalid_year"),
    ] {
        assert!(!is_upper_case_of(name, slug), "{name} {slug}");
    }
}

#[test]
fn error_codes_are_unique_slugs() {
    let mut seen = HashSet::new();
    for code in all_codes() {
        let slug = code.as_str();
        assert!(seen.insert(slug), "{slug} is declared twice");
        assert!(
            !slug.is_empty() && slug.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'),
            "{slug} is not a lowercase slug"
        );
        assert!(
            code.status().is_client_error() || code.status().is_server_error(),
            "{slug} has a non-error status"
        );
        assert!(!code.meaning().is_empty(), "{slug} has no meaning");
    }
}

/// The spec's `ErrorCode` schema as the codes generate it.
fn error_code_schema() -> String {
    let mut out = String::new();
    out.push_str(SPEC_BEGIN);
    out.push('\n');
    out.push_str("    ErrorCode:\n");
    out.push_str("      type: string\n");
    out.push_str("      description: |\n");
    out.push_str("        Every `error.code` the server sends, with the status it comes with.\n");
    out.push_str("        Generated from the `codes` module of each crate.\n\n");
    for code in all_codes() {
        out.push_str(&format!(
            "        - `{}` ({}): {}\n",
            code.as_str(),
            code.status().as_u16(),
            code.meaning()
        ));
    }
    out.push_str("      enum:\n");
    for code in all_codes() {
        out.push_str(&format!("        - {}\n", code.as_str()));
    }
    out.push_str(SPEC_END);
    out
}

const SPEC_BEGIN: &str =
    "    # BEGIN generated ErrorCode: run `UPDATE_SPEC=1 cargo test spec_error_codes`";
const SPEC_END: &str = "    # END generated ErrorCode";

/// The spec's `ErrorCode` enum is generated from the codes. Run with
/// `UPDATE_SPEC=1` to rewrite it after a change.
#[test]
fn spec_error_codes_match_the_registry() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/api/openapi.yaml");
    let text = std::fs::read_to_string(path).expect("read the spec");
    let start = text
        .find(SPEC_BEGIN)
        .expect("the spec has no generated ErrorCode block");
    let end = text[start..]
        .find(SPEC_END)
        .map(|i| start + i + SPEC_END.len())
        .expect("the generated ErrorCode block has no end");
    let want = error_code_schema();
    if text[start..end] != want {
        if std::env::var_os("UPDATE_SPEC").is_some() {
            let updated = format!("{}{}{}", &text[..start], want, &text[end..]);
            std::fs::write(path, updated).expect("write the spec");
            return;
        }
        panic!(
            "api/openapi.yaml ErrorCode differs from the error codes; run \
             `UPDATE_SPEC=1 cargo test spec_error_codes` and review the diff"
        );
    }

    // The parsed spec agrees too, and `Error.code` uses the enum.
    let spec: serde_yaml::Value = serde_yaml::from_str(&text).expect("parse the spec");
    let schemas = &spec["components"]["schemas"];
    let listed: Vec<&str> = schemas["ErrorCode"]["enum"]
        .as_sequence()
        .expect("ErrorCode.enum")
        .iter()
        .map(|v| v.as_str().expect("a string code"))
        .collect();
    let registry: Vec<&str> = all_codes().iter().map(|c| c.as_str()).collect();
    assert_eq!(listed, registry);
    assert_eq!(
        schemas["Error"]["properties"]["error"]["properties"]["code"]["$ref"].as_str(),
        Some("#/components/schemas/ErrorCode")
    );
}
