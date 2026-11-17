//! Go `net/url` semantics, pinned against values produced by Go 1.26.2.

use super::*;

fn parsed(raw: &str) -> GoUrl {
    parse(raw.as_bytes()).unwrap_or_else(|e| panic!("{raw:?}: {e:?}"))
}

fn resolved(base: &str, reference: &str) -> GoUrl {
    let base = parsed(base);
    let reference = parsed(reference);
    resolve_reference(&base, &reference).unwrap_or_else(|e| panic!("{reference:?}: {e:?}"))
}

fn string(u: &GoUrl) -> String {
    String::from_utf8(u.to_bytes()).expect("String() is UTF-8 for these inputs")
}

#[test]
fn parse_matches_go_string_and_request_target() {
    for (raw, want_string, want_target) in [
        (
            "/a!b'()*c,d;e=f&g+h$i:j@k",
            "/a!b'()*c,d;e=f&g+h$i:j@k",
            "/a!b'()*c,d;e=f&g+h$i:j@k",
        ),
        ("/a b", "/a%20b", "/a%20b"),
        ("/a\\b", "/a%5Cb", "/a%5Cb"),
        ("/%2e%2e/b", "/%2e%2e/b", "/%2e%2e/b"),
        ("/a?x= ", "/a?x= ", "/a?x= "),
        ("/p?", "/p?", "/p?"),
        ("#frag ment", "#frag%20ment", "/"),
        ("", "", "/"),
        // WHATWG rewrites these; Go keeps them as written.
        ("http://h/a/../b", "http://h/a/../b", "/a/../b"),
        (
            "http://[::FFFF:127.0.0.1]:9/a",
            "http://[::FFFF:127.0.0.1]:9/a",
            "/a",
        ),
        ("http://h/a#frag ment", "http://h/a#frag%20ment", "/a"),
    ] {
        let u = parsed(raw);
        assert_eq!(string(&u), want_string, "String for {raw:?}");
        assert_eq!(
            String::from_utf8(u.request_target()).expect("target"),
            want_target,
            "RequestURI for {raw:?}"
        );
    }
}

#[test]
fn resolve_reference_matches_go() {
    let base = "http://127.0.0.1:9/movie.mp4?x=1";
    for (reference, want) in [
        // A backslash is a path byte, never an authority separator.
        ("/\\127.0.0.1:99/p", "http://127.0.0.1:9/%5C127.0.0.1:99/p"),
        // A real network-path reference does change the host.
        ("//127.0.0.1:99/p", "http://127.0.0.1:99/p"),
        // Go resolves dot segments in the *escaped* path; %2e is not a dot.
        ("/%2e%2e/b", "http://127.0.0.1:9/%2e%2e/b"),
        ("/../x", "http://127.0.0.1:9/x"),
        ("", "http://127.0.0.1:9/movie.mp4?x=1"),
        ("?q=2", "http://127.0.0.1:9/movie.mp4?q=2"),
        ("#f", "http://127.0.0.1:9/movie.mp4?x=1#f"),
        ("/p?", "http://127.0.0.1:9/p?"),
        ("http:foo", "http:foo"),
        ("a:b", "a:b"),
    ] {
        assert_eq!(string(&resolved(base, reference)), want, "{reference:?}");
    }
}

#[test]
fn resolve_reference_corner_cases_match_go() {
    let base = "http://127.0.0.1:9/a/b?x=1#frag";
    for (reference, want_string, want_target) in [
        ("/a/./b/../c", "http://127.0.0.1:9/a/c", "/a/c"),
        ("a/b", "http://127.0.0.1:9/a/a/b", "/a/a/b"),
        ("../../../g", "http://127.0.0.1:9/g", "/g"),
        ("./", "http://127.0.0.1:9/a/", "/a/"),
        ("..", "http://127.0.0.1:9/", "/"),
        (".", "http://127.0.0.1:9/a/", "/a/"),
        ("?q", "http://127.0.0.1:9/a/b?q", "/a/b?q"),
        ("#f", "http://127.0.0.1:9/a/b?x=1#f", "/a/b?x=1"),
        ("?#", "http://127.0.0.1:9/a/b?", "/a/b?"),
        ("//EXAMPLE.com:080/p", "http://EXAMPLE.com:080/p", "/p"),
        // Raw path spelling is preserved when it is a valid encoding.
        ("/a%2fb", "http://127.0.0.1:9/a%2fb", "/a%2fb"),
        ("/a%2Fb", "http://127.0.0.1:9/a%2Fb", "/a%2Fb"),
        ("/a%2e/b", "http://127.0.0.1:9/a%2e/b", "/a%2e/b"),
        ("/a%2e%2e/b", "http://127.0.0.1:9/a%2e%2e/b", "/a%2e%2e/b"),
        ("/a%2E./b", "http://127.0.0.1:9/a%2E./b", "/a%2E./b"),
        ("http://h", "http://h", "/"),
        ("http://h?", "http://h?", "/?"),
        ("http://h/#", "http://h/", "/"),
        ("https:g", "https:g", "g"),
        ("HTTP://H/A", "http://H/A", "/A"),
        ("/a b?c d", "http://127.0.0.1:9/a%20b?c d", "/a%20b?c d"),
        ("//h/%2e%2e/x", "http://h/%2e%2e/x", "/%2e%2e/x"),
        ("/%41", "http://127.0.0.1:9/%41", "/%41"),
        ("/%7e", "http://127.0.0.1:9/%7e", "/%7e"),
        ("/%41/", "http://127.0.0.1:9/%41/", "/%41/"),
        ("/~a", "http://127.0.0.1:9/~a", "/~a"),
        (
            "/a;b,c=d&e+f$g",
            "http://127.0.0.1:9/a;b,c=d&e+f$g",
            "/a;b,c=d&e+f$g",
        ),
        ("/a:b@c", "http://127.0.0.1:9/a:b@c", "/a:b@c"),
        ("/?a=%zz", "http://127.0.0.1:9/?a=%zz", "/?a=%zz"),
        ("//user:pass@h/p", "http://user:pass@h/p", "/p"),
        ("//@h/p", "http://@h/p", "/p"),
        ("//:80/p", "http://:80/p", "/p"),
        ("/café", "http://127.0.0.1:9/caf%C3%A9", "/caf%C3%A9"),
        ("/caf%C3%A9", "http://127.0.0.1:9/caf%C3%A9", "/caf%C3%A9"),
        ("/\\h/p", "http://127.0.0.1:9/%5Ch/p", "/%5Ch/p"),
        ("\\h/p", "http://127.0.0.1:9/a/%5Ch/p", "/a/%5Ch/p"),
        ("/a?", "http://127.0.0.1:9/a?", "/a?"),
        ("/a??b", "http://127.0.0.1:9/a??b", "/a??b"),
        // `..` resolves against the escaped path, so it eats the %2f segment.
        ("/%2f/../x", "http://127.0.0.1:9/x", "/x"),
    ] {
        let u = resolved(base, reference);
        assert_eq!(string(&u), want_string, "String for {reference:?}");
        assert_eq!(
            String::from_utf8(u.request_target()).expect("target"),
            want_target,
            "RequestURI for {reference:?}"
        );
    }

    // A backslash is illegal in a host, as in Go.
    assert!(parse(b"//h\\p").is_err());
}

#[test]
fn parse_host_and_port_fields_match_go() {
    // (raw, String, Host, Hostname, Port, RequestURI); ERR means parse fails.
    for (raw, want) in [
        (
            "http://h:080/a",
            ("http://h:080/a", "h:080", "h", "080", "/a"),
        ),
        ("http://H:80/a", ("http://H:80/a", "H:80", "H", "80", "/a")),
        (
            "http://[::1]:9/a",
            ("http://[::1]:9/a", "[::1]:9", "::1", "9", "/a"),
        ),
        (
            "http://[fe80::1%25en0]:9/a",
            (
                "http://[fe80::1%25en0]:9/a",
                "[fe80::1%en0]:9",
                "fe80::1%en0",
                "9",
                "/a",
            ),
        ),
        (
            "http://user:pa%40ss@h/p",
            ("http://user:pa%40ss@h/p", "h", "h", "", "/p"),
        ),
        ("http://@h/p", ("http://@h/p", "h", "h", "", "/p")),
        ("http://:@h/p", ("http://:@h/p", "h", "h", "", "/p")),
        // Only http/https enforce one colon; other schemes keep last-colon.
        (
            "foo://a:b:80/x",
            ("foo://a:b:80/x", "a:b:80", "a:b", "80", "/x"),
        ),
        ("http://h:/a", ("http://h:/a", "h:", "h", "", "/a")),
        (
            "http://h:99999/a",
            ("http://h:99999/a", "h:99999", "h", "99999", "/a"),
        ),
        (
            "http://h/a%2fb?x=%2f#z%2f",
            ("http://h/a%2fb?x=%2f#z%2f", "h", "h", "", "/a%2fb?x=%2f"),
        ),
        ("http://h/a b", ("http://h/a%20b", "h", "h", "", "/a%20b")),
        ("http://h//x", ("http://h//x", "h", "h", "", "//x")),
        ("http://h///x", ("http://h///x", "h", "h", "", "///x")),
        ("http:", ("http:", "", "", "", "/")),
        ("http:/x", ("http:/x", "", "", "", "/x")),
        ("http:x", ("http:x", "", "", "", "x")),
        ("//h/p", ("//h/p", "h", "h", "", "/p")),
        ("///h/p", ("///h/p", "", "", "", "///h/p")),
        ("h/p", ("h/p", "", "", "", "h/p")),
        (
            "http://h/!$&'()*+,;=:@[]",
            ("http://h/!$&'()*+,;=:@[]", "h", "h", "", "/!$&'()*+,;=:@[]"),
        ),
        ("http://h/a?", ("http://h/a?", "h", "h", "", "/a?")),
        ("http://h/a#", ("http://h/a", "h", "h", "", "/a")),
    ] {
        let u = parsed(raw);
        let (want_string, want_host, want_hostname, want_port, want_target) = want;
        assert_eq!(string(&u), want_string, "String for {raw:?}");
        assert_eq!(
            String::from_utf8_lossy(u.host_bytes()),
            want_host,
            "Host for {raw:?}"
        );
        assert_eq!(
            String::from_utf8_lossy(u.hostname()),
            want_hostname,
            "Hostname for {raw:?}"
        );
        assert_eq!(
            String::from_utf8_lossy(u.port_bytes()),
            want_port,
            "Port for {raw:?}"
        );
        assert_eq!(
            String::from_utf8_lossy(&u.request_target()),
            want_target,
            "RequestURI for {raw:?}"
        );
    }

    for raw in [
        "http://h:80:90/a",
        "foo://a:b:c/x",
        "http://%31%32%37.0.0.1/a",
        "http://127.0.0.1%2f/a",
        ":foo",
        "http://h/%",
        "http://h/%4",
        "http://h/%zz",
    ] {
        assert!(parse(raw.as_bytes()).is_err(), "{raw:?} must be rejected");
    }
}

#[test]
fn request_url_refuses_whatwg_rewrites() {
    let base = parsed("http://127.0.0.1:9/movie.mp4?x=1");

    // Ordinary URLs convert exactly.
    for raw in [
        "http://127.0.0.1:9/a",
        "http://127.0.0.1:9",
        "http://example.com:8080/a%2Fb?q=%zz",
        "https://example.com/a",
    ] {
        let u = parsed(raw);
        request_url(&u).unwrap_or_else(|e| panic!("{raw:?} refused: {e:?}"));
    }

    // Numeric shorthand hosts would be dialed differently by the URL crate.
    for raw in [
        "http://127.1:9/a",
        "http://0x7f.0.0.1:9/a",
        "http://010.0.0.1:9/a",
    ] {
        assert!(
            request_url(&parsed(raw)).is_err(),
            "{raw:?} must not be sent through WHATWG"
        );
    }

    // What Go sends as %2e%2e the URL crate would collapse to /b.
    let next = resolve_reference(&base, &parsed("/a/%2e%2e/b")).unwrap();
    assert_eq!(string(&next), "http://127.0.0.1:9/a/%2e%2e/b");
    assert!(request_url(&next).is_err(), "encoded dot segments");

    // A non-ASCII host is percent-escaped by URL.String(), and the URL crate
    // decodes and IDNA-maps it to the same A-label Go's canonicalAddr dials.
    assert!(request_url(&parsed("http://bücher.example/a")).is_ok());

    // ...but an opaque URL and a non-UTF-8 query cannot be expressed.
    assert!(request_url(&parsed("http:foo")).is_err());
    assert!(request_url(&parse(b"http://h/a?x=\xff").unwrap()).is_err());
}

#[test]
fn non_utf8_path_is_percent_escaped() {
    let u = parse(b"/final\xff.mp4").unwrap();
    assert_eq!(string(&u), "/final%FF.mp4");
    assert_eq!(u.request_target(), b"/final%FF.mp4".to_vec());

    // Dates, quotes and brackets in a path follow Go's canonical escaping;
    // the raw spelling is kept when it is a valid encoding of the same path.
    assert_eq!(string(&parsed("/a%2fb")), "/a%2fb");
    assert_eq!(string(&parsed("/a%2Fb")), "/a%2Fb");
    assert_eq!(string(&parsed("/a'()*b")), "/a'()*b");
}

#[test]
fn pathless_url_has_no_trailing_slash() {
    let u = parsed("http://127.0.0.1:8080");
    assert_eq!(string(&u), "http://127.0.0.1:8080");
    assert_eq!(u.request_target(), b"/".to_vec());
}

#[test]
fn invalid_locations_match_go_parse_failures() {
    for raw in [
        b"/\tfinal.mp4".as_slice(),
        b"/final%zz.mp4".as_slice(),
        b"/final%2.mp4".as_slice(),
        b"http://h:port/a".as_slice(),
        b"http://[::1/a".as_slice(),
        b"http://[127.0.0.1]/a".as_slice(),
        b"http://h/a b\r".as_slice(),
        b"http://h:80:90/a".as_slice(),
        b"/%zz#frag".as_slice(),
        b"/#%zz".as_slice(),
    ] {
        assert!(parse(raw).is_err(), "{raw:?} must be rejected");
    }
}
