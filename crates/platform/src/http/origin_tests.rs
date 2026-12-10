use http::{HeaderMap, HeaderName, HeaderValue};

use super::source_allowed;

fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
    let mut map = HeaderMap::new();
    for (k, v) in pairs {
        map.insert(
            HeaderName::from_bytes(k.as_bytes()).unwrap(),
            HeaderValue::from_str(v).unwrap(),
        );
    }
    map
}

const PUBLIC: Option<&str> = Some("https://media.example.com");

#[test]
fn own_pages_pass() {
    for good in [
        // Not a browser page.
        &[("host", "moss.lan:8080")][..],
        &[
            ("host", "moss.lan:8080"),
            ("origin", "http://moss.lan:8080"),
        ],
        &[("host", "moss.lan"), ("origin", "https://moss.lan:443")],
        &[
            ("host", "moss.lan:8080"),
            ("referer", "http://moss.lan:8080/app/#/admin"),
        ],
        &[
            ("host", "moss.lan"),
            ("referer", "https://MOSS.lan/app/?q=1"),
        ],
        // A proxy that sends its own Host: the public URL is the page.
        &[
            ("host", "127.0.0.1:8080"),
            ("origin", "https://media.example.com"),
        ],
        &[
            ("host", "127.0.0.1:8080"),
            ("referer", "https://media.example.com/app/"),
        ],
        // Origin wins over Referer.
        &[
            ("host", "moss.lan"),
            ("origin", "http://moss.lan"),
            ("referer", "http://other.lan/"),
        ],
    ] {
        assert!(source_allowed(&headers(good), PUBLIC), "{good:?}");
    }
}

#[test]
fn other_pages_are_refused() {
    for bad in [
        &[("host", "moss.lan"), ("origin", "http://other.lan")][..],
        &[("host", "moss.lan"), ("origin", "http://moss.lan:81")],
        &[("host", "moss.lan"), ("origin", "null")],
        &[("host", "moss.lan"), ("origin", "http://sub.moss.lan")],
        &[
            ("host", "moss.lan"),
            ("referer", "http://other.lan/moss.lan"),
        ],
        &[
            ("host", "moss.lan"),
            ("referer", "http://moss.lan@other.lan/"),
        ],
        &[("host", "moss.lan"), ("referer", "about:blank")],
        // Origin decides, even when Referer is ours.
        &[
            ("host", "moss.lan"),
            ("origin", "http://other.lan"),
            ("referer", "http://moss.lan/"),
        ],
        // The public URL's scheme counts.
        &[
            ("host", "127.0.0.1:8080"),
            ("origin", "http://media.example.com"),
        ],
        &[("origin", "http://moss.lan")],
    ] {
        assert!(!source_allowed(&headers(bad), PUBLIC), "{bad:?}");
    }
}
