use http::HeaderValue;

use super::*;

fn ip(text: &str) -> Option<IpAddr> {
    Some(text.parse().unwrap())
}

fn with_bearer(token: &str) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(
        http::header::AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {token}")).unwrap(),
    );
    headers
}

#[test]
fn admins_and_this_computer_need_no_token() {
    let access = ScrapeAccess::new(Secret::default());
    assert!(access.allows(true, ip("203.0.113.9"), &HeaderMap::new()));
    assert!(access.allows(false, ip("127.0.0.1"), &HeaderMap::new()));
    assert!(access.allows(false, ip("::1"), &HeaderMap::new()));
    assert!(!access.allows(false, ip("203.0.113.9"), &HeaderMap::new()));
    assert!(!access.allows(false, ip("192.168.1.20"), &HeaderMap::new()));
    assert!(!access.allows(false, None, &HeaderMap::new()));
}

#[test]
fn the_token_lets_any_address_in() {
    let access = ScrapeAccess::new(Secret::new("scrape-token-1"));
    assert!(access.allows(false, ip("203.0.113.9"), &with_bearer("scrape-token-1")));
    assert!(!access.allows(false, ip("203.0.113.9"), &with_bearer("scrape-token-2")));
    assert!(!access.allows(false, ip("203.0.113.9"), &with_bearer("scrape-token")));
    let mut basic = HeaderMap::new();
    basic.insert(
        http::header::AUTHORIZATION,
        HeaderValue::from_static("Basic scrape-token-1"),
    );
    assert!(!access.allows(false, ip("203.0.113.9"), &basic));
}

#[test]
fn an_empty_token_matches_nothing_and_a_new_one_applies() {
    let access = ScrapeAccess::new(Secret::default());
    let mut empty = HeaderMap::new();
    empty.insert(
        http::header::AUTHORIZATION,
        HeaderValue::from_static("Bearer "),
    );
    assert!(!access.allows(false, ip("203.0.113.9"), &empty));
    access.set_token(Secret::new("fresh"));
    assert!(access.allows(false, ip("203.0.113.9"), &with_bearer("fresh")));
    access.set_token(Secret::default());
    assert!(!access.allows(false, ip("203.0.113.9"), &with_bearer("fresh")));
}

fn with(name: &'static str, value: &'static str) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(name, HeaderValue::from_static(value));
    headers
}

/// A proxy on this computer connects from loopback too. A request that shows
/// a proxy is not local, so a visitor behind one needs the token.
#[test]
fn a_request_through_a_proxy_on_this_computer_is_not_local() {
    let access = ScrapeAccess::new(Secret::default());
    for host in [
        "localhost",
        "localhost:8080",
        "127.0.0.1:8080",
        "[::1]:8080",
        "LOCALHOST",
    ] {
        assert!(
            access.allows(false, ip("127.0.0.1"), &with("host", host)),
            "{host}"
        );
    }
    for host in [
        "kownip.example.com",
        "192.168.1.5:8080",
        "localhost.example.com",
        "bad host",
    ] {
        assert!(
            !access.allows(false, ip("127.0.0.1"), &with("host", host)),
            "{host}"
        );
    }
    for name in PROXY_HEADERS {
        assert!(
            !access.allows(false, ip("127.0.0.1"), &with(name, "127.0.0.1")),
            "{name}"
        );
    }
    // An administrator and the token are let in through a proxy as before.
    assert!(access.allows(true, ip("127.0.0.1"), &with("host", "kownip.example.com")));
}
