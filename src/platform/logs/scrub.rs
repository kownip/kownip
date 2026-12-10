//! The log scrubber: the second line of defence that keeps secrets out of
//! stored logs (the first is not logging them, and [`Secret`]).
//!
//! It works on message text, because most moss log lines are flat text with
//! `key=value` pairs inside the message. Every replacement prints
//! [`REDACTED`], the text [`Secret`] prints.
//!
//! [`Secret`]: crate::platform::secrets::Secret

use std::borrow::Cow;
use std::sync::LazyLock;

use regex::Regex;

use crate::platform::secrets::REDACTED;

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

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &str = "s3cr3tVALUE42";

    fn assert_clean(input: &str) -> String {
        let out = scrub(input).into_owned();
        assert!(!out.contains(SECRET), "leaked: {input:?} -> {out:?}");
        assert!(out.contains(REDACTED), "no marker: {input:?} -> {out:?}");
        out
    }

    #[test]
    fn scrubber_removes_pem_block() {
        // An Apple .p8 as pasted: header, base64 lines, footer.
        let p8 = format!(
            "-----BEGIN PRIVATE KEY-----\nMIGTAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBHkwdwIBAQQg{SECRET}\nAbCdEf\n-----END PRIVATE KEY-----"
        );
        let out = assert_clean(&format!("apple key {p8} rejected"));
        assert!(!out.contains("MIGTAgEA"), "{out}");
        assert!(
            out.ends_with(" rejected"),
            "text after the block stays: {out}"
        );
        // Other key kinds, and a block cut short by truncation.
        assert_clean(&format!(
            "-----BEGIN EC PRIVATE KEY-----\n{SECRET}\n-----END EC PRIVATE KEY-----"
        ));
        let out = assert_clean(&format!("-----BEGIN RSA PRIVATE KEY-----\n{SECRET}"));
        assert_eq!(out, format!("-----BEGIN RSA PRIVATE KEY-----{REDACTED}"));
        // As a JSON string, with escaped line breaks.
        assert_clean(&format!(
            r#"{{"key":"-----BEGIN PRIVATE KEY-----\n{SECRET}\n-----END PRIVATE KEY-----"}}"#
        ));
        // A certificate is public and stays.
        let cert = "-----BEGIN CERTIFICATE-----\nMIIBszCCAVmg\n-----END CERTIFICATE-----";
        assert!(scrub(cert).contains("MIIBszCCAVmg"));
    }

    #[test]
    fn bearer_tokens() {
        assert_clean(&format!("request failed: Bearer {SECRET}"));
        assert_clean(&format!("auth bearer {SECRET} rejected"));
    }

    #[test]
    fn authorization_and_cookie_values() {
        let out = assert_clean(&format!("header Authorization: Token {SECRET}"));
        assert!(out.starts_with("header Authorization: "), "{out}");
        assert_clean(&format!("Cookie: moss_session={SECRET}; other=1"));
        assert_clean(&format!("set-cookie={SECRET}"));
        assert_clean(&format!("authorization=Basic {SECRET}"));
    }

    #[test]
    fn query_values() {
        let out = assert_clean(&format!(
            "GET https://api.themoviedb.org/3/search?query=alien&api_key={SECRET}"
        ));
        assert!(out.contains("api_key="), "the key stays: {out}");
        assert!(!out.contains("alien"), "every query value goes: {out}");
        assert_clean(&format!("/x?apikey={SECRET}"));
        assert_clean(&format!("/x?a=1&token={SECRET}#frag"));
    }

    #[test]
    fn named_values_outside_urls() {
        assert_clean(&format!("tmdb: api_key={SECRET} status=401"));
        assert_clean(&format!("apikey={SECRET}"));
        assert_clean(&format!("token={SECRET}"));
        assert_clean(&format!("tmdb_api_key: {SECRET}"));
        assert_clean(&format!("password={SECRET}"));
        assert_clean(&format!(r#"body {{"api_key":"{SECRET}","x":1}}"#));
    }

    #[test]
    fn video_token_segment() {
        let out = assert_clean(&format!("GET /video/{SECRET}/abc/master.m3u8 404"));
        assert_eq!(out, format!("GET /video/{REDACTED}/abc/master.m3u8 404"));
    }

    #[test]
    fn export_url_mac() {
        let out = assert_clean(&format!("GET /x/key1/{SECRET}/file1/Heat.mkv 200"));
        assert_eq!(out, format!("GET /x/key1/{REDACTED}/file1/Heat.mkv 200"));
        let out = assert_clean(&format!(
            "fetch https://media.example/x/key1/{SECRET}/f1/a.mkv"
        ));
        assert!(
            out.ends_with(&format!("/x/key1/{REDACTED}/f1/a.mkv")),
            "{out}"
        );
        assert_clean(&format!("path=/x/key1/{SECRET}"));
        assert_clean(&format!("/x/key1/{SECRET}/f1"));
        // `/x/` inside another path is not a file URL.
        let line = "scan /media/x/y/z.mkv";
        assert_eq!(scrub(line), line);
    }

    #[test]
    fn url_userinfo() {
        assert_clean(&format!("postgres://moss:{SECRET}@db:5432/moss"));
    }

    #[test]
    fn plain_lines_stay() {
        for line in [
            "scan finished files=12 library=abc",
            "api request",
            "tasks: claim",
            "key=library:abc kind=scan",
            "listening addr=127.0.0.1:8080",
        ] {
            assert_eq!(scrub(line), line, "changed a plain line");
        }
        assert!(matches!(scrub("no markers here"), Cow::Borrowed(_)));
    }

    #[test]
    fn json_values() {
        let mut value = serde_json::json!({
            "token": SECRET,
            "url": format!("https://x/y?api_key={SECRET}"),
            "list": [format!("Bearer {SECRET}")],
            "count": 3,
        });
        scrub_json(&mut value);
        let text = value.to_string();
        assert!(!text.contains(SECRET), "{text}");
        assert_eq!(value["count"], 3);
    }
}
