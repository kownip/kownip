use std::sync::{Arc, Mutex};

use http::{HeaderMap, HeaderValue};

use super::*;

fn ip(text: &str) -> IpAddr {
    text.parse().unwrap()
}

fn headers(values: &[&str]) -> HeaderMap {
    let mut map = HeaderMap::new();
    for value in values {
        map.append(FORWARDED_FOR, HeaderValue::from_str(value).unwrap());
    }
    map
}

fn proxies(list: &str) -> TrustedProxies {
    TrustedProxies::new(parse_list(list).unwrap())
}

#[derive(Clone, Default)]
struct Lines(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Lines {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Lines {
    fn count(&self, needle: &str) -> usize {
        String::from_utf8(self.0.lock().unwrap().clone())
            .unwrap()
            .matches(needle)
            .count()
    }
}

#[test]
fn a_direct_client_cannot_spoof_its_address() {
    let p = proxies(DEFAULT_TRUSTED_PROXIES);
    let got = p.resolve(ip("203.0.113.9"), &headers(&["198.51.100.1"]));
    assert_eq!(got, ip("203.0.113.9"));
}

#[test]
fn a_direct_client_with_a_forwarding_header_is_recorded() {
    let p = proxies(DEFAULT_TRUSTED_PROXIES);
    assert_eq!(p.untrusted_forwarder(), None);
    p.resolve(ip("203.0.113.9"), &HeaderMap::new());
    assert_eq!(p.untrusted_forwarder(), None);
    p.resolve(ip("10.0.3.100"), &headers(&["198.51.100.1"]));
    p.resolve(ip("203.0.113.9"), &headers(&["198.51.100.1"]));
    assert_eq!(p.untrusted_forwarder(), Some(ip("203.0.113.9")));
    p.set(parse_list("127.0.0.1, 203.0.113.0/24").unwrap());
    assert_eq!(p.untrusted_forwarder(), None);
}

#[test]
fn a_trusted_chain_gives_the_first_untrusted_hop_from_the_right() {
    let p = proxies("127.0.0.1, 10.0.3.100");
    let got = p.resolve(ip("127.0.0.1"), &headers(&["198.51.100.1, 10.0.3.100"]));
    assert_eq!(got, ip("198.51.100.1"));
    let spoofed = p.resolve(
        ip("127.0.0.1"),
        &headers(&["127.0.0.1, 192.0.2.7, 10.0.3.100"]),
    );
    assert_eq!(spoofed, ip("192.0.2.7"));
}

#[test]
fn repeated_headers_are_one_list() {
    let p = proxies("127.0.0.1, 10.0.3.100");
    let got = p.resolve(ip("127.0.0.1"), &headers(&["198.51.100.1", "10.0.3.100"]));
    assert_eq!(got, ip("198.51.100.1"));
}

#[test]
fn a_trusted_peer_without_the_header_is_the_client_and_warns_once() {
    let lines = Lines::default();
    let writer = lines.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish();
    let p = proxies(DEFAULT_TRUSTED_PROXIES);
    crate::platform::testlog::with(subscriber, || {
        assert_eq!(
            p.resolve(ip("127.0.0.1"), &HeaderMap::new()),
            ip("127.0.0.1")
        );
        assert_eq!(p.resolve(ip("::1"), &HeaderMap::new()), ip("::1"));
    });
    assert_eq!(lines.count("without X-Forwarded-For"), 1);
}

#[test]
fn only_trusted_hops_give_the_first_hop() {
    let p = proxies("127.0.0.1, 192.168.1.0/24");
    let got = p.resolve(ip("127.0.0.1"), &headers(&["192.168.1.20"]));
    assert_eq!(got, ip("192.168.1.20"));
}

#[test]
fn an_ipv4_mapped_peer_and_hop_are_read_as_ipv4() {
    let p = proxies(DEFAULT_TRUSTED_PROXIES);
    let got = p.resolve(ip("::ffff:127.0.0.1"), &headers(&["::ffff:198.51.100.1"]));
    assert_eq!(got, ip("198.51.100.1"));
    let direct = p.resolve(ip("::ffff:203.0.113.9"), &HeaderMap::new());
    assert_eq!(direct, ip("203.0.113.9"));
}

#[test]
fn a_malformed_hop_ends_the_walk_at_the_last_good_hop() {
    let p = proxies("127.0.0.1, 10.0.3.100");
    let got = p.resolve(
        ip("127.0.0.1"),
        &headers(&["198.51.100.1, junk, 10.0.3.100"]),
    );
    assert_eq!(got, ip("10.0.3.100"));
    let empty = p.resolve(ip("127.0.0.1"), &headers(&["198.51.100.1,"]));
    assert_eq!(empty, ip("127.0.0.1"));
    let with_port = p.resolve(ip("127.0.0.1"), &headers(&["198.51.100.1:443"]));
    assert_eq!(with_port, ip("127.0.0.1"));
}

#[test]
fn parses_and_formats_the_list() {
    let nets = parse_list(" 127.0.0.0/8,::1\n10.0.3.100\t192.168.1.7/24 ").unwrap();
    assert_eq!(
        format_list(&nets),
        "127.0.0.0/8, ::1, 10.0.3.100, 192.168.1.0/24"
    );
    assert_eq!(parse_list("").unwrap(), Vec::<IpNet>::new());
    let err = parse_list("127.0.0.1, proxy.local").unwrap_err();
    assert!(err.contains("proxy.local"), "{err}");
    assert_eq!(
        format_list(&parse_list(DEFAULT_TRUSTED_PROXIES).unwrap()),
        DEFAULT_TRUSTED_PROXIES
    );
}

#[tokio::test]
async fn the_request_ids_carry_the_client_address() {
    use axum::body::Body;
    use tower::ServiceExt as _;

    let seen = Arc::new(Mutex::new(None));
    let record = Arc::clone(&seen);
    let router = axum::Router::new()
        .fallback(move || {
            let record = Arc::clone(&record);
            async move {
                *record.lock().unwrap() = crate::platform::api::requestid::current();
                "ok"
            }
        })
        .layer(axum::middleware::from_fn(
            crate::platform::api::requestid::assign,
        ))
        .layer(axum::middleware::from_fn_with_state(
            Arc::new(proxies(DEFAULT_TRUSTED_PROXIES)),
            assign,
        ));
    let mut request = http::Request::builder()
        .uri("/api/v1/server")
        .header(FORWARDED_FOR, "198.51.100.1")
        .body(Body::empty())
        .unwrap();
    request
        .extensions_mut()
        .insert(axum::extract::connect_info::ConnectInfo(
            "127.0.0.1:40000".parse::<std::net::SocketAddr>().unwrap(),
        ));
    router.oneshot(request).await.unwrap();
    let ids = seen.lock().unwrap().clone().expect("request ids");
    assert_eq!(ids.addr, Some(ip("198.51.100.1")));
}
