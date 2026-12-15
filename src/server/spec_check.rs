//! Checks an answer of the router against `api/openapi.yaml`. Test code only.
//!
//! [`Spec::check`] takes the method, the path template of the spec, the status,
//! the headers and the body, and returns every problem with the JSON pointer of
//! the place. It reports:
//!
//! - a status, a content type or a body the operation does not document, and a
//!   body that is missing where one is documented;
//! - a header the spec marks required and the answer lacks;
//! - a body that does not match its schema (`jsonschema`, from the JSON form of
//!   the spec);
//! - a field that moss sends and the spec does not declare. JSON Schema allows
//!   it, but kow generates its types from the spec. An object that declares no
//!   properties at all (free-form) may hold anything.
//!
//! The spec says OpenAPI 3.1 and also uses `nullable: true` (3.0). The checker
//! reads `nullable` as kow's generator does: the value may be `null`.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex, OnceLock};

use http::{header, HeaderMap};
use jsonschema::{Registry, Validator};
use serde_json::{json, Map, Value};

/// The base address the spec is registered under. Every `$ref` of the spec is
/// local (`#/...`), so it resolves against this resource.
const BASE: &str = "urn:moss:spec";

/// One difference between an answer and the spec.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Problem {
    /// The JSON pointer of the place in the body, `` for the whole answer.
    pub pointer: String,
    pub message: String,
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let at = if self.pointer.is_empty() {
            "(answer)"
        } else {
            &self.pointer
        };
        write!(f, "{at}: {}", self.message)
    }
}

fn problem(pointer: &str, message: impl Into<String>) -> Problem {
    Problem {
        pointer: pointer.to_string(),
        message: message.into(),
    }
}

/// A spec with its compiled schemas.
pub(crate) struct Spec {
    doc: Value,
    registry: Registry<'static>,
    validators: Mutex<HashMap<String, Arc<Validator>>>,
}

static EMBEDDED: OnceLock<Spec> = OnceLock::new();

impl Spec {
    /// The spec the binary ships, read once.
    pub(crate) fn embedded() -> &'static Spec {
        EMBEDDED.get_or_init(|| {
            let bytes = super::openapi::json().expect("the embedded spec converts to JSON");
            Spec::new(serde_json::from_slice(bytes).expect("the embedded spec is JSON"))
        })
    }

    pub(crate) fn new(mut doc: Value) -> Spec {
        read_nullable(&mut doc);
        let registry = Registry::new()
            .add(BASE, doc.clone())
            .expect("register the spec")
            .prepare()
            .expect("prepare the registry");
        Spec {
            doc,
            registry,
            validators: Mutex::new(HashMap::new()),
        }
    }

    /// Every operation as `(METHOD, path template)`.
    pub(crate) fn operations(&self) -> Vec<(String, &str)> {
        let mut out = Vec::new();
        let Some(paths) = self.doc["paths"].as_object() else {
            return out;
        };
        for (path, item) in paths {
            for (method, operation) in item.as_object().into_iter().flatten() {
                if operation.is_object() && is_method(method) {
                    out.push((method.to_uppercase(), path.as_str()));
                }
            }
        }
        out
    }

    /// The names of the query parameters an operation documents.
    pub(crate) fn query_parameters(&self, method: &str, template: &str) -> Vec<String> {
        let Some((pointer, op)) = self.operation(method, template) else {
            return Vec::new();
        };
        // The path item's parameters apply to each of its operations.
        let shared = pointer
            .rsplit_once('/')
            .and_then(|(item, _)| self.doc.pointer(item))
            .map(|item| &item["parameters"]);
        let mut out = Vec::new();
        for list in shared.into_iter().chain([&op["parameters"]]) {
            for parameter in list.as_array().into_iter().flatten() {
                let parameter = match parameter["$ref"].as_str() {
                    Some(reference) => {
                        let name = reference.rsplit('/').next().unwrap_or_default();
                        &self.doc["components"]["parameters"][name]
                    }
                    None => parameter,
                };
                if parameter["in"] == "query" {
                    if let Some(name) = parameter["name"].as_str() {
                        out.push(name.to_string());
                    }
                }
            }
        }
        out
    }

    /// The statuses an operation documents.
    pub(crate) fn statuses(&self, method: &str, template: &str) -> Vec<u16> {
        self.operation(method, template)
            .and_then(|(_, op)| op["responses"].as_object())
            .map(|responses| responses.keys().filter_map(|s| s.parse().ok()).collect())
            .unwrap_or_default()
    }

    /// Checks the whole answer of one request.
    pub(crate) fn check(
        &self,
        method: &str,
        template: &str,
        status: u16,
        headers: &HeaderMap,
        body: &[u8],
    ) -> Vec<Problem> {
        let mut out = Vec::new();
        let Some((op_ptr, _)) = self.operation(method, template) else {
            return vec![problem(
                "",
                format!("the spec has no operation {method} {template}"),
            )];
        };
        let Some(response_ptr) = self.response(&op_ptr, status) else {
            let documented = self.statuses(method, template);
            return vec![problem(
                "",
                format!("status {status} is not documented (documented: {documented:?})"),
            )];
        };
        self.check_headers(&response_ptr, headers, &mut out);
        let content = self.doc.pointer(&format!("{response_ptr}/content"));
        let Some(content) = content.and_then(Value::as_object).filter(|c| !c.is_empty()) else {
            if !body.is_empty() {
                out.push(problem(
                    "",
                    format!(
                        "status {status} documents no body, but the answer has {} bytes",
                        body.len()
                    ),
                ));
            }
            return out;
        };
        let ct = headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        let essence = ct.split(';').next().unwrap_or("").trim().to_lowercase();
        let Some(media) = media_for(content, &essence) else {
            out.push(problem(
                "",
                format!(
                    "content type {ct:?} is not documented for status {status} (documented: {:?})",
                    content.keys().collect::<Vec<_>>()
                ),
            ));
            return out;
        };
        if body.is_empty() && status != 304 {
            out.push(problem(
                "",
                format!("status {status} documents a {media} body, but the answer is empty"),
            ));
            return out;
        }
        if essence.ends_with("json") {
            match serde_json::from_slice::<Value>(body) {
                Ok(value) => {
                    let schema = format!("{response_ptr}/content/{}/schema", escape(&media));
                    if self.doc.pointer(&schema).is_some() {
                        out.extend(self.check_value(&schema, &value));
                    }
                }
                Err(e) => out.push(problem("", format!("the body is not JSON: {e}"))),
            }
        }
        out
    }

    /// The lists of the spec that the JSON answer `body` has, and whether they
    /// have an item.
    pub(crate) fn lists(
        &self,
        method: &str,
        template: &str,
        status: u16,
        body: &Value,
    ) -> BTreeMap<String, bool> {
        let mut out = BTreeMap::new();
        let operation = self.operation(method, template);
        if let Some(answer) = operation.and_then(|(ptr, _)| self.response(&ptr, status)) {
            let schema = format!("{answer}/content/application~1json/schema");
            self.collect_lists(&schema, body, &mut out);
        }
        out
    }

    fn collect_lists(&self, schema: &str, value: &Value, out: &mut BTreeMap<String, bool>) {
        for part in self.parts(schema, value) {
            match value {
                Value::Array(items) => {
                    let schema = format!("{part}/items");
                    if self.doc.pointer(&schema).is_none() {
                        continue;
                    }
                    *out.entry(part).or_default() |= !items.is_empty();
                    for item in items {
                        self.collect_lists(&schema, item, out);
                    }
                }
                Value::Object(fields) => {
                    for (key, field) in fields {
                        let schema = format!("{part}/properties/{}", escape(key));
                        self.collect_lists(&schema, field, out);
                    }
                }
                _ => {}
            }
        }
    }

    /// Checks the JSON body of a request that the server accepts.
    pub(crate) fn check_request(&self, method: &str, template: &str, body: &Value) -> Vec<Problem> {
        let Some((op_ptr, _)) = self.operation(method, template) else {
            return vec![problem(
                "",
                format!("the spec has no operation {method} {template}"),
            )];
        };
        let request = self.follow(&format!("{op_ptr}/requestBody"));
        self.check_value(&format!("{request}/content/application~1json/schema"), body)
    }

    /// Checks a JSON value against the schema `#/components/schemas/<name>`.
    pub(crate) fn check_schema(&self, name: &str, value: &Value) -> Vec<Problem> {
        self.check_value(&format!("/components/schemas/{}", escape(name)), value)
    }

    /// Checks a JSON value against the schema at the pointer `schema`: the
    /// schema's own errors, then the fields the spec does not declare.
    pub(crate) fn check_value(&self, schema: &str, value: &Value) -> Vec<Problem> {
        let mut out = Vec::new();
        if self.doc.pointer(schema).is_none() {
            return vec![problem("", format!("the spec has no schema at {schema}"))];
        }
        for error in self.validator(schema).iter_errors(value) {
            out.push(problem(
                &error.instance_path().to_string(),
                error.to_string(),
            ));
        }
        self.undeclared(schema, value, "", &mut out);
        out
    }

    // --- the spec ------------------------------------------------------

    /// The pointer of an operation and the operation.
    fn operation(&self, method: &str, template: &str) -> Option<(String, &Value)> {
        let ptr = format!("/paths/{}/{}", escape(template), method.to_lowercase());
        self.doc.pointer(&ptr).map(|op| (ptr, op))
    }

    /// The pointer of the response object for a status (a `$ref` followed).
    fn response(&self, op_ptr: &str, status: u16) -> Option<String> {
        let responses = format!("{op_ptr}/responses");
        for key in [status.to_string(), "default".to_string()] {
            let ptr = format!("{responses}/{key}");
            if self.doc.pointer(&ptr).is_some() {
                return Some(self.follow(&ptr));
            }
        }
        None
    }

    /// Follows `$ref`s from a pointer to the node that holds the content.
    fn follow(&self, ptr: &str) -> String {
        let mut ptr = ptr.to_string();
        while let Some(target) = self
            .doc
            .pointer(&ptr)
            .and_then(|node| node["$ref"].as_str())
        {
            ptr = target.trim_start_matches('#').to_string();
        }
        ptr
    }

    fn check_headers(&self, response_ptr: &str, headers: &HeaderMap, out: &mut Vec<Problem>) {
        let Some(declared) = self
            .doc
            .pointer(&format!("{response_ptr}/headers"))
            .and_then(Value::as_object)
        else {
            return;
        };
        for (name, header_node) in declared {
            let node = self.follow_value(header_node);
            if node["required"] == json!(true) && !headers.contains_key(name.as_str()) {
                out.push(problem("", format!("required header {name} is missing")));
            }
        }
    }

    fn follow_value<'a>(&'a self, node: &'a Value) -> &'a Value {
        match node["$ref"].as_str() {
            Some(target) => self
                .doc
                .pointer(target.trim_start_matches('#'))
                .map_or(node, |n| self.follow_value(n)),
            None => node,
        }
    }

    fn validator(&self, schema_ptr: &str) -> Arc<Validator> {
        let mut cache = self.validators.lock().expect("validator cache");
        if let Some(found) = cache.get(schema_ptr) {
            return Arc::clone(found);
        }
        let reference = format!("{BASE}#{}", fragment(schema_ptr));
        let validator = jsonschema::options()
            .offline()
            .with_registry(&self.registry)
            .build(&json!({ "$ref": reference }))
            .unwrap_or_else(|e| panic!("compile {schema_ptr}: {e}"));
        let validator = Arc::new(validator);
        cache.insert(schema_ptr.to_string(), Arc::clone(&validator));
        validator
    }

    // --- fields the spec does not declare --------------------------------

    /// Follows `schema` and `value` together and reports each object key that
    /// no schema in play declares.
    fn undeclared(&self, schema: &str, value: &Value, at: &str, out: &mut Vec<Problem>) {
        let parts = self.parts(schema, value);
        match value {
            Value::Object(object) => {
                let free_form = parts.iter().all(|p| {
                    self.doc
                        .pointer(&format!("{p}/properties"))
                        .and_then(Value::as_object)
                        .is_none_or(Map::is_empty)
                });
                for (key, child) in object {
                    let child_at = format!("{at}/{}", escape(key));
                    let mut declared = false;
                    for part in &parts {
                        let ptr = format!("{part}/properties/{}", escape(key));
                        if self.doc.pointer(&ptr).is_some() {
                            declared = true;
                            self.undeclared(&ptr, child, &child_at, out);
                        }
                    }
                    if declared {
                        continue;
                    }
                    let mut extra = false;
                    for part in &parts {
                        let ptr = format!("{part}/additionalProperties");
                        match self.doc.pointer(&ptr) {
                            Some(Value::Object(_)) => {
                                extra = true;
                                self.undeclared(&ptr, child, &child_at, out);
                            }
                            Some(Value::Bool(true)) => extra = true,
                            _ => {}
                        }
                    }
                    if !extra && !free_form {
                        out.push(problem(
                            &child_at,
                            format!("field {key:?} is sent but the spec does not declare it"),
                        ));
                    }
                }
            }
            Value::Array(items) => {
                for part in &parts {
                    let ptr = format!("{part}/items");
                    if self.doc.pointer(&ptr).is_some_and(Value::is_object) {
                        for (i, item) in items.iter().enumerate() {
                            self.undeclared(&ptr, item, &format!("{at}/{i}"), out);
                        }
                    }
                }
            }
            _ => {}
        }
    }

    /// The schemas that apply to `value`: the schema itself, its `allOf`
    /// parts, and the `oneOf` or `anyOf` branches that accept the value. `$ref`s
    /// are followed.
    fn parts(&self, schema: &str, value: &Value) -> Vec<String> {
        let mut out = Vec::new();
        self.collect(schema, value, &mut out, &mut BTreeSet::new());
        out
    }

    fn collect(
        &self,
        schema: &str,
        value: &Value,
        out: &mut Vec<String>,
        seen: &mut BTreeSet<String>,
    ) {
        let ptr = self.follow(schema);
        if !seen.insert(ptr.clone()) {
            return;
        }
        let Some(node) = self.doc.pointer(&ptr) else {
            return;
        };
        out.push(ptr.clone());
        if let Some(all) = node["allOf"].as_array() {
            for i in 0..all.len() {
                self.collect(&format!("{ptr}/allOf/{i}"), value, out, seen);
            }
        }
        for key in ["oneOf", "anyOf"] {
            let Some(branches) = node[key].as_array() else {
                continue;
            };
            for i in 0..branches.len() {
                let branch = format!("{ptr}/{key}/{i}");
                if self.validator(&branch).is_valid(value) {
                    self.collect(&branch, value, out, seen);
                }
            }
        }
    }
}

fn is_method(key: &str) -> bool {
    matches!(
        key,
        "get" | "put" | "post" | "delete" | "options" | "head" | "patch" | "trace"
    )
}

/// The documented media type that serves `essence`, exact first.
fn media_for(content: &Map<String, Value>, essence: &str) -> Option<String> {
    if content.contains_key(essence) {
        return Some(essence.to_string());
    }
    let group = essence.split('/').next().unwrap_or("");
    content
        .keys()
        .find(|key| *key == "*/*" || *key == &format!("{group}/*"))
        .cloned()
}

/// A JSON pointer token.
fn escape(token: &str) -> String {
    token.replace('~', "~0").replace('/', "~1")
}

/// A pointer as a URI fragment: the characters a URI does not allow are
/// percent-encoded.
fn fragment(pointer: &str) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    for byte in pointer.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~/:@!$&'()*+,;=".contains(&byte) {
            out.push(byte as char);
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

/// Turns the 3.0 `nullable: true` into what 3.1 says: `null` is allowed.
fn read_nullable(node: &mut Value) {
    match node {
        Value::Array(items) => items.iter_mut().for_each(read_nullable),
        Value::Object(object) => {
            object.values_mut().for_each(read_nullable);
            if object.get("nullable") != Some(&json!(true)) || !looks_like_schema(object) {
                return;
            }
            object.remove("nullable");
            match object.get("type").cloned() {
                Some(Value::String(t)) => {
                    object.insert("type".into(), json!([t, "null"]));
                }
                Some(Value::Array(mut types)) => {
                    types.push(json!("null"));
                    object.insert("type".into(), Value::Array(types));
                }
                _ => {
                    // No single type: the schema or null.
                    let mut inner = std::mem::take(object);
                    for key in ["description", "title", "default", "example"] {
                        if let Some(value) = inner.remove(key) {
                            object.insert(key.into(), value);
                        }
                    }
                    object.insert("anyOf".into(), json!([inner, { "type": "null" }]));
                    return;
                }
            }
            if let Some(Value::Array(choices)) = object.get_mut("enum") {
                choices.push(Value::Null);
            }
        }
        _ => {}
    }
}

/// `nullable` is also a property name in a few objects; a schema has a type or
/// a composition beside it.
fn looks_like_schema(object: &Map<String, Value>) -> bool {
    ["type", "$ref", "allOf", "oneOf", "anyOf", "enum"]
        .iter()
        .any(|k| object.contains_key(*k))
}
