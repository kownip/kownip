//! Unit tests for the raw HTTP/1.1 writer and response framing.
//!
//! The byte-exact end-to-end cases lived in `proxy_tests.rs` (removed with the Go
//! oracle; git tag `go-final`), where a real
//! origin records the request line a Go child and this port put on the wire.
//! These tests pin the pure pieces: the request head Go's `Request.write`
//! produces and `transfer.go`'s framing decisions.

use super::super::gourl;
use super::*;
use std::io::{Read as _, Write as _};
use std::net::{IpAddr, TcpListener};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::time::Instant;

fn url(raw: &str) -> GoUrl {
    let mut url = gourl::parse(raw.as_bytes()).unwrap_or_else(|e| panic!("parse {raw:?}: {e:?}"));
    // `http.NewRequest` drops an empty port from the initial URL.
    url.remove_empty_port();
    url
}

fn head(raw: &str, extra: &[(String, Vec<u8>)]) -> Vec<u8> {
    request_head(&url(raw), extra).unwrap_or_else(|e| panic!("head {raw:?}: {e:?}"))
}

fn text(raw: &str, extra: &[(String, Vec<u8>)]) -> String {
    String::from_utf8(head(raw, extra)).expect("an ASCII head")
}

fn extra(name: &str, value: &[u8]) -> (String, Vec<u8>) {
    (name.to_string(), value.to_vec())
}

/// Go's exact `Request.write` output for a direct ranged GET: request line,
/// Host, User-Agent, then the sorted header set, then the empty line.
#[test]
fn request_head_is_go_request_write() {
    assert_eq!(
        text(
            "http://127.1:8080/a/../movie.mp4?x=1",
            &[extra("Range", b"bytes=0-7")]
        ),
        "GET /a/../movie.mp4?x=1 HTTP/1.1\r\n\
         Host: 127.1:8080\r\n\
         User-Agent: Go-http-client/1.1\r\n\
         Range: bytes=0-7\r\n\
         \r\n"
    );

    // Encoded dot segments are ordinary path bytes to Go.
    assert!(text("http://127.0.0.1:9/a/%2e%2e/b", &[]).starts_with("GET /a/%2e%2e/b HTTP/1.1\r\n"));

    // A raw space in the query is written verbatim (Go's own request line can
    // be unparseable; that is Go's behaviour).
    assert!(text("http://127.0.0.1:9/p?a b", &[]).starts_with("GET /p?a b HTTP/1.1\r\n"));

    // A pathless URL gets `/`, and a forced empty query keeps the `?`.
    assert!(text("http://127.0.0.1:9", &[]).starts_with("GET / HTTP/1.1\r\n"));
    assert!(text("http://127.0.0.1:9/p?", &[]).starts_with("GET /p? HTTP/1.1\r\n"));
}

/// Go keeps the Host spelling: raw case, an explicit default port, numeric
/// shorthands, a punycoded unicode name, and a zone stripped from a literal.
#[test]
fn wire_host_matches_go_spelling() {
    for (raw, want) in [
        ("http://LOCALHOST:80/x", "LOCALHOST:80"),
        ("http://127.1:9/x", "127.1:9"),
        ("http://0x7f.0.0.1:9/x", "0x7f.0.0.1:9"),
        ("http://example.test:/x", "example.test"),
        ("http://bücher.test:8080/x", "xn--bcher-kva.test:8080"),
        ("http://faß.de:8080/x", "xn--fa-hia.de:8080"),
        ("http://[::1%25lo0]:9/x", "[::1]:9"),
        ("http://[::1]:9/x", "[::1]:9"),
    ] {
        let head = text(raw, &[]);
        let host = head
            .lines()
            .find_map(|line| line.strip_prefix("Host: "))
            .unwrap_or_else(|| panic!("no Host for {raw}: {head:?}"));
        assert_eq!(host, want, "Host for {raw}");
    }
}

/// `http.Client.send` adds the URL userinfo as `Basic …`; the extra headers
/// are canonicalized and sorted by name exactly as `Header.writeSubset` does.
#[test]
fn request_head_adds_url_basic_auth_and_sorts_headers() {
    let head = text(
        "http://user:pass@127.1:9/x",
        &[
            extra("Range", b"bytes=0-7"),
            extra("If-Match", b"\"v1\""),
            extra("Referer", b"http://127.1:9/x"),
        ],
    );
    let lines: Vec<&str> = head.lines().collect();
    assert_eq!(lines[0], "GET /x HTTP/1.1");
    assert_eq!(lines[1], "Host: 127.1:9");
    assert_eq!(lines[2], "User-Agent: Go-http-client/1.1");
    assert_eq!(lines[3], "Authorization: Basic dXNlcjpwYXNz");
    assert_eq!(lines[4], "If-Match: \"v1\"");
    assert_eq!(lines[5], "Range: bytes=0-7");
    assert_eq!(lines[6], "Referer: http://127.1:9/x");
    assert_eq!(lines[7], "");
}

/// The raw writer covers both Go schemes now: `https` uses the same
/// `Request.write` bytes (the scheme is not on the wire), and anything else is
/// still the caller's refusal, never a silent scheme change.
#[test]
fn request_head_covers_http_and_https() {
    let https = text("https://127.1:8443/a/../movie.mp4?x=1", &[]);
    assert_eq!(
        https,
        "GET /a/../movie.mp4?x=1 HTTP/1.1\r\n\
         Host: 127.1:8443\r\n\
         User-Agent: Go-http-client/1.1\r\n\
         \r\n"
    );
    // An explicit default port stays in the Host header, as Go's
    // `Request.write` keeps it.
    assert!(text("https://example.test:443/x", &[]).contains("\r\nHost: example.test:443\r\n"));
    for raw in ["ftp://127.1:9/x", "file:///tmp/x", "ws://127.1:9/x"] {
        assert_eq!(
            request_head(&url(raw), &[]).unwrap_err(),
            Failure::Other,
            "{raw}"
        );
    }
}

/// The absolute form a plain-HTTP proxy receives: Go's `Request.write` with
/// `usingProxy = true`. The Host spelling is the origin-form one, the request
/// headers are sorted, and the transport's proxy credential is written *after*
/// that sorted set (`transportRequest.extraHeaders`, which `Request.write`
/// emits after `Header.writeSubset`) — not merged into it. The origin's
/// userinfo credential still travels as `Authorization` on the same request.
#[test]
fn forward_request_head_is_go_using_proxy() {
    let proxy = ProxyAddr::http("127.0.0.1".to_string(), 3128, Some(b"Basic Og==".to_vec()));
    let head = forward_request_head(
        &url("http://127.1:8080/a/../movie.mp4?x=1"),
        &[extra("Range", b"bytes=0-7"), extra("If-Match", b"\"v1\"")],
        &proxy,
    )
    .expect("a forward head");
    assert_eq!(
        String::from_utf8(head).expect("an ASCII head"),
        "GET http://127.1:8080/a/../movie.mp4?x=1 HTTP/1.1\r\n\
         Host: 127.1:8080\r\n\
         User-Agent: Go-http-client/1.1\r\n\
         If-Match: \"v1\"\r\n\
         Range: bytes=0-7\r\n\
         Proxy-Authorization: Basic Og==\r\n\
         \r\n"
    );

    // The URL's userinfo is `Client.send`'s `Authorization`; Go's proxy hop
    // carries it too, because it is a header of the request being forwarded.
    let head = forward_request_head(&url("http://user:pass@127.1:9/x"), &[], &proxy)
        .expect("a forward head");
    let head = String::from_utf8(head).expect("an ASCII head");
    assert!(head.contains("\r\nAuthorization: Basic dXNlcjpwYXNz\r\n"));
    assert!(head.contains("\r\nProxy-Authorization: Basic Og==\r\n"));

    // Go errors on a Host that is not a valid header field when the request
    // goes to a proxy (a proxy cannot use an empty Host), where the direct
    // write empties the field instead.
    let bad = url("http://a<b:9/x");
    assert_eq!(
        forward_request_head(&bad, &[], &proxy).unwrap_err(),
        Failure::Other
    );
    assert_eq!(
        request_head(&bad, &[]).expect("a direct head")[..3],
        *b"GET"
    );

    // A URL with no host at all is Go's `errMissingHost`, never a request with
    // an empty Host handed to a proxy.
    assert_eq!(
        forward_request_head(&url("http:foo"), &[], &proxy).unwrap_err(),
        Failure::Other
    );
}

/// `CONNECT`: authority-form target, the same value as `Host`, and the proxy
/// credential after `User-Agent`. The request is written with
/// `usingProxy = false`, so an authority that is not a valid Host field is
/// emptied rather than rejected, and the zone is stripped here from both
/// fields. Go keeps the zone in the target and strips it only from `Host`, but
/// `send_routed` rejects a zoned origin at `server_name` before this head is
/// built, so the difference is unreachable.
#[test]
fn connect_head_is_go_dial_conn() {
    assert_eq!(
        String::from_utf8(connect_head(
            b"other.test:8443",
            Some(b"Basic dXNlcjpwYXNz")
        ))
        .expect("an ASCII head"),
        "CONNECT other.test:8443 HTTP/1.1\r\n\
         Host: other.test:8443\r\n\
         User-Agent: Go-http-client/1.1\r\n\
         Proxy-Authorization: Basic dXNlcjpwYXNz\r\n\
         \r\n"
    );
    // No userinfo: no proxy header at all.
    assert_eq!(
        String::from_utf8(connect_head(b"[::1]:443", None)).expect("an ASCII head"),
        "CONNECT [::1]:443 HTTP/1.1\r\n\
         Host: [::1]:443\r\n\
         User-Agent: Go-http-client/1.1\r\n\
         \r\n"
    );
    assert_eq!(
        String::from_utf8(connect_head(b"[::1%lo0]:443", None)).expect("an ASCII head"),
        "CONNECT [::1]:443 HTTP/1.1\r\n\
         Host: [::1]:443\r\n\
         User-Agent: Go-http-client/1.1\r\n\
         \r\n"
    );
    assert_eq!(
        String::from_utf8(connect_head(b"a<b:9", None)).expect("an ASCII head"),
        "CONNECT  HTTP/1.1\r\n\
         Host: \r\n\
         User-Agent: Go-http-client/1.1\r\n\
         \r\n"
    );
}

/// The `CONNECT` authority is Go's `canonicalAddr` of the origin, not the raw
/// `URL.Host`: the IDNA A-label, the port as written (leading zeros included)
/// or the scheme's default, bracketed for IPv6. A port the proxy would reject
/// is still sent, because the client never resolves it.
#[test]
fn connect_authority_is_go_canonical_addr() {
    for (raw, want) in [
        ("https://example.test/x", "example.test:443"),
        ("https://LOCALHOST:080/x", "LOCALHOST:080"),
        ("https://[::1]:/x", "[::1]:443"),
        ("https://[::1]:8443/x", "[::1]:8443"),
        ("http://h/x", "h:80"),
        ("https://bücher.test/x", "xn--bcher-kva.test:443"),
        // A numeric shorthand is a DNS name to Go (net.ParseIP rejects it), so
        // it is kept as written in the authority.
        ("https://127.1:9/x", "127.1:9"),
        ("https://h:99999/x", "h:99999"),
    ] {
        assert_eq!(
            String::from_utf8(canonical_authority(&url(raw)).expect("an authority"))
                .expect("an ASCII authority"),
            want,
            "authority for {raw}"
        );
    }
    // A missing host is Go's "no Host in request URL" (a plain failure).
    assert_eq!(
        canonical_authority(&url("http:foo")).unwrap_err(),
        Failure::Other
    );
}

/// `https` defaults to 443 for the dial (`canonicalAddr`), and the TLS identity
/// is the IDNA A-label an ASCII-only name becomes, like the dial host.
#[test]
fn https_dial_and_tls_identity_match_go() {
    assert_eq!(
        dial_host_port(&url("https://example.test/x")).unwrap(),
        ("example.test".to_string(), 443)
    );
    assert_eq!(
        dial_host_port(&url("https://bücher.test:8443/x")).unwrap(),
        ("xn--bcher-kva.test".to_string(), 8443)
    );
    let name = server_name("xn--bcher-kva.test").expect("a DNS name");
    assert_eq!(name.to_str(), "xn--bcher-kva.test");
    // An IP literal is verified against IP SANs, never as a DNS name.
    let ip = server_name("127.0.0.1").expect("an IP literal");
    assert!(matches!(ip, ServerName::IpAddress(_)));
    let v6 = server_name("::1").expect("an IPv6 literal");
    assert!(matches!(v6, ServerName::IpAddress(_)));
    // A zoned literal is not a valid TLS name; it fails closed before dialing.
    assert_eq!(server_name("::1%lo0").unwrap_err(), Failure::Other);
    assert_eq!(server_name("").unwrap_err(), Failure::Other);
    // A numeric-shorthand host is not an IP to Go (`net.ParseIP` is nil), so
    // Go verifies it as the DNS name "127.1". `rustls-pki-types` rejects a
    // DNS name whose final label is all numeric, so this port fails closed
    // before a connection. Documented residual: it is not normalized to an
    // address, which would verify a different identity than Go.
    assert_eq!(server_name("127.1").unwrap_err(), Failure::Other);
    assert_eq!(server_name("0x7f.0.0.1").unwrap_err(), Failure::Other);
}

/// Go's `sockssplitHostPort` and the SOCKS address-type choice: `net.ParseIP`
/// for literals (with `To4` reducing an IPv4-mapped IPv6 literal), a
/// length-prefixed name for everything else — including a numeric shorthand,
/// which `net.ParseIP` rejects — and `1 > port || port > 0xffff` for the port.
#[test]
fn socks_target_address_types_match_go() {
    let name = socks_target("example.test", b"443").expect("a name");
    assert_eq!(name.atyp, 3);
    assert_eq!(name.address, b"example.test");
    assert_eq!(name.port, 443);

    // A numeric shorthand is not an IP literal to Go, so it travels as a name
    // and the proxy resolves it.
    assert_eq!(socks_target("127.1", b"80").unwrap().atyp, 3);
    // Nor is a zoned literal: `net.ParseIP` returns nil for it.
    assert_eq!(socks_target("fe80::1%lo0", b"80").unwrap().atyp, 3);

    let v4 = socks_target("127.0.0.1", b"8080").unwrap();
    assert_eq!((v4.atyp, v4.address), (1, vec![127, 0, 0, 1]));
    assert_eq!(v4.port, 8080);
    // `IP.To4()` reduces the mapped form, exactly as Go does.
    let mapped = socks_target("::ffff:127.0.0.1", b"8080").unwrap();
    assert_eq!((mapped.atyp, mapped.address), (1, vec![127, 0, 0, 1]));
    let v6 = socks_target("::1", b"8080").unwrap();
    assert_eq!((v6.atyp, v6.address.len()), (4, 16));

    // `strconv.Atoi`, then the 1..=0xffff range check; leading zeros are fine.
    assert_eq!(socks_target("h", b"080").unwrap().port, 80);
    for bad in [&b""[..], b"0", b"65536", b"99999", b"x", b"-1", b"+"] {
        assert_eq!(
            socks_target("h", bad).unwrap_err(),
            Failure::Connection,
            "port {:?}",
            String::from_utf8_lossy(bad)
        );
    }

    // The one-byte length field: 255 bytes fit, 256 are Go's "FQDN too long".
    assert_eq!(
        socks_target(&"a".repeat(255), b"80").unwrap().address.len(),
        255
    );
    assert_eq!(
        socks_target(&"a".repeat(256), b"80").unwrap_err(),
        Failure::Connection
    );
}

/// `canonicalAddr` of the origin split for the two proxy protocols: the
/// SOCKS target needs the host alone and the literal port (leading zeros
/// kept), while `CONNECT` needs them joined. Both share one spelling, so a
/// SOCKS request can never name a host the `CONNECT` would not.
#[test]
fn canonical_host_port_matches_the_connect_authority() {
    for (raw, host, port) in [
        ("http://h/x", "h", &b"80"[..]),
        ("https://h/x", "h", b"443"),
        ("https://LOCALHOST:080/x", "LOCALHOST", b"080"),
        ("https://bücher.test:8443/x", "xn--bcher-kva.test", b"8443"),
        ("https://[::1]:8443/x", "::1", b"8443"),
        ("http://127.1:9/x", "127.1", b"9"),
    ] {
        let url = url(raw);
        let (got_host, got_port) = canonical_host_port(&url).expect("host and port");
        assert_eq!(
            (got_host.as_str(), got_port.as_slice()),
            (host, port),
            "{raw}"
        );
        let authority = canonical_authority(&url).expect("authority");
        let joined = if host.contains(':') {
            format!("[{host}]:{}", String::from_utf8_lossy(port))
        } else {
            format!("{host}:{}", String::from_utf8_lossy(port))
        };
        assert_eq!(
            String::from_utf8(authority).expect("an ASCII authority"),
            joined,
            "{raw}"
        );
    }
}

/// The SOCKS greeting, optional RFC 1929 exchange and `CONNECT` command, byte
/// for byte, against a scripted server: the same bytes Go's
/// `socksDialer.connect` writes for a `socks5://user:pass@proxy` URL.
#[test]
fn socks_handshake_bytes_match_go() {
    // Spawns a child process (Go oracle, helper or ffmpeg): one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let recorder = seen.clone();
    std::thread::spawn(move || {
        let Some(mut conn) = accept_own(&listener) else {
            return;
        };
        let mut hello = [0u8; 2];
        if conn.read_exact(&mut hello).is_err() {
            return;
        }
        let mut methods = vec![0u8; hello[1] as usize];
        if conn.read_exact(&mut methods).is_err() {
            return;
        }
        recorder.lock().unwrap().extend_from_slice(&hello);
        recorder.lock().unwrap().extend_from_slice(&methods);
        let _ = conn.write_all(&[5, 2]);
        let mut head = [0u8; 2];
        if conn.read_exact(&mut head).is_err() {
            return;
        }
        let mut user = vec![0u8; head[1] as usize];
        if conn.read_exact(&mut user).is_err() {
            return;
        }
        let mut len = [0u8; 1];
        if conn.read_exact(&mut len).is_err() {
            return;
        }
        let mut pass = vec![0u8; len[0] as usize];
        if conn.read_exact(&mut pass).is_err() {
            return;
        }
        recorder
            .lock()
            .unwrap()
            .extend_from_slice(&[head[0], head[1]]);
        recorder.lock().unwrap().extend_from_slice(&user);
        recorder.lock().unwrap().push(len[0]);
        recorder.lock().unwrap().extend_from_slice(&pass);
        let _ = conn.write_all(&[1, 0]);
        let mut request = [0u8; 4];
        if conn.read_exact(&mut request).is_err() {
            return;
        }
        recorder.lock().unwrap().extend_from_slice(&request);
        let mut len = [0u8; 1];
        if conn.read_exact(&mut len).is_err() {
            return;
        }
        let mut host = vec![0u8; len[0] as usize];
        if conn.read_exact(&mut host).is_err() {
            return;
        }
        let mut port = [0u8; 2];
        if conn.read_exact(&mut port).is_err() {
            return;
        }
        recorder.lock().unwrap().push(len[0]);
        recorder.lock().unwrap().extend_from_slice(&host);
        recorder.lock().unwrap().extend_from_slice(&port);
        let _ = conn.write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 0, 0]);
    });

    let target = socks_target("example.test", b"443").expect("a name");
    let auth = SocksAuth {
        username: b"user".to_vec(),
        password: b"pass".to_vec(),
    };
    let result = super::super::block_on(async {
        let mut stream = tokio::net::TcpStream::connect(addr)
            .await
            .expect("scripted server");
        socks5_connect(
            &mut stream,
            &target,
            Some(&auth),
            Some(Instant::now() + Duration::from_secs(5)),
        )
        .await
    });
    assert_eq!(result, Ok(()), "the scripted handshake failed");
    assert_eq!(
        *seen.lock().unwrap(),
        b"\x05\x02\x00\x02\
          \x01\x04user\x04pass\
          \x05\x01\x00\x03\x0cexample.test\x01\xbb",
        "handshake bytes"
    );
}

/// A proxy identity rustls cannot represent fails before the proxy is dialled,
/// in Go's `proxyconnect` class (a connection error), never as a plain
/// transport failure and never as a direct connection.
#[test]
fn proxy_identity_failures_are_connect_errors() {
    let url = url("http://origin.test/x");
    let route = Route::Proxy(ProxyAddr::https("::1%lo0".to_string(), 443, None));
    let failure = dial_failure(super::super::block_on(send_routed(
        &url,
        &head_of(&url),
        &route,
        None,
        no_tls(),
        None,
    )));
    assert_eq!(failure, Failure::Connection);
}

#[test]
fn base64_matches_std() {
    for (plain, want) in [
        (&b""[..], ""),
        (b"f", "Zg=="),
        (b"fo", "Zm8="),
        (b"foo", "Zm9v"),
        (b"foob", "Zm9vYg=="),
        (b"fooba", "Zm9vYmE="),
        (b"foobar", "Zm9vYmFy"),
        (b"user:pass", "dXNlcjpwYXNz"),
    ] {
        assert_eq!(base64(plain), want, "{:?}", String::from_utf8_lossy(plain));
    }
}

fn headers(pairs: &[(&str, &[u8])]) -> Vec<(Vec<u8>, Vec<u8>)> {
    pairs
        .iter()
        .map(|(name, value)| (name.as_bytes().to_vec(), value.to_vec()))
        .collect()
}

fn plan(status: u16, http11: bool, pairs: &[(&str, &[u8])]) -> Result<Body, Failure> {
    body_plan(status, http11, &headers(pairs))
}

fn is_none(body: &Body) -> bool {
    matches!(body, Body::None)
}

fn length(body: &Body) -> Option<u64> {
    match body {
        Body::Length(n) => Some(*n),
        _ => None,
    }
}

/// `net/http/transfer.go`'s response framing.
#[test]
fn body_plan_matches_go_transfer_rules() {
    // Chunked overrides Content-Length.
    assert!(matches!(
        plan(
            200,
            true,
            &[
                ("content-length", b"100"),
                ("transfer-encoding", b"chunked")
            ]
        ),
        Ok(Body::Chunked(_))
    ));
    // Transfer-Encoding must be a single `chunked`; no OWS trimming.
    assert_eq!(
        plan(200, true, &[("transfer-encoding", b"gzip")]).unwrap_err(),
        Failure::Other
    );
    assert_eq!(
        plan(200, true, &[("transfer-encoding", b"chunked ")]).unwrap_err(),
        Failure::Other
    );
    assert_eq!(
        plan(
            200,
            true,
            &[
                ("transfer-encoding", b"chunked"),
                ("transfer-encoding", b"chunked")
            ]
        )
        .unwrap_err(),
        Failure::Other
    );
    // HTTP/1.0 ignores Transfer-Encoding (Issue 12785) and falls back to CL.
    assert_eq!(
        length(
            &plan(
                200,
                false,
                &[("content-length", b"7"), ("transfer-encoding", b"chunked")]
            )
            .unwrap()
        ),
        Some(7)
    );
    // Duplicate Content-Length: identical (after OWS) is accepted, differing
    // is a framing error.
    assert_eq!(
        length(
            &plan(
                200,
                true,
                &[("content-length", b" 7\t"), ("content-length", b"7")]
            )
            .unwrap()
        ),
        Some(7)
    );
    assert_eq!(
        plan(
            200,
            true,
            &[("content-length", b"7"), ("content-length", b"8")]
        )
        .unwrap_err(),
        Failure::Other
    );
    // CL is parsed even on a bodyless status, as fixLength does first.
    assert!(is_none(
        &plan(204, true, &[("content-length", b"0")]).unwrap()
    ));
    assert!(is_none(&plan(304, true, &[]).unwrap()));
    assert_eq!(
        plan(204, true, &[("content-length", b"nope")]).unwrap_err(),
        Failure::Other
    );
    // parseTransferEncoding runs before fixLength: a bad coding is an error
    // even on a status that has no body.
    assert_eq!(
        plan(
            204,
            true,
            &[("transfer-encoding", b"gzip"), ("content-length", b"0")]
        )
        .unwrap_err(),
        Failure::Other
    );
    // Digits only, no sign, bounded to 63 bits.
    for bad in [&b""[..], b"+7", b"-7", b"0x7", b"7 7"] {
        assert_eq!(
            plan(200, true, &[("content-length", bad)]).unwrap_err(),
            Failure::Other,
            "content-length {:?}",
            String::from_utf8_lossy(bad)
        );
    }
    assert_eq!(
        plan(200, true, &[("content-length", b"9223372036854775808")]).unwrap_err(),
        Failure::Other
    );
    // No CL and no chunked on a body-permitting status is close-delimited.
    assert!(matches!(plan(206, true, &[]), Ok(Body::Eof)));
    // A zero Content-Length is a length body, not an EOF body.
    assert_eq!(
        length(&plan(200, true, &[("content-length", b"0")]).unwrap()),
        Some(0)
    );
}

/// `readChunkLine` + `removeChunkExtension` + `parseHexUint`.
#[test]
fn chunk_size_grammar_matches_go() {
    for (line, want) in [
        (&b"0"[..], 0u64),
        (b"a", 10),
        (b"A", 10),
        (b"00ff", 255),
        (b"0;token=val", 0),
        (b"12  ", 0x12),
        (b"ffffffffffffffff", u64::MAX),
    ] {
        assert_eq!(
            parse_chunk_size(line)
                .unwrap_or_else(|e| panic!("{:?}: {e}", String::from_utf8_lossy(line))),
            want,
            "{:?}",
            String::from_utf8_lossy(line)
        );
    }
    // Go trims trailing OWS, then cuts the extension: whitespace before the
    // `;` or before the digits is an invalid byte, not padding. A blank or
    // whitespace-only line, and one left empty by the extension cut, is Go
    // 1.26's "empty hex number for chunk length" (`parseHexUint`), never the
    // final chunk: only the digit `0` terminates a body.
    for bad in [
        &b""[..],
        b" ",
        b" \t",
        b";ext",
        b"zz",
        b"1g",
        b"10000000000000000",
        b"1f ;ext",
        b"  12",
    ] {
        assert!(
            parse_chunk_size(bad).is_err(),
            "{:?}",
            String::from_utf8_lossy(bad)
        );
    }
    // The final chunk is exactly `0`, with optional OWS or an extension.
    for good in [&b"0"[..], b"0  ", b"0;ext=1"] {
        assert_eq!(parse_chunk_size(good).unwrap(), 0);
    }
}

/// `HeaderName::as_str()` is lower-case; Go writes canonical names. The raw
/// writer must restore `Range:`/`If-Match:` (and sort by the canonical name).
#[test]
fn header_names_are_canonicalized_like_go() {
    let head = text(
        "http://127.1:9/x",
        &[extra("range", b"bytes=0-7"), extra("if-match", b"\"v1\"")],
    );
    assert!(
        head.contains("\r\nIf-Match: \"v1\"\r\nRange: bytes=0-7\r\n"),
        "{head:?}"
    );
    for (raw, want) in [
        ("x-my-header", "X-My-Header"),
        ("RANGE", "Range"),
        ("range", "Range"),
        ("authorization", "Authorization"),
    ] {
        assert_eq!(canonical_header_name(raw), want);
    }
}

// ---------------------------------------------------------------------------
// Dial: Go's canonical host, resolver order and the shared deadline
// ---------------------------------------------------------------------------

/// Go 1.26.2's `canonicalAddr`, measured with a custom `DialContext`: a
/// unicode name is IDNA-mapped to its A-label, ASCII is untouched (case
/// included), a zone is kept, and the scheme's default port is added.
#[test]
fn dial_host_matches_go_canonical_addr() {
    for (raw, want_host, want_port) in [
        ("http://bücher.test:8080/x", "xn--bcher-kva.test", 8080),
        ("http://faß.de:8080/x", "xn--fa-hia.de", 8080),
        ("http://LOCALHOST:8080/x", "LOCALHOST", 8080),
        ("http://127.1:9/x", "127.1", 9),
        ("http://example.test/x", "example.test", 80),
        ("http://[::1%25lo0]:9/x", "::1%lo0", 9),
    ] {
        let (host, port) = dial_host_port(&url(raw)).unwrap_or_else(|e| panic!("{raw}: {e:?}"));
        assert_eq!(host, want_host, "dial host for {raw}");
        assert_eq!(port, want_port, "dial port for {raw}");
    }
    // A non-UTF-8 host is a connection failure here, like Go's failed lookup;
    // it is never lossily converted into a name that could resolve.
    let bad = gourl::parse(b"http://%FF.test:9/x").expect("Go's url.Parse accepts %FF in a host");
    assert_eq!(dial_host_port(&bad).unwrap_err(), Failure::Connection);
}

/// Accept the next connection this test process opened.
///
/// The listener is a loopback port, so another process on the machine can dial
/// it (a local tool probing newly opened localhost ports sends `GET /`). Only a
/// connection from one of this process's own sockets is the client under test:
/// a foreign one is dropped and the wait continues, so a probe can never take
/// the place of the request a test scripts here.
fn accept_own(listener: &TcpListener) -> Option<std::net::TcpStream> {
    loop {
        let (conn, peer) = listener.accept().ok()?;
        if crate::test_support::peer_is_own(&peer) {
            return Some(conn);
        }
    }
}

fn serve_once(listener: TcpListener, response: Vec<u8>) {
    std::thread::spawn(move || {
        if let Some(mut conn) = accept_own(&listener) {
            let mut buf = [0u8; 4096];
            let _ = conn.read(&mut buf);
            let _ = conn.write_all(&response);
            let _ = conn.flush();
            let _ = conn.shutdown(std::net::Shutdown::Write);
        }
    });
}

fn head_of(url: &GoUrl) -> Vec<u8> {
    request_head(url, &[]).expect("request head")
}

/// The dial tests below only speak plain HTTP, which never consults a TLS
/// configuration; `None` would be a hard failure for an `https` URL.
fn no_tls() -> Option<Arc<ClientConfig>> {
    None
}

fn dial_failure(result: Result<Response, Failure>) -> Failure {
    match result {
        Ok(_) => panic!("the dial unexpectedly succeeded"),
        Err(failure) => failure,
    }
}

/// Go's `dialSerial` walks the resolver's list in order: a refused first
/// address does not skip the second, and the later one still answers.
#[test]
fn dial_tries_resolver_addresses_in_order() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let open_addr = listener.local_addr().unwrap();
    serve_once(
        listener,
        b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-7/100\r\nContent-Length: 8\r\n\r\n01234567".to_vec(),
    );
    let refused_addr = {
        let bound = TcpListener::bind("127.0.0.1:0").unwrap();
        bound.local_addr().unwrap()
    };

    let attempts = Arc::new(Mutex::new(Vec::new()));
    let recorder = attempts.clone();
    let dialer = Dialer::for_test(
        move |_, _| Ok(vec![refused_addr, open_addr]),
        move |addr| {
            recorder.lock().unwrap().push(addr);
            Box::pin(TcpStream::connect(addr))
        },
        Duration::from_secs(30),
    );
    let _guard = TestDialer::install("raw-dial-order.test", dialer);

    let url = url("http://raw-dial-order.test:8080/x");
    let response =
        super::super::block_on(send(&url, &head_of(&url), None, no_tls(), None)).expect("response");
    assert_eq!(response.status(), 206);
    assert_eq!(
        *attempts.lock().unwrap(),
        vec![refused_addr, open_addr],
        "addresses were not tried in resolver order"
    );
}

/// `getaddrinfo` is inside Go's dial deadline: a resolver that outlives it must
/// not hold the caller past the deadline.
#[test]
fn dial_deadline_bounds_resolution() {
    let dialer = Dialer::for_test(
        |_, _| {
            // The resolver outlives the dial deadline by a lot: if resolution
            // were outside it, this test would take five seconds, not 60 ms.
            std::thread::sleep(Duration::from_secs(5));
            Ok(Vec::new())
        },
        |_| {
            Box::pin(async {
                Err(io::Error::new(
                    io::ErrorKind::ConnectionRefused,
                    "connect was not reached",
                ))
            })
        },
        Duration::from_millis(60),
    );
    let _guard = TestDialer::install("raw-dial-resolution.test", dialer);

    let url = url("http://raw-dial-resolution.test:8080/x");
    let started = Instant::now();
    let failure = dial_failure(super::super::block_on(send(
        &url,
        &head_of(&url),
        None,
        no_tls(),
        None,
    )));
    assert_eq!(failure, Failure::Timeout);
    let bound = crate::test_support::prompt_bound(Duration::from_millis(60));
    assert!(
        started.elapsed() < bound,
        "resolution ran {:?}, past the dial deadline and past {bound:?}",
        started.elapsed()
    );
}

/// One deadline covers every address attempt. A first address that hangs ends
/// the dial at the shared deadline instead of buying the second address a fresh
/// timeout.
#[test]
fn dial_shares_one_deadline_across_addresses() {
    let first: SocketAddr = "127.0.0.1:1".parse().unwrap();
    let second: SocketAddr = "127.0.0.1:2".parse().unwrap();
    let attempts = Arc::new(Mutex::new(Vec::new()));
    let recorder = attempts.clone();
    let dialer = Dialer::for_test(
        move |_, _| Ok(vec![first, second]),
        move |addr| {
            recorder.lock().unwrap().push(addr);
            Box::pin(async {
                tokio::time::sleep(Duration::from_secs(5)).await;
                Err(io::Error::new(io::ErrorKind::ConnectionRefused, "no"))
            })
        },
        Duration::from_millis(100),
    );
    let _guard = TestDialer::install("raw-dial-shared.test", dialer);

    let url = url("http://raw-dial-shared.test:8080/x");
    let started = Instant::now();
    let failure = dial_failure(super::super::block_on(send(
        &url,
        &head_of(&url),
        None,
        no_tls(),
        None,
    )));
    assert_eq!(failure, Failure::Timeout);
    assert_eq!(
        *attempts.lock().unwrap(),
        vec![first],
        "the second address was tried after the shared deadline"
    );
    let bound = crate::test_support::prompt_bound(Duration::from_millis(100));
    assert!(
        started.elapsed() < bound,
        "dial ran {:?}, past {bound:?}",
        started.elapsed()
    );
}

/// `http.Client.Timeout` is an earlier request deadline, so it caps the dial
/// even when the transport's own timeout is longer.
#[test]
fn client_deadline_caps_the_dial() {
    let addr: SocketAddr = "127.0.0.1:1".parse().unwrap();
    let dialer = Dialer::for_test(
        move |_, _| Ok(vec![addr]),
        |_| {
            Box::pin(async {
                tokio::time::sleep(Duration::from_secs(5)).await;
                Err(io::Error::new(io::ErrorKind::ConnectionRefused, "no"))
            })
        },
        Duration::from_secs(30),
    );
    let _guard = TestDialer::install("raw-dial-client-deadline.test", dialer);

    let url = url("http://raw-dial-client-deadline.test:8080/x");
    let deadline = Some(Instant::now() + Duration::from_millis(80));
    let started = Instant::now();
    let failure = dial_failure(super::super::block_on(send(
        &url,
        &head_of(&url),
        deadline,
        no_tls(),
        None,
    )));
    assert_eq!(failure, Failure::Timeout);
    let bound = crate::test_support::prompt_bound(Duration::from_millis(80));
    assert!(
        started.elapsed() < bound,
        "dial ran {:?} past the client deadline and past {bound:?}",
        started.elapsed()
    );
}

/// Go's `partialDeadline`: divide the remaining budget among the addresses
/// left, floor the share at two seconds, and report no time left at zero.
#[test]
fn partial_deadline_divides_the_shared_budget_like_go() {
    let now = Instant::now();
    let deadline = now + Duration::from_secs(30);
    assert_eq!(
        partial_deadline(now, deadline, 3),
        Some(now + Duration::from_secs(10))
    );
    assert_eq!(partial_deadline(now, deadline, 1), Some(deadline));
    // Less than Go's two-second floor: the attempt gets all that remains.
    let short = now + Duration::from_millis(500);
    assert_eq!(partial_deadline(now, short, 4), Some(short));
    assert_eq!(partial_deadline(short, short, 1), None);
    assert_eq!(partial_deadline(now + Duration::from_secs(1), now, 1), None);
}

/// Go's `testHookProxyConnectTimeout(ctx, 1*time.Minute)`: one minute for the
/// whole `CONNECT` write-and-read, capped by an earlier request deadline. The
/// instant is taken once per exchange, before the write, so a slow write
/// consumes the same budget as the read that follows it.
#[test]
fn connect_deadline_is_go_proxy_connect_timeout() {
    let now = Instant::now();
    assert_eq!(connect_deadline(now, None), now + Duration::from_secs(60));
    let sooner = now + Duration::from_secs(5);
    assert_eq!(connect_deadline(now, Some(sooner)), sooner);
    let later = now + Duration::from_secs(600);
    assert_eq!(
        connect_deadline(now, Some(later)),
        now + Duration::from_secs(60)
    );
    // Relative to the CONNECT start, not to the request start.
    let connect_start = now + Duration::from_secs(7);
    assert_eq!(
        connect_deadline(connect_start, None),
        connect_start + Duration::from_secs(60)
    );
}

/// Go's `Transport.TLSHandshakeTimeout` is 10 s, and an earlier request
/// deadline wins. Both bounds produce the same error class (`net.Error` with
/// `Timeout() == true`), so only the instant matters here.
#[test]
fn tls_handshake_deadline_matches_go() {
    let now = Instant::now();
    assert_eq!(
        handshake_deadline(now, None, TLS_HANDSHAKE_TIMEOUT),
        now + TLS_HANDSHAKE_TIMEOUT
    );
    let sooner = now + Duration::from_millis(250);
    assert_eq!(
        handshake_deadline(now, Some(sooner), TLS_HANDSHAKE_TIMEOUT),
        sooner
    );
    let later = now + Duration::from_secs(30);
    assert_eq!(
        handshake_deadline(now, Some(later), TLS_HANDSHAKE_TIMEOUT),
        now + TLS_HANDSHAKE_TIMEOUT
    );
    // Exactly at the transport timeout, the request deadline is the one that
    // fires (both are ready at once; the caller deadline is the earlier or
    // equal bound).
    let equal = now + TLS_HANDSHAKE_TIMEOUT;
    assert_eq!(
        handshake_deadline(now, Some(equal), TLS_HANDSHAKE_TIMEOUT),
        equal
    );
    // The test seam shortens the transport bound without touching the
    // request-deadline rule.
    let seam = Duration::from_millis(50);
    assert_eq!(handshake_deadline(now, None, seam), now + seam);
    assert_eq!(
        handshake_deadline(
            now,
            Some(now + Duration::from_secs(30)),
            Duration::from_secs(9)
        ),
        now + Duration::from_secs(9)
    );
}

/// Go's `transportError` gives a `net.Error` timeout the deadline class; a
/// certificate/hostname/alert failure is not a `*net.OpError` and stays the
/// plain transport failure, while a real socket error keeps the connection
/// class. The end-to-end certificate cases are compared with the Go oracle in
/// `proxy_tests.rs`; this pins the mapping itself.
#[test]
fn tls_failure_classes_match_go() {
    for kind in [
        io::ErrorKind::ConnectionReset,
        io::ErrorKind::ConnectionAborted,
        io::ErrorKind::BrokenPipe,
        io::ErrorKind::NotConnected,
    ] {
        assert_eq!(
            tls_failure(&io::Error::new(kind, "socket")),
            Failure::Connection
        );
    }
    for kind in [
        io::ErrorKind::InvalidData,
        io::ErrorKind::UnexpectedEof,
        io::ErrorKind::WouldBlock,
        io::ErrorKind::Other,
    ] {
        assert_eq!(tls_failure(&io::Error::new(kind, "tls")), Failure::Other);
    }
}

/// The production configuration is built once and cached. It uses the
/// platform verifier, so a machine with no usable platform roots yields
/// `None` and every `https` request fails closed rather than trusting
/// something else.
#[test]
fn native_client_config_is_built_once_from_the_platform_verifier() {
    let first = native_client_config();
    let second = native_client_config();
    match (first, second) {
        (Ok(a), Ok(b)) => assert!(Arc::ptr_eq(&a, &b), "the verifier was rebuilt"),
        (Err(_), Err(_)) => {}
        _ => panic!("the platform verifier result changed between calls"),
    }
}

/// A TLS close between records and one cut inside a record reach the reader as
/// the same `UnexpectedEof`; only the on-wire record framing tells them apart.
#[test]
fn tls_record_tracker_marks_only_record_boundaries() {
    let mut t = RecordTracking::default();
    assert!(t.at_boundary());
    // A complete record: type 0x17, version 0x0303, length 3, three bytes.
    t.track(&[0x17, 0x03, 0x03, 0x00, 0x03, 1, 2, 3]);
    assert!(!t.malformed);
    assert!(t.at_boundary(), "a complete record is not a boundary");
    // A second record cut after two header bytes.
    t.track(&[0x17, 0x03]);
    assert!(!t.malformed);
    assert!(!t.at_boundary());
    assert_eq!(t.header_len, 2, "the partial header was not recorded");
    // A header split across reads is tracked the same way.
    t.track(&[0x03, 0x00, 0x02]);
    assert_eq!((t.header_len, t.remaining), (0, 2));
    assert!(!t.at_boundary());
    t.track(&[9, 9]);
    assert!(t.at_boundary());
    // A claimed length beyond any TLS record is never a clean boundary.
    t.track(&[0x17, 0x03, 0x03, 0xff, 0xff]);
    assert!(t.malformed);
    assert!(!t.at_boundary());
}

/// Go's `net.IP.Equal` equates `127.0.0.1` with `::ffff:127.0.0.1`; the
/// server name is normalized to the IPv4 form so an IPv4 IP SAN matches.
#[test]
fn server_name_normalizes_ipv4_mapped_ipv6() {
    use tokio_rustls::rustls::pki_types::IpAddr as TlsIpAddr;
    let mapped = server_name("::ffff:127.0.0.1").expect("a mapped literal");
    assert_eq!(
        mapped,
        ServerName::IpAddress(IpAddr::V4("127.0.0.1".parse().unwrap()).into())
    );
    assert!(matches!(
        server_name("::ffff:7f00:1").expect("a mapped literal"),
        ServerName::IpAddress(TlsIpAddr::V4(_))
    ));
    // A plain IPv6 literal is not normalized.
    assert!(matches!(
        server_name("::1").expect("an IPv6 literal"),
        ServerName::IpAddress(TlsIpAddr::V6(_))
    ));
}
