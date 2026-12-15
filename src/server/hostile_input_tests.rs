//! Hostile text in every place a request can carry it: each path parameter
//! of every route, and each query parameter the spec documents (plus the
//! common names, for routes outside the spec). No answer may be a 5xx or
//! show database error text, and the accounts must be as they were.
//!
//! This is the gate of "every value from a request is a bound parameter"
//! (the reading of 2026-12-14 found no SQL built from one): a value that
//! reaches SQL text, an FTS `MATCH` expression or a `LIKE` pattern unescaped
//! makes the statement fail, which is a 500 here. The skill
//! `.agents/skills/verify-sign-in` runs it.

use axum::body::Body;
use http::{header, Request};
use http_body_util::BodyExt as _;
use tower::ServiceExt as _;

use super::app_tests::{sign_in, Env};
use super::routing_tests::{fill, full_env, table};
use super::spec_check::Spec;

/// Text that changes the meaning of, or breaks, SQL, an FTS5 query, a LIKE
/// pattern, a path, a number or a header when it is not kept as data.
const HOSTILE: &[&str] = &[
    "'",
    "\"",
    "' OR '1'='1",
    "'; DROP TABLE users;--",
    "\" OR \"\"=\"",
    "1; DELETE FROM auth_sessions",
    "x' UNION SELECT password_hash FROM credentials--",
    "?",
    "$1",
    "%",
    "_",
    "\\",
    "%' ESCAPE '",
    "\"*",
    "*",
    "NEAR(",
    "a AND",
    "a OR",
    "NOT",
    "^a",
    "title:a",
    "(",
    ")",
    "-a",
    "a\0b",
    "../../../../etc/passwd",
    "..\\..\\x",
    "/etc/passwd",
    "-1",
    "0",
    "99999999999999999999999999",
    "1e999",
    "NaN",
    "true",
    "null",
    "[]",
    "{\"$ne\":null}",
    "{{7*7}}",
    "<script>alert(1)</script>",
    "a\r\nSet-Cookie: x=1",
    "İstanbul ß ǅ",
    "\u{202e}txt.exe",
    "😀",
];

/// Query names tried on every route, with the ones its operation documents.
const COMMON_QUERY: &[&str] = &[
    "q", "sort", "order", "limit", "cursor", "offset", "after", "before", "kind", "state", "id",
    "ids", "library", "w",
];

/// `text`, every byte percent-encoded.
fn encoded(text: &str) -> String {
    text.bytes().map(|b| format!("%{b:02X}")).collect()
}

/// The text a database or its driver puts in an error.
const DATABASE_ERRORS: &[&str] = &[
    "syntax error",
    "SQLITE_",
    "no such column",
    "no such table",
    "unrecognized token",
    "malformed MATCH",
    "fts5:",
    "error returned from database",
    "panicked",
];

struct Answer {
    status: u16,
    body: String,
}

/// Sends the request and reads the answer; a stream that stays open is read
/// for a moment only.
async fn send(env: &Env, method: &str, uri: &str, authorization: &str) -> Answer {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::AUTHORIZATION, authorization);
    let body = if method == "GET" {
        Body::empty()
    } else {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
        Body::from("{}")
    };
    let mut request = builder.body(body).expect("request");
    request
        .extensions_mut()
        .insert(axum::extract::connect_info::ConnectInfo(
            "127.0.0.1:34567"
                .parse::<std::net::SocketAddr>()
                .expect("addr"),
        ));
    let response = env.router().oneshot(request).await.expect("response");
    let (parts, body) = response.into_parts();
    let streams = parts
        .headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|t| t.starts_with("text/event-stream"));
    let body = if streams {
        String::new()
    } else {
        match tokio::time::timeout(std::time::Duration::from_secs(5), body.collect()).await {
            Ok(Ok(collected)) => String::from_utf8_lossy(&collected.to_bytes()).into_owned(),
            _ => String::new(),
        }
    };
    Answer {
        status: parts.status.as_u16(),
        body,
    }
}

/// Whether the answer is a refusal the server chose: a 503 with an error
/// code says a feature is off or not ready (no metadata provider, say).
fn chosen_refusal(answer: &Answer) -> bool {
    answer.status == 503 && answer.body.contains("\"code\":\"")
}

fn check(problems: &mut Vec<String>, what: &str, hostile: &str, answer: &Answer) {
    let body: String = answer.body.chars().take(200).collect();
    if answer.status >= 500 && !chosen_refusal(answer) {
        problems.push(format!("{what} with {hostile:?}: {} {body}", answer.status));
        return;
    }
    // Error text is looked at only in a refusal: a success may hold any
    // words (the settings list names the database engine).
    if answer.status < 400 {
        return;
    }
    if let Some(found) = DATABASE_ERRORS.iter().find(|e| answer.body.contains(**e)) {
        problems.push(format!(
            "{what} with {hostile:?}: database text {found:?} in {body}"
        ));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn no_route_fails_on_hostile_path_or_query_text() {
    let (env, _web) = full_env().await;
    let admin = format!("Bearer {}", env.token);
    let viewer = format!("Bearer {}", sign_in(&env, "carol", false).await);
    let spec = Spec::embedded();
    let users_before = env.app.users.count().await.expect("count users");

    let mut problems = Vec::new();
    let mut sent = 0;
    for (pattern, _level, method, path) in table(&env).await {
        let has_parameter = path.contains('{');
        // A write is sent only at one object, and the object does not
        // exist: a write to a whole collection would do its work.
        if method != "GET" && !has_parameter {
            continue;
        }
        if has_parameter {
            for hostile in HOSTILE {
                let uri = fill(&path, &encoded(hostile));
                for who in [&admin, &viewer] {
                    let answer = send(&env, &method, &uri, who).await;
                    check(&mut problems, &pattern, hostile, &answer);
                    sent += 1;
                }
            }
        }
        if method != "GET" {
            continue;
        }
        let mut names = spec.query_parameters("GET", &path);
        names.extend(COMMON_QUERY.iter().map(|name| name.to_string()));
        names.sort();
        names.dedup();
        let target = fill(&path, "x1");
        for hostile in HOSTILE {
            let value = encoded(hostile);
            // Each name alone, so a refusal of one does not hide the next.
            for name in &names {
                let uri = format!("{target}?{name}={value}");
                let answer = send(&env, "GET", &uri, &admin).await;
                check(
                    &mut problems,
                    &format!("{pattern} ?{name}"),
                    hostile,
                    &answer,
                );
                sent += 1;
            }
        }
    }

    assert!(sent > 5000, "only {sent} requests");
    // What the server logged for its own failures says which statement
    // broke; the answer never does.
    let mut causes: Vec<String> = env
        .logs
        .captured()
        .lines()
        .filter(|line| line.contains("internal error") || line.contains("handler panic"))
        .map(|line| line.chars().take(400).collect())
        .collect();
    causes.sort();
    causes.dedup();
    causes.truncate(20);
    assert!(
        problems.is_empty(),
        "{} of {sent} requests failed:\n{}\nlogged by the server:\n{}",
        problems.len(),
        problems.join("\n"),
        causes.join("\n")
    );
    // Nothing was dropped, deleted or signed out.
    assert_eq!(
        env.app.users.count().await.expect("count users"),
        users_before
    );
    let me = send(&env, "GET", "/api/v1/auth/me", &admin).await;
    assert_eq!(me.status, 200, "{}", me.body);
}
