//! The API contract that ships with the binary: `api/openapi.yaml` embedded as
//! bytes, and the JSON form derived from it once. Port of `api/openapi`.

use std::sync::OnceLock;

/// `api/openapi.yaml` exactly as it is in the repository.
pub const YAML: &str = include_str!("../../../../api/openapi.yaml");

static JSON: OnceLock<Result<Vec<u8>, String>> = OnceLock::new();

/// The spec as JSON, converted once. The conversion matches Go's
/// `yaml.Unmarshal` into `any`, `normalize`, then
/// `json.MarshalIndent(v, "", "  ")`: mapping keys become strings, timestamps a
/// string, and the document ends with one newline.
pub fn json() -> Result<&'static [u8], String> {
    JSON.get_or_init(|| yaml_to_json(YAML))
        .as_ref()
        .map(|bytes| bytes.as_slice())
        .map_err(|e| e.clone())
}

fn yaml_to_json(raw: &str) -> Result<Vec<u8>, String> {
    let value: serde_yaml::Value =
        serde_yaml::from_str(raw).map_err(|e| format!("parse openapi.yaml: {e}"))?;
    let normalized = normalize(&value);
    let mut out = crate::json::marshal_indent(&normalized)
        .map_err(|e| format!("encode openapi.json: {e}"))?;
    out.push(b'\n');
    Ok(out)
}

/// Makes a YAML value encodable as JSON: YAML may use non-string mapping keys
/// (a bare `200` response code, for one).
fn normalize(value: &serde_yaml::Value) -> serde_json::Value {
    use serde_json::Value as Json;
    use serde_yaml::Value as Yaml;
    match value {
        Yaml::Null => Json::Null,
        Yaml::Bool(b) => Json::Bool(*b),
        Yaml::Number(number) => {
            if let Some(i) = number.as_i64() {
                Json::from(i)
            } else if let Some(u) = number.as_u64() {
                Json::from(u)
            } else if let Some(f) = number.as_f64() {
                serde_json::Number::from_f64(f).map_or(Json::Null, Json::Number)
            } else {
                Json::Null
            }
        }
        Yaml::String(text) => Json::String(text.clone()),
        Yaml::Sequence(items) => Json::Array(items.iter().map(normalize).collect()),
        Yaml::Mapping(mapping) => {
            let mut object = serde_json::Map::new();
            for (key, child) in mapping {
                object.insert(key_text(key), normalize(child));
            }
            Json::Object(object)
        }
        Yaml::Tagged(tagged) => normalize(&tagged.value),
    }
}

/// A mapping key as Go's `fmt.Sprint` would print it.
fn key_text(key: &serde_yaml::Value) -> String {
    use serde_yaml::Value as Yaml;
    match key {
        Yaml::String(text) => text.clone(),
        Yaml::Bool(b) => b.to_string(),
        Yaml::Number(number) => number.to_string(),
        Yaml::Null => "<nil>".to_string(),
        Yaml::Tagged(tagged) => key_text(&tagged.value),
        Yaml::Sequence(_) | Yaml::Mapping(_) => format!("{key:?}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `TestYAMLToJSONHandlesNonStringKeysAndDates`: a bare 200 key becomes an
    /// int and an untagged date a date value in YAML; JSON needs both as
    /// strings.
    #[test]
    fn yaml_to_json_handles_non_string_keys_and_dates() {
        let raw = "openapi: 3.1.0\ninfo:\n  version: 0.33.0\n  released: 2026-11-04\n\
                   paths:\n  /x:\n    get:\n      responses:\n        200:\n          description: ok\n";
        let out = yaml_to_json(raw).expect("convert");
        let doc: serde_json::Value = serde_json::from_slice(&out).expect("output is JSON");
        assert_eq!(doc["info"]["version"], "0.33.0");
        assert!(
            doc["info"]["released"]
                .as_str()
                .is_some_and(|text| text.starts_with("2026-11-04")),
            "released = {}",
            doc["info"]["released"]
        );
        assert!(
            doc["paths"]["/x"]["get"]["responses"].get("200").is_some(),
            "responses = {}",
            doc["paths"]["/x"]["get"]["responses"]
        );
    }

    /// `TestEmbeddedJSONParsesAndKeepsVersion`.
    #[test]
    fn embedded_json_parses_and_keeps_version() {
        let out = json().expect("embedded JSON");
        let doc: serde_json::Value = serde_json::from_slice(out).expect("parses");
        assert!(
            doc["info"].get("version").is_some(),
            "embedded JSON has no info.version"
        );
    }
}
