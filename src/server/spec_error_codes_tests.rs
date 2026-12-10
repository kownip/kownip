//! The spec's `ErrorCode` enum against the error code registry
//! (moss_platform::api::ErrorCode). The spec belongs to this crate, so the test
//! does too.

use moss_platform::api::ErrorCode;

/// The spec's `ErrorCode` schema as the registry generates it.
fn error_code_schema() -> String {
    let mut out = String::new();
    out.push_str(SPEC_BEGIN);
    out.push('\n');
    out.push_str("    ErrorCode:\n");
    out.push_str("      type: string\n");
    out.push_str("      description: |\n");
    out.push_str("        Every `error.code` the server sends, with the status it comes with.\n");
    out.push_str("        Generated from `src/platform/api/codes.rs`.\n\n");
    for code in ErrorCode::ALL {
        out.push_str(&format!(
            "        - `{}` ({}): {}\n",
            code.as_str(),
            code.status().as_u16(),
            code.meaning()
        ));
    }
    out.push_str("      enum:\n");
    for code in ErrorCode::ALL {
        out.push_str(&format!("        - {}\n", code.as_str()));
    }
    out.push_str(SPEC_END);
    out
}

const SPEC_BEGIN: &str =
    "    # BEGIN generated ErrorCode: run `UPDATE_SPEC=1 cargo test spec_error_codes`";
const SPEC_END: &str = "    # END generated ErrorCode";

/// The spec's `ErrorCode` enum is generated from the registry. Run with
/// `UPDATE_SPEC=1` to rewrite it after a registry change.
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
            "api/openapi.yaml ErrorCode differs from the registry; run \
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
    let registry: Vec<&str> = ErrorCode::ALL.iter().map(|c| c.as_str()).collect();
    assert_eq!(listed, registry);
    assert_eq!(
        schemas["Error"]["properties"]["error"]["properties"]["code"]["$ref"].as_str(),
        Some("#/components/schemas/ErrorCode")
    );
}
