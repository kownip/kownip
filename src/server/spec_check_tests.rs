//! The checker on a small made-up spec: each kind of problem is found, and a
//! right answer is clean.

use http::{header, HeaderMap, HeaderValue};
use serde_json::json;

use super::spec_check::{Problem, Spec};

const SPEC: &str = r##"
openapi: 3.1.0
info: { title: t, version: "1" }
paths:
  /things/{id}:
    get:
      responses:
        "200":
          description: ok
          headers:
            ETag: { required: true, schema: { type: string } }
          content:
            application/json:
              schema: { $ref: "#/components/schemas/Thing" }
        "404": { $ref: "#/components/responses/NotFound" }
    put:
      requestBody:
        content:
          application/json:
            schema: { $ref: "#/components/schemas/Cat" }
      responses:
        "204": { description: changed }
    delete:
      responses:
        "204": { description: gone }
  /file:
    get:
      responses:
        "200":
          description: a file
          content:
            "image/*": { schema: { type: string, format: binary } }
  /pick:
    get:
      responses:
        "200":
          description: ok
          content:
            application/json:
              schema:
                oneOf:
                  - { $ref: "#/components/schemas/Cat" }
                  - { $ref: "#/components/schemas/Dog" }
components:
  responses:
    NotFound:
      description: none
      content:
        application/json:
          schema: { $ref: "#/components/schemas/Error" }
  schemas:
    Error:
      type: object
      required: [error]
      properties:
        error: { type: object, required: [code], properties: { code: { type: string } } }
    Base:
      type: object
      required: [id]
      properties:
        id: { type: string }
    Thing:
      allOf:
        - { $ref: "#/components/schemas/Base" }
        - type: object
          properties:
            name: { type: string, nullable: true }
            size: { type: integer }
            kind: { type: string, enum: [a, b], nullable: true }
            tags: { type: array, items: { $ref: "#/components/schemas/Tag" } }
            extra: { type: object }
            counts: { type: object, additionalProperties: { type: integer } }
            owner: { $ref: "#/components/schemas/Owner", nullable: true }
    Tag:
      type: object
      properties:
        label: { type: string }
    Owner:
      type: object
      properties:
        login: { type: string }
    Cat:
      type: object
      required: [meow]
      properties:
        meow: { type: boolean }
    Dog:
      type: object
      required: [bark]
      properties:
        bark: { type: boolean }
"##;

fn spec() -> Spec {
    Spec::from_yaml(SPEC)
}

fn headers(content_type: &str, etag: bool) -> HeaderMap {
    let mut map = HeaderMap::new();
    if !content_type.is_empty() {
        map.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_str(content_type).unwrap(),
        );
    }
    if etag {
        map.insert(header::ETAG, HeaderValue::from_static("\"x\""));
    }
    map
}

fn get_thing(value: serde_json::Value) -> Vec<Problem> {
    spec().check(
        "GET",
        "/things/{id}",
        200,
        &headers("application/json; charset=utf-8", true),
        value.to_string().as_bytes(),
    )
}

fn texts(problems: &[Problem]) -> Vec<String> {
    problems.iter().map(ToString::to_string).collect()
}

fn pointers(problems: &[Problem]) -> Vec<&str> {
    problems.iter().map(|p| p.pointer.as_str()).collect()
}

#[test]
fn a_right_answer_has_no_problem() {
    let found = get_thing(json!({
        "id": "1", "name": null, "size": 3, "kind": null,
        "tags": [{"label": "x"}], "extra": {"anything": [1, 2]},
        "counts": {"a": 1}, "owner": null
    }));
    assert!(found.is_empty(), "{:?}", texts(&found));
    assert!(get_thing(json!({"id": "1", "owner": {"login": "me"}, "kind": "b"})).is_empty());
}

#[test]
fn a_wrong_type_is_found_with_its_pointer() {
    let found = get_thing(json!({"id": "1", "size": "big", "tags": [{"label": 4}]}));
    let mut at = pointers(&found);
    at.sort_unstable();
    assert_eq!(at, ["/size", "/tags/0/label"], "{:?}", texts(&found));
}

#[test]
fn a_missing_required_field_and_a_bad_enum_are_found() {
    let found = get_thing(json!({"kind": "c"}));
    assert_eq!(found.len(), 2, "{:?}", texts(&found));
    assert!(found
        .iter()
        .any(|p| p.message.contains("\"id\" is a required property")));
    assert!(found.iter().any(|p| p.pointer == "/kind"));
}

#[test]
fn a_field_the_spec_does_not_declare_is_found_at_any_depth() {
    let found = get_thing(json!({
        "id": "1", "surprise": 1,
        "tags": [{"label": "x", "colour": "red"}],
        "owner": {"login": "me", "email": "x"},
        "extra": {"free": {"form": true}}
    }));
    let mut at = pointers(&found);
    at.sort_unstable();
    assert_eq!(
        at,
        ["/owner/email", "/surprise", "/tags/0/colour"],
        "{:?}",
        texts(&found)
    );
    assert!(
        found[0].message.contains("does not declare"),
        "{}",
        found[0]
    );
}

#[test]
fn only_the_declaring_branch_of_a_one_of_counts() {
    let check = |value: serde_json::Value| {
        spec().check(
            "GET",
            "/pick",
            200,
            &headers("application/json", false),
            value.to_string().as_bytes(),
        )
    };
    assert!(check(json!({"meow": true})).is_empty());
    assert!(check(json!({"bark": false})).is_empty());
    let found = check(json!({"bark": false, "meow": 1}));
    assert!(
        !found.is_empty(),
        "meow is a number in Cat and absent in Dog"
    );
    let found = check(json!({"bark": true, "tail": 1}));
    assert!(
        found.iter().any(|p| p.pointer == "/tail"),
        "{:?}",
        texts(&found)
    );
}

#[test]
fn an_undocumented_status_is_found() {
    let found = spec().check(
        "GET",
        "/things/{id}",
        500,
        &headers("application/json", false),
        b"{}",
    );
    assert_eq!(found.len(), 1);
    assert!(
        found[0].message.contains("status 500 is not documented"),
        "{}",
        found[0]
    );
}

#[test]
fn an_undocumented_content_type_is_found_and_a_wildcard_matches() {
    let found = spec().check(
        "GET",
        "/things/{id}",
        200,
        &headers("text/plain", true),
        b"hi",
    );
    assert!(
        found
            .iter()
            .any(|p| p.message.contains("content type \"text/plain\"")),
        "{:?}",
        texts(&found)
    );
    let found = spec().check(
        "GET",
        "/file",
        200,
        &headers("image/png", false),
        b"\x89PNG",
    );
    assert!(found.is_empty(), "{:?}", texts(&found));
    let found = spec().check("GET", "/file", 200, &headers("video/mp4", false), b"x");
    assert_eq!(found.len(), 1);
}

#[test]
fn a_body_where_none_is_documented_is_found() {
    let found = spec().check("DELETE", "/things/{id}", 204, &headers("", false), b"oops");
    assert_eq!(found.len(), 1);
    assert!(
        found[0].message.contains("documents no body"),
        "{}",
        found[0]
    );
    assert!(spec()
        .check("DELETE", "/things/{id}", 204, &headers("", false), b"")
        .is_empty());
}

#[test]
fn a_missing_body_is_found() {
    let found = spec().check(
        "GET",
        "/things/{id}",
        200,
        &headers("application/json", true),
        b"",
    );
    assert_eq!(found.len(), 1);
    assert!(
        found[0].message.contains("the answer is empty"),
        "{}",
        found[0]
    );
}

#[test]
fn a_missing_required_header_is_found() {
    let found = spec().check(
        "GET",
        "/things/{id}",
        200,
        &headers("application/json", false),
        br#"{"id":"1"}"#,
    );
    assert_eq!(found.len(), 1);
    assert!(found[0].message.contains("header ETag"), "{}", found[0]);
}

#[test]
fn a_referenced_response_and_an_unknown_operation_are_handled() {
    let ok = spec().check(
        "GET",
        "/things/{id}",
        404,
        &headers("application/json", false),
        br#"{"error":{"code":"not_found"}}"#,
    );
    assert!(ok.is_empty(), "{:?}", texts(&ok));
    let bad = spec().check(
        "GET",
        "/things/{id}",
        404,
        &headers("application/json", false),
        br#"{"error":{}}"#,
    );
    assert_eq!(pointers(&bad), ["/error"], "{:?}", texts(&bad));
    let none = spec().check("GET", "/nothing", 200, &headers("", false), b"");
    assert!(none[0].message.contains("no operation"), "{}", none[0]);
}

#[test]
fn a_body_that_is_not_json_is_found() {
    let found = spec().check(
        "GET",
        "/things/{id}",
        200,
        &headers("application/json", true),
        b"{not json",
    );
    assert_eq!(found.len(), 1);
    assert!(found[0].message.contains("not JSON"), "{}", found[0]);
}

#[test]
fn a_request_body_is_checked_like_an_answer() {
    let check = |body| spec().check_request("PUT", "/things/{id}", &body);
    assert!(check(json!({"meow": true})).is_empty());
    assert_eq!(pointers(&check(json!({"meow": 1}))), ["/meow"]);
    assert_eq!(
        pointers(&check(json!({"meow": true, "bark": true}))),
        ["/bark"]
    );
}
