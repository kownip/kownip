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
