//! The API contract that ships with the binary: `api/openapi.yaml` embedded as
//! bytes, and the JSON form derived from it once.

use std::sync::OnceLock;

/// `api/openapi.yaml` exactly as it is in the repository.
pub const YAML: &str = include_str!("../../api/openapi.yaml");

static JSON: OnceLock<Result<Vec<u8>, String>> = OnceLock::new();

/// The spec as JSON, converted once. Mapping keys become strings.
pub fn json() -> Result<&'static [u8], String> {
    JSON.get_or_init(|| yaml_to_json(YAML))
        .as_ref()
        .map(|bytes| bytes.as_slice())
        .map_err(|e| e.clone())
}

fn yaml_to_json(raw: &str) -> Result<Vec<u8>, String> {
    let value: serde_yaml::Value =
        serde_yaml::from_str(raw).map_err(|e| format!("parse openapi.yaml: {e}"))?;
    serde_json::to_vec_pretty(&normalize(&value)).map_err(|e| format!("encode openapi.json: {e}"))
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

/// A mapping key as text.
fn key_text(key: &serde_yaml::Value) -> String {
    use serde_yaml::Value as Yaml;
    match key {
        Yaml::String(text) => text.clone(),
        Yaml::Bool(b) => b.to_string(),
        Yaml::Number(number) => number.to_string(),
        Yaml::Null => "null".to_string(),
        Yaml::Tagged(tagged) => key_text(&tagged.value),
        Yaml::Sequence(_) | Yaml::Mapping(_) => format!("{key:?}"),
    }
}
