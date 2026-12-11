//! The log scrubber: the second line of defence that keeps secrets out of
//! stored logs (the first is not logging them, and [`Secret`]).
//!
//! It works on message text, because most moss log lines are flat text with
//! `key=value` pairs inside the message. Every replacement prints
//! [`REDACTED`], the text [`Secret`] prints.
//!
//! [`Secret`]: crate::secrets::Secret

use std::borrow::Cow;
use std::sync::LazyLock;

use regex::Regex;

use crate::secrets::REDACTED;

/// One pattern and its replacement. `$1`, `$2` keep the parts around the
/// secret.
struct Rule {
    pattern: Regex,
    replace: String,
}

fn rule(pattern: &str, keep: &str) -> Rule {
    Rule {
        pattern: Regex::new(pattern).expect("scrub: pattern compiles"),
        replace: keep.replace("{R}", REDACTED),
    }
}

/// The rules, compiled once, applied in order.
static RULES: LazyLock<Vec<Rule>> = LazyLock::new(|| {
    vec![
        // A PEM private key (an Apple .p8, a TLS key): the whole block, to
        // its END line or, when cut short, to the end of the text. First, so
        // later rules see no part of it.
        rule(
            r"(?s)(-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----).*?(?:-----END [A-Z0-9 ]*PRIVATE KEY-----|\z)",
            "${1}{R}",
        ),
        // `Authorization: ...`, `Cookie: ...`, `Set-Cookie=...`: the whole
        // value to the end of the line.
        rule(
            r"(?i)\b((?:proxy-)?authorization|set-cookie|cookie|x-api-key)(\s*[:=]\s*)[^\r\n]+",
            "${1}${2}{R}",
        ),
        // A bearer credential anywhere.
        rule(r"(?i)\b(bearer)\s+[A-Za-z0-9._~+/=-]+", "${1} {R}"),
        // User and password in a URL.
        rule(r"(://)[^/\s@:]+:[^/\s@]*@", "${1}{R}@"),
        // The signed playback token, the first segment after `/video/`.
        rule(r"(/video/)[^/\s?#]+", "${1}{R}"),
        // The mac of an other-app file URL, the second segment after `/x/`
        // (`/x/<key id>/<mac>/...`). The path must start the value or follow
        // a host, so `/x/` inside another path is left alone.
        rule(
            r#"(^|[\s="'(<]|://[^/\s]+)(/x/[^/\s?#]+/)[^/\s?#]+"#,
            "${1}${2}{R}",
        ),
        // Any URL query value. The key stays, so the line still says which
        // parameter it was.
        rule(r"([?&][^=&\s#]+=)[^&\s#]*", "${1}{R}"),
        // `api_key=`, `apikey=`, `token=`, `password=` and the like, also
        // outside a URL. The name may have a prefix (`tmdb_api_key`).
        rule(
            r#"(?i)\b([a-z0-9_.-]*(?:api[_-]?key|apikey|token|password|passwd|secret|signature))(\s*[=:]\s*)[^\s&"',;]+"#,
            "${1}${2}{R}",
        ),
        // The same names as JSON keys.
        rule(
            r#"(?i)("[a-z0-9_.-]*(?:api[_-]?key|apikey|token|password|passwd|secret|signature|authorization|cookie)"\s*:\s*)"[^"]*""#,
            "${1}\"{R}\"",
        ),
    ]
});

/// Whether `text` could hold anything a rule matches. Most lines hold none
/// of these, and skip the patterns.
fn has_marker(text: &str) -> bool {
    let bytes = text.as_bytes();
    if bytes.iter().any(|b| matches!(b, b'=' | b':' | b'/' | b'"')) {
        return true;
    }
    // `Bearer abc` has none of the bytes above, nor may a PEM block.
    bytes.windows(6).any(|w| w.eq_ignore_ascii_case(b"bearer")) || text.contains("PRIVATE KEY-----")
}

/// `text` with every secret the rules know replaced by [`REDACTED`].
/// Borrows when nothing matched.
pub fn scrub(text: &str) -> Cow<'_, str> {
    if !has_marker(text) {
        return Cow::Borrowed(text);
    }
    let mut out = Cow::Borrowed(text);
    for rule in RULES.iter() {
        if let Cow::Owned(replaced) = rule.pattern.replace_all(&out, rule.replace.as_str()) {
            out = Cow::Owned(replaced);
        }
    }
    out
}

/// [`scrub`] into an owned string, reusing `text` when nothing matched.
pub fn scrub_owned(text: String) -> String {
    match scrub(&text) {
        Cow::Borrowed(_) => text,
        Cow::Owned(replaced) => replaced,
    }
}

/// Scrubs every string inside a JSON value: object values and array items.
/// Object keys stay.
pub fn scrub_json(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::String(text) => {
            if let Cow::Owned(replaced) = scrub(text) {
                *text = replaced;
            }
        }
        serde_json::Value::Array(items) => items.iter_mut().for_each(scrub_json),
        serde_json::Value::Object(map) => {
            for (key, item) in map.iter_mut() {
                // A secret-named key loses its whole value.
                if let serde_json::Value::String(text) = item {
                    if secret_name(key) && !text.is_empty() {
                        *text = REDACTED.to_string();
                        continue;
                    }
                }
                scrub_json(item);
            }
        }
        _ => {}
    }
}

/// Whether a field name is one whose value is always secret.
pub fn secret_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [
        "api_key",
        "apikey",
        "api-key",
        "token",
        "password",
        "passwd",
        "secret",
        "signature",
        "authorization",
        "cookie",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}
