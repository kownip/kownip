use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::http::{header, StatusCode, Uri};
use axum::response::IntoResponse;

use super::{is_refused, Lookup, Outbound, OutboundError, Trusted};

const WAIT: Duration = Duration::from_secs(10);

fn ip(s: &str) -> IpAddr {
    s.parse().unwrap()
}

#[test]
fn every_address_class_is_judged() {
    // (address, refused)
    let table: &[(&str, bool)] = &[
        // IPv4 local and special ranges.
        ("127.0.0.1", true),
        ("127.9.9.9", true),
        ("0.0.0.0", true),
        ("0.1.2.3", true),
        ("10.0.0.5", true),
        ("172.16.0.1", true),
        ("172.31.255.255", true),
        ("192.168.1.1", true),
        ("169.254.169.254", true),
        ("169.254.0.1", true),
        ("100.64.0.1", true),
        ("100.127.255.255", true),
        ("192.0.0.1", true),
        ("192.0.0.255", true),
        ("198.18.0.1", true),
        ("198.19.255.255", true),
        ("240.0.0.1", true),
        ("255.255.255.255", true),
        ("224.0.0.1", true),
        // IPv4 public, at the edges of the ranges above.
        ("8.8.8.8", false),
        ("1.1.1.1", false),
        ("100.63.255.255", false),
        ("100.128.0.1", false),
        ("172.32.0.1", false),
        ("192.169.0.1", false),
        ("192.0.1.1", false),
        ("198.17.255.255", false),
        ("198.20.0.1", false),
        ("239.255.255.255", true),
        ("223.255.255.255", false),
        // IPv6 local and special ranges.
        ("::1", true),
        ("::", true),
        ("fc00::1", true),
        ("fd12:3456::1", true),
        ("fe80::1", true),
        ("fec0::1", true),
        ("ff02::1", true),
        ("2001:db8::1", true),
        ("64:ff9b:1::808:808", true),
        // IPv6 forms judged by their IPv4 address.
        ("::ffff:127.0.0.1", true),
        ("::ffff:10.0.0.1", true),
        ("::ffff:169.254.169.254", true),
        ("::ffff:100.64.0.1", true),
        ("::ffff:8.8.8.8", false),
        ("::ffff:0:127.0.0.1", true),
        ("::ffff:0:8.8.8.8", false),
        ("::127.0.0.1", true),
        ("64:ff9b::a00:1", true),
        ("64:ff9b::808:808", false),
        ("2002:a00:1::1", true),
        ("2002:a9fe:a9fe::1", true),
        ("2002:808:808::1", false),
        // Teredo: server 8.8.8.8, client 10.0.0.1 inverted (f5ff:fffe).
        ("2001:0:808:808:0:0:f5ff:fffe", true),
        // Teredo: server 10.0.0.1, client 8.8.8.8 inverted.
        ("2001:0:a00:1:0:0:f7f7:f7f7", true),
        // Teredo: both public.
        ("2001:0:808:808:0:0:f7f7:f7f7", false),
        // IPv6 public.
        ("2606:4700:4700::1111", false),
        ("2001:4860:4860::8888", false),
    ];
    for (addr, refused) in table {
        assert_eq!(is_refused(ip(addr)), *refused, "{addr}");
    }
}

/// Names answered from a table.
struct Table(HashMap<&'static str, Vec<IpAddr>>);

#[async_trait::async_trait]
impl Lookup for Table {
    async fn lookup(&self, host: &str) -> std::io::Result<Vec<IpAddr>> {
        self.0
            .get(host)
            .cloned()
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "no such host"))
    }
}

/// `public.test` is the stub on loopback, treated as a public host; the
/// other names resolve to local addresses.
fn outbound() -> Outbound {
    let table = Table(HashMap::from([
        ("public.test", vec![ip("127.0.0.1")]),
        ("loop.test", vec![ip("127.0.0.1")]),
        ("localhost", vec![ip("127.0.0.1"), ip("::1")]),
        ("lan.test", vec![ip("10.0.0.5")]),
        ("metadata.test", vec![ip("169.254.169.254")]),
        ("ula.test", vec![ip("fd00::1")]),
        ("mapped.test", vec![ip("::ffff:192.168.0.1")]),
        ("cgnat.test", vec![ip("100.64.0.1")]),
    ]));
    Outbound::with_lookup(Arc::new(table), Vec::new())
}

fn outbound_with_public_stub() -> Outbound {
    let table = Table(HashMap::from([
        ("public.test", vec![ip("127.0.0.1")]),
        ("lan.test", vec![ip("10.0.0.5")]),
    ]));
    Outbound::with_lookup(Arc::new(table), vec![ip("127.0.0.1")])
}

/// A stub on 127.0.0.1 that answers by path, whatever the Host header, and
/// records the paths it saw. `{port}` in a location is its own port.
struct Stub {
    port: u16,
    seen: Arc<Mutex<Vec<String>>>,
}

async fn stub(routes: Vec<(&'static str, StatusCode, Option<String>)>) -> Stub {
    let seen: Arc<Mutex<Vec<String>>> = Arc::default();
    let routes = Arc::new(routes);
    let log = Arc::clone(&seen);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let app = axum::Router::new().fallback(move |uri: Uri| {
        let routes = Arc::clone(&routes);
        let log = Arc::clone(&log);
        async move {
            log.lock().unwrap().push(uri.path().to_string());
            match routes.iter().find(|(p, ..)| *p == uri.path()) {
                Some((_, status, Some(location))) => {
                    let location = location.replace("{port}", &port.to_string());
                    (*status, [(header::LOCATION, location)], "").into_response()
                }
                Some((_, status, None)) => (*status, "hello").into_response(),
                None => StatusCode::NOT_FOUND.into_response(),
            }
        }
    });
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    Stub { port, seen }
}

impl Stub {
    fn seen(&self) -> Vec<String> {
        self.seen.lock().unwrap().clone()
    }
}

#[tokio::test]
async fn names_that_resolve_to_local_addresses_are_refused() {
    let out = outbound();
    for host in [
        "loop.test",
        "lan.test",
        "metadata.test",
        "ula.test",
        "mapped.test",
        "cgnat.test",
    ] {
        let err = out
            .get(&format!("http://{host}:9/x.nzb"), None, WAIT, None)
            .await
            .unwrap_err();
        assert_eq!(err, OutboundError::Refused(host.into()), "{host}");
    }
}

#[tokio::test]
async fn local_ip_literals_are_refused() {
    let s = stub(vec![("/x.nzb", StatusCode::OK, None)]).await;
    let out = outbound();
    for url in [
        format!("http://127.0.0.1:{}/x.nzb", s.port),
        format!("http://localhost:{}/x.nzb", s.port),
        format!("http://[::1]:{}/x.nzb", s.port),
        format!("http://[::ffff:127.0.0.1]:{}/x.nzb", s.port),
        "http://169.254.169.254/latest/meta-data/".to_string(),
        "http://192.168.1.1/".to_string(),
        "http://[fd00::1]/".to_string(),
    ] {
        let err = out.get(&url, None, WAIT, None).await.unwrap_err();
        assert!(matches!(err, OutboundError::Refused(_)), "{url}: {err:?}");
    }
    assert!(s.seen().is_empty(), "nothing reached the stub");
}

#[tokio::test]
async fn a_redirect_from_a_public_host_to_a_local_address_is_refused() {
    let s = stub(vec![
        ("/plain", StatusCode::OK, None),
        (
            "/to-loopback",
            StatusCode::FOUND,
            Some("http://127.0.0.1:{port}/secret".into()),
        ),
        (
            "/to-lan",
            StatusCode::TEMPORARY_REDIRECT,
            Some("http://lan.test/secret".into()),
        ),
        ("/secret", StatusCode::OK, None),
    ])
    .await;
    let out = outbound_with_public_stub();
    let plain = out
        .get(
            &format!("http://public.test:{}/plain", s.port),
            None,
            WAIT,
            None,
        )
        .await
        .unwrap();
    assert_eq!(
        plain.status(),
        StatusCode::OK,
        "the public host itself is fine"
    );

    let err = out
        .get(
            &format!("http://public.test:{}/to-loopback", s.port),
            None,
            WAIT,
            None,
        )
        .await
        .unwrap_err();
    assert_eq!(err, OutboundError::Refused("127.0.0.1".into()));
    let err = out
        .get(
            &format!("http://public.test:{}/to-lan", s.port),
            None,
            WAIT,
            None,
        )
        .await
        .unwrap_err();
    assert_eq!(err, OutboundError::Refused("lan.test".into()));
    assert!(
        !s.seen().iter().any(|p| p == "/secret"),
        "the redirect target was never fetched: {:?}",
        s.seen()
    );
}

#[tokio::test]
async fn the_admins_base_url_on_loopback_is_allowed() {
    let s = stub(vec![
        ("/api", StatusCode::OK, None),
        ("/get/1", StatusCode::OK, None),
    ])
    .await;
    let out = outbound();
    let base = format!("http://127.0.0.1:{}", s.port);
    let trusted = Trusted::of_base_url(&base, true).unwrap();
    for path in ["/api?t=caps", "/get/1"] {
        let response = out
            .get(&format!("{base}{path}"), Some(&trusted), WAIT, None)
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK, "{path}");
    }
}

#[tokio::test]
async fn the_exception_is_the_base_urls_host_and_port_only() {
    let other = stub(vec![("/secret", StatusCode::OK, None)]).await;
    let base = stub(vec![(
        "/jump",
        StatusCode::FOUND,
        Some(format!("http://127.0.0.1:{}/secret", other.port)),
    )])
    .await;
    let out = outbound();
    let trusted = Trusted::of_base_url(&format!("http://127.0.0.1:{}/", base.port), true).unwrap();
    let err = out
        .get(
            &format!("http://127.0.0.1:{}/jump", base.port),
            Some(&trusted),
            WAIT,
            None,
        )
        .await
        .unwrap_err();
    assert_eq!(err, OutboundError::Refused("127.0.0.1".into()));
    assert!(other.seen().is_empty(), "another local port is not reached");
    // Another local host on the base URL's port is refused too.
    let err = out
        .get(
            &format!("http://lan.test:{}/x", base.port),
            Some(&trusted),
            WAIT,
            None,
        )
        .await
        .unwrap_err();
    assert_eq!(err, OutboundError::Refused("lan.test".into()));
}

#[tokio::test]
async fn a_redirect_to_a_magnet_link_is_the_answer() {
    let s = stub(vec![(
        "/t",
        StatusCode::FOUND,
        Some("magnet:?xt=urn:btih:abc".into()),
    )])
    .await;
    let out = outbound();
    let trusted = Trusted::of_base_url(&format!("http://127.0.0.1:{}", s.port), true).unwrap();
    let response = out
        .get(
            &format!("http://127.0.0.1:{}/t", s.port),
            Some(&trusted),
            WAIT,
            None,
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FOUND);
    assert_eq!(
        response.headers()[header::LOCATION],
        "magnet:?xt=urn:btih:abc"
    );
}

#[tokio::test]
async fn a_redirect_loop_stops() {
    let s = stub(vec![("/loop", StatusCode::FOUND, Some("/loop".into()))]).await;
    let out = outbound();
    let trusted = Trusted::of_base_url(&format!("http://127.0.0.1:{}", s.port), true).unwrap();
    let err = out
        .get(
            &format!("http://127.0.0.1:{}/loop", s.port),
            Some(&trusted),
            WAIT,
            None,
        )
        .await
        .unwrap_err();
    assert_eq!(err, OutboundError::TooManyRedirects);
    assert_eq!(s.seen().len(), super::MAX_REDIRECTS + 1);
}

#[tokio::test]
async fn the_production_client_carries_the_address_check() {
    // `Outbound::new` has no fallback to an unchecked client: a name that
    // the system resolves to loopback is refused.
    let err = Outbound::new()
        .get("http://localhost:9/x.nzb", None, WAIT, None)
        .await
        .unwrap_err();
    assert_eq!(err, OutboundError::Refused("localhost".into()));
}

#[tokio::test]
async fn a_base_is_local_by_its_addresses_not_its_name() {
    let table = Table(HashMap::from([
        ("lan.test", vec![ip("10.0.0.5")]),
        ("both.test", vec![ip("8.8.8.8"), ip("10.0.0.5")]),
        ("public.test", vec![ip("8.8.8.8")]),
    ]));
    let out = Outbound::with_lookup(Arc::new(table), Vec::new());
    for (base, local) in [
        ("http://127.0.0.1:9696", Some(true)),
        ("http://[::1]:9696", Some(true)),
        ("http://192.168.1.2/prowlarr/1", Some(true)),
        ("https://8.8.8.8", Some(false)),
        ("http://lan.test:9696", Some(true)),
        // One public address: the name is public, so it is checked.
        ("http://both.test", Some(false)),
        ("https://public.test", Some(false)),
        // Does not resolve: undecided, treated as public.
        ("https://nowhere.test", None),
        ("not a url", None),
    ] {
        assert_eq!(out.base_is_local(base).await, local, "{base}");
    }
}

#[tokio::test]
async fn a_public_base_that_turns_local_is_refused_until_tested_again() {
    let s = stub(vec![("/api", StatusCode::OK, None)]).await;
    // `indexer.test` resolves to the stub on loopback, first treated as a
    // public address.
    let table = || {
        Arc::new(Table(HashMap::from([(
            "indexer.test",
            vec![ip("127.0.0.1")],
        )])))
    };
    let before = Outbound::with_lookup(table(), vec![ip("127.0.0.1")]);
    let base = format!("http://indexer.test:{}", s.port);
    let url = format!("{base}/api");

    // Saved while public: fetched through the checked client.
    let saved = before.base_is_local(&base).await;
    assert_eq!(saved, Some(false));
    let trusted = Trusted::of_base_url(&base, saved == Some(true)).unwrap();
    let response = before.get(&url, Some(&trusted), WAIT, None).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    // Its DNS now points to the local network (a new client: no pooled
    // connection from before): refused, with advice.
    let out = Outbound::with_lookup(table(), Vec::new());
    let err = out.get(&url, Some(&trusted), WAIT, None).await.unwrap_err();
    assert_eq!(err, OutboundError::BaseNowLocal("indexer.test".into()));
    assert!(err.to_string().contains("save or test the indexer again"));
    assert_eq!(s.seen().len(), 1, "the local address was not reached");

    // The admin tests it again: now a local base, allowed.
    let tested = out.base_is_local(&base).await;
    assert_eq!(tested, Some(true));
    let trusted = Trusted::of_base_url(&base, true).unwrap();
    let response = out.get(&url, Some(&trusted), WAIT, None).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
}

#[tokio::test]
async fn a_local_base_that_turns_public_is_still_fetched() {
    // Saved while local; its name now gives a (pretend) public address.
    // The trusted client reaches it as before: the admin chose this server.
    let s = stub(vec![("/api", StatusCode::OK, None)]).await;
    let table = Table(HashMap::from([("indexer.test", vec![ip("127.0.0.1")])]));
    let out = Outbound::with_lookup(Arc::new(table), vec![ip("127.0.0.1")]);
    let base = format!("http://indexer.test:{}", s.port);
    let trusted = Trusted::of_base_url(&base, true).unwrap();
    let response = out
        .get(&format!("{base}/api"), Some(&trusted), WAIT, None)
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    // A test now finds it public, and it stays reachable through the
    // checked client.
    assert_eq!(out.base_is_local(&base).await, Some(false));
    let trusted = Trusted::of_base_url(&base, false).unwrap();
    let response = out
        .get(&format!("{base}/api"), Some(&trusted), WAIT, None)
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
}

#[tokio::test]
async fn a_public_name_base_never_gets_the_exception() {
    // The old rule trusted the base by its name: a hostile indexer could
    // point its own name at the metadata address and be fetched. Saved
    // public, it goes through the checked client and is refused.
    let out = outbound();
    let trusted = Trusted::of_base_url("http://metadata.test", false).unwrap();
    let err = out
        .get(
            "http://metadata.test/latest/meta-data/",
            Some(&trusted),
            WAIT,
            None,
        )
        .await
        .unwrap_err();
    assert_eq!(err, OutboundError::BaseNowLocal("metadata.test".into()));
}

#[tokio::test]
async fn a_public_hop_cannot_lead_into_the_local_base() {
    // The local base is 127.0.0.1:<base>. A grab link on a public host
    // redirects into it: the chain did not start on the base, so the hop
    // goes through the checked client and is refused.
    let base = stub(vec![("/secret", StatusCode::OK, None)]).await;
    let public = stub(vec![(
        "/jump",
        StatusCode::FOUND,
        Some(format!("http://127.0.0.1:{}/secret", base.port)),
    )])
    .await;
    let out = outbound_with_public_stub();
    let trusted = Trusted::of_base_url(&format!("http://127.0.0.1:{}", base.port), true).unwrap();
    let err = out
        .get(
            &format!("http://public.test:{}/jump", public.port),
            Some(&trusted),
            WAIT,
            None,
        )
        .await
        .unwrap_err();
    assert_eq!(err, OutboundError::Refused("127.0.0.1".into()));
    assert!(base.seen().is_empty(), "the base was not reached");

    // A chain that starts on the base and stays there is allowed.
    let s = stub(vec![
        ("/a", StatusCode::FOUND, Some("/b".into())),
        ("/b", StatusCode::OK, None),
    ])
    .await;
    let trusted = Trusted::of_base_url(&format!("http://127.0.0.1:{}", s.port), true).unwrap();
    let response = out
        .get(
            &format!("http://127.0.0.1:{}/a", s.port),
            Some(&trusted),
            WAIT,
            None,
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
}

#[test]
fn an_https_redirect_may_not_drop_to_http_off_the_local_base() {
    let u = |s: &str| url::Url::parse(s).unwrap();
    // (from, to, to the local base, refused)
    let table = [
        ("https://idx.test/a", "http://idx.test/b", false, true),
        ("https://idx.test/a", "http://cdn.test/b", false, true),
        ("https://idx.test/a", "https://cdn.test/b", false, false),
        ("http://idx.test/a", "http://cdn.test/b", false, false),
        ("http://idx.test/a", "https://cdn.test/b", false, false),
        // The admin typed the local base as http.
        ("https://idx.test/a", "http://10.0.0.5:9696/b", true, false),
    ];
    for (from, to, to_base, refused) in table {
        assert_eq!(
            super::is_downgrade(&u(from), &u(to), to_base),
            refused,
            "{from} -> {to}"
        );
    }
}

/// A server on loopback whose `/endless` answers a chunked body that never
/// ends, and whose `/slow/<n>` waits 150 ms, then redirects to
/// `/slow/<n-1>` (`/slow/0` answers).
async fn endless_and_slow() -> u16 {
    use axum::extract::Path;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let app = axum::Router::new()
        .route(
            "/endless",
            axum::routing::get(|| async {
                let chunk = bytes::Bytes::from(vec![b'x'; 64 * 1024]);
                let stream = futures_util::stream::repeat_with(move || {
                    Ok::<_, std::convert::Infallible>(chunk.clone())
                });
                axum::body::Body::from_stream(stream)
            }),
        )
        .route(
            "/slow/{n}",
            axum::routing::get(|Path(n): Path<u32>| async move {
                tokio::time::sleep(Duration::from_millis(150)).await;
                if n == 0 {
                    (StatusCode::OK, "done").into_response()
                } else {
                    let next = format!("/slow/{}", n - 1);
                    (StatusCode::FOUND, [(header::LOCATION, next)], "").into_response()
                }
            }),
        );
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    port
}

#[tokio::test]
async fn an_endless_chunked_body_stops_at_the_limit() {
    let port = endless_and_slow().await;
    let base = format!("http://127.0.0.1:{port}");
    let trusted = Trusted::of_base_url(&base, true).unwrap();
    let response = outbound()
        .get(&format!("{base}/endless"), Some(&trusted), WAIT, None)
        .await
        .unwrap();
    assert_eq!(response.content_length(), None, "no length is given");
    let started = std::time::Instant::now();
    let err = super::read_body(response, 1024 * 1024).await.unwrap_err();
    assert_eq!(err, super::BodyError::TooLarge);
    assert!(
        started.elapsed() < WAIT,
        "stopped at the limit, not the timeout"
    );
}

#[tokio::test]
async fn one_deadline_covers_the_whole_redirect_chain() {
    let port = endless_and_slow().await;
    let base = format!("http://127.0.0.1:{port}");
    let trusted = Trusted::of_base_url(&base, true).unwrap();
    let out = outbound();
    // Each hop takes 150 ms: one hop fits in 400 ms, but four do not.
    let response = out
        .get(
            &format!("{base}/slow/0"),
            Some(&trusted),
            Duration::from_millis(400),
            None,
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let started = std::time::Instant::now();
    let err = out
        .get(
            &format!("{base}/slow/3"),
            Some(&trusted),
            Duration::from_millis(400),
            None,
        )
        .await
        .unwrap_err();
    assert!(matches!(err, OutboundError::Request(_)), "{err:?}");
    assert!(
        started.elapsed() < Duration::from_millis(550),
        "{:?}",
        started.elapsed()
    );
}
