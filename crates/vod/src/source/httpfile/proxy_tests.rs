//! Proxy resolution and transport tests.
//!
//! Go reads the proxy environment once per process (`http.envProxyOnce`), so
//! every test that depends on the environment runs in a **subprocess**: the
//! parent hosts the origin and proxy servers and spawns both a Go child (the
//! oracle, built from stdlib only) and a Rust child (this test binary, filtered
//! to [`proxy_child_runner`]). Nothing here mutates the test process's
//! environment, so these tests cannot race each other or the rest of the suite.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{IpAddr, TcpListener, TcpStream, ToSocketAddrs, UdpSocket};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use std::time::Instant;

use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::{ServerConfig, ServerConnection, StreamOwned};

use bytes::Bytes;
use http_body_util::Full;
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::{TokioExecutor, TokioIo};

#[path = "tls_testdata.rs"]
mod tls_testdata;

use super::{ip_equal, parse_cidr, parse_prefix, GoIp, ProxyChoice, ProxyConfig};
use crate::context::Context;
use crate::source::httpfile::testpeers::{self, Client, Log, Markers};
use crate::source::httpfile::{open, with_window, HttpClient};

/// Whether this process owns the socket the connection came from: true for an
/// in-process client, false for a child process or any other local program.
fn own_peer(conn: &TcpStream) -> bool {
    conn.peer_addr()
        .map(|addr| testpeers::peer_is_own(&addr))
        .unwrap_or(false)
}

// ---------------------------------------------------------------------------
// Decision parity: our resolver against Go's net/http.ProxyFromEnvironment
// ---------------------------------------------------------------------------

struct EnvCase {
    name: &'static str,
    /// Every value is set in the child; anything not listed is removed.
    vars: &'static [(&'static str, &'static str)],
    url: &'static str,
    /// `nil`, `err`, or `url|SCHEME|HOST|PORT|USER|PASS`.
    want: &'static str,
}

const fn case(
    name: &'static str,
    vars: &'static [(&'static str, &'static str)],
    url: &'static str,
    want: &'static str,
) -> EnvCase {
    EnvCase {
        name,
        vars,
        url,
        want,
    }
}

const PROXY: &[(&str, &str)] = &[("HTTP_PROXY", "proxy.example:3128")];

/// Go's own table (`net/http/transport_test.go:3443`) plus the CIDR, port and
/// IPv6 rules from `httpproxy`'s matchers.
const CASES: &[EnvCase] = &[
    case("no_env", &[], "http://example.com/", "nil"),
    case(
        "host_port",
        &[("HTTP_PROXY", "127.0.0.1:8080")],
        "http://example.com/",
        "url|http|127.0.0.1|8080|-|-",
    ),
    case(
        "host_port_name",
        &[("HTTP_PROXY", "cache.corp.example.com:1234")],
        "http://example.com/",
        "url|http|cache.corp.example.com|1234|-|-",
    ),
    case(
        "host_no_port",
        &[("HTTP_PROXY", "cache.corp.example.com")],
        "http://example.com/",
        "url|http|cache.corp.example.com|80|-|-",
    ),
    case(
        "scheme_https",
        &[("HTTP_PROXY", "https://cache.corp.example.com")],
        "http://example.com/",
        "url|https|cache.corp.example.com|443|-|-",
    ),
    case(
        "explicit_http",
        &[("HTTP_PROXY", "http://127.0.0.1:8080")],
        "http://example.com/",
        "url|http|127.0.0.1|8080|-|-",
    ),
    case(
        "socks5_decision",
        &[("HTTP_PROXY", "socks5://127.0.0.1")],
        "http://example.com/",
        "url|socks5|127.0.0.1|1080|-|-",
    ),
    case(
        "insecure_uses_http_proxy",
        &[
            ("HTTP_PROXY", "http.proxy.tld"),
            ("HTTPS_PROXY", "secure.proxy.tld"),
        ],
        "http://insecure.tld/",
        "url|http|http.proxy.tld|80|-|-",
    ),
    case(
        "secure_uses_https_proxy",
        &[
            ("HTTP_PROXY", "http.proxy.tld"),
            ("HTTPS_PROXY", "secure.proxy.tld"),
        ],
        "https://secure.tld/",
        "url|http|secure.proxy.tld|80|-|-",
    ),
    case(
        "secure_scheme_kept",
        &[
            ("HTTP_PROXY", "http.proxy.tld"),
            ("HTTPS_PROXY", "https://secure.proxy.tld"),
        ],
        "https://secure.tld/",
        "url|https|secure.proxy.tld|443|-|-",
    ),
    // Go 1.26 does not fall back from HTTPS_PROXY to HTTP_PROXY.
    case(
        "https_no_fallback",
        &[("HTTP_PROXY", "http.proxy.tld")],
        "https://secure.tld/",
        "nil",
    ),
    // ...and an HTTP request never uses HTTPS_PROXY.
    case(
        "http_ignores_https_proxy",
        &[("HTTPS_PROXY", "secure.proxy.tld")],
        "http://insecure.tld/",
        "nil",
    ),
    case(
        "cgi_refuses_http_proxy",
        &[
            ("HTTP_PROXY", "http://10.1.2.3:8080"),
            ("REQUEST_METHOD", "POST"),
        ],
        "http://example.com/",
        "err",
    ),
    // The refusal is only for HTTP_PROXY and only for http requests.
    case(
        "cgi_allows_https_proxy",
        &[
            ("HTTP_PROXY", "http://10.1.2.3:8080"),
            ("HTTPS_PROXY", "http://10.2.3.4:8080"),
            ("REQUEST_METHOD", "POST"),
        ],
        "https://example.com/",
        "url|http|10.2.3.4|8080|-|-",
    ),
    case(
        "cgi_https_no_http_fallback",
        &[
            ("HTTP_PROXY", "http://10.1.2.3:8080"),
            ("REQUEST_METHOD", "POST"),
        ],
        "https://example.com/",
        "nil",
    ),
    case(
        "cgi_empty_request_method",
        &[("HTTP_PROXY", "10.1.2.3:8080"), ("REQUEST_METHOD", "")],
        "http://example.com/",
        "url|http|10.1.2.3|8080|-|-",
    ),
    // No proxy for any non-http scheme, even with a proxy configured.
    case("ftp_scheme_no_proxy", PROXY, "ftp://example.com/", "nil"),
    // localhost and loopback bypass, before NO_PROXY.
    case("loopback_v4", PROXY, "http://127.0.0.1:9000/", "nil"),
    case("loopback_v4_other", PROXY, "http://127.9.9.9/", "nil"),
    case("loopback_v6", PROXY, "http://[::1]:9000/", "nil"),
    case("localhost", PROXY, "http://localhost:9000/", "nil"),
    case(
        "loopback_wins_over_no_proxy_all",
        &[("HTTP_PROXY", "proxy.example:3128"), ("NO_PROXY", "*")],
        "http://127.0.0.1:9000/",
        "nil",
    ),
    // NO_PROXY domains.
    case(
        "no_proxy_exact",
        &[("HTTP_PROXY", "proxy"), ("NO_PROXY", "example.com")],
        "http://example.com/",
        "nil",
    ),
    case(
        "no_proxy_exact_miss",
        &[("HTTP_PROXY", "proxy"), ("NO_PROXY", "ample.com")],
        "http://example.com/",
        "url|http|proxy|80|-|-",
    ),
    case(
        "no_proxy_subdomain",
        &[("HTTP_PROXY", "proxy"), ("NO_PROXY", "example.com")],
        "http://foo.example.com/",
        "nil",
    ),
    case(
        "no_proxy_leading_dot_bare",
        &[("HTTP_PROXY", "proxy"), ("NO_PROXY", ".example.com")],
        "http://example.com/",
        "url|http|proxy|80|-|-",
    ),
    case(
        "no_proxy_leading_dot_sub",
        &[("HTTP_PROXY", "proxy"), ("NO_PROXY", ".example.com")],
        "http://x.example.com/",
        "nil",
    ),
    case(
        "no_proxy_wildcard_sub",
        &[("HTTP_PROXY", "proxy"), ("NO_PROXY", "*.example.com")],
        "http://x.example.com/",
        "nil",
    ),
    case(
        "no_proxy_wildcard_sub_bare",
        &[("HTTP_PROXY", "proxy"), ("NO_PROXY", "*.example.com")],
        "http://example.com/",
        "url|http|proxy|80|-|-",
    ),
    case(
        "no_proxy_port_match",
        &[("HTTP_PROXY", "proxy"), ("NO_PROXY", "example.com:8080")],
        "http://example.com:8080/",
        "nil",
    ),
    case(
        "no_proxy_port_miss",
        &[("HTTP_PROXY", "proxy"), ("NO_PROXY", "example.com:8080")],
        "http://example.com:8081/",
        "url|http|proxy|80|-|-",
    ),
    case(
        "no_proxy_any_port",
        &[("HTTP_PROXY", "proxy"), ("NO_PROXY", "example.com")],
        "http://example.com:8081/",
        "nil",
    ),
    case(
        "no_proxy_ipv4",
        &[("HTTP_PROXY", "proxy"), ("NO_PROXY", "192.168.1.5")],
        "http://192.168.1.5:81/",
        "nil",
    ),
    case(
        "no_proxy_ipv4_port_miss",
        &[("HTTP_PROXY", "proxy"), ("NO_PROXY", "192.168.1.5:80")],
        "http://192.168.1.5:81/",
        "url|http|proxy|80|-|-",
    ),
    case(
        "no_proxy_cidr_match",
        &[("HTTP_PROXY", "proxy"), ("NO_PROXY", "10.0.0.0/8")],
        "http://10.1.2.3/",
        "nil",
    ),
    case(
        "no_proxy_cidr_miss",
        &[("HTTP_PROXY", "proxy"), ("NO_PROXY", "10.0.0.0/8")],
        "http://11.1.2.3/",
        "url|http|proxy|80|-|-",
    ),
    case(
        "no_proxy_cidr_16",
        &[("HTTP_PROXY", "proxy"), ("NO_PROXY", "192.168.0.0/16")],
        "http://192.168.3.4/",
        "nil",
    ),
    case(
        "no_proxy_ipv6_cidr",
        &[("HTTP_PROXY", "proxy"), ("NO_PROXY", "2001:db8::/32")],
        "http://[2001:db8::5]/",
        "nil",
    ),
    case(
        "no_proxy_ipv6_literal",
        &[("HTTP_PROXY", "proxy"), ("NO_PROXY", "2001:db8::5")],
        "http://[2001:db8::5]:8080/",
        "nil",
    ),
    case(
        "no_proxy_ipv6_port",
        &[("HTTP_PROXY", "proxy"), ("NO_PROXY", "[2001:db8::5]:8080")],
        "http://[2001:db8::5]:8080/",
        "nil",
    ),
    case(
        "no_proxy_ipv6_port_miss",
        &[("HTTP_PROXY", "proxy"), ("NO_PROXY", "[2001:db8::5]:8080")],
        "http://[2001:db8::5]:8081/",
        "url|http|proxy|80|-|-",
    ),
    // A bracketed IPv6 without a port is a domain entry in Go, never an IP.
    case(
        "no_proxy_ipv6_bare_brackets",
        &[("HTTP_PROXY", "proxy"), ("NO_PROXY", "[2001:db8::5]")],
        "http://[2001:db8::5]/",
        "url|http|proxy|80|-|-",
    ),
    // Malformed values whose Go decision is *not* a URL with comparable
    // fields are covered by malformed_proxy_values_match_go_direct_or_error;
    // the table here keeps only values whose decision fields both parsers
    // render the same way.
    case(
        "no_proxy_wildcard_all",
        &[("HTTP_PROXY", "proxy"), ("NO_PROXY", "*")],
        "http://example.com/",
        "nil",
    ),
    case(
        "no_proxy_wildcard_listed",
        &[("HTTP_PROXY", "proxy"), ("NO_PROXY", "foo.com, *")],
        "http://example.com/",
        "nil",
    ),
    case(
        "no_proxy_whitespace_case",
        &[
            ("HTTP_PROXY", "proxy"),
            ("NO_PROXY", "  Example.COM , foo "),
        ],
        "http://example.com/",
        "nil",
    ),
    case(
        "no_proxy_empty_host_entry",
        &[("HTTP_PROXY", "proxy"), ("NO_PROXY", ":80")],
        "http://example.com/",
        "url|http|proxy|80|-|-",
    ),
    case(
        "no_proxy_empty_entries",
        &[("HTTP_PROXY", "proxy"), ("NO_PROXY", " , ,")],
        "http://example.com/",
        "url|http|proxy|80|-|-",
    ),
    // URL forms and userinfo.
    case(
        "userinfo",
        &[("HTTP_PROXY", "http://user:pass@proxy.example:3128")],
        "http://example.com/",
        "url|http|proxy.example|3128|user|pass",
    ),
    case(
        "userinfo_no_password",
        &[("HTTP_PROXY", "http://user@proxy.example:3128")],
        "http://example.com/",
        "url|http|proxy.example|3128|user|-",
    ),
    // lowercase spellings, and uppercase wins when both are set.
    case(
        "lowercase_spelling",
        &[("http_proxy", "proxy.example:3128")],
        "http://example.com/",
        "url|http|proxy.example|3128|-|-",
    ),
    case(
        "lowercase_no_proxy",
        &[("HTTP_PROXY", "proxy"), ("no_proxy", "example.com")],
        "http://example.com/",
        "nil",
    ),
    case(
        "uppercase_wins",
        &[
            ("HTTP_PROXY", "upper.example:3128"),
            ("http_proxy", "lower.example:3128"),
        ],
        "http://example.com/",
        "url|http|upper.example|3128|-|-",
    ),
    case(
        "empty_uppercase_falls_back",
        &[("HTTP_PROXY", ""), ("http_proxy", "lower.example:3128")],
        "http://example.com/",
        "url|http|lower.example|3128|-|-",
    ),
    // A scheme Go treats as a plain HTTP proxy still appears as itself in the
    // decision; only the connection layer rewrites it.
    case(
        "socks5h_decision",
        &[("HTTP_PROXY", "socks5h://127.0.0.1")],
        "http://example.com/",
        "url|socks5h|127.0.0.1||-|-",
    ),
    case(
        "socks4_decision",
        &[("HTTP_PROXY", "socks4://127.0.0.1:1080")],
        "http://example.com/",
        "url|socks4|127.0.0.1|1080|-|-",
    ),
    case(
        "ftp_decision",
        &[("HTTP_PROXY", "ftp://proxy.example:21")],
        "http://example.com/",
        "url|ftp|proxy.example|21|-|-",
    ),
    // Go's canonicalAddr and NO_PROXY entries both use idna.Lookup, so a
    // unicode name matches its A-label in either direction.
    case(
        "idna_no_proxy_unicode",
        &[("HTTP_PROXY", "proxy"), ("NO_PROXY", "bücher.example")],
        "http://bücher.example/",
        "nil",
    ),
    case(
        "idna_no_proxy_ascii_for_unicode_host",
        &[
            ("HTTP_PROXY", "proxy"),
            ("NO_PROXY", "xn--bcher-kva.example"),
        ],
        "http://bücher.example/",
        "nil",
    ),
    case(
        "idna_no_proxy_unicode_for_ascii_host",
        &[("HTTP_PROXY", "proxy"), ("NO_PROXY", "bücher.example")],
        "http://xn--bcher-kva.example/",
        "nil",
    ),
    case(
        "idna_no_proxy_wildcard",
        &[("HTTP_PROXY", "proxy"), ("NO_PROXY", "*.bücher.example")],
        "http://x.bücher.example/",
        "nil",
    ),
    case(
        "idna_no_proxy_wildcard_bare_miss",
        &[("HTTP_PROXY", "proxy"), ("NO_PROXY", "*.bücher.example")],
        "http://bücher.example/",
        "url|http|proxy|80|-|-",
    ),
    // Non-transitional IDNA: ß maps to ss only in transitional processing.
    case(
        "idna_sharp_s",
        &[("HTTP_PROXY", "proxy"), ("NO_PROXY", "faß.de")],
        "http://faß.de/",
        "nil",
    ),
    case(
        "idna_sharp_s_not_transitional",
        &[("HTTP_PROXY", "proxy"), ("NO_PROXY", "fass.de")],
        "http://faß.de/",
        "url|http|proxy|80|-|-",
    ),
    // parseProxy rejects these outright, so config.init never sets a proxy and
    // the CGI marker has nothing to refuse.
    case(
        "cgi_malformed_invalid_escape_is_direct",
        &[("HTTP_PROXY", "%zz"), ("REQUEST_METHOD", "POST")],
        "http://example.com/",
        "nil",
    ),
    case(
        "malformed_invalid_escape_is_direct",
        &[("HTTP_PROXY", "http://proxy.example/%zz")],
        "http://example.com/",
        "nil",
    ),
    // A value with a valid parse but no host is non-nil in Go, so CGI refuses
    // it before the transport ever discovers it cannot dial.
    case(
        "cgi_malformed_hostless_still_refuses",
        &[("HTTP_PROXY", " socks "), ("REQUEST_METHOD", "POST")],
        "http://example.com/",
        "err",
    ),
    // CGI refuses HTTP_PROXY for http requests regardless of proxy scheme.
    case(
        "cgi_refuses_socks_http_proxy",
        &[
            ("HTTP_PROXY", "socks5://127.0.0.1:1080"),
            ("REQUEST_METHOD", "POST"),
        ],
        "http://example.com/",
        "err",
    ),
    // Go's net/url shape. A value beginning with "//" or "/" loses its host
    // in the "http://"-prefixed retry even when the first parse had one.
    case(
        "url_double_slash_is_hostless",
        &[("HTTP_PROXY", "//127.0.0.1:3128")],
        "http://example.com/",
        "url|http||80|-|-",
    ),
    case(
        "url_leading_slash_is_hostless",
        &[("HTTP_PROXY", "/127.0.0.1:3128")],
        "http://example.com/",
        "url|http||80|-|-",
    ),
    case(
        "url_double_slash_name_is_hostless",
        &[("HTTP_PROXY", "//proxy.example")],
        "http://example.com/",
        "url|http||80|-|-",
    ),
    case(
        "url_triple_slash_name_is_hostless",
        &[("HTTP_PROXY", "///proxy.example:80")],
        "http://example.com/",
        "url|http||80|-|-",
    ),
    // "http:///host" first parses hostless; the retry reads the embedded
    // "http:" as the authority, so the proxy host is "http", not the path.
    case(
        "url_http_triple_slash_retry_host",
        &[("HTTP_PROXY", "http:///127.0.0.1:3128")],
        "http://example.com/",
        "url|http|http|80|-|-",
    ),
    case(
        "url_http_prefix_only",
        &[("HTTP_PROXY", "http://")],
        "http://example.com/",
        "url|http|http|80|-|-",
    ),
    case(
        "url_http_scheme_only",
        &[("HTTP_PROXY", "http:")],
        "http://example.com/",
        "url|http|http|80|-|-",
    ),
    case(
        "url_http_scheme_opaque_colons",
        &[("HTTP_PROXY", "http:proxy:80")],
        "http://example.com/",
        "url|http||80|-|-",
    ),
    // An opaque reference is not unescaped, so "80%" survives the first
    // parse; the prefixed retry then rejects the port and Go keeps the
    // hostless opaque URL. Both parses fail for a space in a host/relative
    // segment with a colon, so those are direct.
    case(
        "url_opaque_bad_percent",
        &[("HTTP_PROXY", "proxy:80%")],
        "http://example.com/",
        "url|proxy|||-|-",
    ),
    case(
        "url_space_host_direct",
        &[("HTTP_PROXY", "ho st:80")],
        "http://example.com/",
        "nil",
    ),
    case(
        "url_percent_space_host_direct",
        &[("HTTP_PROXY", "a%20b:80")],
        "http://example.com/",
        "nil",
    ),
    case(
        "url_leading_space_direct",
        &[("HTTP_PROXY", " http://proxy:80")],
        "http://example.com/",
        "nil",
    ),
    case(
        "url_numeric_bad_port_direct",
        &[("HTTP_PROXY", "127.0.0.1:80%")],
        "http://example.com/",
        "nil",
    ),
    // The retry reinterprets a malformed http value's own "http:" as a host.
    case(
        "url_bad_port_retry_host",
        &[("HTTP_PROXY", "http://proxy.example:8o")],
        "http://example.com/",
        "url|http|http|80|-|-",
    ),
    case(
        "url_ascii_host_escape_retry_host",
        &[("HTTP_PROXY", "http://a%41b:80")],
        "http://example.com/",
        "url|http|http|80|-|-",
    ),
    // A port is digits only and is not range-checked at parse time; escapes
    // in the query are not validated, but a fragment is.
    case(
        "url_port_out_of_range",
        &[("HTTP_PROXY", "http://host:99999")],
        "http://example.com/",
        "url|http|host|99999|-|-",
    ),
    case(
        "url_query_bad_escape_ok",
        &[("HTTP_PROXY", "http://proxy:80?a=%zz")],
        "http://example.com/",
        "url|http|proxy|80|-|-",
    ),
    case(
        "url_fragment_bad_escape_direct",
        &[("HTTP_PROXY", "http://proxy:80#frag%zz")],
        "http://example.com/",
        "nil",
    ),
    // The literal port is kept as written.
    case(
        "url_literal_port_zeros",
        &[("HTTP_PROXY", "HTTP://PROXY.EXAMPLE:00080")],
        "http://example.com/",
        "url|http|PROXY.EXAMPLE|00080|-|-",
    ),
    case(
        "url_empty_http_port",
        &[("HTTP_PROXY", "http://proxy:")],
        "http://example.com/",
        "url|http|proxy|80|-|-",
    ),
    // Userinfo: an empty one is still present in Go (and sends Basic Og==),
    // and '@' is legal inside the password because the last '@' splits.
    case(
        "url_empty_userinfo",
        &[("HTTP_PROXY", "http://@proxy:80")],
        "http://example.com/",
        "url|http|proxy|80||-",
    ),
    case(
        "url_empty_user_and_password",
        &[("HTTP_PROXY", "http://:@proxy:80")],
        "http://example.com/",
        "url|http|proxy|80||",
    ),
    case(
        "url_at_in_password",
        &[("HTTP_PROXY", "http://user:p@ss@proxy:80")],
        "http://example.com/",
        "url|http|proxy|80|user|p@ss",
    ),
    case(
        "url_percent_userinfo",
        &[("HTTP_PROXY", "http://user%40name:p%3Ass@proxy:80")],
        "http://example.com/",
        "url|http|proxy|80|user@name|p:ss",
    ),
    // IPv6 literals stay as written in the decision (Go does not compress).
    case(
        "url_ipv6_proxy",
        &[("HTTP_PROXY", "http://[::1]:8080")],
        "http://example.com/",
        "url|http|::1|8080|-|-",
    ),
    case(
        "url_ipv4_mapped_ipv6_proxy",
        &[("HTTP_PROXY", "http://[::ffff:127.0.0.1]:8080")],
        "http://example.com/",
        "url|http|::ffff:127.0.0.1|8080|-|-",
    ),
    case(
        "url_unicode_proxy_host",
        &[("HTTP_PROXY", "http://bücher.example:80")],
        "http://example.com/",
        "url|http|bücher.example|80|-|-",
    ),
    // The proxy value keeps the host as Go's parser leaves it; the URL crate's
    // WHATWG numeric forms do not apply to this side of the decision.
    case(
        "url_numeric_shorthand_proxy",
        &[("HTTP_PROXY", "127.1:8080")],
        "http://example.com/",
        "url|http|127.1|8080|-|-",
    ),
    case(
        "url_hex_numeric_proxy",
        &[("HTTP_PROXY", "0x7f.0.0.1:8080")],
        "http://example.com/",
        "url|http|0x7f.0.0.1|8080|-|-",
    ),
    case(
        "url_leading_zero_v4_proxy",
        &[("HTTP_PROXY", "http://010.0.0.1:8080")],
        "http://example.com/",
        "url|http|010.0.0.1|8080|-|-",
    ),
    case(
        "url_other_scheme_multi_colon",
        &[("HTTP_PROXY", "foo://a:b:80")],
        "http://example.com/",
        "url|foo|a:b|80|-|-",
    ),
    // Go's net.IP.IsLoopback applies To4 first, so a mapped loopback address
    // bypasses even though it is 16 bytes on the wire.
    case(
        "loopback_mapped_v6_dotted",
        PROXY,
        "http://[::ffff:127.0.0.1]:9000/",
        "nil",
    ),
    case(
        "loopback_mapped_v6_hex",
        PROXY,
        "http://[::ffff:7f00:1]:9000/",
        "nil",
    ),
    case(
        "mapped_v6_non_loopback_uses_proxy",
        PROXY,
        "http://[::ffff:10.1.2.3]:9000/",
        "url|http|proxy.example|3128|-|-",
    ),
    // net.IPNet.Contains is length-based: a 16-byte network never contains a
    // 4-byte-aware candidate. Only a CIDR whose *masked* network is still
    // IPv4-mapped acts as an IPv4 range.
    case(
        "no_proxy_cidr_v6_zero_does_not_match_v4",
        &[("HTTP_PROXY", "proxy"), ("NO_PROXY", "::/0")],
        "http://10.1.2.3/",
        "url|http|proxy|80|-|-",
    ),
    case(
        "no_proxy_cidr_v6_zero_matches_v6",
        &[("HTTP_PROXY", "proxy"), ("NO_PROXY", "::/0")],
        "http://[2001:db8::1]/",
        "nil",
    ),
    case(
        "no_proxy_cidr_mapped_90_does_not_match_v4",
        &[("HTTP_PROXY", "proxy"), ("NO_PROXY", "::ffff:0:0/90")],
        "http://10.1.2.3/",
        "url|http|proxy|80|-|-",
    ),
    case(
        "no_proxy_cidr_mapped_90_does_not_match_mapped",
        &[("HTTP_PROXY", "proxy"), ("NO_PROXY", "::ffff:0:0/90")],
        "http://[::ffff:10.1.2.3]/",
        "url|http|proxy|80|-|-",
    ),
    case(
        "no_proxy_cidr_mapped_95_does_not_match_v4",
        &[("HTTP_PROXY", "proxy"), ("NO_PROXY", "::ffff:0:0/95")],
        "http://10.1.2.3/",
        "url|http|proxy|80|-|-",
    ),
    case(
        "no_proxy_cidr_mapped_96_matches_v4",
        &[("HTTP_PROXY", "proxy"), ("NO_PROXY", "::ffff:0:0/96")],
        "http://10.1.2.3/",
        "nil",
    ),
    case(
        "no_proxy_cidr_mapped_96_matches_mapped",
        &[("HTTP_PROXY", "proxy"), ("NO_PROXY", "::ffff:0:0/96")],
        "http://[::ffff:10.1.2.3]/",
        "nil",
    ),
    case(
        "no_proxy_cidr_mapped_104_matches_v4",
        &[("HTTP_PROXY", "proxy"), ("NO_PROXY", "::ffff:10.0.0.0/104")],
        "http://10.1.2.3/",
        "nil",
    ),
    case(
        "no_proxy_cidr_mapped_104_network_elsewhere",
        &[("HTTP_PROXY", "proxy"), ("NO_PROXY", "::ffff:0:0/104")],
        "http://10.1.2.3/",
        "url|http|proxy|80|-|-",
    ),
    case(
        "no_proxy_cidr_v4_zero_matches_v4",
        &[("HTTP_PROXY", "proxy"), ("NO_PROXY", "0.0.0.0/0")],
        "http://10.1.2.3/",
        "nil",
    ),
    case(
        "no_proxy_cidr_v4_zero_does_not_match_v6",
        &[("HTTP_PROXY", "proxy"), ("NO_PROXY", "0.0.0.0/0")],
        "http://[2001:db8::1]/",
        "url|http|proxy|80|-|-",
    ),
    // net.IP.Equal equates an IPv4 address with its mapped form.
    case(
        "no_proxy_ip_mapped_matches_v4",
        &[("HTTP_PROXY", "proxy"), ("NO_PROXY", "::ffff:10.1.2.3")],
        "http://10.1.2.3/",
        "nil",
    ),
    case(
        "no_proxy_ip_v4_matches_mapped",
        &[("HTTP_PROXY", "proxy"), ("NO_PROXY", "10.1.2.3")],
        "http://[::ffff:10.1.2.3]/",
        "nil",
    ),
    // CIDR prefixes are ASCII digits only (leading zeros allowed; a sign,
    // space, trailing junk or an out-of-range value is a malformed entry).
    case(
        "no_proxy_cidr_leading_zero_prefix",
        &[("HTTP_PROXY", "proxy"), ("NO_PROXY", "10.0.0.0/08")],
        "http://10.1.2.3/",
        "nil",
    ),
    case(
        "no_proxy_cidr_plus_prefix_ignored",
        &[("HTTP_PROXY", "proxy"), ("NO_PROXY", "10.0.0.0/+8")],
        "http://10.1.2.3/",
        "url|http|proxy|80|-|-",
    ),
    case(
        "no_proxy_cidr_space_prefix_ignored",
        &[("HTTP_PROXY", "proxy"), ("NO_PROXY", "10.0.0.0/ 8")],
        "http://10.1.2.3/",
        "url|http|proxy|80|-|-",
    ),
    case(
        "no_proxy_cidr_negative_prefix_ignored",
        &[("HTTP_PROXY", "proxy"), ("NO_PROXY", "10.0.0.0/-1")],
        "http://10.1.2.3/",
        "url|http|proxy|80|-|-",
    ),
    case(
        "no_proxy_cidr_over_v4_bits_ignored",
        &[("HTTP_PROXY", "proxy"), ("NO_PROXY", "10.0.0.0/33")],
        "http://10.1.2.3/",
        "url|http|proxy|80|-|-",
    ),
    case(
        "no_proxy_cidr_trailing_junk_ignored",
        &[("HTTP_PROXY", "proxy"), ("NO_PROXY", "10.0.0.0/8x")],
        "http://10.1.2.3/",
        "url|http|proxy|80|-|-",
    ),
];

fn vars_map(vars: &[(&str, &str)]) -> HashMap<String, String> {
    vars.iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

/// Render a decision the way the Go oracle prints it.
fn format_decision(config: &ProxyConfig, url: &str) -> String {
    let url = reqwest::Url::parse(url).expect("case URL");
    match config.resolve(&url) {
        ProxyChoice::Direct => "nil".to_string(),
        ProxyChoice::Refuse => "err".to_string(),
        ProxyChoice::Proxy(p) => {
            let scheme = p.scheme();
            let mut port = p.port_raw_display();
            if port.is_empty() {
                port = match scheme {
                    "http" => "80",
                    "https" => "443",
                    "socks5" => "1080",
                    _ => "",
                }
                .to_string();
            }
            let (user, pass) = match p.user_parts() {
                Some((user, pass)) => (user, pass.unwrap_or_else(|| "-".to_string())),
                None => ("-".to_string(), "-".to_string()),
            };
            format!(
                "url|{}|{}|{}|{}|{}",
                scheme,
                p.hostname_display(),
                port,
                user,
                pass
            )
        }
    }
}

#[test]
fn decisions_match_the_go_semantics() {
    for c in CASES {
        let vars = vars_map(c.vars);
        let config = ProxyConfig::from_env_vars(&|name| vars.get(name).cloned());
        assert_eq!(
            format_decision(&config, c.url),
            c.want,
            "case {}: resolver decision",
            c.name
        );
    }
}

#[test]
fn resolve_go_uses_go_host_and_port_bytes() {
    let config = ProxyConfig::from_parts("proxy:3128", "", "", false);
    // A numeric-shorthand host is not an IP to Go, so `localhost`/loopback
    // bypasses do not apply and the request is proxied.
    assert!(matches!(
        config.resolve_go("http", b"127.1", b"8080"),
        ProxyChoice::Proxy(_)
    ));
    // Go's `host == "localhost"` test is case-sensitive; WHATWG's parser had
    // already lowercased it on the reqwest path.
    assert!(matches!(
        config.resolve_go("http", b"LOCALHOST", b""),
        ProxyChoice::Proxy(_)
    ));
    assert!(matches!(
        config.resolve_go("http", b"localhost", b""),
        ProxyChoice::Direct
    ));
    assert!(matches!(
        config.resolve_go("http", b"127.0.0.1", b"8080"),
        ProxyChoice::Direct
    ));
    // NO_PROXY sees the literal Go port, leading zeros included.
    let config = ProxyConfig::from_parts("proxy:3128", "", "h:080", false);
    assert!(matches!(
        config.resolve_go("http", b"h", b"080"),
        ProxyChoice::Direct
    ));
    assert!(matches!(
        config.resolve_go("http", b"h", b"80"),
        ProxyChoice::Proxy(_)
    ));
    // A host name that is not UTF-8 takes the proxy rather than risking a
    // direct connection through an unreadable NO_PROXY decision.
    assert!(matches!(
        config.resolve_go("http", b"h\xff", b"80"),
        ProxyChoice::Proxy(_)
    ));
}

#[test]
fn decisions_match_go_proxy_from_environment() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(oracle) = go_oracle("decide", GO_DECIDE) else {
        fail_or_skip("decisions_match_go_proxy_from_environment", "decide");
        return;
    };
    for c in CASES {
        let output = Command::new(&oracle)
            .arg(c.url)
            .env_clear()
            .envs(vars_map(c.vars))
            .output()
            .expect("run the Go decision oracle");
        assert!(
            output.status.success(),
            "case {}: Go oracle failed: {}",
            c.name,
            String::from_utf8_lossy(&output.stderr)
        );
        let got = String::from_utf8_lossy(&output.stdout).trim().to_string();
        let vars = vars_map(c.vars);
        let config = ProxyConfig::from_env_vars(&|name| vars.get(name).cloned());
        assert_eq!(
            format_decision(&config, c.url),
            got,
            "case {}: Rust decision differs from Go",
            c.name
        );
    }
}

// ---------------------------------------------------------------------------
// Go net.IP / net.IPNet rules, exercised without the URL parser
// ---------------------------------------------------------------------------

#[test]
fn ip_and_cidr_match_go_net_semantics() {
    let cidr = |s: &str| parse_cidr(s).unwrap_or_else(|| panic!("{s} must parse"));
    let ip = |s: &str| GoIp::parse(s).unwrap_or_else(|| panic!("{s} must parse"));

    // Loopback is decided after To4, so mapped addresses are loopback.
    for s in [
        "127.0.0.1",
        "127.9.9.9",
        "::ffff:127.0.0.1",
        "::ffff:7f00:1",
        "::1",
    ] {
        assert!(ip(s).is_loopback(), "{s} must be loopback");
    }
    for s in ["10.0.0.1", "::ffff:10.0.0.1", "2001:db8::1", "::2"] {
        assert!(!ip(s).is_loopback(), "{s} must not be loopback");
    }

    // IP.Equal equates IPv4 and mapped IPv6 in both directions; a pure IPv6
    // address never equals an IPv4 one.
    assert!(ip_equal(ip("10.1.2.3"), ip("::ffff:10.1.2.3")));
    assert!(ip_equal(ip("::ffff:10.1.2.3"), ip("10.1.2.3")));
    assert!(!ip_equal(ip("10.1.2.3"), ip("10.1.2.4")));
    assert!(!ip_equal(ip("10.1.2.3"), ip("2001:db8::1")));

    // A 16-byte network only contains candidates that stay 16 bytes.
    assert!(cidr("::/0").contains(ip("2001:db8::1")));
    assert!(!cidr("::/0").contains(ip("10.1.2.3")));
    assert!(!cidr("::/0").contains(ip("::ffff:10.1.2.3")));

    // Only a CIDR whose masked network is still IPv4-mapped is an IPv4 range.
    assert!(cidr("::ffff:0:0/96").contains(ip("10.1.2.3")));
    assert!(cidr("::ffff:0:0/96").contains(ip("::ffff:10.1.2.3")));
    assert!(!cidr("::ffff:0:0/96").contains(ip("2001:db8::1")));
    for c in ["::ffff:0:0/90", "::ffff:0:0/95"] {
        assert!(!cidr(c).contains(ip("10.1.2.3")), "{c} matched IPv4");
        assert!(
            !cidr(c).contains(ip("::ffff:10.1.2.3")),
            "{c} matched mapped IPv6"
        );
    }
    assert!(cidr("::ffff:0:0/97").contains(ip("0.1.2.3")));
    assert!(!cidr("::ffff:0:0/97").contains(ip("128.1.2.3")));
    assert!(cidr("::ffff:10.0.0.0/104").contains(ip("10.1.2.3")));
    assert!(!cidr("::ffff:10.0.0.0/104").contains(ip("11.1.2.3")));

    // IPv4 networks and mapped candidates.
    assert!(cidr("10.0.0.0/8").contains(ip("10.1.2.3")));
    assert!(cidr("10.0.0.0/8").contains(ip("::ffff:10.1.2.3")));
    assert!(!cidr("10.0.0.0/8").contains(ip("2001:db8::1")));
    assert!(cidr("0.0.0.0/0").contains(ip("10.1.2.3")));
    assert!(!cidr("0.0.0.0/0").contains(ip("2001:db8::1")));

    // Prefix spelling follows Go's dtoi: ASCII digits, leading zeros allowed,
    // whole string consumed, no sign/space/junk, within the address bit length.
    assert_eq!(parse_prefix("08"), Some(8));
    assert_eq!(parse_prefix("0"), Some(0));
    assert_eq!(parse_prefix("032"), Some(32));
    for bad in ["", "+8", "-8", " 8", "8 ", "8x", "0x8", "8.0"] {
        assert_eq!(parse_prefix(bad), None, "prefix {bad:?}");
    }
    assert_eq!(parse_prefix("999999999999999999999"), None);
    assert!(parse_cidr("10.0.0.0/33").is_none());
    assert!(parse_cidr("::/129").is_none());
    assert!(parse_cidr("10.0.0.0/8/9").is_none());
    assert!(parse_cidr("::ffff:0:0/90").is_some());
}

// ---------------------------------------------------------------------------
// Transport tests: origin and forward proxy servers, and the two children
// ---------------------------------------------------------------------------

fn test_data(n: usize) -> Vec<u8> {
    (0..n).map(|i| ((i * 131 + 17) % 251) as u8).collect()
}

fn read_head(reader: &mut impl BufRead) -> Option<(String, Vec<(String, String)>)> {
    let hit = read_head_bytes(reader)?;
    let first = String::from_utf8_lossy(&hit.first_line).into_owned();
    let headers = hit
        .headers
        .iter()
        .map(|(name, value)| {
            (
                String::from_utf8_lossy(name).into_owned(),
                String::from_utf8_lossy(value).into_owned(),
            )
        })
        .collect();
    Some((first, headers))
}

/// One request exactly as it arrived: the request line and header values are
/// kept as bytes, because a Go request target may contain a raw space or
/// obs-text that `str` conversion would destroy.
#[derive(Clone, Debug, PartialEq, Eq)]
struct RawHit {
    first_line: Vec<u8>,
    /// Header names lowercased, values with their OWS trimmed.
    headers: Vec<(Vec<u8>, Vec<u8>)>,
}

impl RawHit {
    fn header(&self, name: &str) -> &[u8] {
        self.headers
            .iter()
            .find(|(header, _)| header.eq_ignore_ascii_case(name.as_bytes()))
            .map(|(_, value)| value.as_slice())
            .unwrap_or_default()
    }

    fn text(&self, name: &str) -> String {
        String::from_utf8_lossy(self.header(name)).into_owned()
    }
}

fn read_head_bytes(reader: &mut impl BufRead) -> Option<RawHit> {
    read_head_bytes_capturing(reader).map(|(hit, _)| hit)
}

/// Like [`read_head_bytes`], but also returns the exact bytes consumed,
/// terminator included. Only the scripted origin needs the raw spelling (one
/// test pins Go's header order); everything else keeps the decoded fields.
fn read_head_bytes_capturing(reader: &mut impl BufRead) -> Option<(RawHit, Vec<u8>)> {
    let (first_line, mut raw) = read_line_bytes_raw(reader)?;
    let mut headers = Vec::new();
    loop {
        let (line, line_raw) = read_line_bytes_raw(reader)?;
        raw.extend_from_slice(&line_raw);
        if line.is_empty() {
            break;
        }
        let Some(colon) = line.iter().position(|&b| b == b':') else {
            continue;
        };
        let name = line[..colon].to_ascii_lowercase();
        let value = trim_ows_bytes(&line[colon + 1..]).to_vec();
        headers.push((name, value));
    }
    Some((
        RawHit {
            first_line,
            headers,
        },
        raw,
    ))
}

/// One CRLF- or LF-terminated line as raw bytes, without the terminator.
fn read_line_bytes(reader: &mut impl BufRead) -> Option<Vec<u8>> {
    read_line_bytes_raw(reader).map(|(line, _)| line)
}

/// One line with its original terminator, for the byte-exact capture.
fn read_line_bytes_raw(reader: &mut impl BufRead) -> Option<(Vec<u8>, Vec<u8>)> {
    let mut raw = Vec::new();
    if reader.read_until(b'\n', &mut raw).ok()? == 0 {
        return None;
    }
    let mut line = raw.clone();
    if line.last() == Some(&b'\n') {
        line.pop();
    }
    if line.last() == Some(&b'\r') {
        line.pop();
    }
    Some((line, raw))
}

fn trim_ows_bytes(value: &[u8]) -> &[u8] {
    let mut start = 0;
    let mut end = value.len();
    while start < end && matches!(value[start], b' ' | b'\t') {
        start += 1;
    }
    while end > start && matches!(value[end - 1], b' ' | b'\t') {
        end -= 1;
    }
    &value[start..end]
}

fn header<'a>(headers: &'a [(String, String)], name: &str) -> &'a str {
    headers
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.as_str())
        .unwrap_or("")
}

/// One request as an origin saw it. `proxy_authorization` is the header a
/// client must never send to an origin: it belongs to the proxy hop only.
/// The forwarded headers are the ones a ranged read sets, so a redirect hop
/// must carry the same Range/If-Match and Go's Referer rule.
#[derive(Clone, Debug, PartialEq, Eq)]
struct OriginHit {
    host: String,
    target: String,
    proxy_authorization: String,
    authorization: String,
    range: String,
    if_match: String,
    referer: String,
}

fn origin_hit(headers: &[(String, String)], target: &str) -> OriginHit {
    OriginHit {
        host: header(headers, "host").to_string(),
        target: target.to_string(),
        proxy_authorization: header(headers, "proxy-authorization").to_string(),
        authorization: header(headers, "authorization").to_string(),
        range: header(headers, "range").to_string(),
        if_match: header(headers, "if-match").to_string(),
        referer: header(headers, "referer").to_string(),
    }
}

/// A ranged-GET origin, bound on all interfaces so a LAN address can reach it.
/// Paths in `redirects` answer that status with the mapped absolute or
/// relative Location; every other request gets the 206 range response.
///
/// Each request is recorded with the peer that sent it (see
/// [`super::testpeers`]), so a test counts only the client under test's requests:
/// the port is machine-wide, and a foreign `GET /` from a local tool or another
/// test run would otherwise be counted as this test's traffic.
struct Origin {
    port: u16,
    hits: Log<OriginHit>,
    raw_hits: Log<RawHit>,
    stop: Arc<AtomicBool>,
}

impl Origin {
    fn start(data: Vec<u8>) -> Origin {
        Origin::start_redirecting_with(data, |_| HashMap::new())
    }

    /// `redirects` receives the port the origin was bound to, so a redirect
    /// Location can point back at this same origin.
    fn start_redirecting_with(
        data: Vec<u8>,
        redirects: impl FnOnce(u16) -> HashMap<String, (u16, String)>,
    ) -> Origin {
        Origin::start_slow_redirecting_with(data, Duration::ZERO, redirects)
    }

    /// A redirecting origin whose `Location` values are raw header bytes: a
    /// Go URL may contain non-UTF-8 obs-text that is still legal in a header
    /// value and legal in a URL path.
    fn start_redirecting_bytes_with(
        data: Vec<u8>,
        redirects: impl FnOnce(u16) -> HashMap<String, (u16, Vec<u8>)>,
    ) -> Origin {
        Origin::start_slow_redirecting_bytes_with(data, Duration::ZERO, redirects)
    }

    /// A redirecting origin that waits `delay` before writing each redirect
    /// response, so a client timeout can be shown to span the whole chain.
    fn start_slow_redirecting_with(
        data: Vec<u8>,
        delay: Duration,
        redirects: impl FnOnce(u16) -> HashMap<String, (u16, String)>,
    ) -> Origin {
        Origin::start_slow_redirecting_bytes_with(data, delay, |port| {
            redirects(port)
                .into_iter()
                .map(|(target, (status, location))| (target, (status, location.into_bytes())))
                .collect()
        })
    }

    fn start_slow_redirecting_bytes_with(
        data: Vec<u8>,
        delay: Duration,
        redirects: impl FnOnce(u16) -> HashMap<String, (u16, Vec<u8>)>,
    ) -> Origin {
        testpeers::ensure_prober();
        let ln = TcpListener::bind("0.0.0.0:0").expect("origin listener");
        let port = ln.local_addr().unwrap().port();
        let redirects = redirects(port);
        let data = Arc::new(data);
        let redirects = Arc::new(redirects);
        let hits = Log::new();
        let raw_hits = Log::new();
        let stop = Arc::new(AtomicBool::new(false));
        let (d, r, h, raw, s) = (
            data.clone(),
            redirects.clone(),
            hits.clone(),
            raw_hits.clone(),
            stop.clone(),
        );
        std::thread::spawn(move || {
            for conn in ln.incoming() {
                if s.load(Ordering::SeqCst) {
                    return;
                }
                let Ok(conn) = conn else { continue };
                let (d, r, h, raw) = (d.clone(), r.clone(), h.clone(), raw.clone());
                std::thread::spawn(move || serve_origin(conn, &d, &r, delay, &h, &raw));
            }
        });
        Origin {
            port,
            hits,
            raw_hits,
            stop,
        }
    }

    fn loopback_connect(&self) -> std::net::SocketAddr {
        format!("127.0.0.1:{}", self.port).parse().unwrap()
    }

    fn url(&self, host: &str) -> String {
        format!("http://{host}:{}/movie.mp4?token=SECRET", self.port)
    }

    /// The requests the client under test made, in arrival order.
    fn hits(&self, client: &Client) -> Vec<OriginHit> {
        self.hits.for_client(client)
    }

    fn hit_count(&self, client: &Client) -> usize {
        self.hits.count_for(client)
    }

    /// The byte-exact requests the client under test made, for targets and Host
    /// spellings that a `String` would truncate or rewrite.
    fn raw_hits(&self, client: &Client) -> Vec<RawHit> {
        self.raw_hits.for_client(client)
    }

    fn raw_hit_count(&self, client: &Client) -> usize {
        self.raw_hits.count_for(client)
    }

    fn len(&self) -> usize {
        self.hits.len()
    }

    fn raw_len(&self) -> usize {
        self.raw_hits.len()
    }

    /// The byte-exact requests from index `at` on that the client under test
    /// made.
    fn raw_hits_since(&self, at: usize, client: &Client) -> Vec<RawHit> {
        self.raw_hits.since_for(at, client)
    }

    /// The byte-exact requests from index `at` on that carry a marker of this
    /// test's own resources: the Go oracle's form.
    fn raw_hits_since_matching(&self, at: usize, markers: &Markers) -> Vec<RawHit> {
        self.raw_hits.since_matching(at, |hit| {
            markers.names(&String::from_utf8_lossy(&hit.first_line))
        })
    }

    /// The requests from index `at` on that the client under test made.
    fn hits_since(&self, at: usize, client: &Client) -> Vec<OriginHit> {
        self.hits.since_for(at, client)
    }

    /// The requests from index `at` on that carry a marker of this test's own
    /// resources: the Go oracle's form.
    fn hits_since_matching(&self, at: usize, markers: &Markers) -> Vec<OriginHit> {
        // A marker may name any part of the request the test asked for,
        // including a header a foreign probe does not send (`Range`).
        self.hits.since_matching(at, |hit| {
            markers.names(&hit.target) || markers.names(&hit.range)
        })
    }

    /// Every request recorded, whoever sent it. Diagnostics only.
    fn all_hits(&self) -> Vec<OriginHit> {
        self.hits.all().into_iter().map(|r| r.hit).collect()
    }
}

impl Drop for Origin {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
    }
}

fn serve_origin(
    conn: TcpStream,
    data: &[u8],
    redirects: &HashMap<String, (u16, Vec<u8>)>,
    delay: Duration,
    hits: &Log<OriginHit>,
    raw_hits: &Log<RawHit>,
) {
    let _ = conn.set_nodelay(true);
    let peer = peer_of(conn.peer_addr().ok());
    let own = own_peer(&conn);
    if conn.set_read_timeout(Some(CLIENT_READ_TIMEOUT)).is_err() {
        return;
    }
    let mut reader = BufReader::new(conn.try_clone().unwrap());
    let Some(raw) = read_head_bytes(&mut reader) else {
        return;
    };
    raw_hits.push(&peer, own, raw.clone());
    let first = String::from_utf8_lossy(&raw.first_line).into_owned();
    let headers: Vec<(String, String)> = raw
        .headers
        .iter()
        .map(|(name, value)| {
            (
                String::from_utf8_lossy(name).into_owned(),
                String::from_utf8_lossy(value).into_owned(),
            )
        })
        .collect();
    let target = first.split_whitespace().nth(1).unwrap_or("/").to_string();
    hits.push(&peer, own, origin_hit(&headers, &target));
    let mut w = conn;
    if let Some((status, location)) = redirects.get(&target) {
        if !delay.is_zero() {
            std::thread::sleep(delay);
        }
        let mut head = format!("HTTP/1.1 {status} Redirect\r\nLocation: ").into_bytes();
        head.extend_from_slice(location);
        head.extend_from_slice(b"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        let _ = w.write_all(&head);
        let _ = w.flush();
        let _ = w.shutdown(std::net::Shutdown::Both);
        return;
    }
    let (head, body) = range_response(data, &headers);
    let _ = w.write_all(head.as_bytes());
    let _ = w.write_all(&body);
    let _ = w.flush();
    let _ = w.shutdown(std::net::Shutdown::Write);
}

/// The 206 response head and body for a ranged GET.
fn range_response(data: &[u8], headers: &[(String, String)]) -> (String, Vec<u8>) {
    let (start, end) = match header(headers, "range").strip_prefix("bytes=") {
        Some(range) => match range.split_once('-') {
            Some((a, b)) => (
                a.parse::<usize>().unwrap_or(0),
                b.parse::<usize>().unwrap_or(data.len() - 1),
            ),
            None => (0, data.len() - 1),
        },
        None => (0, data.len() - 1),
    };
    let end = end.min(data.len() - 1);
    let body = data[start..=end].to_vec();
    let head = format!(
        "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{end}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        data.len(),
        body.len()
    );
    (head, body)
}

/// One step of a scripted origin's response.
#[derive(Clone)]
enum Step {
    Sleep(Duration),
    /// Through the TLS session: whole records.
    Write(Vec<u8>),
    /// Straight onto the TLS record layer, bypassing the session that would
    /// encrypt it. For a direct TLS origin that is the TCP socket; inside a
    /// `CONNECT` tunnel it is the outer TLS stream, so the bytes land on the
    /// *inner* session's record layer.
    WireRaw(Vec<u8>),
    /// Straight onto the TCP socket, below every TLS session. Only the
    /// TLS-proxy double can reach it; elsewhere it is the same as [`Step::WireRaw`].
    WireTcp(Vec<u8>),
    Close,
}

/// One request as a scripted origin recorded it: the peer that sent it, the
/// request target, the decoded hit and the exact head bytes.
#[derive(Clone, Debug)]
struct ScriptedHit {
    peer: String,
    target: String,
    hit: RawHit,
    head: Vec<u8>,
}

/// An origin that answers each connection with exactly the bytes a test
/// scripts, so malformed or partial HTTP/1.1 framing can be exercised. Used
/// only by the raw-transport tests; the normal `Origin` serves correct 206s.
struct ScriptedOrigin {
    port: u16,
    log: Log<ScriptedHit>,
    stop: Arc<AtomicBool>,
}

impl ScriptedOrigin {
    fn start(script: impl Fn(&RawHit) -> Vec<Step> + Send + Sync + 'static) -> ScriptedOrigin {
        ScriptedOrigin::start_on("127.0.0.1:0", script)
    }

    fn start_on(
        addr: &str,
        script: impl Fn(&RawHit) -> Vec<Step> + Send + Sync + 'static,
    ) -> ScriptedOrigin {
        testpeers::ensure_prober();
        let ln = TcpListener::bind(addr).expect("scripted origin listener");
        let port = ln.local_addr().unwrap().port();
        let log: Log<ScriptedHit> = Log::new();
        let stop = Arc::new(AtomicBool::new(false));
        let script: Arc<dyn Fn(&RawHit) -> Vec<Step> + Send + Sync> = Arc::new(script);
        let (l, s, sc) = (log.clone(), stop.clone(), script.clone());
        std::thread::spawn(move || {
            for conn in ln.incoming() {
                if s.load(Ordering::SeqCst) {
                    return;
                }
                let Ok(conn) = conn else { continue };
                let (l, sc) = (l.clone(), sc.clone());
                std::thread::spawn(move || serve_scripted(conn, &*sc, &l));
            }
        });
        ScriptedOrigin { port, log, stop }
    }

    fn url(&self, host: &str, target: &str) -> String {
        format!("http://{host}:{}{target}", self.port)
    }

    fn port(&self) -> u16 {
        self.port
    }

    fn addr(&self) -> std::net::SocketAddr {
        format!("127.0.0.1:{}", self.port).parse().unwrap()
    }

    /// The requests the client under test made, in arrival order.
    fn hits(&self, client: &Client) -> Vec<RawHit> {
        self.entries(client).into_iter().map(|e| e.hit).collect()
    }

    fn hit_count(&self, client: &Client) -> usize {
        self.log.count_for(client)
    }

    /// The exact head bytes the client under test sent, in connection order.
    fn raw_heads(&self, client: &Client) -> Vec<Vec<u8>> {
        self.entries(client).into_iter().map(|e| e.head).collect()
    }

    fn entries(&self, client: &Client) -> Vec<ScriptedHit> {
        self.log
            .all()
            .into_iter()
            .filter(|r| client.describes(r))
            .map(|r| r.hit)
            .collect()
    }

    /// Requests for `target` that came from the client under test.
    ///
    /// The target says which request this was; the peer says who sent it. Both
    /// are needed: the listener is a loopback port any local process can reach,
    /// so a foreign request could carry any target a probe can guess, and a
    /// count of the target alone is not evidence about the client under test.
    fn hits_for_target(&self, client: &Client, target: &str) -> usize {
        self.entries(client)
            .into_iter()
            .filter(|e| e.target == target)
            .count()
    }

    /// `(peer, target)` for every request, in arrival order (diagnostics only).
    fn peer_log(&self) -> Vec<(String, String)> {
        self.log
            .all()
            .into_iter()
            .map(|r| (r.peer, r.hit.target))
            .collect()
    }

    /// Requests for `target` from any client: used for the Go oracle, which
    /// cannot report its sockets, so the target is the only marker available.
    fn hit_count_for_target(&self, target: &str) -> usize {
        self.log.matching(|e| e.target == target).len()
    }

    /// Every request recorded, whoever sent it. Diagnostics only.
    fn all_hits(&self) -> Vec<RawHit> {
        self.log.all().into_iter().map(|r| r.hit.hit).collect()
    }

    /// The requests carrying a marker of this test's own resources, from any
    /// client, with their head bytes: the Go oracle's form.
    fn entries_matching(&self, markers: &Markers) -> Vec<ScriptedHit> {
        self.log
            .all()
            .into_iter()
            .map(|r| r.hit)
            .filter(|entry| markers.names(&entry.target))
            .collect()
    }
}

impl Drop for ScriptedOrigin {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
    }
}

/// The request target (the middle field) of a stored request line.
fn request_target(first_line: &[u8]) -> &[u8] {
    first_line.split(|b| *b == b' ').nth(1).unwrap_or(b"")
}

fn serve_scripted(
    conn: TcpStream,
    script: &(dyn Fn(&RawHit) -> Vec<Step> + Send + Sync),
    log: &Log<ScriptedHit>,
) {
    let _ = conn.set_nodelay(true);
    let peer = peer_of(conn.peer_addr().ok());
    let own = own_peer(&conn);
    if conn.set_read_timeout(Some(CLIENT_READ_TIMEOUT)).is_err() {
        return;
    }
    let mut reader = BufReader::new(conn.try_clone().unwrap());
    let Some((hit, raw)) = read_head_bytes_capturing(&mut reader) else {
        return;
    };
    let target = String::from_utf8_lossy(request_target(&hit.first_line)).into_owned();
    if std::env::var_os("VOD_TEST_ORIGIN_TRACE").is_some() {
        eprintln!("ORIGIN request peer={peer} target={target}");
    }
    log.push(
        &peer,
        own,
        ScriptedHit {
            peer: peer.clone(),
            target,
            hit: hit.clone(),
            head: raw,
        },
    );
    let mut w = conn;
    for step in script(&hit) {
        match step {
            Step::Sleep(d) => std::thread::sleep(d),
            Step::Write(bytes) | Step::WireRaw(bytes) | Step::WireTcp(bytes) => {
                if w.write_all(&bytes).is_err() {
                    return;
                }
                let _ = w.flush();
            }
            Step::Close => {
                let _ = w.shutdown(std::net::Shutdown::Both);
                return;
            }
        }
    }
    let _ = w.flush();
    let _ = w.shutdown(std::net::Shutdown::Both);
}

// ---- a scripted TLS origin for the raw `https` route ------------------------

/// The rustls server configuration for one of the embedded test certificates.
/// The provider is installed once per process; installing it twice is harmless
/// and reqwest may already have done so.
fn tls_server_config(cert_pem: &str, key_pem: &str) -> Arc<ServerConfig> {
    static PROVIDER: OnceLock<()> = OnceLock::new();
    PROVIDER.get_or_init(|| {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    });
    let cert = CertificateDer::from_pem_slice(cert_pem.as_bytes()).expect("test certificate");
    let key = PrivateKeyDer::from_pem_slice(key_pem.as_bytes()).expect("test key");
    Arc::new(
        ServerConfig::builder()
            .with_no_client_auth()
            .with_single_cert(vec![cert], key)
            .expect("test TLS config"),
    )
}

/// One accepted connection at a scripted origin: who connected, whether the
/// peer opened with a TLS handshake, and (when it did) the SNI it carried.
/// Recorded so a failed count can name the connections it saw.
#[derive(Clone, Debug)]
struct AcceptRecord {
    peer: String,
    /// Whether the peer is a socket owned by this test process.
    own: bool,
    tls: bool,
    sni: Option<String>,
}

/// A TLS origin that records the request head it received and answers with the
/// bytes a test scripts. Used for the raw `https` route: the port must verify
/// the certificate before this origin ever sees a request line, so a hit is
/// proof that TLS was terminated by the port itself.
///
/// Every accept and every request is recorded with the peer that sent it: a
/// loopback port is machine-wide, so a count of handshakes or requests says
/// "somebody reached this port", not "the client under test did" (see
/// [`super::testpeers`]).
struct TlsScriptedOrigin {
    port: u16,
    /// The request head the client under test sent, per connection.
    requests: Log<RawHit>,
    /// Every accepted connection, in arrival order.
    accepts: Log<AcceptRecord>,
    stop: Arc<AtomicBool>,
}

impl TlsScriptedOrigin {
    fn start(
        cert_pem: &str,
        key_pem: &str,
        script: impl Fn(&RawHit) -> Vec<Step> + Send + Sync + 'static,
    ) -> TlsScriptedOrigin {
        let config = tls_server_config(cert_pem, key_pem);
        let script: Arc<dyn Fn(&RawHit) -> Vec<Step> + Send + Sync> = Arc::new(script);
        Self::spawn(Some(config), Some(script))
    }

    /// Accept TCP and never speak TLS: a stalled handshake the client must end
    /// at its own deadline or on cancellation.
    fn start_stalling() -> TlsScriptedOrigin {
        Self::spawn(None, None)
    }

    fn spawn(
        config: Option<Arc<ServerConfig>>,
        script: Option<Arc<dyn Fn(&RawHit) -> Vec<Step> + Send + Sync>>,
    ) -> TlsScriptedOrigin {
        Self::spawn_on("127.0.0.1:0", config, script)
    }

    /// The same origin on an explicit address, so a test can put one port
    /// number on both loopback families (what a name resolving to `[::1]` and
    /// `127.0.0.1` reaches).
    fn spawn_on(
        addr: &str,
        config: Option<Arc<ServerConfig>>,
        script: Option<Arc<dyn Fn(&RawHit) -> Vec<Step> + Send + Sync>>,
    ) -> TlsScriptedOrigin {
        let ln = TcpListener::bind(addr).expect("TLS scripted origin listener");
        Self::from_listener(ln, config, script)
    }

    /// Serve on an already-bound listener, so two origins can share one port
    /// number on different addresses.
    fn from_listener(
        ln: TcpListener,
        config: Option<Arc<ServerConfig>>,
        script: Option<Arc<dyn Fn(&RawHit) -> Vec<Step> + Send + Sync>>,
    ) -> TlsScriptedOrigin {
        testpeers::ensure_prober();
        let port = ln.local_addr().unwrap().port();
        let requests: Log<RawHit> = Log::new();
        let accepts: Log<AcceptRecord> = Log::new();
        let stop = Arc::new(AtomicBool::new(false));
        let (r, a, s) = (requests.clone(), accepts.clone(), stop.clone());
        std::thread::spawn(move || {
            for conn in ln.incoming() {
                if s.load(Ordering::SeqCst) {
                    return;
                }
                let Ok(conn) = conn else { continue };
                match (config.clone(), script.clone()) {
                    (Some(config), Some(script)) => {
                        let (r, a) = (r.clone(), a.clone());
                        std::thread::spawn(move || {
                            serve_tls_scripted(conn, config, &*script, &r, &a)
                        });
                    }
                    _ => {
                        let a = a.clone();
                        std::thread::spawn(move || serve_tls_stalled(conn, &a));
                    }
                }
            }
        });
        TlsScriptedOrigin {
            port,
            requests,
            accepts,
            stop,
        }
    }

    /// A URL whose Go target the URL crate would rewrite (literal dot
    /// segments), so the hop takes the raw transport.
    fn url(&self, host: &str, target: &str) -> String {
        format!("https://{host}:{}{target}", self.port)
    }

    fn port(&self) -> u16 {
        self.port
    }

    fn addr(&self) -> std::net::SocketAddr {
        format!("127.0.0.1:{}", self.port).parse().unwrap()
    }

    /// The requests the client under test made, in arrival order.
    fn hits(&self, client: &Client) -> Vec<RawHit> {
        self.requests.for_client(client)
    }

    fn hit_count(&self, client: &Client) -> usize {
        self.requests.count_for(client)
    }

    /// Connections from the client under test that began a TLS handshake,
    /// whether or not a request head followed.
    ///
    /// This is the attributable form of a handshake count: a bare count says
    /// only that someone reached the port, and any local process -- a probe, a
    /// dev-server detector, another test run -- can do that. A TLS client always
    /// opens with a handshake record, so requiring one still keeps the property
    /// these tests are about: the platform verifier was reached and certificate
    /// verification is what failed.
    fn handshakes_for(&self, client: &Client) -> usize {
        self.accepts
            .for_client(client)
            .into_iter()
            .filter(|a| a.tls)
            .count()
    }

    /// Requests from the client under test.
    fn requests_for(&self, client: &Client) -> usize {
        self.requests.count_for(client)
    }

    /// Every accepted connection in arrival order (diagnostics only).
    fn accepts(&self) -> Vec<AcceptRecord> {
        self.accepts.all().into_iter().map(|r| r.hit).collect()
    }

    /// Accepts whose peer the client under test cannot account for: traffic that
    /// is reported in failure messages and never counted.
    fn foreign_accepts(&self, client: &Client) -> Vec<AcceptRecord> {
        self.accepts
            .foreign(client)
            .into_iter()
            .map(|r| r.hit)
            .collect()
    }

    /// Every request recorded, whoever sent it (diagnostics only).
    fn all_hits(&self) -> Vec<RawHit> {
        self.requests.all().into_iter().map(|r| r.hit).collect()
    }

    fn len(&self) -> usize {
        self.requests.len()
    }

    /// The requests from index `at` on that the client under test made.
    fn hits_since(&self, at: usize, client: &Client) -> Vec<RawHit> {
        self.requests.since_for(at, client)
    }

    /// The requests from index `at` on that carry a marker of this test's own
    /// resources: the Go oracle's form.
    fn hits_since_matching(&self, at: usize, markers: &Markers) -> Vec<RawHit> {
        self.requests.since_matching(at, |hit| {
            markers.names(&String::from_utf8_lossy(&hit.first_line))
        })
    }
}

impl Drop for TlsScriptedOrigin {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
    }
}

fn serve_tls_scripted(
    conn: TcpStream,
    config: Arc<ServerConfig>,
    script: &(dyn Fn(&RawHit) -> Vec<Step> + Send + Sync),
    requests: &Log<RawHit>,
    accepts: &Log<AcceptRecord>,
) {
    let _ = conn.set_nodelay(true);
    let peer = peer_of(conn.peer_addr().ok());
    let own = own_peer(&conn);
    if !count_if_tls_handshake(&conn, &peer, own, accepts) {
        return;
    }
    if conn.set_read_timeout(Some(CLIENT_READ_TIMEOUT)).is_err() {
        return;
    }
    let Ok(session) = ServerConnection::new(config) else {
        return;
    };
    let mut reader = BufReader::new(StreamOwned::new(session, conn));
    let Some(hit) = read_head_bytes(&mut reader) else {
        return;
    };
    requests.push(&peer, own, hit.clone());
    let mut tls = reader.into_inner();
    for step in script(&hit) {
        match step {
            Step::Sleep(d) => std::thread::sleep(d),
            Step::Write(bytes) => {
                if tls.write_all(&bytes).is_err() {
                    return;
                }
                let _ = tls.flush();
            }
            // Bypasses the session on purpose: the bytes are already framed
            // records, and a partial one makes the peer close mid-record.
            Step::WireRaw(bytes) | Step::WireTcp(bytes) => {
                if tls.sock.write_all(&bytes).is_err() {
                    return;
                }
                let _ = tls.sock.flush();
            }
            Step::Close => {
                let _ = tls.sock.shutdown(std::net::Shutdown::Both);
                return;
            }
        }
    }
    let _ = tls.flush();
    let _ = tls.sock.shutdown(std::net::Shutdown::Both);
}

/// Hold a TCP connection open without ever writing a TLS record, so the
/// client's handshake can only end at its own deadline.
fn serve_tls_stalled(conn: TcpStream, accepts: &Log<AcceptRecord>) {
    let _ = conn.set_nodelay(true);
    let peer = peer_of(conn.peer_addr().ok());
    let own = own_peer(&conn);
    let _ = count_if_tls_handshake(&conn, &peer, own, accepts);
    let _ = conn.set_read_timeout(None);
    std::thread::sleep(Duration::from_secs(3));
    let _ = conn.shutdown(std::net::Shutdown::Both);
}

/// Record the connection with who opened it and whether the peer begins with a
/// TLS handshake record, and say whether this is one.
///
/// A TLS client's first bytes are a handshake record header: content type
/// `0x16`, major version `0x03`, minor version `0x01`..=`0x04` (a ClientHello
/// carries the legacy `0x0301` record version even for TLS 1.3). `peek` is
/// non-consuming: the header is still there for rustls.
///
/// Every accept is recorded with its peer address and, for a handshake, the SNI
/// it carried, so a count that disagrees with the test can say which connections
/// it saw -- and so the count itself can be taken over one client's peers.
fn count_if_tls_handshake(
    conn: &TcpStream,
    peer: &str,
    own: bool,
    accepts: &Log<AcceptRecord>,
) -> bool {
    let first = peek_first_bytes(conn);
    let tls = first.len() >= 3
        && first[0] == 0x16
        && first[1] == 0x03
        && (0x01..=0x04).contains(&first[2]);
    let sni = if tls {
        parse_client_hello_sni(&first)
    } else {
        None
    };
    accepts.push(
        peer,
        own,
        AcceptRecord {
            peer: peer.to_string(),
            own,
            tls,
            sni,
        },
    );
    tls
}

/// The printed form of a peer address, so accepts recorded at different times
/// are comparable with the addresses a child reported.
fn peer_of(addr: Option<std::net::SocketAddr>) -> String {
    addr.map(|a| a.to_string())
        .unwrap_or_else(|| "<unknown>".to_string())
}

/// The peer's first bytes, peeked without consuming them. Waits for at least
/// three bytes (a TLS record header) or the deadline, then returns everything
/// the kernel has queued, so a ClientHello that arrives in several writes is
/// classified from its start rather than from a short first read.
fn peek_first_bytes(conn: &TcpStream) -> Vec<u8> {
    const PEEK_TIMEOUT: Duration = Duration::from_millis(250);
    // Long enough that a client starved between `connect` and its ClientHello
    // is still classified from the record it eventually writes. A silent peer
    // is not what any test relies on here.
    const PEEK_DEADLINE: Duration = Duration::from_secs(60);
    if conn.set_read_timeout(Some(PEEK_TIMEOUT)).is_err() {
        return Vec::new();
    }
    let deadline = Instant::now() + PEEK_DEADLINE;
    let mut buf = [0u8; 1024];
    loop {
        match conn.peek(&mut buf) {
            Ok(0) => return Vec::new(),
            Ok(n) => {
                if n >= 3 || Instant::now() >= deadline {
                    return buf[..n].to_vec();
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                if Instant::now() >= deadline {
                    return Vec::new();
                }
            }
            Err(_) => return Vec::new(),
        }
    }
}

/// The server name (SNI) carried by a TLS ClientHello, if any. `None` for a
/// client that sent no `server_name` extension (an IP-literal target sends no
/// SNI), which is itself the diagnostic.
fn parse_client_hello_sni(buf: &[u8]) -> Option<String> {
    // Record header (5) + handshake header (4).
    let hs = buf.get(5..)?;
    if hs.first()? != &0x01 {
        return None;
    }
    let mut p: usize = 4; // type + 3-byte length
    p = p.checked_add(2 + 32)?; // legacy version + random
    let sid = *hs.get(p)? as usize;
    p = p.checked_add(1 + sid)?;
    let cis = u16::from_be_bytes([*hs.get(p)?, *hs.get(p + 1)?]) as usize;
    p = p.checked_add(2 + cis)?;
    let comp = *hs.get(p)? as usize;
    p = p.checked_add(1 + comp)?;
    let total = u16::from_be_bytes([*hs.get(p)?, *hs.get(p + 1)?]) as usize;
    p = p.checked_add(2)?;
    let end = p.checked_add(total)?.min(hs.len());
    while p.checked_add(4)? <= end {
        let ty = u16::from_be_bytes([hs[p], hs[p + 1]]);
        let len = u16::from_be_bytes([hs[p + 2], hs[p + 3]]) as usize;
        p = p.checked_add(4)?;
        let data = hs.get(p..p.checked_add(len)?)?;
        if ty == 0 {
            let list = u16::from_be_bytes([*data.first()?, *data.get(1)?]) as usize;
            let mut q: usize = 2;
            let list_end = (2 + list).min(data.len());
            while q.checked_add(3)? <= list_end {
                let name_type = data[q];
                let name_len = u16::from_be_bytes([data[q + 1], data[q + 2]]) as usize;
                q += 3;
                if name_type == 0 {
                    let name = data.get(q..q.checked_add(name_len)?)?;
                    return Some(String::from_utf8_lossy(name).into_owned());
                }
                q = q.checked_add(name_len)?;
            }
            return None;
        }
        p = p.checked_add(len)?;
    }
    None
}

/// One byte-script for a raw origin or a TLS proxy double: the shared 206 range
/// response for a recorded request.
fn raw_range_bytes(data: &[u8]) -> impl Fn(&RawHit) -> Vec<u8> + Send + Sync + 'static {
    let data = data.to_vec();
    move |hit| {
        let headers: Vec<(String, String)> = hit
            .headers
            .iter()
            .map(|(name, value)| {
                (
                    String::from_utf8_lossy(name).into_owned(),
                    String::from_utf8_lossy(value).into_owned(),
                )
            })
            .collect();
        let (head, body) = range_response(&data, &headers);
        let mut out = head.into_bytes();
        out.extend_from_slice(&body);
        out
    }
}

/// The shared-origin range response over TLS for a recorded request.
fn raw_range_script(data: &[u8]) -> impl Fn(&RawHit) -> Vec<Step> + Send + Sync + 'static {
    let bytes = raw_range_bytes(data);
    move |hit| vec![Step::Write(bytes(hit))]
}

/// A two-request script for the header-order test: the open asks for a 64-byte
/// window and is answered with a short 32-byte window and an ETag, so the
/// client's 64-byte read must fetch again with `If-Match` set. The refetch is
/// the request whose header order this test pins.
fn two_window_script(data: Vec<u8>) -> impl Fn(&RawHit) -> Vec<Step> + Send + Sync + 'static {
    move |hit| {
        let first = hit.header("if-match").is_empty();
        let (end, body) = if first {
            (31, data[..32].to_vec())
        } else {
            (63, data.clone())
        };
        let head = format!(
            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-{end}/1000\r\nContent-Length: {}\r\nETag: \"v1\"\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let mut out = head.into_bytes();
        out.extend_from_slice(&body);
        vec![Step::Write(out), Step::Close]
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ProxyHit {
    method: String,
    target: String,
    authorization: String,
    host: String,
    range: String,
    if_match: String,
    referer: String,
}

/// A forward proxy that also accepts CONNECT. A forwarded request is sent to
/// `route(&target)`; the requested authority is only recorded when the test
/// domain does not resolve. `tunnel` makes CONNECT open a real bidirectional
/// tunnel to that destination (needed to reach a TLS origin through the
/// proxy); without it, CONNECT answers 200 and closes at once, which fails the
/// client's TLS handshake — enough for tests that only inspect the CONNECT.
///
/// Requests are recorded with the peer that sent them: a proxy port is
/// machine-wide, and a local tool probing every new localhost port sends a
/// `GET /` a bare hit count would attribute to the client under test.
struct ForwardProxy {
    port: u16,
    hits: Log<ProxyHit>,
    /// The local address of each connection this proxy opened to its upstream.
    /// An origin reached through a tunnel sees the *proxy's* socket, not the
    /// client's, so this is the set that attributes the origin's handshakes.
    upstreams: Log<std::net::SocketAddr>,
    stop: Arc<AtomicBool>,
}

impl ForwardProxy {
    fn start(forward_to: std::net::SocketAddr) -> ForwardProxy {
        ForwardProxy::start_routed(forward_to, false, HashMap::new())
    }

    /// A proxy whose CONNECT requests are real tunnels. `routes` maps a
    /// `host:port` authority to the address that authority is served at;
    /// anything unlisted goes to `forward_to`.
    fn start_tunnelling(
        forward_to: std::net::SocketAddr,
        routes: HashMap<String, std::net::SocketAddr>,
    ) -> ForwardProxy {
        ForwardProxy::start_routed(forward_to, true, routes)
    }

    fn start_routed(
        forward_to: std::net::SocketAddr,
        tunnel: bool,
        routes: HashMap<String, std::net::SocketAddr>,
    ) -> ForwardProxy {
        testpeers::ensure_prober();
        let ln = TcpListener::bind("127.0.0.1:0").expect("proxy listener");
        let port = ln.local_addr().unwrap().port();
        let hits = Log::new();
        let upstreams: Log<std::net::SocketAddr> = Log::new();
        let stop = Arc::new(AtomicBool::new(false));
        let routes = Arc::new(routes);
        let (h, up, s, r) = (
            hits.clone(),
            upstreams.clone(),
            stop.clone(),
            routes.clone(),
        );
        std::thread::spawn(move || {
            for conn in ln.incoming() {
                if s.load(Ordering::SeqCst) {
                    return;
                }
                let Ok(conn) = conn else { continue };
                let (h, up, r) = (h.clone(), up.clone(), r.clone());
                std::thread::spawn(move || serve_proxy(conn, forward_to, &r, tunnel, &h, &up));
            }
        });
        ForwardProxy {
            port,
            hits,
            upstreams,
            stop,
        }
    }

    fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    /// The proxy URL as an empty userinfo (`Proxy-Authorization: Basic Og==`).
    fn url_with_empty_userinfo(&self) -> String {
        format!("http://@127.0.0.1:{}", self.port)
    }

    fn url_with_auth(&self, user: &str, pass: &str) -> String {
        format!("http://{user}:{pass}@127.0.0.1:{}", self.port)
    }

    /// The requests the client under test made, in arrival order.
    fn hits(&self, client: &Client) -> Vec<ProxyHit> {
        self.hits.for_client(client)
    }

    fn hit_count(&self, client: &Client) -> usize {
        self.hits.count_for(client)
    }

    fn clear(&self) {
        self.hits.clear();
    }

    /// The peers this proxy's own upstream connections came from.
    fn upstream_peers(&self) -> Vec<std::net::SocketAddr> {
        self.upstreams.all().into_iter().map(|r| r.hit).collect()
    }

    /// Every request recorded, whoever sent it (diagnostics only).
    fn all_hits(&self) -> Vec<ProxyHit> {
        self.hits.all().into_iter().map(|r| r.hit).collect()
    }

    /// Requests carrying a marker of this test's own resources, from any client:
    /// the form used for the Go oracle, which cannot report its sockets.
    fn hits_matching(&self, keep: impl Fn(&ProxyHit) -> bool) -> Vec<ProxyHit> {
        self.hits.matching(keep)
    }

    fn len(&self) -> usize {
        self.hits.len()
    }

    /// The requests from index `at` on that the client under test made.
    fn hits_since(&self, at: usize, client: &Client) -> Vec<ProxyHit> {
        self.hits.since_for(at, client)
    }

    /// The requests from index `at` on that carry a marker of this test's own
    /// resources: the Go oracle's form.
    fn hits_since_matching(&self, at: usize, markers: &Markers) -> Vec<ProxyHit> {
        self.hits
            .since_matching(at, |hit| markers.names(&hit.target))
    }

    /// Every request from index `at` on, whoever sent it (diagnostics only).
    fn hits_since_all(&self, at: usize) -> Vec<ProxyHit> {
        self.hits
            .all()
            .into_iter()
            .skip(at)
            .map(|r| r.hit)
            .collect()
    }
}

impl Drop for ForwardProxy {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
    }
}

fn serve_proxy(
    conn: TcpStream,
    forward_to: std::net::SocketAddr,
    routes: &HashMap<String, std::net::SocketAddr>,
    tunnel: bool,
    hits: &Log<ProxyHit>,
    upstreams: &Log<std::net::SocketAddr>,
) {
    let _ = conn.set_nodelay(true);
    let peer = peer_of(conn.peer_addr().ok());
    let own = own_peer(&conn);
    if conn.set_read_timeout(Some(CLIENT_READ_TIMEOUT)).is_err() {
        return;
    }
    let mut reader = BufReader::new(conn.try_clone().unwrap());
    let Some((first, headers)) = read_head(&mut reader) else {
        return;
    };
    let hit = proxy_hit_of(&first, &headers);
    let (method, target) = (hit.method.clone(), hit.target.clone());
    hits.push(&peer, own, hit);
    let mut client = conn;
    if method == "CONNECT" {
        if !tunnel {
            // Refuse to tunnel and close at once: the client's TLS handshake
            // then fails, which is all such a test needs.
            let _ = client.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n");
            let _ = client.flush();
            std::thread::sleep(Duration::from_millis(50));
            let _ = client.shutdown(std::net::Shutdown::Both);
            return;
        }
        let dest = routes.get(&target).copied().unwrap_or(forward_to);
        let Ok(upstream) = TcpStream::connect(dest) else {
            let _ = client.write_all(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\n\r\n");
            return;
        };
        if let Ok(local) = upstream.local_addr() {
            upstreams.push(&local.to_string(), true, local);
        }
        let _ = upstream.set_nodelay(true);
        if client
            .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
            .and_then(|_| client.flush())
            .is_err()
        {
            return;
        }
        let mut upstream_read = upstream.try_clone().unwrap();
        let mut client_write = client.try_clone().unwrap();
        let pump_upstream = std::thread::spawn(move || {
            let _ = std::io::copy(&mut upstream_read, &mut client_write);
            let _ = client_write.shutdown(std::net::Shutdown::Both);
        });
        let mut client_read = client.try_clone().unwrap();
        let mut upstream_write = upstream;
        let _ = std::io::copy(&mut client_read, &mut upstream_write);
        let _ = upstream_write.shutdown(std::net::Shutdown::Both);
        let _ = pump_upstream.join();
        return;
    }
    let dest = routes.get(&target).copied().unwrap_or(forward_to);
    let Ok(url) = reqwest::Url::parse(&target) else {
        let _ = client.write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n");
        return;
    };
    let path = match url.query() {
        Some(q) => format!("{}?{}", url.path(), q),
        None => url.path().to_string(),
    };
    let mut origin = match TcpStream::connect(dest) {
        Ok(c) => c,
        Err(_) => {
            let _ = client.write_all(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\n\r\n");
            return;
        }
    };
    // The origin sees this socket, not the client's: record it so an origin
    // behind the proxy can attribute its requests to the run that used it.
    if let Ok(local) = origin.local_addr() {
        upstreams.push(&local.to_string(), true, local);
    }
    let mut head = format!("{method} {path} HTTP/1.1\r\n");
    for (name, value) in &headers {
        if name == "proxy-authorization" || name == "proxy-connection" || name == "connection" {
            continue;
        }
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("Connection: close\r\n\r\n");
    let _ = origin.write_all(head.as_bytes());
    let mut origin_reader = BufReader::new(origin.try_clone().unwrap());
    let mut buf = [0u8; 8192];
    loop {
        match origin_reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if client.write_all(&buf[..n]).is_err() {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    let _ = client.flush();
    let _ = client.shutdown(std::net::Shutdown::Both);
}

/// One recorded proxy request: method, target/authority and the headers the
/// hop must carry (and the ones an origin must never see).
fn proxy_hit_of(first: &str, headers: &[(String, String)]) -> ProxyHit {
    let mut parts = first.split_whitespace();
    ProxyHit {
        method: parts.next().unwrap_or("").to_string(),
        target: parts.next().unwrap_or("").to_string(),
        authorization: header(headers, "proxy-authorization").to_string(),
        host: header(headers, "host").to_string(),
        range: header(headers, "range").to_string(),
        if_match: header(headers, "if-match").to_string(),
        referer: header(headers, "referer").to_string(),
    }
}

/// A proxy that answers every request with one scripted head and records what
/// it received, or (with [`RejectingProxy::start_stalling`]) never answers at
/// all. Used for a 407, an interim answer to `CONNECT`, a `CONNECT` answer with
/// a framing error, and the `CONNECT` deadline.
///
/// Both the requests and the bare TCP connections are recorded with the peer
/// that opened them, so "this route opened no socket at all" is a claim about
/// the client under test and not about everything else on the machine.
struct RejectingProxy {
    port: u16,
    hits: Log<ProxyHit>,
    accepts: Log<()>,
    stop: Arc<AtomicBool>,
}

impl RejectingProxy {
    fn start(response: &'static [u8]) -> RejectingProxy {
        Self::start_scripted(Some(response))
    }

    /// Accept, record the request head, then hold the connection without
    /// writing anything until the client gives up.
    fn start_stalling() -> RejectingProxy {
        Self::start_scripted(None)
    }

    fn start_scripted(response: Option<&'static [u8]>) -> RejectingProxy {
        testpeers::ensure_prober();
        let ln = TcpListener::bind("127.0.0.1:0").expect("rejecting proxy listener");
        let port = ln.local_addr().unwrap().port();
        let hits = Log::new();
        let accepts: Log<()> = Log::new();
        let stop = Arc::new(AtomicBool::new(false));
        let (h, a, s) = (hits.clone(), accepts.clone(), stop.clone());
        std::thread::spawn(move || {
            for conn in ln.incoming() {
                if s.load(Ordering::SeqCst) {
                    return;
                }
                let Ok(conn) = conn else { continue };
                let peer = peer_of(conn.peer_addr().ok());
                a.push(&peer, own_peer(&conn), ());
                let h = h.clone();
                std::thread::spawn(move || serve_rejecting(conn, response, &h));
            }
        });
        RejectingProxy {
            port,
            hits,
            accepts,
            stop,
        }
    }

    fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    fn url_with_auth(&self, user: &str, pass: &str) -> String {
        format!("http://{user}:{pass}@127.0.0.1:{}", self.port)
    }

    fn url_with_empty_userinfo(&self) -> String {
        format!("http://@127.0.0.1:{}", self.port)
    }

    fn port(&self) -> u16 {
        self.port
    }

    /// The requests the client under test made, in arrival order.
    fn hits(&self, client: &Client) -> Vec<ProxyHit> {
        self.hits.for_client(client)
    }

    fn hit_count(&self, client: &Client) -> usize {
        self.hits.count_for(client)
    }

    /// TCP connections the client under test opened, whether or not a request
    /// head arrived: the proof that a refused route opened no socket at all.
    fn accept_count(&self, client: &Client) -> usize {
        self.accepts.count_for(client)
    }

    /// Every request recorded, whoever sent it (diagnostics only).
    fn all_hits(&self) -> Vec<ProxyHit> {
        self.hits.all().into_iter().map(|r| r.hit).collect()
    }
}

impl Drop for RejectingProxy {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
    }
}

fn serve_rejecting(conn: TcpStream, response: Option<&'static [u8]>, hits: &Log<ProxyHit>) {
    let _ = conn.set_nodelay(true);
    let peer = peer_of(conn.peer_addr().ok());
    let own = own_peer(&conn);
    if conn.set_read_timeout(Some(CLIENT_READ_TIMEOUT)).is_err() {
        return;
    }
    let mut reader = BufReader::new(conn.try_clone().unwrap());
    let Some((first, headers)) = read_head(&mut reader) else {
        return;
    };
    // This double is also used as an `https` proxy that accepts TCP and never
    // speaks TLS (`start_stalling`), where the client's ClientHello arrives on
    // the connection. A ClientHello is binary and the line reader splits it on
    // a stray LF, occasionally yielding something that looks like a head; a
    // recorded hit would then trip the "no head was sent before TLS"
    // assertion at random (~2% of runs measured). Only a real HTTP request
    // line is a hit; the scripted stall/response still happens either way.
    if is_http_request_line(&first) {
        hits.push(&peer, own, proxy_hit_of(&first, &headers));
    }
    let mut client = conn;
    match response {
        Some(bytes) => {
            let _ = client.write_all(bytes);
            let _ = client.flush();
            let _ = client.shutdown(std::net::Shutdown::Both);
        }
        None => {
            // Long enough for a request timeout or a cancellation to win; the
            // client closes its side of the connection when it gives up.
            std::thread::sleep(Duration::from_secs(2));
            let _ = client.shutdown(std::net::Shutdown::Both);
        }
    }
}

/// Whether a parsed first line is an HTTP/1 request line.
///
/// Used by the doubles that can receive a TLS ClientHello on a connection whose
/// bytes are not HTTP at all: only a method token, a target and an HTTP/1
/// version separated by single spaces can be a request.
fn is_http_request_line(first: &str) -> bool {
    let mut parts = first.split(' ');
    let (Some(method), Some(target), Some(version), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    !method.is_empty()
        && method.len() <= 20
        && method.bytes().all(|b| b.is_ascii_uppercase())
        && !target.is_empty()
        && version.starts_with("HTTP/1.")
}

/// Whether the platform resolver accepts this spelling and yields an address.
/// Used to skip a numeric/uppercase host form on a host whose `getaddrinfo`
/// does not understand it: Go uses the same resolver, so both sides fail
/// identically there and there is no wire form to compare.
fn resolves(host: &str, port: u16) -> bool {
    (host, port)
        .to_socket_addrs()
        .map(|mut addrs| addrs.next().is_some())
        .unwrap_or(false)
}

/// A TCP port with nothing listening, for connection-refused tests.
fn closed_port() -> u16 {
    let ln = TcpListener::bind("127.0.0.1:0").expect("closed port");
    ln.local_addr().unwrap().port()
}

fn non_loopback_ipv4() -> Option<IpAddr> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect(("192.0.2.1", 9)).ok()?;
    match socket.local_addr().ok()?.ip() {
        ip @ IpAddr::V4(_) if !ip.is_loopback() && !ip.is_unspecified() => Some(ip),
        _ => None,
    }
}

// ---- a minimal SOCKS5 server ------------------------------------------------

#[derive(Clone, Debug)]
struct SocksHit {
    atyp: u8,
    addr: String,
    port: u16,
    user: String,
    pass: String,
}

/// How the test SOCKS server answers, beyond a normal negotiation.
#[derive(Clone)]
enum SocksBehavior {
    /// Username/password when the server was configured with credentials and
    /// the client offered method 2, otherwise no authentication.
    Normal,
    /// Answer the greeting with this method whatever was offered.
    Method(u8),
    /// Negotiate normally, then answer the `CONNECT` command with these raw
    /// bytes instead of a success reply.
    Reply(Vec<u8>),
    /// Negotiate normally, then hold the connection open without the
    /// `CONNECT` reply: only a client deadline or cancellation can end it.
    Stall,
    /// Accept the TCP connection and never read a byte.
    StallBeforeGreeting,
}

/// A SOCKS5 proxy that records the handshake and tunnels to `forward_to`.
/// It understands no-auth and username/password, so it can be pointed at both
/// clients with the same environment, and it can be told to answer abnormally
/// for the failure paths.
///
/// Every greeting and every `CONNECT` is recorded with the peer that sent it, as
/// is every accepted TCP connection: a loopback port is machine-wide, so only
/// the peers the client under test reported dialling from may be counted.
struct SocksProxy {
    port: u16,
    hits: Log<SocksHit>,
    /// Every greeting as received, method list included: the proof of which
    /// authentication methods a client offers for a given proxy URL.
    greetings: Log<Vec<u8>>,
    accepts: Log<()>,
    stop: Arc<AtomicBool>,
}

impl SocksProxy {
    fn start(forward_to: std::net::SocketAddr, auth: Option<(&str, &str)>) -> SocksProxy {
        Self::start_behavior(forward_to, auth, SocksBehavior::Normal)
    }

    fn start_behavior(
        forward_to: std::net::SocketAddr,
        auth: Option<(&str, &str)>,
        behavior: SocksBehavior,
    ) -> SocksProxy {
        testpeers::ensure_prober();
        let ln = TcpListener::bind("127.0.0.1:0").expect("socks listener");
        let port = ln.local_addr().unwrap().port();
        let hits = Log::new();
        let greetings = Log::new();
        let acceptsid = Log::new();
        let stop = Arc::new(AtomicBool::new(false));
        let (h, g, a, s) = (
            hits.clone(),
            greetings.clone(),
            acceptsid.clone(),
            stop.clone(),
        );
        let auth = auth.map(|(u, p)| (u.to_string(), p.to_string()));
        std::thread::spawn(move || {
            for conn in ln.incoming() {
                if s.load(Ordering::SeqCst) {
                    return;
                }
                let Ok(conn) = conn else { continue };
                let peer = peer_of(conn.peer_addr().ok());
                a.push(&peer, own_peer(&conn), ());
                let (h, g) = (h.clone(), g.clone());
                let a = auth.clone();
                let b = behavior.clone();
                std::thread::spawn(move || serve_socks(conn, forward_to, a, b, &h, &g));
            }
        });
        SocksProxy {
            port,
            hits,
            greetings,
            accepts: acceptsid,
            stop,
        }
    }

    fn url(&self, scheme: &str) -> String {
        format!("{scheme}://127.0.0.1:{}", self.port)
    }

    fn url_with_auth(&self) -> String {
        format!("socks5://user:supersecret@127.0.0.1:{}", self.port)
    }

    fn url_with_userinfo(&self, userinfo: &str) -> String {
        format!("socks5://{userinfo}@127.0.0.1:{}", self.port)
    }

    /// The `CONNECT` commands the client under test sent, in arrival order.
    fn hits(&self, client: &Client) -> Vec<SocksHit> {
        self.hits.for_client(client)
    }

    fn hit_count(&self, client: &Client) -> usize {
        self.hits.count_for(client)
    }

    /// The greetings the client under test sent.
    fn greetings(&self, client: &Client) -> Vec<Vec<u8>> {
        self.greetings.for_client(client)
    }

    fn greetings_len(&self) -> usize {
        self.greetings.len()
    }

    /// The SOCKS5 greetings recorded from index `at` on: the Go oracle's form.
    ///
    /// A version byte of 5 is what makes the bytes a greeting at all; a local
    /// probe's plaintext head starts with its method, so it is not one and is
    /// never counted as Go's.
    fn socks5_greetings_since(&self, at: usize) -> Vec<Vec<u8>> {
        self.greetings
            .since_matching(at, |greeting| greeting.first() == Some(&5))
    }

    fn clear(&self) {
        self.hits.clear();
        self.greetings.clear();
        self.accepts.clear();
    }

    /// TCP connections the client under test opened, whether or not a greeting
    /// arrived.
    fn accept_count(&self, client: &Client) -> usize {
        self.accepts.count_for(client)
    }

    /// Every `CONNECT` recorded, whoever sent it (diagnostics only).
    fn all_hits(&self) -> Vec<SocksHit> {
        self.hits.all().into_iter().map(|r| r.hit).collect()
    }

    fn len(&self) -> usize {
        self.hits.len()
    }

    /// The `CONNECT` commands from index `at` on that the client under test
    /// made.
    fn hits_since(&self, at: usize, client: &Client) -> Vec<SocksHit> {
        self.hits.since_for(at, client)
    }

    /// The `CONNECT` commands from any client whose address names one of this
    /// test's own resources: the Go oracle's form.
    fn hits_matching(&self, keep: impl Fn(&SocksHit) -> bool) -> Vec<SocksHit> {
        self.hits.matching(keep)
    }

    /// The `CONNECT` commands from index `at` on that name this test's own
    /// resources: the Go oracle's form.
    fn hits_since_matching(&self, at: usize, markers: &Markers) -> Vec<SocksHit> {
        self.hits.since_matching(at, |hit| {
            markers.names(&format!("{}:{}", hit.addr, hit.port))
        })
    }
}

impl Drop for SocksProxy {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
    }
}

fn serve_socks(
    mut conn: TcpStream,
    forward_to: std::net::SocketAddr,
    auth: Option<(String, String)>,
    behavior: SocksBehavior,
    hits: &Log<SocksHit>,
    greetings: &Log<Vec<u8>>,
) {
    let _ = conn.set_nodelay(true);
    let peer = peer_of(conn.peer_addr().ok());
    let own = own_peer(&conn);
    if matches!(behavior, SocksBehavior::StallBeforeGreeting) {
        std::thread::sleep(Duration::from_secs(3));
        let _ = conn.shutdown(std::net::Shutdown::Both);
        return;
    }
    if conn.set_read_timeout(Some(CLIENT_READ_TIMEOUT)).is_err() {
        return;
    }
    let mut head = [0u8; 2];
    if conn.read_exact(&mut head).is_err() {
        return;
    }
    let mut greeting = head.to_vec();
    if head[0] != 5 {
        greetings.push(&peer, own, greeting);
        return;
    }
    let mut methods = vec![0u8; head[1] as usize];
    if conn.read_exact(&mut methods).is_err() {
        return;
    }
    greeting.extend_from_slice(&methods);
    greetings.push(&peer, own, greeting);
    let method = match behavior {
        SocksBehavior::Method(m) => m,
        _ => {
            if auth.is_some() && methods.contains(&2) {
                2
            } else if methods.contains(&0) {
                0
            } else if methods.contains(&2) {
                2
            } else {
                0xff
            }
        }
    };
    if conn.write_all(&[5, method]).is_err() || method == 0xff {
        return;
    }

    let mut user = String::new();
    let mut pass = String::new();
    if method == 2 {
        let mut v = [0u8; 2];
        if conn.read_exact(&mut v).is_err() || v[0] != 1 {
            return;
        }
        let mut ub = vec![0u8; v[1] as usize];
        if conn.read_exact(&mut ub).is_err() {
            return;
        }
        let mut pl = [0u8; 1];
        if conn.read_exact(&mut pl).is_err() {
            return;
        }
        let mut pb = vec![0u8; pl[0] as usize];
        if conn.read_exact(&mut pb).is_err() {
            return;
        }
        user = String::from_utf8_lossy(&ub).into_owned();
        pass = String::from_utf8_lossy(&pb).into_owned();
        let ok = auth.as_ref().is_some_and(|(u, p)| u == &user && p == &pass);
        let _ = conn.write_all(&[1, if ok { 0 } else { 1 }]);
        if !ok {
            return;
        }
    }

    let mut req = [0u8; 4];
    if conn.read_exact(&mut req).is_err() || req[0] != 5 || req[1] != 1 {
        return;
    }
    let atyp = req[3];
    let addr = match atyp {
        1 => {
            let mut b = [0u8; 4];
            if conn.read_exact(&mut b).is_err() {
                return;
            }
            IpAddr::from(b).to_string()
        }
        3 => {
            let mut l = [0u8; 1];
            if conn.read_exact(&mut l).is_err() {
                return;
            }
            let mut b = vec![0u8; l[0] as usize];
            if conn.read_exact(&mut b).is_err() {
                return;
            }
            String::from_utf8_lossy(&b).into_owned()
        }
        4 => {
            let mut b = [0u8; 16];
            if conn.read_exact(&mut b).is_err() {
                return;
            }
            IpAddr::from(b).to_string()
        }
        _ => return,
    };
    let mut pb = [0u8; 2];
    if conn.read_exact(&mut pb).is_err() {
        return;
    }
    let port = u16::from_be_bytes(pb);
    // An address the proxy "resolves": any name (remote DNS), which is what Go
    // sends for a `socks5` and a `socks5h` URL alike. An IP is dialled as is.
    let dial = if addr.parse::<IpAddr>().is_err() {
        forward_to.to_string()
    } else {
        format!("{addr}:{port}")
    };
    hits.push(
        &peer,
        own,
        SocksHit {
            atyp,
            addr,
            port,
            user,
            pass,
        },
    );

    if let SocksBehavior::Reply(bytes) = behavior {
        let _ = conn.write_all(&bytes);
        let _ = conn.flush();
        let _ = conn.shutdown(std::net::Shutdown::Both);
        return;
    }
    if matches!(behavior, SocksBehavior::Stall) {
        std::thread::sleep(Duration::from_secs(3));
        let _ = conn.shutdown(std::net::Shutdown::Both);
        return;
    }
    let Ok(mut target) = TcpStream::connect(dial) else {
        let _ = conn.write_all(&[5, 5, 0, 1, 0, 0, 0, 0, 0, 0]);
        return;
    };
    let _ = conn.write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 0, 0]);
    let mut client_read = conn.try_clone().unwrap();
    let mut target_write = target.try_clone().unwrap();
    let t = std::thread::spawn(move || {
        let _ = std::io::copy(&mut client_read, &mut target_write);
        let _ = target_write.shutdown(std::net::Shutdown::Write);
    });
    let _ = std::io::copy(&mut target, &mut conn);
    let _ = conn.shutdown(std::net::Shutdown::Both);
    let _ = t.join();
}

// ---- an HTTPS (TLS-to-proxy) test double -----------------------------------
//
// Go's `Transport.dialConn` terminates TLS to an `https://` proxy and then
// speaks the HTTP proxy protocol over it; an `https` origin adds a *second*,
// independently verified TLS session nested inside. This double mirrors that
// shape: a TLS listener with one certificate, then either a forwarded request
// (absolute form) or a `CONNECT` followed by a nested TLS server session with
// a different certificate. Recording both handshakes' SNI is what proves the
// two identities are verified separately.

struct TlsProxy {
    port: u16,
    /// The proxy-protocol request each connection sent (absolute form or
    /// `CONNECT`).
    hits: Log<ProxyHit>,
    /// The origin request inside a `CONNECT`'s nested TLS session.
    inner_hits: Log<RawHit>,
    /// The SNI of each connection's own TLS handshake, and of the nested
    /// origin handshake inside a `CONNECT`.
    outer_sni: Log<Option<String>>,
    inner_sni: Log<Option<String>>,
    accepts: Log<()>,
    stop: Arc<AtomicBool>,
}

/// What the nested origin session answers with: the bytes handed back by
/// [`TlsProxy::start`], or a [`Step`] script for the truncation tests, which
/// need to cut the inner record layer (and, below it, the outer one) mid-write.
#[derive(Clone)]
enum InnerReply {
    Bytes(Arc<dyn Fn(&RawHit) -> Vec<u8> + Send + Sync>),
    Steps(Arc<dyn Fn(&RawHit) -> Vec<Step> + Send + Sync>),
}

impl TlsProxy {
    /// `outer_cert` terminates TLS to the proxy; `inner_cert` terminates the
    /// origin's TLS session inside a `CONNECT`. `inner_reply` produces the
    /// bytes that session answers with.
    fn start(
        forward_to: std::net::SocketAddr,
        outer_cert: (&str, &str),
        inner_cert: (&str, &str),
        inner_reply: impl Fn(&RawHit) -> Vec<u8> + Send + Sync + 'static,
    ) -> TlsProxy {
        let reply: Arc<dyn Fn(&RawHit) -> Vec<u8> + Send + Sync> = Arc::new(inner_reply);
        Self::start_with_reply(forward_to, outer_cert, inner_cert, InnerReply::Bytes(reply))
    }

    /// The same double with a scripted inner session, so a test can decide
    /// exactly which TLS layer is cut and where.
    fn start_scripted(
        forward_to: std::net::SocketAddr,
        outer_cert: (&str, &str),
        inner_cert: (&str, &str),
        script: impl Fn(&RawHit) -> Vec<Step> + Send + Sync + 'static,
    ) -> TlsProxy {
        let script: Arc<dyn Fn(&RawHit) -> Vec<Step> + Send + Sync> = Arc::new(script);
        Self::start_with_reply(
            forward_to,
            outer_cert,
            inner_cert,
            InnerReply::Steps(script),
        )
    }

    fn start_with_reply(
        forward_to: std::net::SocketAddr,
        outer_cert: (&str, &str),
        inner_cert: (&str, &str),
        reply: InnerReply,
    ) -> TlsProxy {
        testpeers::ensure_prober();
        let outer = tls_server_config(outer_cert.0, outer_cert.1);
        let inner = tls_server_config(inner_cert.0, inner_cert.1);
        let ln = TcpListener::bind("127.0.0.1:0").expect("TLS proxy listener");
        let port = ln.local_addr().unwrap().port();
        let hits = Log::new();
        let inner_hits = Log::new();
        let outer_sni = Log::new();
        let inner_sni = Log::new();
        let accepts: Log<()> = Log::new();
        let stop = Arc::new(AtomicBool::new(false));
        let (h, ih, os, isn, a, s) = (
            hits.clone(),
            inner_hits.clone(),
            outer_sni.clone(),
            inner_sni.clone(),
            accepts.clone(),
            stop.clone(),
        );
        std::thread::spawn(move || {
            for conn in ln.incoming() {
                if s.load(Ordering::SeqCst) {
                    return;
                }
                let Ok(conn) = conn else { continue };
                let peer = peer_of(conn.peer_addr().ok());
                a.push(&peer, own_peer(&conn), ());
                let (h, ih, os, isn) = (h.clone(), ih.clone(), os.clone(), isn.clone());
                let (outer, inner, reply) = (outer.clone(), inner.clone(), reply.clone());
                std::thread::spawn(move || {
                    serve_tls_proxy(conn, forward_to, outer, inner, &reply, &h, &ih, &os, &isn)
                });
            }
        });
        TlsProxy {
            port,
            hits,
            inner_hits,
            outer_sni,
            inner_sni,
            accepts,
            stop,
        }
    }

    fn url(&self) -> String {
        format!("https://127.0.0.1:{}", self.port)
    }

    fn url_with_auth(&self, user: &str, pass: &str) -> String {
        format!("https://{user}:{pass}@127.0.0.1:{}", self.port)
    }

    fn url_with_empty_userinfo(&self) -> String {
        format!("https://@127.0.0.1:{}", self.port)
    }

    /// The proxy addressed by a DNS name, so the TLS handshake carries that
    /// name in SNI and verification is against it (the certificate must cover
    /// it). The listener is still loopback.
    fn url_named_with_auth(&self, host: &str, user: &str, pass: &str) -> String {
        format!("https://{user}:{pass}@{host}:{}", self.port)
    }

    /// The proxy requests the client under test made, in arrival order.
    fn hits(&self, client: &Client) -> Vec<ProxyHit> {
        self.hits.for_client(client)
    }

    fn hit_count(&self, client: &Client) -> usize {
        self.hits.count_for(client)
    }

    /// The origin requests the client under test made inside a tunnel.
    fn inner_hits(&self, client: &Client) -> Vec<RawHit> {
        self.inner_hits.for_client(client)
    }

    /// Tunneled origin requests whose request line carries a marker of this
    /// test's own resources: the Go oracle's form.
    fn inner_hits_matching(&self, keep: impl Fn(&RawHit) -> bool) -> Vec<RawHit> {
        self.inner_hits.matching(keep)
    }

    fn clear(&self) {
        self.hits.clear();
        self.inner_hits.clear();
        self.outer_sni.clear();
        self.inner_sni.clear();
        self.accepts.clear();
    }

    /// SNI the client under test's own handshake carried (`None` for an IP
    /// literal, which sends none), in connection order.
    fn outer_sni(&self, client: &Client) -> Vec<String> {
        self.outer_sni
            .for_client(client)
            .into_iter()
            .map(|name| name.unwrap_or_default())
            .collect()
    }

    /// SNI of the nested origin handshake inside a `CONNECT`.
    fn inner_sni(&self, client: &Client) -> Vec<String> {
        self.inner_sni
            .for_client(client)
            .into_iter()
            .map(|name| name.unwrap_or_default())
            .collect()
    }

    /// TCP connections the client under test opened, whether or not it spoke
    /// TLS on them.
    fn accept_count(&self, client: &Client) -> usize {
        self.accepts.count_for(client)
    }

    /// Every proxy request recorded, whoever sent it (diagnostics only).
    fn all_hits(&self) -> Vec<ProxyHit> {
        self.hits.all().into_iter().map(|r| r.hit).collect()
    }

    /// Proxy requests carrying a marker of this test's own resources, from any
    /// client: the form used for the Go oracle, which cannot report its sockets.
    fn hits_matching(&self, keep: impl Fn(&ProxyHit) -> bool) -> Vec<ProxyHit> {
        self.hits.matching(keep)
    }

    fn len(&self) -> usize {
        self.hits.len()
    }

    /// Every proxy request from index `at` on, whoever sent it (diagnostics
    /// only).
    fn hits_since_all(&self, at: usize) -> Vec<ProxyHit> {
        self.hits
            .all()
            .into_iter()
            .skip(at)
            .map(|r| r.hit)
            .collect()
    }

    /// The peers of the connections recorded from index `at` on.
    fn peers_since(&self, at: usize) -> Vec<String> {
        self.hits.peers_since(at)
    }

    /// Every accepted connection from index `at` on, whoever opened it: a
    /// handshake failure produces no request, so the accept log is the only
    /// place the dial is visible.
    fn accepts_len(&self) -> usize {
        self.accepts.len()
    }

    fn accept_peers_since(&self, at: usize) -> Vec<String> {
        self.accepts.peers_since(at)
    }
}

impl Drop for TlsProxy {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
    }
}

fn serve_tls_proxy(
    conn: TcpStream,
    forward_to: std::net::SocketAddr,
    outer: Arc<ServerConfig>,
    inner: Arc<ServerConfig>,
    reply: &InnerReply,
    hits: &Log<ProxyHit>,
    inner_hits: &Log<RawHit>,
    outer_sni: &Log<Option<String>>,
    inner_sni: &Log<Option<String>>,
) {
    let _ = conn.set_nodelay(true);
    let peer = peer_of(conn.peer_addr().ok());
    let own = own_peer(&conn);
    if conn.set_read_timeout(Some(CLIENT_READ_TIMEOUT)).is_err() {
        return;
    }
    let Ok(session) = ServerConnection::new(outer) else {
        return;
    };
    let mut tls = StreamOwned::new(session, conn);
    let head = {
        let mut reader = BufReader::new(&mut tls);
        read_head_bytes(&mut reader)
    };
    outer_sni.push(&peer, own, tls.conn.server_name().map(str::to_string));
    let Some(hit) = head else { return };
    let first = String::from_utf8_lossy(&hit.first_line).into_owned();
    let headers: Vec<(String, String)> = hit
        .headers
        .iter()
        .map(|(name, value)| {
            (
                String::from_utf8_lossy(name).into_owned(),
                String::from_utf8_lossy(value).into_owned(),
            )
        })
        .collect();
    let proxy_hit = proxy_hit_of(&first, &headers);
    let method = proxy_hit.method.clone();
    let target = proxy_hit.target.clone();
    hits.push(&peer, own, proxy_hit);

    if method == "CONNECT" {
        if tls
            .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
            .and_then(|_| tls.flush())
            .is_err()
        {
            return;
        }
        // The client's origin TLS session arrives inside this TLS stream.
        let Ok(inner_session) = ServerConnection::new(inner) else {
            return;
        };
        let mut nested = StreamOwned::new(inner_session, tls);
        let head = {
            let mut reader = BufReader::new(&mut nested);
            read_head_bytes(&mut reader)
        };
        inner_sni.push(&peer, own, nested.conn.server_name().map(str::to_string));
        let Some(hit) = head else { return };
        inner_hits.push(&peer, own, hit.clone());
        match reply {
            InnerReply::Bytes(reply) => {
                let bytes = reply(&hit);
                let _ = nested.write_all(&bytes);
                let _ = nested.flush();
                let _ = nested.sock.sock.shutdown(std::net::Shutdown::Both);
            }
            InnerReply::Steps(script) => {
                for step in script(&hit) {
                    match step {
                        Step::Sleep(d) => std::thread::sleep(d),
                        Step::Write(bytes) => {
                            if nested.write_all(&bytes).is_err() {
                                return;
                            }
                            let _ = nested.flush();
                        }
                        // The inner session's own record layer: the outer TLS
                        // stream's plaintext. A partial record here is an
                        // inner-layer cut.
                        Step::WireRaw(bytes) => {
                            if nested.sock.write_all(&bytes).is_err() {
                                return;
                            }
                            let _ = nested.sock.flush();
                        }
                        // The sockets below both sessions: a partial record
                        // here is a cut of the tunnel itself, with the inner
                        // stream left at a clean record boundary.
                        Step::WireTcp(bytes) => {
                            if nested.sock.sock.write_all(&bytes).is_err() {
                                return;
                            }
                            let _ = nested.sock.sock.flush();
                        }
                        Step::Close => {
                            let _ = nested.sock.sock.shutdown(std::net::Shutdown::Both);
                            return;
                        }
                    }
                }
                let _ = nested.flush();
                let _ = nested.sock.sock.shutdown(std::net::Shutdown::Both);
            }
        }
        return;
    }

    // A forwarded request: the proxy connects to the origin in the clear and
    // relays one response. The origin-form target is cut out of the absolute
    // form as bytes, so a Go target (`..` segments included) reaches the origin
    // exactly as a real proxy's `Request.write` would have written it.
    let path = target
        .split_once("://")
        .and_then(|(_, rest)| rest.find('/').map(|at| rest[at..].to_string()))
        .unwrap_or_else(|| "/".to_string());
    let Ok(mut origin) = TcpStream::connect(forward_to) else {
        let _ = tls.write_all(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\n\r\n");
        return;
    };
    let mut head = format!("{method} {path} HTTP/1.1\r\n");
    for (name, value) in &headers {
        if name == "proxy-authorization" || name == "proxy-connection" || name == "connection" {
            continue;
        }
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("Connection: close\r\n\r\n");
    if origin.write_all(head.as_bytes()).is_err() {
        return;
    }
    let mut buf = [0u8; 8192];
    loop {
        match origin.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if tls.write_all(&buf[..n]).is_err() {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    let _ = tls.flush();
    let _ = tls.sock.shutdown(std::net::Shutdown::Both);
}

// ---- a TLS origin that redirects to plain HTTP ------------------------------

/// A self-signed certificate for `localhost` and `127.0.0.1` (100 years).
/// Test-only: it exists so the HTTPS-redirect test can terminate TLS locally.
/// The same PEM is the server certificate and the client's added root.
const TLS_CERT_PEM: &str = "-----BEGIN CERTIFICATE-----
MIIDBjCCAe6gAwIBAgIUUMRgPSXqBp4bsmqE2skQ00ufj2kwDQYJKoZIhvcNAQEL
BQAwFDESMBAGA1UEAwwJbG9jYWxob3N0MCAXDTI2MTExNjA1NTM0NFoYDzIxMjYx
MDIzMDU1MzQ0WjAUMRIwEAYDVQQDDAlsb2NhbGhvc3QwggEiMA0GCSqGSIb3DQEB
AQUAA4IBDwAwggEKAoIBAQC6/lypCh+bPFleF1HfCjmoew/OXbx/Rb4s3JwFFtOq
lOC5PAKt7ZFDGiiVG51JlZIUKyBxOdVWNJthRwPImrXv5iNPcgmykglP5iS6BU8Z
TOlo/WQP7amJruMfG34A/jl5sDHg8K95bVCEDazKo++NIYeBMRRG3Nrz57HjNkEh
nvUdYkmXw0TK3BfMOTMxycq/eKuWwhd+D8JnQ/d2EnpeKf+1auebvrmwlraoYvKf
7Rl9j6NxGtuP/n7aK51LKv8kdM2+NghWfqjmyZpZrJ8DbXNcL9uF4NxXFC7fUnq5
ogNKzVqFTvRL1ZCw9UZUhAtL5rgRE2kTwI83raxfvLtjAgMBAAGjTjBMMB0GA1Ud
DgQWBBQWlgEMxVBMtHkoUvJyjLi4PoQ7nzAPBgNVHRMBAf8EBTADAQH/MBoGA1Ud
EQQTMBGCCWxvY2FsaG9zdIcEfwAAATANBgkqhkiG9w0BAQsFAAOCAQEARUs29jOF
XSqRyB/QW88pFr/vrBiNorbmnYoF3iTgEZ3d1usQULYAVbldfnznMsI1V//svDrF
JVn6vXyClv4g+o+bG8c68Rh8M8NND+EBLqZl9GlGvaJKSetXk2Cx4QYidkIA1UOh
7mqt2NuQmRl2V3JCOxJp8M5GMbS0sgPvO24f2j0M8B8UuyTH4cQtPcp92UxuNr9j
653II1MOj8iDePLbD+K6THBSsCO0qTLuSSQbYlwpG/1Yckz8rSFWBdmJwD6fmxKb
5aIpwBj87gNE5DIzgQzKLH1yTnPJUzWqsbCH3vavQQv66a31U6mOGylUkxjZAipJ
uALytuPRL1CxfA==
-----END CERTIFICATE-----";

const TLS_KEY_PEM: &str = "-----BEGIN PRIVATE KEY-----
MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQC6/lypCh+bPFle
F1HfCjmoew/OXbx/Rb4s3JwFFtOqlOC5PAKt7ZFDGiiVG51JlZIUKyBxOdVWNJth
RwPImrXv5iNPcgmykglP5iS6BU8ZTOlo/WQP7amJruMfG34A/jl5sDHg8K95bVCE
DazKo++NIYeBMRRG3Nrz57HjNkEhnvUdYkmXw0TK3BfMOTMxycq/eKuWwhd+D8Jn
Q/d2EnpeKf+1auebvrmwlraoYvKf7Rl9j6NxGtuP/n7aK51LKv8kdM2+NghWfqjm
yZpZrJ8DbXNcL9uF4NxXFC7fUnq5ogNKzVqFTvRL1ZCw9UZUhAtL5rgRE2kTwI83
raxfvLtjAgMBAAECggEABpmQTKxD5epxEj4xdtu5O3L7rlVzOZ/zcK+11zbxVpQP
NtdHr7rZHyyu4c0waOOQdqMrb6oFl34Fo+vQb6w70qrlQScUJFgKLLNBq/0glKyF
xBDGQnFDEOetMkpgN3AoBPcAJuFn2BnQtzB1kk6YV5T0Eue+c8ShlIbV3PnSJHnh
cfA7idhzMmTbZSd4VRYGtphHEtMfGn69gJzZl4tL/VrYK8Ek8XeIV5Py6T5kngVJ
lGnj+vM200y8Tmzs56bWEc6nzSCaAJ/6T1KzJoAFGPrYPQUWMiaSbxCcs9iLAio8
YQiB60+5d3OYmxR5tIiDtfMiHfcQGsZNKS5279SGyQKBgQDeS9QDL2LigyrIdXkn
U/OGn5Ctzpjiqq67dChxLMPMjBqGry7AgEMSULP1C26tMK0f+h5X5pquAsAlVmZ+
KWnplBuV2sI/GyzfB5+NWCvrAG9fZJc3OjkqKsvqJJAEAFZppII9m0IK/GN+1Eru
inFByPBxUq8ZNTu3fF9SddmoGQKBgQDXWE3G276NPSOxVBCNVny988U7bVH/Zsq7
blCom2U93jsWJfl+e7SmYJhXH5fiiOdTIxqpAC5TgBPiJWUQdYH8lHZ6xUsWgy6q
+LIYHhfW/uo+QnblQcwtBFtrLqytVy2MHhl4SNwpctUKB2YR3VQXTBXBdY88Fm5F
uKtQum8e2wKBgQDGc3WLfmNOCoFIQi9tn7HZblwP/k9Yk724FYQBPVBzLGSF9qDL
M/YsxKVTTuh4busvj/BE0tcmH8h/zLllSf2GjDVwO8KL6evOFBUpbxyOCG5k//1L
TYw5C8nNduSm3dJHL5kh/JgiDJ2aXVWjzS4853FYCdPNsktkjADhMdqlCQKBgFjy
sn2XOqggPuP6MzQOK0xSqn8Xcq0qCkdNE6fxN+pMJt/JI7ro4f9vGr2x4QzDO7mN
YG+6EWiQGKZqh8o6n0xzDlU7tP5BhT89pmJr27EEbkD1NyMPAIT/rbsh9lVLExcz
P5X9kmLUecbAs5phb2CIHtxf8KADK91EoA6iU0/NAoGAFk/OuICVbDGuvUbBEfsJ
+fD5fWn0NKEi7NJKioBLlM5wxtxi0FEnKb0YK2AumB+9JUklTJb6zX4djGMuFXwX
dumZnDBcGO58PxYk/iJVs99S4NCQGWC3GKMNO9MW3VAvfvPYq89ivkdN/TUyApVt
eD9rGPIiw9bJpH/2BBFj0kE=
-----END PRIVATE KEY-----";

struct TlsRedirectOrigin {
    port: u16,
    hits: Log<OriginHit>,
    stop: Arc<AtomicBool>,
}

impl TlsRedirectOrigin {
    fn start(location: String) -> TlsRedirectOrigin {
        static PROVIDER: OnceLock<()> = OnceLock::new();
        PROVIDER.get_or_init(|| {
            let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        });
        testpeers::ensure_prober();
        let cert = CertificateDer::from_pem_slice(TLS_CERT_PEM.as_bytes())
            .expect("embedded test certificate");
        let key = PrivateKeyDer::from_pem_slice(TLS_KEY_PEM.as_bytes()).expect("embedded test key");
        let config = Arc::new(
            ServerConfig::builder()
                .with_no_client_auth()
                .with_single_cert(vec![cert], key)
                .expect("test TLS config"),
        );
        let ln = TcpListener::bind("127.0.0.1:0").expect("TLS listener");
        let port = ln.local_addr().unwrap().port();
        let hits = Log::new();
        let stop = Arc::new(AtomicBool::new(false));
        let (h, s) = (hits.clone(), stop.clone());
        std::thread::spawn(move || {
            for conn in ln.incoming() {
                if s.load(Ordering::SeqCst) {
                    return;
                }
                let Ok(conn) = conn else { continue };
                let (c, h) = (config.clone(), h.clone());
                let location = location.clone();
                std::thread::spawn(move || serve_tls(conn, c, &location, &h));
            }
        });
        TlsRedirectOrigin { port, hits, stop }
    }

    fn url(&self) -> String {
        format!("https://localhost:{}/movie.mp4?token=SECRET", self.port)
    }

    /// A URL whose host is only reachable through a proxy route (the test
    /// domain does not resolve).
    fn url_with_host(&self, host: &str) -> String {
        format!("https://{host}:{}/movie.mp4?token=SECRET", self.port)
    }

    fn authority(&self, host: &str) -> String {
        format!("{host}:{}", self.port)
    }

    fn loopback_connect(&self) -> std::net::SocketAddr {
        format!("127.0.0.1:{}", self.port).parse().unwrap()
    }

    /// The requests the client under test made, in arrival order.
    fn hits(&self, client: &Client) -> Vec<OriginHit> {
        self.hits.for_client(client)
    }

    fn hit_count(&self, client: &Client) -> usize {
        self.hits.count_for(client)
    }

    /// Every request recorded, whoever sent it (diagnostics only).
    fn all_hits(&self) -> Vec<OriginHit> {
        self.hits.all().into_iter().map(|r| r.hit).collect()
    }

    fn len(&self) -> usize {
        self.hits.len()
    }

    /// The requests from index `at` on that the client under test made.
    fn hits_since(&self, at: usize, client: &Client) -> Vec<OriginHit> {
        self.hits.since_for(at, client)
    }

    /// The requests from index `at` on that carry a marker of this test's own
    /// resources: the Go oracle's form.
    fn hits_since_matching(&self, at: usize, markers: &Markers) -> Vec<OriginHit> {
        self.hits
            .since_matching(at, |hit| markers.names(&hit.target))
    }
}

impl Drop for TlsRedirectOrigin {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
    }
}

fn serve_tls(conn: TcpStream, config: Arc<ServerConfig>, location: &str, hits: &Log<OriginHit>) {
    let _ = conn.set_nodelay(true);
    let peer = peer_of(conn.peer_addr().ok());
    let own = own_peer(&conn);
    if conn.set_read_timeout(Some(CLIENT_READ_TIMEOUT)).is_err() {
        return;
    }
    let Ok(session) = ServerConnection::new(config) else {
        return;
    };
    let mut tls = StreamOwned::new(session, conn);
    let mut req = Vec::new();
    let mut buf = [0u8; 2048];
    loop {
        match tls.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                req.extend_from_slice(&buf[..n]);
                if req.windows(4).any(|w| w == b"\r\n\r\n") {
                    break;
                }
            }
            Err(_) => return,
        }
    }
    let Some((first, headers)) = parse_head(&req) else {
        return;
    };
    let target = first.split_whitespace().nth(1).unwrap_or("/").to_string();
    hits.push(&peer, own, origin_hit(&headers, &target));
    let response = format!(
        "HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    );
    let _ = tls.write_all(response.as_bytes());
    let _ = tls.flush();
    let _ = tls.sock.shutdown(std::net::Shutdown::Both);
}

// ---- a TLS origin that serves ranged bytes ---------------------------------

/// A ranged-GET origin over TLS, recording every request's headers. The client
/// children accept the self-signed certificate; the test domain does not
/// resolve, so a proxied `https` URL can only reach it through a CONNECT
/// tunnel — which is exactly the boundary under test.
struct TlsOrigin {
    port: u16,
    hits: Log<OriginHit>,
    stop: Arc<AtomicBool>,
}

impl TlsOrigin {
    fn start(data: Vec<u8>) -> TlsOrigin {
        static PROVIDER: OnceLock<()> = OnceLock::new();
        PROVIDER.get_or_init(|| {
            let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        });
        let cert = CertificateDer::from_pem_slice(TLS_CERT_PEM.as_bytes())
            .expect("embedded test certificate");
        let key = PrivateKeyDer::from_pem_slice(TLS_KEY_PEM.as_bytes()).expect("embedded test key");
        let config = Arc::new(
            ServerConfig::builder()
                .with_no_client_auth()
                .with_single_cert(vec![cert], key)
                .expect("test TLS config"),
        );
        testpeers::ensure_prober();
        let ln = TcpListener::bind("127.0.0.1:0").expect("TLS origin listener");
        let port = ln.local_addr().unwrap().port();
        let data = Arc::new(data);
        let hits = Log::new();
        let stop = Arc::new(AtomicBool::new(false));
        let (d, h, s) = (data.clone(), hits.clone(), stop.clone());
        std::thread::spawn(move || {
            for conn in ln.incoming() {
                if s.load(Ordering::SeqCst) {
                    return;
                }
                let Ok(conn) = conn else { continue };
                let (c, d, h) = (config.clone(), d.clone(), h.clone());
                std::thread::spawn(move || serve_tls_origin(conn, c, &d, &h));
            }
        });
        TlsOrigin { port, hits, stop }
    }

    fn loopback_connect(&self) -> std::net::SocketAddr {
        format!("127.0.0.1:{}", self.port).parse().unwrap()
    }

    /// The authority a proxied request for this origin has to ask CONNECT for.
    fn authority(&self, host: &str) -> String {
        format!("{host}:{}", self.port)
    }

    fn url(&self, host: &str) -> String {
        format!("https://{host}:{}/movie.mp4?token=SECRET", self.port)
    }

    /// The requests the client under test made, in arrival order.
    fn hits(&self, client: &Client) -> Vec<OriginHit> {
        self.hits.for_client(client)
    }

    fn hit_count(&self, client: &Client) -> usize {
        self.hits.count_for(client)
    }

    /// Every request recorded, whoever sent it (diagnostics only).
    fn all_hits(&self) -> Vec<OriginHit> {
        self.hits.all().into_iter().map(|r| r.hit).collect()
    }

    fn len(&self) -> usize {
        self.hits.len()
    }

    /// The requests from index `at` on that the client under test made.
    fn hits_since(&self, at: usize, client: &Client) -> Vec<OriginHit> {
        self.hits.since_for(at, client)
    }

    /// The requests from index `at` on that carry a marker of this test's own
    /// resources: the Go oracle's form.
    fn hits_since_matching(&self, at: usize, markers: &Markers) -> Vec<OriginHit> {
        self.hits
            .since_matching(at, |hit| markers.names(&hit.target))
    }
}

impl Drop for TlsOrigin {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
    }
}

fn serve_tls_origin(
    conn: TcpStream,
    config: Arc<ServerConfig>,
    data: &[u8],
    hits: &Log<OriginHit>,
) {
    let _ = conn.set_nodelay(true);
    let peer = peer_of(conn.peer_addr().ok());
    let own = own_peer(&conn);
    if conn.set_read_timeout(Some(CLIENT_READ_TIMEOUT)).is_err() {
        return;
    }
    let Ok(session) = ServerConnection::new(config) else {
        return;
    };
    let mut tls = StreamOwned::new(session, conn);
    let mut raw = Vec::new();
    let mut buf = [0u8; 2048];
    loop {
        match tls.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                raw.extend_from_slice(&buf[..n]);
                if raw.windows(4).any(|w| w == b"\r\n\r\n") {
                    break;
                }
            }
            Err(_) => return,
        }
    }
    let Some((first, headers)) = parse_head(&raw) else {
        return;
    };
    let target = first.split_whitespace().nth(1).unwrap_or("/").to_string();
    hits.push(&peer, own, origin_hit(&headers, &target));
    let (head, body) = range_response(data, &headers);
    let _ = tls.write_all(head.as_bytes());
    let _ = tls.write_all(&body);
    let _ = tls.flush();
    let _ = tls.sock.shutdown(std::net::Shutdown::Both);
}

/// Split a raw request head into its request line and lowercased headers.
fn parse_head(raw: &[u8]) -> Option<(String, Vec<(String, String)>)> {
    let text = String::from_utf8_lossy(raw);
    let mut lines = text.split("\r\n");
    let first = lines.next()?.trim_end().to_string();
    if first.is_empty() {
        return None;
    }
    let mut headers = Vec::new();
    for line in lines {
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            headers.push((name.to_ascii_lowercase(), value.trim().to_string()));
        }
    }
    Some((first, headers))
}

// ---- an HTTP/2 or HTTP/1.1-only TLS origin for the ordinary route ---------

/// One request as the TLS origin saw it, including the negotiated protocol.
/// `version` is `HTTP/2.0` only when ALPN selected h2, so a hit is proof of
/// what the ordinary (reqwest) route negotiated, not just that a request
/// arrived.
#[derive(Clone, Debug)]
struct H2Hit {
    alpn: String,
    version: String,
    method: String,
    target: String,
    headers: Vec<(String, String)>,
}

impl H2Hit {
    fn header(&self, name: &str) -> String {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.clone())
            .unwrap_or_default()
    }
}

#[derive(Clone)]
enum H2Reply {
    Range,
    Redirect(String),
    Stall,
}

type H2Handler = Arc<dyn Fn(&H2Hit) -> H2Reply + Send + Sync>;

/// A TLS origin speaking HTTP/2 (or HTTP/1.1 only when that is the sole ALPN
/// offered) with a real ranged-GET implementation. The ordinary route is the
/// only client here: the raw exact-target transport keeps its HTTP/1.1-only
/// ALPN and is exercised separately.
struct H2Origin {
    port: u16,
    hits: Log<H2Hit>,
    stop: Arc<AtomicBool>,
}

impl H2Origin {
    fn start(
        data: Vec<u8>,
        cert_pem: &str,
        key_pem: &str,
        alpns: &[&str],
        handler: impl Fn(&H2Hit) -> H2Reply + Send + Sync + 'static,
    ) -> H2Origin {
        testpeers::ensure_prober();
        let config = tls_server_config_alpn(cert_pem, key_pem, alpns);
        let data = Arc::new(data);
        let handler: H2Handler = Arc::new(handler);
        let hits = Log::new();
        let stop = Arc::new(AtomicBool::new(false));
        let (d, h, s) = (data.clone(), hits.clone(), stop.clone());
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("h2 origin runtime");
        let ln = TcpListener::bind("127.0.0.1:0").expect("h2 origin listener");
        let port = ln.local_addr().unwrap().port();
        ln.set_nonblocking(true).expect("nonblocking listener");
        std::thread::spawn(move || {
            rt.block_on(async move {
                let ln = tokio::net::TcpListener::from_std(ln).expect("tokio listener");
                loop {
                    if s.load(Ordering::SeqCst) {
                        break;
                    }
                    let accepted =
                        tokio::time::timeout(Duration::from_millis(50), ln.accept()).await;
                    let Ok(Ok((tcp, peer))) = accepted else {
                        continue;
                    };
                    // Record who opened the connection before it can be
                    // attributed to anything else: a loopback port is
                    // machine-wide.
                    let peer = peer.to_string();
                    let own = testpeers::peer_is_own(
                        &tcp.peer_addr().unwrap_or(
                            peer.parse()
                                .unwrap_or_else(|_| "0.0.0.0:0".parse().unwrap()),
                        ),
                    );
                    let acceptor = tokio_rustls::TlsAcceptor::from(config.clone());
                    let (d, h, handler) = (d.clone(), h.clone(), handler.clone());
                    tokio::spawn(async move {
                        let Ok(tls) = acceptor.accept(tcp).await else {
                            return;
                        };
                        let alpn = tls
                            .get_ref()
                            .1
                            .alpn_protocol()
                            .map(|p| String::from_utf8_lossy(p).into_owned())
                            .unwrap_or_default();
                        if alpn.is_empty() {
                            // This origin names its ALPN protocols, so it needs
                            // one. rustls accepts a client that offers none
                            // (unlike a mismatched offer, which fails the
                            // handshake); closing here makes "no ALPN" a
                            // refusal instead of an accidental HTTP/1 fallback.
                            return;
                        }
                        let is_h2 = alpn == "h2";
                        let svc = service_fn(move |req| {
                            h2_serve(
                                req,
                                d.clone(),
                                h.clone(),
                                handler.clone(),
                                alpn.clone(),
                                peer.clone(),
                                own,
                            )
                        });
                        if is_h2 {
                            let _ = hyper::server::conn::http2::Builder::new(TokioExecutor::new())
                                .serve_connection(TokioIo::new(tls), svc)
                                .await;
                        } else {
                            let _ = hyper::server::conn::http1::Builder::new()
                                .serve_connection(TokioIo::new(tls), svc)
                                .await;
                        }
                    });
                }
            });
        });
        H2Origin { port, hits, stop }
    }

    fn url(&self, host: &str, target: &str) -> String {
        format!("https://{host}:{}{target}", self.port)
    }

    fn addr(&self) -> std::net::SocketAddr {
        format!("127.0.0.1:{}", self.port).parse().unwrap()
    }

    /// The requests the client under test made, in arrival order.
    fn hits(&self, client: &Client) -> Vec<H2Hit> {
        self.hits.for_client(client)
    }

    fn hit_count(&self, client: &Client) -> usize {
        self.hits.count_for(client)
    }

    fn count(&self, client: &Client) -> usize {
        self.hits.count_for(client)
    }

    /// Every request recorded, whoever sent it (diagnostics only).
    fn all_hits(&self) -> Vec<H2Hit> {
        self.hits.all().into_iter().map(|r| r.hit).collect()
    }

    /// Requests carrying a marker of this test's own resources, from any
    /// client: the form used for the Go oracle, which cannot report its
    /// sockets.
    fn hits_matching(&self, keep: impl Fn(&H2Hit) -> bool) -> Vec<H2Hit> {
        self.hits.matching(keep)
    }

    fn len(&self) -> usize {
        self.hits.len()
    }

    /// The requests from index `at` on that the client under test made.
    fn hits_since(&self, at: usize, client: &Client) -> Vec<H2Hit> {
        self.hits.since_for(at, client)
    }

    /// The requests from index `at` on that carry a marker of this test's own
    /// resources: the Go oracle's form.
    fn hits_since_matching(&self, at: usize, markers: &Markers) -> Vec<H2Hit> {
        self.hits
            .since_matching(at, |hit| markers.names(&hit.target))
    }
}

impl Drop for H2Origin {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
    }
}

fn tls_server_config_alpn(cert_pem: &str, key_pem: &str, alpns: &[&str]) -> Arc<ServerConfig> {
    let mut config = (*tls_server_config(cert_pem, key_pem)).clone();
    config.alpn_protocols = alpns.iter().map(|p| p.as_bytes().to_vec()).collect();
    Arc::new(config)
}

fn version_text(version: hyper::Version) -> &'static str {
    match version {
        hyper::Version::HTTP_09 => "HTTP/0.9",
        hyper::Version::HTTP_10 => "HTTP/1.0",
        hyper::Version::HTTP_11 => "HTTP/1.1",
        hyper::Version::HTTP_2 => "HTTP/2.0",
        hyper::Version::HTTP_3 => "HTTP/3.0",
        _ => "other",
    }
}

async fn h2_serve(
    req: Request<Incoming>,
    data: Arc<Vec<u8>>,
    hits: Log<H2Hit>,
    handler: H2Handler,
    alpn: String,
    peer: String,
    own: bool,
) -> std::result::Result<Response<Full<Bytes>>, std::convert::Infallible> {
    let target = req
        .uri()
        .path_and_query()
        .map(|p| p.as_str().to_string())
        .unwrap_or_else(|| "/".to_string());
    let headers: Vec<(String, String)> = req
        .headers()
        .iter()
        .map(|(k, v)| {
            (
                k.as_str().to_string(),
                String::from_utf8_lossy(v.as_bytes()).into_owned(),
            )
        })
        .collect();
    let hit = H2Hit {
        alpn,
        version: version_text(req.version()).to_string(),
        method: req.method().as_str().to_string(),
        target,
        headers,
    };
    hits.push(&peer, own, hit.clone());
    let response = match handler(&hit) {
        H2Reply::Stall => {
            tokio::time::sleep(Duration::from_secs(5)).await;
            h2_response(StatusCode::SERVICE_UNAVAILABLE, &[], Vec::new())
        }
        H2Reply::Redirect(location) => {
            h2_response(StatusCode::FOUND, &[("location", &location)], Vec::new())
        }
        H2Reply::Range => h2_range_response(&hit, &data),
    };
    Ok(response)
}

fn h2_response(
    status: StatusCode,
    headers: &[(&str, &str)],
    body: Vec<u8>,
) -> Response<Full<Bytes>> {
    let mut builder = Response::builder().status(status);
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    builder
        .body(Full::new(Bytes::from(body)))
        .expect("scripted response")
}

fn h2_range_response(hit: &H2Hit, data: &[u8]) -> Response<Full<Bytes>> {
    const ETAG: &str = "\"v1\"";
    const LAST_MODIFIED: &str = "Wed, 21 Oct 2015 07:28:00 GMT";
    let total = data.len();
    let if_match = hit.header("if-match");
    if !if_match.is_empty() && if_match != ETAG {
        return h2_response(
            StatusCode::PRECONDITION_FAILED,
            &[("content-length", "0"), ("etag", ETAG)],
            Vec::new(),
        );
    }
    let range = hit.header("range");
    let Some((start, end)) = parse_bytes_range(&range, total) else {
        return h2_response(
            StatusCode::OK,
            &[
                ("content-length", &total.to_string()),
                ("etag", ETAG),
                ("last-modified", LAST_MODIFIED),
            ],
            data.to_vec(),
        );
    };
    let body = data[start..=end].to_vec();
    h2_response(
        StatusCode::PARTIAL_CONTENT,
        &[
            ("content-range", &format!("bytes {start}-{end}/{total}")),
            ("content-length", &body.len().to_string()),
            ("etag", ETAG),
            ("last-modified", LAST_MODIFIED),
            ("accept-ranges", "bytes"),
        ],
        body,
    )
}

fn parse_bytes_range(value: &str, total: usize) -> Option<(usize, usize)> {
    let spec = value.strip_prefix("bytes=")?;
    let (first, last) = spec.split_once('-')?;
    let start: usize = first.parse().ok()?;
    let end = if last.is_empty() {
        total.checked_sub(1)?
    } else {
        last.parse::<usize>().ok()?.min(total.checked_sub(1)?)
    };
    if start >= total || end < start {
        return None;
    }
    Some((start, end))
}

fn test_root_der() -> CertificateDer<'static> {
    CertificateDer::from_pem_slice(tls_testdata::CA_PEM.as_bytes()).expect("test CA")
}

/// Read a plan of `(offset, length)` from a file, with a negative offset
/// counted from the end. The kind mirrors the Go oracle's `READCHILD` field.
fn planned_reads(
    f: &dyn crate::source::File,
    plan: &[(i64, i64)],
) -> Vec<(i64, usize, Vec<u8>, String)> {
    use crate::error::EOF;
    plan.iter()
        .map(|&(off, length)| {
            let off = if off < 0 { off + f.size() } else { off };
            let mut buf = vec![0u8; length as usize];
            let (n, err) = f.read_at(&mut buf, off);
            buf.truncate(n);
            let kind = match &err {
                None => "-".to_string(),
                Some(e) if e.is(&EOF) => "eof".to_string(),
                Some(_) => "other".to_string(),
            };
            (off, n, buf, kind)
        })
        .collect()
}

/// The bytes the origin serves for a plan, so both clients are compared with
/// the content, not only with each other.
fn expected_reads(data: &[u8], plan: &[(i64, i64)]) -> Vec<(i64, usize, Vec<u8>, String)> {
    plan.iter()
        .map(|&(raw_off, length)| {
            let off = if raw_off < 0 {
                raw_off + data.len() as i64
            } else {
                raw_off
            };
            let n = length.min(data.len() as i64 - off).max(0) as usize;
            let body = data[off as usize..off as usize + n].to_vec();
            let kind = if off as usize + n == data.len() {
                "eof".to_string()
            } else {
                "-".to_string()
            };
            (off, n, body, kind)
        })
        .collect()
}

/// `READCHILD <i> read <off> <n> <hex> <kind>` lines from the Go oracle.
fn go_child_reads(child: &ChildResult) -> Vec<(i64, usize, Vec<u8>, String)> {
    child
        .lines
        .iter()
        .filter_map(|line| {
            let parts: Vec<&str> = line
                .strip_prefix("READCHILD ")?
                .split_whitespace()
                .collect();
            if parts.len() != 6 || parts[1] != "read" {
                return None;
            }
            Some((
                parts[2].parse().ok()?,
                parts[3].parse().ok()?,
                hex_decode(parts[4]),
                parts[5].to_string(),
            ))
        })
        .collect()
}

fn hex_decode(s: &str) -> Vec<u8> {
    if !s.len().is_multiple_of(2) || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Vec::new();
    }
    (0..s.len() / 2)
        .map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).expect("validated hex"))
        .collect()
}

fn assert_h2_hits(hits: &[H2Hit]) {
    for hit in hits {
        assert_eq!(hit.alpn, "h2", "origin hit did not negotiate h2: {hit:?}");
        assert_eq!(
            hit.version, "HTTP/2.0",
            "origin hit was not an HTTP/2 request: {hit:?}"
        );
        assert_eq!(hit.method, "GET", "{hit:?}");
        assert_eq!(
            hit.header("authorization"),
            "Basic dXNlcjpwYXNz",
            "URL userinfo did not become Authorization over h2: {hit:?}"
        );
    }
}

// ---- the children ----

/// How long a test double waits for a client's request head before giving up
/// on the connection.
///
/// The doubles are real sockets driven by child processes on a machine that is
/// running the rest of the suite: between `connect` and the request head a
/// starved client can be descheduled for seconds. This bound only ends a
/// connection that will never speak; it is not an assertion, so it is long
/// enough that load cannot empty a double's hit list out from under a test.
const CLIENT_READ_TIMEOUT: Duration = Duration::from_secs(60);

const CHILD_PREFIX: &str = "PROXYCHILD";

/// The child's own clock for one URL attempt, in milliseconds.
///
/// A parent that timed the child process would include exec, libtest startup
/// and scheduling delay, which says nothing about the deadline under test and
/// everything about how loaded the machine is. Both children print this around
/// `open`/`Do` and the first read instead.
const CLOCK_PREFIX: &str = "PROXYCLOCK";

/// Extract the child's `PROXYCHILD …` payloads. libtest writes its
/// `test <name> ... ` prefix without a newline before the first line a test
/// prints, so the marker can start mid-line. `READCHILD` lines are the h2
/// oracle's per-read detail and are kept here so [`go_child_reads`] can see
/// them; every other consumer filters on `PROXYCHILD` fields.
fn child_lines(stdout: &[u8]) -> Vec<String> {
    String::from_utf8_lossy(stdout)
        .lines()
        .filter_map(|line| {
            let proxy = line.find(CHILD_PREFIX);
            let read = line.find("READCHILD");
            let at = match (proxy, read) {
                (Some(a), Some(b)) => a.min(b),
                (Some(a), None) | (None, Some(a)) => a,
                (None, None) => return None,
            };
            Some(line[at..].trim_end().to_string())
        })
        .collect()
}

/// The Rust child. It is a normal test that does nothing unless the parent
/// handed it a spec, so `cargo test` runs it as a no-op.
#[test]
fn proxy_child_runner() {
    let Ok(urls) = std::env::var("VOD_PROXY_CHILD_URLS") else {
        return;
    };
    let mutate = std::env::var("VOD_PROXY_CHILD_MUTATE").ok();
    // The HTTPS-redirect test terminates TLS locally; accepting that one
    // self-signed certificate is not the behaviour under test.
    let insecure = std::env::var_os("VOD_PROXY_CHILD_INSECURE").is_some();
    let timeout = std::env::var("VOD_PROXY_CHILD_TIMEOUT_MS")
        .ok()
        .and_then(|s| s.parse::<u64>().ok());
    // The raw `https` parity tests run an origin signed by a CA they control.
    // Trusting only that CA is the test seam; production always uses the
    // platform verifier (there is no environment switch in a shipped build).
    // Without `VOD_PROXY_CHILD_CA_FILE` this child runs the production
    // configuration, which the `SSL_CERT_FILE` test relies on.
    let ca_file = std::env::var("VOD_PROXY_CHILD_CA_FILE").ok();
    let handshake_ms = std::env::var("VOD_PROXY_CHILD_TLS_HANDSHAKE_MS")
        .ok()
        .and_then(|s| s.parse::<u64>().ok());
    let client = if let Some(path) = ca_file {
        let pem = std::fs::read(path).expect("test CA file");
        let cert = CertificateDer::from_pem_slice(&pem).expect("test CA certificate");
        Some(HttpClient::new_with_test_roots(vec![cert]))
    } else if insecure {
        Some(HttpClient::new_insecure_for_test())
    } else if timeout.is_some() || handshake_ms.is_some() {
        Some(HttpClient::new())
    } else {
        None
    };
    let client = match (client, timeout) {
        (Some(c), Some(ms)) => Some(c.with_test_timeout(Duration::from_millis(ms))),
        (c, _) => c,
    };
    let client = match (client, handshake_ms) {
        (Some(c), Some(ms)) => Some(c.with_test_tls_handshake_timeout(Duration::from_millis(ms))),
        (None, Some(ms)) => {
            Some(HttpClient::new().with_test_tls_handshake_timeout(Duration::from_millis(ms)))
        }
        (c, None) => c,
    };
    // A deterministic resolver for a non-loopback name: the proxy-bypass test
    // proves the origin is reachable without a proxy before asserting the
    // proxy refuses it, so the name never depends on the machine's DNS.
    let dial_spec = std::env::var("VOD_PROXY_CHILD_DIAL").ok();
    // The parent asks for the local address of every connection this child
    // completes: a loopback origin cannot tell the client under test apart from
    // any other local process that dialled the same port number.
    let dial_trace = std::env::var("VOD_PROXY_CHILD_DIAL_TRACE").ok();
    let _dial_guard = dial_spec.and_then(|spec| {
        let (host, addr) = spec.split_once('=')?;
        let addr: std::net::SocketAddr = addr.parse().ok()?;
        let trace = dial_trace.clone();
        let dialer = super::super::raw::Dialer::for_test(
            move |_, _| Ok(vec![addr]),
            move |addr| {
                let trace = trace.clone();
                Box::pin(async move {
                    let stream = tokio::net::TcpStream::connect(addr).await?;
                    if let Some(path) = trace {
                        if let Ok(local) = stream.local_addr() {
                            record_dial(&path, &local.to_string());
                        }
                    }
                    Ok(stream)
                })
            },
            Duration::from_secs(30),
        );
        Some(super::super::raw::TestDialer::install(host, dialer))
    });
    // Cancellation is raced against a Context, as a caller's cancel would be.
    let (ctx, cancel_ms) = (
        Context::background(),
        std::env::var("VOD_PROXY_CHILD_CANCEL_MS")
            .ok()
            .and_then(|s| s.parse::<u64>().ok()),
    );
    let ctx = if let Some(ms) = cancel_ms {
        let (ctx, cancel) = ctx.with_cancel();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(ms));
            cancel.cancel();
        });
        ctx
    } else {
        ctx
    };
    for (i, url) in urls.split(',').enumerate() {
        if i == 1 {
            if let Some(v) = &mutate {
                // The snapshot is already taken by the first request; Go's
                // envProxyOnce has run too. Edition 2021: set_var is safe.
                std::env::set_var("NO_PROXY", v);
            }
        }
        // The clock the parent bounds: it covers `open` and the first read, so
        // a "returned promptly" assertion is about the deadline, not about how
        // long it took to start this process on a loaded machine.
        let attempt = std::time::Instant::now();
        match open(&ctx, url, client.as_ref(), &[with_window(64)]) {
            Ok(f) => {
                let mut buf = vec![0u8; 64];
                let (n, err) = f.read_at(&mut buf, 0);
                println!("{CHILD_PREFIX} {i} ok {n} {}", err.is_some());
            }
            Err(e) => {
                if std::env::var_os("VOD_PROXY_CHILD_KINDS").is_some() {
                    // Only the class of the error, never its text: the
                    // transport diagnostics of the two implementations differ.
                    println!("{CHILD_PREFIX} {i} err {}", error_kind(&e));
                } else {
                    println!("{CHILD_PREFIX} {i} err {e}");
                }
            }
        }
        println!("{CLOCK_PREFIX} {i} {}", attempt.elapsed().as_millis());
    }
}

/// The error class shared with the Go `httpfile` oracle. Go's `readExact`
/// reports `io.ErrUnexpectedEOF` for a body failure and the file Context's own
/// error when that Context is done; the wrapper sentinels make the same split
/// observable here.
fn error_kind(e: &crate::error::Error) -> &'static str {
    use crate::error::{CONTEXT_CANCELED, DEADLINE_EXCEEDED, ERR_UNEXPECTED_EOF};
    if e.is(&ERR_UNEXPECTED_EOF) {
        "unexpectedeof"
    } else if e.is(&DEADLINE_EXCEEDED) {
        "deadline"
    } else if e.is(&CONTEXT_CANCELED) {
        "canceled"
    } else {
        "other"
    }
}

struct ChildResult {
    lines: Vec<String>,
    /// The child's own elapsed milliseconds per URL attempt, from `CLOCK_PREFIX`.
    clock: Vec<(usize, u64)>,
    success: bool,
    /// The local addresses the child reported dialling from, in connection
    /// order: the identity every count about the client under test is taken
    /// over. Empty for a Go child, which cannot report its sockets.
    peers: Vec<std::net::SocketAddr>,
}

/// The child's own elapsed time for one URL attempt.
fn child_clock(child: &ChildResult, index: usize) -> Duration {
    child
        .clock
        .iter()
        .find(|(i, _)| *i == index)
        .map(|(_, ms)| Duration::from_millis(*ms))
        .unwrap_or_else(|| {
            panic!(
                "no {CLOCK_PREFIX} line for attempt {index}: {:?}",
                child.lines
            )
        })
}

/// Parse the `PROXYCLOCK <index> <ms>` lines out of a child's stdout.
fn child_clock_lines(stdout: &[u8]) -> Vec<(usize, u64)> {
    String::from_utf8_lossy(stdout)
        .lines()
        .filter_map(|line| {
            let at = line.find(CLOCK_PREFIX)?;
            let rest = line[at + CLOCK_PREFIX.len()..].trim();
            let (index, ms) = rest.split_once(char::is_whitespace)?;
            Some((index.trim().parse().ok()?, ms.trim().parse().ok()?))
        })
        .collect()
}

/// Assert attempt `index` of `child` was released promptly.
///
/// `configured` is the deadline the attempt was given (a request timeout, a
/// context cancel or a transport handshake bound). The bound is
/// [`crate::test_support::prompt_bound`] — four times that deadline plus two
/// seconds — and the lower bound is the deadline itself, so a client that
/// failed before waiting for it is caught too.
#[track_caller]
fn assert_released_promptly(what: &str, configured: Duration, child: &ChildResult, index: usize) {
    let elapsed = child_clock(child, index);
    let bound = crate::test_support::prompt_bound(configured);
    // The child reports whole milliseconds, so a value one below the deadline
    // is the same instant truncated, not an early release.
    assert!(
        elapsed.saturating_add(Duration::from_millis(1)) >= configured,
        "{what}: released after {elapsed:?}, before the {configured:?} deadline it was waiting for"
    );
    assert!(
        elapsed < bound,
        "{what}: ran {elapsed:?}; a deadline of {configured:?} was not what released it"
    );
}

/// A fresh file for the child's dial trace. Removed first, so a reused name
/// never carries a previous run's peers.
fn dial_trace_path(tag: &str) -> std::path::PathBuf {
    let path =
        std::env::temp_dir().join(format!("vod-dial-trace-{}-{tag}.log", std::process::id()));
    let _ = std::fs::remove_file(&path);
    path
}

fn path_str(path: &std::path::Path) -> &str {
    path.to_str().expect("a UTF-8 temporary path")
}

/// Append one line to the child's dial trace.
fn record_dial(path: &str, line: &str) {
    use std::io::Write;
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(file, "{line}");
    }
}

/// The local addresses the client under test dialled from.
///
/// The child writes one line per completed connection. A loopback origin cannot
/// attribute what it accepted to a client: the port is machine-wide, so another
/// process's stray connection, another concurrent test run, or a probe that
/// happens to dial the recycled port number looks exactly like the client's
/// own traffic. Neither a bare accept nor a TLS ClientHello distinguishes them.
/// These addresses do: only the client under test could have opened a socket
/// from its own local port.
fn traced_peers(path: &std::path::Path) -> Vec<std::net::SocketAddr> {
    let peers = match std::fs::read_to_string(path) {
        Ok(text) => text
            .lines()
            .filter_map(|line| line.trim().parse::<std::net::SocketAddr>().ok())
            .collect(),
        Err(_) => Vec::new(),
    };
    // The trace has been read; leave nothing behind in the temp directory.
    let _ = std::fs::remove_file(path);
    peers
}

fn run_rust_child(urls: &[String], env: &[(&str, &str)]) -> ChildResult {
    static RUN: AtomicUsize = AtomicUsize::new(0);
    let run = RUN.fetch_add(1, Ordering::SeqCst);
    let trace = dial_trace_path(&format!("run{run}"));
    let exe = std::env::current_exe().expect("current_exe");
    let mut cmd = Command::new(exe);
    cmd.args(["proxy_child_runner", "--nocapture", "--test-threads=1"])
        .env_clear()
        .env("VOD_PROXY_CHILD_URLS", urls.join(","));
    for (k, v) in env {
        cmd.env(k, v);
    }
    // Every Rust child reports the local address of every connection it
    // completes, so a test can attribute the doubles' counters to it. Set last:
    // a caller never needs to name the trace itself.
    cmd.env("VOD_PROXY_CHILD_DIAL_TRACE", path_str(&trace));
    let output = cmd.output().expect("run the Rust child");
    ChildResult {
        lines: child_lines(&output.stdout),
        clock: child_clock_lines(&output.stdout),
        success: output.status.success(),
        peers: traced_peers(&trace),
    }
}

fn run_go_child(urls: &[String], env: &[(&str, &str)]) -> ChildResult {
    let oracle = go_oracle("fetch", GO_FETCH).expect("Go oracle built by the caller");
    let mut cmd = Command::new(oracle);
    cmd.arg(urls.join(","))
        .env_clear()
        .envs(env.iter().map(|(k, v)| (k.to_string(), v.to_string())));
    let output = cmd.output().expect("run the Go child");
    ChildResult {
        lines: child_lines(&output.stdout),
        clock: child_clock_lines(&output.stdout),
        success: output.status.success(),
        peers: Vec::new(),
    }
}

/// The redirect oracle: a client with the test CA trusted and default proxy
/// handling, so every redirect hop consults the real `ProxyFromEnvironment`.
fn run_go_redirect(url: &str, env: &[(&str, &str)]) -> ChildResult {
    let oracle = go_oracle("redirect", GO_REDIRECT).expect("Go redirect oracle");
    let mut cmd = Command::new(oracle);
    cmd.arg(url)
        .env_clear()
        .envs(env.iter().map(|(k, v)| (k.to_string(), v.to_string())));
    let output = cmd.output().expect("run the Go redirect child");
    ChildResult {
        lines: child_lines(&output.stdout),
        clock: child_clock_lines(&output.stdout),
        success: output.status.success(),
        peers: Vec::new(),
    }
}

/// The Go `httpfile` oracle: the repository's own Go implementation driven
/// through the same child protocol as the Rust child. Its error lines always
/// carry the class (`PROXYCHILD <i> err <kind>`), so a body failure can be
/// compared with Go's `io.ErrUnexpectedEOF` mapping rather than with wording.
fn run_go_httpfile(urls: &[String], env: &[(&str, &str)]) -> ChildResult {
    let oracle = go_httpfile_oracle().expect("Go httpfile oracle built by the caller");
    let mut cmd = Command::new(oracle);
    cmd.arg(urls.join(","))
        .env_clear()
        .envs(env.iter().map(|(k, v)| (k.to_string(), v.to_string())));
    let output = cmd.output().expect("run the Go httpfile child");
    ChildResult {
        lines: child_lines(&output.stdout),
        clock: child_clock_lines(&output.stdout),
        success: output.status.success(),
        peers: Vec::new(),
    }
}

/// `PROXYCHILD <i> ok <n> <err?>` → `(i, ok, n)`. Error text is deliberately
/// dropped: the two implementations word it differently, and the port promises
/// only that a transport error is redacted.
fn outcome(line: &str) -> (usize, bool, usize) {
    let parts: Vec<&str> = line.split_whitespace().collect();
    let idx: usize = parts[1].parse().expect("child index");
    match parts[2] {
        "ok" => (idx, true, parts[3].parse().expect("byte count")),
        _ => (idx, false, 0),
    }
}

fn outcomes(child: &ChildResult) -> Vec<(usize, bool, usize)> {
    child.lines.iter().map(|l| outcome(l)).collect()
}

/// The `err <kind>` lines of a child run. Only produced when the child was
/// asked for error classes (`VOD_PROXY_CHILD_KINDS` for the Rust child; always
/// for the Go `httpfile` oracle), so the ordinary protocol is unchanged.
fn error_kinds(child: &ChildResult) -> Vec<(usize, String)> {
    child
        .lines
        .iter()
        .filter_map(|line| {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() == 4 && parts[2] == "err" {
                Some((parts[1].parse().ok()?, parts[3].to_string()))
            } else {
                None
            }
        })
        .collect()
}

/// The exact `err <text>` of a child run. The Rust child prints the text unless
/// `VOD_PROXY_CHILD_KINDS` is set; the Go `httpfile` oracle prints it when
/// `VOD_GO_ERROR_TEXT` is set. Both texts are already redacted by the
/// implementation, so pinning them is safe and catches an error-class mapping
/// that happens to land in the same broad kind.
fn error_texts(child: &ChildResult) -> Vec<(usize, String)> {
    child
        .lines
        .iter()
        .filter_map(|line| {
            let rest = line.strip_prefix(&format!("{CHILD_PREFIX} "))?;
            let (index, tail) = rest.split_once(' ')?;
            Some((index.parse().ok()?, tail.strip_prefix("err ")?.to_string()))
        })
        .collect()
}

/// What one client run did, as the proxy and the origins saw it.
struct Observed {
    lines: Vec<String>,
    outcome: (usize, bool, usize),
    proxy: Vec<ProxyHit>,
    plain: Vec<OriginHit>,
    tls: Vec<OriginHit>,
}

impl Observed {
    /// A comparable view of one run: what reached the proxy and the origins.
    /// Diagnostics that differ by wording (error text, header order) are left
    /// out so a Rust/Go mismatch points at routing or credentials.
    fn summary(&self) -> (Vec<String>, Vec<String>, Vec<String>) {
        (
            self.proxy
                .iter()
                .map(|h| {
                    format!(
                        "{} {} [{}] [{}] [{}] [{}]",
                        h.method, h.target, h.authorization, h.range, h.if_match, h.referer
                    )
                })
                .collect(),
            self.plain
                .iter()
                .map(|h| {
                    format!(
                        "{} [{}] [{}] [{}] [{}] [{}]",
                        h.target,
                        h.proxy_authorization,
                        h.authorization,
                        h.range,
                        h.if_match,
                        h.referer
                    )
                })
                .collect(),
            self.tls
                .iter()
                .map(|h| {
                    format!(
                        "{} [{}] [{}] [{}] [{}] [{}]",
                        h.target,
                        h.proxy_authorization,
                        h.authorization,
                        h.range,
                        h.if_match,
                        h.referer
                    )
                })
                .collect(),
        )
    }
}

/// How the connections of one client run are identified.
///
/// The Rust child (and an in-process client) says which sockets it dialled from.
/// The Go oracle child cannot, so its phase attributes by content instead: only
/// the requests that carry one of the test's own resource markers are counted,
/// and a foreign probe's `GET /` carries none. Never a bare count.
enum Attrib<'a> {
    /// Local addresses the client reported dialling from, plus the sockets a
    /// test proxy opened upstream: an origin reached through a tunnel sees the
    /// *proxy's* connection, not the client's.
    Peers(Vec<std::net::SocketAddr>),
    /// The test's own resource markers (the Go oracle's form).
    Markers(&'a Markers),
}

impl Attrib<'_> {
    fn client(&self) -> Client {
        match self {
            Attrib::Peers(peers) => Client::child(peers.clone()),
            Attrib::Markers(_) => Client::in_process(),
        }
    }
}

/// Run one client and report the requests the observers received during it.
///
/// `markers` is `None` for a client that reports its sockets (the Rust child),
/// and the test's own resource markers for the Go oracle.
fn observe_one(
    run: impl FnOnce() -> ChildResult,
    markers: Option<&Markers>,
    proxy: &ForwardProxy,
    plain: &Origin,
    tls: &TlsOrigin,
) -> Observed {
    let at = (proxy.len(), plain.len(), tls.len());
    let child = run();
    let outcome = *outcomes(&child)
        .first()
        .unwrap_or_else(|| panic!("child produced no outcome: {:?}", child.lines));
    let attrib = match markers {
        Some(markers) => Attrib::Markers(markers),
        None => {
            let mut peers = child.peers.clone();
            peers.extend(proxy.upstream_peers());
            Attrib::Peers(peers)
        }
    };
    let (p, o, t) = match &attrib {
        Attrib::Peers(_) => {
            let client = attrib.client();
            (
                proxy.hits_since(at.0, &client),
                plain.hits_since(at.1, &client),
                tls.hits_since(at.2, &client),
            )
        }
        Attrib::Markers(markers) => (
            proxy.hits_since_matching(at.0, markers),
            plain.hits_since_matching(at.1, markers),
            tls.hits_since_matching(at.2, markers),
        ),
    };
    Observed {
        lines: child.lines,
        outcome,
        proxy: p,
        plain: o,
        tls: t,
    }
}

/// Both clients, one after the other, with the same URL and environment: the
/// Go oracle and this port must leave the same trace at every observer.
fn observe_both(
    url: &str,
    env: &[(&str, &str)],
    markers: &Markers,
    proxy: &ForwardProxy,
    plain: &Origin,
    tls: &TlsOrigin,
) -> (Observed, Observed) {
    let mut rust_env: Vec<(&str, &str)> = env.to_vec();
    rust_env.push(("VOD_PROXY_CHILD_INSECURE", "1"));
    let rust = observe_one(
        || run_rust_child(&[url.to_string()], &rust_env),
        None,
        proxy,
        plain,
        tls,
    );
    let go = observe_one(
        || run_go_redirect(url, env),
        Some(markers),
        proxy,
        plain,
        tls,
    );
    assert_eq!(
        rust.summary(),
        go.summary(),
        "Rust vs Go trace for {url}\nrust {:?}\ngo {:?}",
        rust.lines,
        go.lines
    );
    assert_eq!(rust.outcome, go.outcome, "Rust vs Go outcome for {url}");
    (rust, go)
}

/// The same parity check when the first hop's TLS origin answers with a
/// redirect instead of bytes (https -> http).
fn observe_both_tls_redirect(
    url: &str,
    env: &[(&str, &str)],
    markers: &Markers,
    proxy: &ForwardProxy,
    plain: &Origin,
    tls: &TlsRedirectOrigin,
) -> (Observed, Observed) {
    let at = (proxy.len(), plain.len(), tls.len());
    let mut rust_env: Vec<(&str, &str)> = env.to_vec();
    rust_env.push(("VOD_PROXY_CHILD_INSECURE", "1"));
    let rust_child = run_rust_child(&[url.to_string()], &rust_env);
    let rust_outcome = *outcomes(&rust_child)
        .first()
        .unwrap_or_else(|| panic!("child produced no outcome: {:?}", rust_child.lines));
    let mut peers = rust_child.peers.clone();
    peers.extend(proxy.upstream_peers());
    let rust_client = Client::child(peers);
    let rust = Observed {
        lines: rust_child.lines,
        outcome: rust_outcome,
        proxy: proxy.hits_since(at.0, &rust_client),
        plain: plain.hits_since(at.1, &rust_client),
        tls: tls.hits_since(at.2, &rust_client),
    };
    let go_at = (proxy.len(), plain.len(), tls.len());
    let go_child = run_go_redirect(url, env);
    let go_outcome = *outcomes(&go_child)
        .first()
        .unwrap_or_else(|| panic!("child produced no outcome: {:?}", go_child.lines));
    let go = Observed {
        lines: go_child.lines,
        outcome: go_outcome,
        proxy: proxy.hits_since_matching(go_at.0, markers),
        plain: plain.hits_since_matching(go_at.1, markers),
        tls: tls.hits_since_matching(go_at.2, markers),
    };
    assert_eq!(
        rust.summary(),
        go.summary(),
        "Rust vs Go trace for {url}\nrust {:?}\ngo {:?}",
        rust.lines,
        go.lines
    );
    assert_eq!(rust.outcome, go.outcome, "Rust vs Go outcome for {url}");
    (rust, go)
}

/// One client run observed at two plain origins: the redirecting origin and a
/// second host a hostile `Location` must (or, for a real network-path
/// reference, must not) reach. Attributed by the child's own sockets.
fn observe_two_origins(
    run: impl FnOnce() -> ChildResult,
    first: &Origin,
    second: &Origin,
) -> (Vec<(usize, bool, usize)>, Vec<OriginHit>, Vec<OriginHit>) {
    let (a, b) = (first.len(), second.len());
    let child = run();
    let client = Client::child(child.peers.clone());
    (
        outcomes(&child),
        first.hits_since(a, &client),
        second.hits_since(b, &client),
    )
}

/// The same for the Go oracle: the requests carrying the test's own markers.
fn observe_two_origins_go(
    run: impl FnOnce() -> ChildResult,
    markers: &Markers,
    first: &Origin,
    second: &Origin,
) -> (Vec<(usize, bool, usize)>, Vec<OriginHit>, Vec<OriginHit>) {
    let (a, b) = (first.len(), second.len());
    let child = run();
    (
        outcomes(&child),
        first.hits_since_matching(a, markers),
        second.hits_since_matching(b, markers),
    )
}

// ---------------------------------------------------------------------------
// Transport scenarios
// ---------------------------------------------------------------------------

#[test]
fn http_proxy_is_used_and_bypasses_loopback() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(_) = go_oracle_or_skip("http_proxy_is_used_and_bypasses_loopback") else {
        return;
    };
    let data = test_data(1000);
    let origin = Origin::start(data.clone());
    let proxy = ForwardProxy::start(origin.loopback_connect());

    // A name the proxy resolves (it ignores the authority and connects to the
    // origin): the client must send it to the proxy, absolute-form.
    let proxied = origin.url("example.test");
    let proxy_url = proxy.url();
    let env_refs = [("HTTP_PROXY", proxy_url.as_str())];
    let markers = Markers::new()
        .port(origin.port)
        .port(proxy.port)
        .path("/movie.mp4?token=SECRET");
    let origin_at = origin.len();
    let rust = run_rust_child(std::slice::from_ref(&proxied), &env_refs);
    assert!(rust.success, "Rust child failed");
    assert_eq!(
        outcomes(&rust),
        vec![(0, true, 64)],
        "Rust: {:?}",
        rust.lines
    );
    let rust_client = Client::child(rust.peers.clone());
    let hits = proxy.hits(&rust_client);
    assert_eq!(
        hits.len(),
        1,
        "Rust: proxy hits {hits:?}; foreign {:?}",
        proxy.hits_since_all(0)
    );
    assert_eq!(hits[0].method, "GET");
    assert!(
        hits[0].target.starts_with("http://example.test:"),
        "Rust: forward proxy wants an absolute-form target, got {:?}",
        hits[0].target
    );
    assert_eq!(hits[0].authorization, "", "Rust: no proxy credentials");
    assert_eq!(
        origin.hits_since(origin_at, &Client::in_process()).len(),
        1,
        "Rust: the proxied request reached the origin"
    );

    let at = proxy.len();
    let go = run_go_child(&[proxied], &env_refs);
    assert!(go.success, "Go child failed");
    assert_eq!(outcomes(&go), outcomes(&rust), "Go vs Rust outcome");
    let go_hits = proxy.hits_since_matching(at, &markers);
    assert_eq!(
        go_hits.len(),
        1,
        "Go: proxy hits {go_hits:?}; everything since: {:?}",
        proxy.hits_since_all(at)
    );
    assert_eq!(go_hits[0].target, hits[0].target, "Go vs Rust target");

    // Loopback never uses a proxy, even though one is configured and would
    // accept the request.
    let direct = format!("http://127.0.0.1:{}/movie.mp4?token=SECRET", origin.port);
    let at = (proxy.len(), origin.len());
    let rust = run_rust_child(std::slice::from_ref(&direct), &env_refs);
    assert_eq!(
        outcomes(&rust),
        vec![(0, true, 64)],
        "Rust: {:?}",
        rust.lines
    );
    let rust_direct = Client::child(rust.peers.clone());
    assert_eq!(
        proxy.hits_since(at.0, &rust_direct).len(),
        0,
        "Rust: loopback used the proxy"
    );
    assert_eq!(
        origin.hits_since(at.1, &rust_direct).len(),
        1,
        "Rust: the direct request reached the origin"
    );
    let at = proxy.len();
    let go = run_go_child(&[direct], &env_refs);
    assert_eq!(outcomes(&go), vec![(0, true, 64)], "Go: {:?}", go.lines);
    assert_eq!(
        proxy.hits_since_matching(at, &markers).len(),
        0,
        "Go: loopback used the proxy"
    );
}

#[test]
fn go_url_forms_route_like_go() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(_) = go_oracle_or_skip("go_url_forms_route_like_go") else {
        return;
    };
    let origin = Origin::start(test_data(1000));
    let proxy = ForwardProxy::start(origin.loopback_connect());
    // A non-loopback target keeps the loopback bypass out of the decision.
    let Some(ip) = non_loopback_ipv4() else {
        eprintln!("skipping go_url_forms_route_like_go: no non-loopback IPv4");
        return;
    };
    if TcpStream::connect_timeout(&(ip, origin.port).into(), Duration::from_secs(2)).is_err() {
        eprintln!("skipping go_url_forms_route_like_go: {ip} unreachable");
        return;
    }
    let target = format!("http://{ip}:{}/movie.mp4?token=SECRET", origin.port);

    #[derive(Clone, Copy, PartialEq, Debug)]
    enum Route {
        /// The live forward proxy must see the absolute-form request.
        Proxy,
        /// The request must reach the origin without touching the proxy.
        Direct,
        /// Neither the proxy nor the origin may be reached.
        Fail,
    }
    struct RouteCase {
        name: &'static str,
        value: String,
        route: Route,
        auth: Option<&'static str>,
    }
    let p = proxy.port;
    let cases = vec![
        RouteCase {
            name: "plain_proxy",
            value: format!("http://127.0.0.1:{p}"),
            route: Route::Proxy,
            auth: None,
        },
        RouteCase {
            name: "uppercase_scheme",
            value: format!("HTTP://127.0.0.1:{p}"),
            route: Route::Proxy,
            auth: None,
        },
        RouteCase {
            name: "literal_port_zeros",
            value: format!("http://127.0.0.1:0{p}"),
            route: Route::Proxy,
            auth: None,
        },
        // An empty userinfo is present in Go's URL, so it sends Basic Og==;
        // the transport form has to keep that presence.
        RouteCase {
            name: "empty_userinfo",
            value: format!("http://@127.0.0.1:{p}"),
            route: Route::Proxy,
            auth: Some("Basic Og=="),
        },
        RouteCase {
            name: "empty_password",
            value: format!("http://user:@127.0.0.1:{p}"),
            route: Route::Proxy,
            auth: Some("Basic dXNlcjo="),
        },
        RouteCase {
            name: "at_in_password",
            value: format!("http://user:p@ss@127.0.0.1:{p}"),
            route: Route::Proxy,
            auth: Some("Basic dXNlcjpwQHNz"),
        },
        RouteCase {
            name: "percent_userinfo",
            value: format!("http://user%40name:p%3Ass@127.0.0.1:{p}"),
            route: Route::Proxy,
            auth: Some("Basic dXNlckBuYW1lOnA6c3M="),
        },
        RouteCase {
            name: "query_bad_escape",
            value: format!("http://127.0.0.1:{p}/ignored?a=%zz"),
            route: Route::Proxy,
            auth: None,
        },
        RouteCase {
            name: "socks4_scheme",
            value: format!("socks4://127.0.0.1:{p}"),
            route: Route::Proxy,
            auth: None,
        },
        // Both parses fail, so Go's config.init ignores the value and the
        // request goes direct.
        RouteCase {
            name: "space_host_direct",
            value: "ho st:80".to_string(),
            route: Route::Direct,
            auth: None,
        },
        RouteCase {
            name: "percent_space_host_direct",
            value: "a%20b:80".to_string(),
            route: Route::Direct,
            auth: None,
        },
        RouteCase {
            name: "numeric_bad_port_direct",
            value: "127.0.0.1:80%".to_string(),
            route: Route::Direct,
            auth: None,
        },
        RouteCase {
            name: "leading_space_direct",
            value: format!(" http://127.0.0.1:{p}"),
            route: Route::Direct,
            auth: None,
        },
        // Parsed but undialable: a non-nil proxy in Go, never a direct
        // connection. None of these may reach the live proxy or the origin.
        RouteCase {
            name: "double_slash_hostless",
            value: format!("//127.0.0.1:{p}"),
            route: Route::Fail,
            auth: None,
        },
        RouteCase {
            name: "leading_slash_hostless",
            value: format!("/127.0.0.1:{p}"),
            route: Route::Fail,
            auth: None,
        },
        RouteCase {
            name: "opaque_bad_percent",
            value: "proxy:80%".to_string(),
            route: Route::Fail,
            auth: None,
        },
        RouteCase {
            name: "port_out_of_range",
            value: "http://127.0.0.1:99999".to_string(),
            route: Route::Fail,
            auth: None,
        },
    ];

    // A request of this test's own carries the origin's port and the target
    // path; a foreign probe's `GET /` carries neither.
    let markers = Markers::new()
        .port(origin.port)
        .port(p)
        .path("/movie.mp4?token=SECRET");
    for c in &cases {
        let env = [("HTTP_PROXY", c.value.as_str())];
        let rust_at = (proxy.len(), origin.len());
        let rust = run_rust_child(std::slice::from_ref(&target), &env);
        let rust_client = Client::child(rust.peers.clone());
        let rust_hits = proxy.hits_since(rust_at.0, &rust_client);
        // A proxied hop reaches the origin from the proxy double's socket; a
        // direct hop from the child's. The client covers both ends of its own
        // chain.
        let rust_origin = origin.hits_since(rust_at.1, &rust_client).len();
        assert!(
            !rust
                .lines
                .iter()
                .any(|l| l.contains("supersecret") || l.contains("p@ss") || l.contains("p:ss")),
            "{}: Rust child output leaks proxy credentials: {:?}",
            c.name,
            rust.lines
        );

        let go_at = (proxy.len(), origin.len());
        let go = run_go_child(std::slice::from_ref(&target), &env);
        let go_hits = proxy.hits_since_matching(go_at.0, &markers);
        let go_origin = origin.hits_since_matching(go_at.1, &markers).len();

        assert_eq!(
            outcomes(&rust),
            outcomes(&go),
            "{}: Rust vs Go outcome: {:?} vs {:?}",
            c.name,
            rust.lines,
            go.lines
        );
        assert_eq!(
            rust_hits.len(),
            go_hits.len(),
            "{}: proxy hit count: Rust {:?} vs Go {:?}",
            c.name,
            rust_hits,
            go_hits
        );
        assert_eq!(
            rust_origin, go_origin,
            "{}: origin hit count: Rust {rust_origin} vs Go {go_origin}",
            c.name
        );
        match c.route {
            Route::Proxy => {
                assert_eq!(rust_hits.len(), 1, "{}: {:?}", c.name, rust.lines);
                assert_eq!(go_hits.len(), 1, "{}: {:?}", c.name, go.lines);
                assert_eq!(rust_origin, 1, "{}: origin not reached", c.name);
                assert_eq!(
                    rust_hits[0].authorization, go_hits[0].authorization,
                    "{}: Proxy-Authorization: Rust vs Go",
                    c.name
                );
                if let Some(auth) = c.auth {
                    assert_eq!(rust_hits[0].authorization, auth, "{}: Rust auth", c.name);
                    assert_eq!(go_hits[0].authorization, auth, "{}: Go auth", c.name);
                }
            }
            Route::Direct => {
                assert_eq!(rust_hits.len(), 0, "{}: {:?}", c.name, rust.lines);
                assert_eq!(go_hits.len(), 0, "{}: {:?}", c.name, go.lines);
                assert_eq!(rust_origin, 1, "{}: Rust must go direct", c.name);
                assert_eq!(go_origin, 1, "{}: Go must go direct", c.name);
            }
            Route::Fail => {
                assert_eq!(rust_hits.len(), 0, "{}: {:?}", c.name, rust.lines);
                assert_eq!(go_hits.len(), 0, "{}: {:?}", c.name, go.lines);
                assert_eq!(rust_origin, 0, "{}: Rust reached the origin", c.name);
                assert_eq!(go_origin, 0, "{}: Go reached the origin", c.name);
                assert!(!outcomes(&rust)[0].1, "{}: Rust must fail", c.name);
                assert!(!outcomes(&go)[0].1, "{}: Go must fail", c.name);
            }
        }
    }
}

#[test]
fn no_proxy_selects_the_route() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(_) = go_oracle_or_skip("no_proxy_selects_the_route") else {
        return;
    };
    let data = test_data(1000);
    let origin = Origin::start(data);
    let proxy = ForwardProxy::start(origin.loopback_connect());
    // A non-loopback address of this host, so NO_PROXY — not the localhost
    // rule — is what decides. Skip only when the address is actually
    // unreachable (sandbox or firewall), never on a mismatch.
    let Some(ip) = non_loopback_ipv4() else {
        eprintln!("skipping no_proxy_selects_the_route: no non-loopback IPv4");
        return;
    };
    if TcpStream::connect_timeout(&(ip, origin.port).into(), Duration::from_secs(2)).is_err() {
        eprintln!("skipping no_proxy_selects_the_route: {ip} unreachable");
        return;
    }
    let url = format!("http://{ip}:{}/movie.mp4?token=SECRET", origin.port);
    let no_proxy = ip.to_string();
    let proxy_url = proxy.url();
    let env = [
        ("HTTP_PROXY", proxy_url.as_str()),
        ("NO_PROXY", no_proxy.as_str()),
    ];

    let markers = Markers::new()
        .port(origin.port)
        .port(origin.port)
        .path("/movie.mp4?token=SECRET")
        .path("/movie.mp4");
    let rust = run_rust_child(std::slice::from_ref(&url), &env);
    assert_eq!(
        outcomes(&rust),
        vec![(0, true, 64)],
        "Rust: {:?}",
        rust.lines
    );
    let rust_client = Client::child(rust.peers.clone());
    assert_eq!(proxy.hits(&rust_client).len(), 0, "Rust: NO_PROXY ignored");
    let at = proxy.len();
    let go = run_go_child(&[url], &env);
    assert_eq!(outcomes(&go), vec![(0, true, 64)], "Go: {:?}", go.lines);
    assert_eq!(
        proxy.hits_since_matching(at, &markers).len(),
        0,
        "Go: NO_PROXY ignored"
    );

    // Without NO_PROXY the same address goes to the proxy.
    let env_proxy = [("HTTP_PROXY", proxy_url.as_str())];
    let rust = run_rust_child(
        &[format!("http://{ip}:{}/movie.mp4", origin.port)],
        &env_proxy,
    );
    assert_eq!(
        outcomes(&rust),
        vec![(0, true, 64)],
        "Rust: {:?}",
        rust.lines
    );
    let rust_client = Client::child(rust.peers.clone());
    assert_eq!(
        proxy.hits(&rust_client).len(),
        1,
        "Rust: proxy not used without NO_PROXY"
    );
}

#[test]
fn socks5_proxies_match_go_remote_dns_and_auth() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(_) = go_oracle_or_skip("socks5_proxies_match_go_remote_dns_and_auth") else {
        return;
    };
    let origin = Origin::start(test_data(1000));
    // The target name does not resolve locally; the SOCKS server is the
    // resolver and maps it to the local origin. A client that resolves the
    // name itself fails before the handshake.
    let url = origin.url("example.test");

    let socks = SocksProxy::start(origin.loopback_connect(), None);
    // The name the client asks the proxy to resolve is the test's own; a local
    // probe cannot produce a SOCKS `CONNECT` for it.
    let markers = Markers::new().port(origin.port).text("example.test");
    // Go treats socks5 exactly like socks5h: the host name is sent to the
    // proxy. reqwest's socks5 does local DNS, so the port normalizes both.
    for scheme in ["socks5", "socks5h"] {
        let proxy_url = socks.url(scheme);
        let env = [("HTTP_PROXY", proxy_url.as_str())];
        socks.clear();

        let rust = run_rust_child(std::slice::from_ref(&url), &env);
        assert_eq!(
            outcomes(&rust),
            vec![(0, true, 64)],
            "{scheme}: Rust: {:?}",
            rust.lines
        );
        let rust_client = Client::child(rust.peers.clone());
        let hits = socks.hits(&rust_client);
        assert_eq!(hits.len(), 1, "{scheme}: Rust hits {hits:?}");
        assert_eq!(hits[0].atyp, 3, "{scheme}: Rust must send a host name");
        assert_eq!(hits[0].addr, "example.test", "{scheme}: Rust target host");
        assert_eq!(hits[0].port, origin.port, "{scheme}: Rust target port");

        let at = socks.len();
        let go = run_go_child(std::slice::from_ref(&url), &env);
        assert_eq!(
            outcomes(&go),
            vec![(0, true, 64)],
            "{scheme}: Go: {:?}",
            go.lines
        );
        let go_hits = socks.hits_since_matching(at, &markers);
        assert_eq!(go_hits.len(), 1, "{scheme}: Go hits {go_hits:?}");
        assert_eq!(go_hits[0].atyp, hits[0].atyp, "{scheme}: atyp");
        assert_eq!(go_hits[0].addr, hits[0].addr, "{scheme}: address");
        assert_eq!(go_hits[0].port, hits[0].port, "{scheme}: port");
    }

    // Username/password goes to the SOCKS server (not Proxy-Authorization).
    let socks = SocksProxy::start(origin.loopback_connect(), Some(("user", "supersecret")));
    let proxy_url = socks.url_with_auth();
    let env = [("HTTP_PROXY", proxy_url.as_str())];

    let rust = run_rust_child(std::slice::from_ref(&url), &env);
    assert_eq!(
        outcomes(&rust),
        vec![(0, true, 64)],
        "auth: Rust: {:?}",
        rust.lines
    );
    let rust_client = Client::child(rust.peers.clone());
    let hits = socks.hits(&rust_client);
    assert_eq!(hits.len(), 1, "auth: Rust hits {hits:?}");
    assert_eq!(hits[0].user, "user", "auth: Rust SOCKS username");
    assert_eq!(hits[0].pass, "supersecret", "auth: Rust SOCKS password");
    assert!(
        !rust.lines.iter().any(|l| l.contains("supersecret")),
        "auth: Rust child output leaks the proxy password"
    );

    let at = socks.len();
    let go = run_go_child(std::slice::from_ref(&url), &env);
    assert_eq!(
        outcomes(&go),
        vec![(0, true, 64)],
        "auth: Go: {:?}",
        go.lines
    );
    let go_hits = socks.hits_since_matching(at, &markers);
    assert_eq!(go_hits.len(), 1, "auth: Go hits {go_hits:?}");
    assert_eq!(go_hits[0].user, hits[0].user, "auth: Go vs Rust username");
    assert_eq!(go_hits[0].pass, hits[0].pass, "auth: Go vs Rust password");
    assert!(
        !go.lines.iter().any(|l| l.contains("supersecret")),
        "auth: Go child output leaks the proxy password"
    );

    // A loopback target bypasses the SOCKS proxy entirely for both clients,
    // even though the proxy is configured and reachable.
    let direct = format!("http://127.0.0.1:{}/movie.mp4?token=SECRET", origin.port);
    let rust = run_rust_child(std::slice::from_ref(&direct), &env);
    assert_eq!(
        outcomes(&rust),
        vec![(0, true, 64)],
        "loopback: Rust: {:?}",
        rust.lines
    );
    let rust_client = Client::child(rust.peers.clone());
    assert_eq!(
        socks.accept_count(&rust_client),
        0,
        "loopback: Rust used SOCKS"
    );
    let at = socks.len();
    let go = run_go_child(&[direct], &env);
    assert_eq!(
        outcomes(&go),
        vec![(0, true, 64)],
        "loopback: Go: {:?}",
        go.lines
    );
    assert_eq!(
        socks.hits_since_matching(at, &markers).len(),
        0,
        "loopback: Go used SOCKS"
    );
}

#[test]
fn proxy_credentials_are_sent_as_basic_auth() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(_) = go_oracle_or_skip("proxy_credentials_are_sent_as_basic_auth") else {
        return;
    };
    let data = test_data(1000);
    let origin = Origin::start(data);
    let proxy = ForwardProxy::start(origin.loopback_connect());
    let url = origin.url("example.test");
    let auth = proxy.url_with_auth("user", "supersecret");
    let env = [("HTTP_PROXY", auth.as_str())];

    let rust = run_rust_child(std::slice::from_ref(&url), &env);
    assert_eq!(
        outcomes(&rust),
        vec![(0, true, 64)],
        "Rust: {:?}",
        rust.lines
    );
    let rust_client = Client::child(rust.peers.clone());
    let hits = proxy.hits(&rust_client);
    assert_eq!(hits.len(), 1, "Rust hits: {hits:?}");
    // base64("user:supersecret")
    assert_eq!(
        hits[0].authorization, "Basic dXNlcjpzdXBlcnNlY3JldA==",
        "Rust: Proxy-Authorization"
    );
    assert!(
        !rust.lines.iter().any(|l| l.contains("supersecret")),
        "Rust child output leaks the proxy password"
    );
    let at = proxy.len();
    let go = run_go_child(&[url], &env);
    assert_eq!(outcomes(&go), vec![(0, true, 64)], "Go: {:?}", go.lines);
    let markers = Markers::new()
        .port(origin.port)
        .path("/movie.mp4?token=SECRET");
    let go_hits = proxy.hits_since_matching(at, &markers);
    assert_eq!(go_hits.len(), 1);
    assert_eq!(
        go_hits[0].authorization, hits[0].authorization,
        "Go vs Rust Proxy-Authorization"
    );
    assert!(
        !go.lines.iter().any(|l| l.contains("supersecret")),
        "Go child output leaks the proxy password"
    );
}

#[test]
fn https_uses_https_proxy_only() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(_) = go_oracle_or_skip("https_uses_https_proxy_only") else {
        return;
    };
    let data = test_data(1000);
    let origin = Origin::start(data);
    let proxy = ForwardProxy::start(origin.loopback_connect());
    // The tunnel target is a name that does not resolve; both clients must
    // still ask the proxy for it. TLS then fails, which is expected.
    let url = format!(
        "https://example.test:{}/movie.mp4?token=SECRET",
        origin.port
    );
    // Credentials in the proxy URL must reach the CONNECT request.
    let proxy_url = proxy.url_with_auth("user", "supersecret");

    let env = [("HTTPS_PROXY", proxy_url.as_str())];
    let rust = run_rust_child(std::slice::from_ref(&url), &env);
    assert_eq!(
        outcomes(&rust),
        vec![(0, false, 0)],
        "Rust: {:?}",
        rust.lines
    );
    // The Rust client's CONNECT fails inside its connector (the TLS session in
    // the tunnel never starts), and a connector reports no local address for a
    // hop that failed, so this one count is by content: the request names this
    // test's own origin port, which a foreign probe's `GET /` cannot carry.
    let marker = Markers::new().port(origin.port);
    let hits = proxy.hits_matching(|hit| marker.names(&hit.target));
    assert_eq!(hits.len(), 1, "Rust: CONNECT hits {hits:?}");
    assert_eq!(hits[0].method, "CONNECT", "Rust: method");
    assert_eq!(
        hits[0].target,
        format!("example.test:{}", origin.port),
        "Rust: CONNECT authority"
    );
    assert_eq!(
        hits[0].authorization, "Basic dXNlcjpzdXBlcnNlY3JldA==",
        "Rust: CONNECT Proxy-Authorization"
    );
    let at = proxy.len();
    let markers = Markers::new()
        .port(origin.port)
        .path("/movie.mp4?token=SECRET");
    let go = run_go_child(std::slice::from_ref(&url), &env);
    assert_eq!(outcomes(&go), vec![(0, false, 0)], "Go: {:?}", go.lines);
    let go_hits = proxy.hits_since_matching(at, &markers);
    assert_eq!(go_hits.len(), 1, "Go: CONNECT hits {go_hits:?}");
    assert_eq!(go_hits[0].method, "CONNECT");
    assert_eq!(
        go_hits[0].target, hits[0].target,
        "Go vs Rust CONNECT authority"
    );
    assert_eq!(
        go_hits[0].authorization, hits[0].authorization,
        "Go vs Rust CONNECT Proxy-Authorization"
    );
    proxy.clear();

    // HTTP_PROXY alone must not be used for an https request (Go 1.26).
    let env_http = [("HTTP_PROXY", proxy_url.as_str())];
    let rust = run_rust_child(std::slice::from_ref(&url), &env_http);
    assert_eq!(
        outcomes(&rust),
        vec![(0, false, 0)],
        "Rust: {:?}",
        rust.lines
    );
    let rust_client = Client::child(rust.peers.clone());
    assert_eq!(
        proxy.hits(&rust_client).len(),
        0,
        "Rust: HTTP_PROXY used for https"
    );
    // (The CONNECT marker above is the only content-attributed count here; the
    // negative below is over every request that names this test's origin.)
    let at = proxy.len();
    let go = run_go_child(&[url], &env_http);
    assert_eq!(outcomes(&go), vec![(0, false, 0)], "Go: {:?}", go.lines);
    assert_eq!(
        proxy.hits_since_matching(at, &markers).len(),
        0,
        "Go: HTTP_PROXY used for https"
    );
}

#[test]
fn proxy_authorization_stays_on_the_https_proxy_hop() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    if go_redirect_oracle_or_skip("proxy_authorization_stays_on_the_https_proxy_hop").is_none() {
        return;
    }
    let data = test_data(1000);
    let tls = TlsOrigin::start(data.clone());
    let plain = Origin::start(data);
    let authority = tls.authority("example.test");
    let mut routes = HashMap::new();
    routes.insert(authority.clone(), tls.loopback_connect());
    let proxy = ForwardProxy::start_tunnelling(tls.loopback_connect(), routes);
    let url = tls.url("example.test");

    // Every credential form Go can read from a proxy URL. The empty ones are
    // why this test exists: the header belongs to the tunnel, not to the
    // request that travels inside it.
    let cases = [
        (
            "empty userinfo",
            proxy.url_with_empty_userinfo(),
            "Basic Og==",
        ),
        (
            "empty user and password",
            format!("http://:@127.0.0.1:{}", proxy.port),
            "Basic Og==",
        ),
        (
            "named user",
            proxy.url_with_auth("user", "supersecret"),
            "Basic dXNlcjpzdXBlcnNlY3JldA==",
        ),
    ];
    // A request of this test's own names the tunnel authority (which carries the
    // origin's port) and the target path; a foreign probe's `GET /` names
    // neither.
    let markers = Markers::new()
        .port(tls.port)
        .port(plain.port)
        .path("/movie.mp4?token=SECRET");
    for (name, proxy_url, want_auth) in cases {
        let env = [("HTTPS_PROXY", proxy_url.as_str())];
        let (rust, go) = observe_both(&url, &env, &markers, &proxy, &plain, &tls);

        assert_eq!(
            rust.outcome,
            (0, true, 64),
            "{name}: Rust: {:?}",
            rust.lines
        );
        assert_eq!(rust.proxy.len(), 1, "{name}: proxy hits {:?}", rust.proxy);
        assert_eq!(rust.proxy[0].method, "CONNECT", "{name}: method");
        assert_eq!(rust.proxy[0].target, authority, "{name}: CONNECT authority");
        assert_eq!(
            rust.proxy[0].authorization, want_auth,
            "{name}: CONNECT Proxy-Authorization"
        );

        assert_eq!(rust.tls.len(), 1, "{name}: TLS origin hits {:?}", rust.tls);
        assert_eq!(rust.tls[0].target, "/movie.mp4?token=SECRET", "{name}");
        assert_eq!(
            rust.tls[0].proxy_authorization, "",
            "{name}: Rust sent proxy credentials on the origin request"
        );
        assert_eq!(
            go.tls[0].proxy_authorization, "",
            "{name}: Go sent proxy credentials on the origin request"
        );
        assert!(
            !rust.lines.iter().any(|l| l.contains("supersecret")),
            "{name}: Rust child output leaks the proxy password"
        );
        assert!(
            !go.lines.iter().any(|l| l.contains("supersecret")),
            "{name}: Go child output leaks the proxy password"
        );
    }
}

/// A redirect starts a new request, so it takes its own proxy hop: the hop
/// carries that hop's credentials, and a hop that goes direct carries none.
/// Both clients are compared at the proxy and at the origin that actually
/// received the request; the TLS origin records the headers inside the tunnel.
#[test]
fn proxy_authorization_follows_each_redirect_hop_only() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    if go_redirect_oracle_or_skip("proxy_authorization_follows_each_redirect_hop_only").is_none() {
        return;
    }
    let data = test_data(1000);
    let tls = TlsOrigin::start(data.clone());
    let authority = tls.authority("example.test");

    // Each initial URL is on the plain origin, and the plain origin names the
    // next hop. The same-host and loopback locations point back at this origin,
    // so they are built from the port it was bound to; the cross-host one only
    // has to be a name the proxy carries (the proxy forwards every target
    // here), and the https one ends at the TLS origin.
    let plain = Origin::start_redirecting_with(data, |port| {
        let mut redirects = HashMap::new();
        redirects.insert(
            "/movie.mp4?token=SECRET".to_string(),
            (
                302,
                format!("https://example.test:{}/final.mp4?token=SECRET", tls.port),
            ),
        );
        redirects.insert(
            "/cross.mp4?token=SECRET".to_string(),
            (
                302,
                "http://other.test:8081/final.mp4?token=SECRET".to_string(),
            ),
        );
        redirects.insert(
            "/same.mp4?token=SECRET".to_string(),
            (
                302,
                format!("http://example.test:{port}/final.mp4?token=SECRET"),
            ),
        );
        redirects.insert(
            "/direct.mp4?token=SECRET".to_string(),
            (
                302,
                format!("http://127.0.0.1:{port}/final.mp4?token=SECRET"),
            ),
        );
        redirects
    });
    let mut routes = HashMap::new();
    routes.insert(authority.clone(), tls.loopback_connect());
    let proxy = ForwardProxy::start_tunnelling(plain.loopback_connect(), routes);

    let cases = [
        (
            "empty http proxy, named https proxy",
            proxy.url_with_empty_userinfo(),
            proxy.url_with_auth("user", "supersecret"),
            "Basic Og==",
            "Basic dXNlcjpzdXBlcnNlY3JldA==",
        ),
        (
            "named http proxy, empty https proxy",
            proxy.url_with_auth("user", "supersecret"),
            proxy.url_with_empty_userinfo(),
            "Basic dXNlcjpzdXBlcnNlY3JldA==",
            "Basic Og==",
        ),
    ];
    // Every hop names this test's own resources: the two origin ports and the
    // targets the redirects point at.
    let markers = Markers::new()
        .port(plain.port)
        .port(tls.port)
        .text("other.test:8081")
        .path("/movie.mp4")
        .path("/final.mp4")
        .path("/same.mp4")
        .path("/direct.mp4")
        .path("/cross.mp4");
    for (name, http_proxy, https_proxy, http_auth, https_auth) in cases {
        let env = [
            ("HTTP_PROXY", http_proxy.as_str()),
            ("HTTPS_PROXY", https_proxy.as_str()),
        ];

        // http -> https: the forward hop carries the http proxy's credentials,
        // the tunnel carries the https proxy's, and the TLS origin gets
        // neither.
        let url = format!("http://example.test:{}/movie.mp4?token=SECRET", plain.port);
        let (rust, go) = observe_both(&url, &env, &markers, &proxy, &plain, &tls);
        assert_eq!(
            rust.outcome,
            (0, true, 64),
            "{name}: Rust: {:?}",
            rust.lines
        );
        assert_eq!(rust.proxy.len(), 2, "{name}: proxy hits {:?}", rust.proxy);
        assert_eq!(rust.proxy[0].method, "GET", "{name}: first hop method");
        assert_eq!(
            rust.proxy[0].authorization, http_auth,
            "{name}: http hop credentials"
        );
        assert_eq!(rust.proxy[1].method, "CONNECT", "{name}: second hop method");
        assert_eq!(rust.proxy[1].target, authority, "{name}: CONNECT authority");
        assert_eq!(
            rust.proxy[1].authorization, https_auth,
            "{name}: https hop credentials"
        );
        assert_eq!(rust.tls.len(), 1, "{name}: TLS hits {:?}", rust.tls);
        assert_eq!(
            rust.tls[0].proxy_authorization, "",
            "{name}: Rust sent proxy credentials inside the tunnel"
        );
        assert_eq!(
            go.tls[0].proxy_authorization, "",
            "{name}: Go sent proxy credentials inside the tunnel"
        );

        // Cross-host redirect: both hops are proxied. The client rebuilds the
        // request for the new URL, so reqwest recomputes the transport-level
        // proxy credential exactly as Go's `connectMethod.proxyAuth` does; the
        // second hop carries the same credentials and the origin still sees
        // none.
        let url = format!("http://example.test:{}/cross.mp4?token=SECRET", plain.port);
        let mut rust_env: Vec<(&str, &str)> = env.to_vec();
        rust_env.push(("VOD_PROXY_CHILD_INSECURE", "1"));
        let rust = observe_one(
            || run_rust_child(std::slice::from_ref(&url), &rust_env),
            None,
            &proxy,
            &plain,
            &tls,
        );
        let go = observe_one(
            || run_go_redirect(&url, &env),
            Some(&markers),
            &proxy,
            &plain,
            &tls,
        );
        assert_eq!(
            rust.outcome,
            (0, true, 64),
            "{name}: Rust: {:?}",
            rust.lines
        );
        assert_eq!(go.outcome, (0, true, 64), "{name}: Go: {:?}", go.lines);
        assert_eq!(rust.proxy.len(), 2, "{name}: cross hits {:?}", rust.proxy);
        assert_eq!(go.proxy.len(), 2, "{name}: Go cross hits {:?}", go.proxy);
        assert!(
            rust.proxy.iter().all(|h| h.method == "GET"),
            "{name}: cross methods {:?}",
            rust.proxy
        );
        assert_eq!(
            rust.proxy[0].authorization, http_auth,
            "{name}: cross first-hop credentials"
        );
        assert_eq!(
            go.proxy[0].authorization, http_auth,
            "{name}: Go cross first-hop credentials"
        );
        assert_eq!(
            rust.proxy[1].target, "http://other.test:8081/final.mp4?token=SECRET",
            "{name}: cross second hop"
        );
        assert_eq!(
            rust.proxy[1].target, go.proxy[1].target,
            "{name}: Go cross second hop"
        );
        assert_eq!(
            rust.proxy[1].authorization, http_auth,
            "{name}: cross-host hop must recompute the proxy credentials"
        );
        assert_eq!(
            go.proxy[1].authorization, http_auth,
            "{name}: Go sends the credentials on every proxy hop"
        );
        assert_eq!(rust.plain.len(), 2, "{name}: cross origin hits");
        assert_eq!(go.plain.len(), 2, "{name}: Go cross origin hits");
        assert!(
            rust.plain.iter().all(|h| h.proxy_authorization.is_empty()),
            "{name}: proxy credentials reached the origin: {:?}",
            rust.plain
        );
        assert!(
            go.plain.iter().all(|h| h.proxy_authorization.is_empty()),
            "{name}: Go sent proxy credentials to the origin: {:?}",
            go.plain
        );

        // Same-host redirect: the hop stays on the proxy (same host, port and
        // scheme), so it must carry the credentials again, and only there.
        let url = format!("http://example.test:{}/same.mp4?token=SECRET", plain.port);
        let (rust, _go) = observe_both(&url, &env, &markers, &proxy, &plain, &tls);
        assert_eq!(
            rust.outcome,
            (0, true, 64),
            "{name}: Rust: {:?}",
            rust.lines
        );
        assert_eq!(rust.proxy.len(), 2, "{name}: same hits {:?}", rust.proxy);
        assert!(
            rust.proxy.iter().all(|h| h.authorization == http_auth),
            "{name}: same credentials {:?}",
            rust.proxy
        );
        assert_eq!(rust.plain.len(), 2, "{name}: same origin hits");
        assert!(
            rust.plain.iter().all(|h| h.proxy_authorization.is_empty()),
            "{name}: proxy credentials reached the origin: {:?}",
            rust.plain
        );

        // Proxied -> direct (loopback bypasses the proxy): the direct hop must
        // not inherit the proxy credentials from the first hop's headers.
        let url = format!("http://example.test:{}/direct.mp4?token=SECRET", plain.port);
        let (rust, _go) = observe_both(&url, &env, &markers, &proxy, &plain, &tls);
        assert_eq!(
            rust.outcome,
            (0, true, 64),
            "{name}: Rust: {:?}",
            rust.lines
        );
        assert_eq!(
            rust.proxy.len(),
            1,
            "{name}: the direct hop used the proxy: {:?}",
            rust.proxy
        );
        assert_eq!(
            rust.proxy[0].authorization, http_auth,
            "{name}: proxied hop credentials"
        );
        assert_eq!(rust.plain.len(), 2, "{name}: direct origin hits");
        assert_eq!(
            rust.plain[1].target, "/final.mp4?token=SECRET",
            "{name}: the direct hop did not reach the origin"
        );
        assert_eq!(
            rust.plain[1].host,
            format!("127.0.0.1:{}", plain.port),
            "{name}: direct hop Host"
        );
        assert_eq!(
            rust.plain[1].proxy_authorization, "",
            "{name}: proxy credentials survived onto the direct hop"
        );
        assert!(
            !rust.lines.iter().any(|l| l.contains("supersecret")),
            "{name}: Rust child output leaks the proxy password"
        );
    }
}

#[test]
fn https_to_http_redirect_recomputes_proxy_auth() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    if go_redirect_oracle_or_skip("https_to_http_redirect_recomputes_proxy_auth").is_none() {
        return;
    }
    let data = test_data(1000);
    let plain = Origin::start(data);
    // The TLS hop redirects to a plain-HTTP host the proxy must carry. It is
    // not loopback, so the second hop cannot bypass the proxy accidentally.
    let location = format!("http://example.test:{}/final.mp4?token=SECRET", plain.port);
    let tls = TlsRedirectOrigin::start(location);
    let mut routes = HashMap::new();
    routes.insert(tls.authority("example.test"), tls.loopback_connect());
    let proxy = ForwardProxy::start_tunnelling(plain.loopback_connect(), routes);

    let http_proxy = proxy.url_with_auth("http-user", "http-secret");
    let https_proxy = proxy.url_with_auth("tls-user", "tls-secret");
    let env = [
        ("HTTP_PROXY", http_proxy.as_str()),
        ("HTTPS_PROXY", https_proxy.as_str()),
    ];
    let url = tls.url_with_host("example.test");
    let markers = Markers::new()
        .port(tls.port)
        .port(plain.port)
        .path("/movie.mp4")
        .path("/final.mp4");
    let (rust, go) = observe_both_tls_redirect(&url, &env, &markers, &proxy, &plain, &tls);

    assert_eq!(
        rust.outcome,
        (0, true, 64),
        "https->http: Rust: {:?}",
        rust.lines
    );
    assert_eq!(rust.proxy.len(), 2, "https->http hits {:?}", rust.proxy);
    assert_eq!(rust.proxy[0].method, "CONNECT", "https->http first hop");
    assert_eq!(
        rust.proxy[0].target,
        tls.authority("example.test"),
        "https->http CONNECT authority"
    );
    assert_eq!(
        rust.proxy[0].authorization, "Basic dGxzLXVzZXI6dGxzLXNlY3JldA==",
        "https->http CONNECT credentials"
    );
    assert_eq!(rust.proxy[1].method, "GET", "https->http second hop");
    assert_eq!(
        rust.proxy[1].target,
        format!("http://example.test:{}/final.mp4?token=SECRET", plain.port),
        "https->http second hop target"
    );
    assert_eq!(
        rust.proxy[1].authorization, "Basic aHR0cC11c2VyOmh0dHAtc2VjcmV0",
        "https->http forward hop must use the http proxy's own credentials"
    );
    assert_eq!(
        rust.proxy[1].authorization, go.proxy[1].authorization,
        "https->http credentials vs Go"
    );
    assert_eq!(
        rust.proxy[1].range, "bytes=0-63",
        "https->http range must survive the scheme change"
    );
    assert_eq!(
        rust.proxy[1].referer, "",
        "an https->http hop must not send a Referer"
    );
    assert_eq!(
        rust.plain.len(),
        1,
        "https->http origin hits {:?}",
        rust.plain
    );
    assert_eq!(
        rust.plain[0].proxy_authorization, "",
        "proxy credentials reached the plain origin"
    );
    assert_eq!(rust.plain[0].range, "bytes=0-63", "origin Range");
    assert_eq!(rust.plain[0].referer, "", "origin Referer");
    assert_eq!(rust.tls.len(), 1, "https->http TLS origins {:?}", rust.tls);
    assert_eq!(
        rust.tls[0].proxy_authorization, "",
        "proxy credentials reached the TLS origin inside the tunnel"
    );
    assert_eq!(rust.tls[0].range, "bytes=0-63", "TLS origin Range");
    assert!(
        !rust
            .lines
            .iter()
            .any(|l| l.contains("http-secret") || l.contains("tls-secret")),
        "https->http child output leaks a proxy password"
    );
}

#[test]
fn redirect_from_proxy_to_no_proxy_host_stays_direct() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(_) = go_redirect_oracle_or_skip("redirect_from_proxy_to_no_proxy_host_stays_direct")
    else {
        return;
    };
    let Some(ip) = non_loopback_ipv4() else {
        eprintln!(
            "skipping redirect_from_proxy_to_no_proxy_host_stays_direct: no non-loopback IPv4"
        );
        return;
    };
    let data = test_data(1000);
    let origin = Origin::start_redirecting_with(data, |port| {
        let mut redirects = HashMap::new();
        redirects.insert(
            "/movie.mp4?token=SECRET".to_string(),
            (302, format!("http://{ip}:{port}/final.mp4?token=SECRET")),
        );
        redirects
    });
    if TcpStream::connect_timeout(&(ip, origin.port).into(), Duration::from_secs(2)).is_err() {
        eprintln!("skipping redirect_from_proxy_to_no_proxy_host_stays_direct: {ip} unreachable");
        return;
    }
    let proxy = ForwardProxy::start(origin.loopback_connect());
    let tls = TlsOrigin::start(test_data(1000));
    let proxy_url = proxy.url();
    let no_proxy = ip.to_string();
    let env = [
        ("HTTP_PROXY", proxy_url.as_str()),
        ("NO_PROXY", no_proxy.as_str()),
    ];
    let url = format!("http://example.test:{}/movie.mp4?token=SECRET", origin.port);
    let markers = Markers::new()
        .port(origin.port)
        .port(tls.port)
        .path("/movie.mp4")
        .path("/final.mp4");
    let (rust, _go) = observe_both(&url, &env, &markers, &proxy, &origin, &tls);

    assert_eq!(
        rust.outcome,
        (0, true, 64),
        "proxy->NO_PROXY: Rust: {:?}",
        rust.lines
    );
    assert_eq!(
        rust.proxy.len(),
        1,
        "proxy->NO_PROXY: only the first hop may use the proxy: {:?}",
        rust.proxy
    );
    assert_eq!(rust.plain.len(), 2, "proxy->NO_PROXY origin hits");
    assert_eq!(
        rust.plain[1].host,
        format!("{ip}:{}", origin.port),
        "proxy->NO_PROXY: second hop Host"
    );
    assert_eq!(
        rust.plain[1].proxy_authorization, "",
        "proxy->NO_PROXY: proxy credentials survived onto the direct hop"
    );
    assert_eq!(
        rust.plain[1].range, "bytes=0-63",
        "proxy->NO_PROXY: Range must survive the direct hop"
    );
    assert_eq!(
        rust.plain[1].referer, url,
        "proxy->NO_PROXY: Referer comes from the proxied hop"
    );
}

#[test]
fn origin_userinfo_basic_auth_does_not_follow_a_cross_host_redirect() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(_) = go_redirect_oracle_or_skip(
        "origin_userinfo_basic_auth_does_not_follow_a_cross_host_redirect",
    ) else {
        return;
    };
    let data = test_data(1000);
    let origin = Origin::start_redirecting_with(data, |port| {
        let mut redirects = HashMap::new();
        redirects.insert(
            "/movie.mp4?token=SECRET".to_string(),
            (
                302,
                format!("http://other.test:{port}/final.mp4?token=SECRET"),
            ),
        );
        redirects.insert(
            "/same.mp4?token=SECRET".to_string(),
            (
                302,
                format!("http://example.test:{port}/final.mp4?token=SECRET"),
            ),
        );
        redirects
    });
    let proxy = ForwardProxy::start(origin.loopback_connect());
    let tls = TlsOrigin::start(test_data(1000));
    let proxy_url = proxy.url();
    let env = [("HTTP_PROXY", proxy_url.as_str())];
    // Userinfo on the origin URL is not a Go bearer credential: Go never turns
    // it into Authorization, so a cross-host redirect must not invent one.
    let url = format!(
        "http://origin-user:origin-secret@example.test:{}/movie.mp4?token=SECRET",
        origin.port
    );
    let markers = Markers::new()
        .port(origin.port)
        .port(tls.port)
        .text("other.test:")
        .path("/movie.mp4")
        .path("/final.mp4")
        .path("/same.mp4");
    let (rust, go) = observe_both(&url, &env, &markers, &proxy, &origin, &tls);

    assert_eq!(
        rust.outcome,
        (0, true, 64),
        "origin userinfo: Rust: {:?}",
        rust.lines
    );
    assert_eq!(
        rust.plain.len(),
        2,
        "origin userinfo: hits {:?}",
        rust.plain
    );
    assert_eq!(
        rust.plain[0].authorization, "Basic b3JpZ2luLXVzZXI6b3JpZ2luLXNlY3JldA==",
        "origin URL userinfo is Basic auth on its own request, as in Go"
    );
    assert_eq!(
        rust.plain[1].authorization, "",
        "origin credentials must not follow an absolute cross-host redirect"
    );
    assert_eq!(
        go.plain[1].authorization, "",
        "Go stripped the origin credentials on the cross-host hop"
    );
    assert_eq!(
        rust.plain[0].authorization, go.plain[0].authorization,
        "origin userinfo Basic auth vs Go"
    );
    assert!(
        !rust
            .lines
            .iter()
            .any(|l| l.contains("origin-secret") || l.contains("origin-user")),
        "origin userinfo leaked into child output"
    );

    // An absolute same-host Location without userinfo also loses the URL auth:
    // Go's `send` derives Authorization from the hop URL, and makeHeadersCopier
    // never captured the URL-derived header in the first place.
    let url = format!(
        "http://origin-user:origin-secret@example.test:{}/same.mp4?token=SECRET",
        origin.port
    );
    let (rust, go) = observe_both(&url, &env, &markers, &proxy, &origin, &tls);
    assert_eq!(rust.outcome, (0, true, 64), "same host: {:?}", rust.lines);
    assert_eq!(rust.plain.len(), 2, "same host hits {:?}", rust.plain);
    assert_eq!(
        rust.plain[0].authorization, "Basic b3JpZ2luLXVzZXI6b3JpZ2luLXNlY3JldA==",
        "same host: first hop auth"
    );
    assert_eq!(
        rust.plain[1].authorization, "",
        "same host absolute Location: URL auth must not be copied by the redirect"
    );
    assert_eq!(
        rust.plain[1].authorization, go.plain[1].authorization,
        "same host absolute Location: Go behavior"
    );
}

#[test]
fn redirect_status_codes_and_relative_location_match_go() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(_) =
        go_redirect_oracle_or_skip("redirect_status_codes_and_relative_location_match_go")
    else {
        return;
    };
    let statuses: [(&str, u16); 5] = [
        ("/m301.mp4?token=SECRET", 301),
        ("/m302.mp4?token=SECRET", 302),
        ("/m303.mp4?token=SECRET", 303),
        ("/m307.mp4?token=SECRET", 307),
        ("/m308.mp4?token=SECRET", 308),
    ];
    let origin = Origin::start_redirecting_with(test_data(1000), |_| {
        let mut redirects = HashMap::new();
        for (path, code) in statuses {
            // Relative to the current URL, as a server commonly sends.
            redirects.insert(
                path.to_string(),
                (code, "final.mp4?token=SECRET".to_string()),
            );
        }
        redirects
    });
    let proxy = ForwardProxy::start(origin.loopback_connect());
    let tls = TlsOrigin::start(test_data(1000));

    for (path, code) in statuses {
        let url = format!("http://127.0.0.1:{}{path}", origin.port);
        let markers = Markers::new()
            .port(origin.port)
            .port(tls.port)
            .path(path)
            .path("/final.mp4?token=SECRET");
        let (rust, _go) = observe_both(&url, &[], &markers, &proxy, &origin, &tls);
        assert_eq!(
            rust.outcome,
            (0, true, 64),
            "status {code}: Rust: {:?}",
            rust.lines
        );
        assert_eq!(rust.plain.len(), 2, "status {code}: origin hits");
        assert_eq!(
            rust.plain[1].target, "/final.mp4?token=SECRET",
            "status {code}: a relative Location must resolve against the current URL"
        );
        assert_eq!(
            rust.plain[1].range, "bytes=0-63",
            "status {code}: Range must survive the redirect"
        );
        assert_eq!(
            rust.plain[1].referer, url,
            "status {code}: Referer is the previous request URL"
        );
    }
}

#[test]
fn redirect_location_parsing_matches_go_and_never_hits_an_unintended_host() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(_) = go_redirect_oracle_or_skip(
        "redirect_location_parsing_matches_go_and_never_hits_an_unintended_host",
    ) else {
        return;
    };

    // The second origin stands in for a host a malicious Location might name.
    // It is bound and reachable, so reaching it is observable.
    let unintended = Origin::start(test_data(1000));
    let unintended_port = unintended.port;

    let origin = Origin::start_redirecting_bytes_with(test_data(1000), |_port| {
        let mut redirects = HashMap::new();
        // Go: a backslash is a path byte, so the hop stays on this origin and
        // the request target is /%5C127.0.0.1:<port>/stolen.mp4. WHATWG URL
        // resolution would make it a different host.
        redirects.insert(
            "/slash-backslash".to_string(),
            (
                302,
                format!("/\\127.0.0.1:{unintended_port}/stolen.mp4").into_bytes(),
            ),
        );
        // A real network-path reference: Go does change host here.
        redirects.insert(
            "/unc".to_string(),
            (
                302,
                format!("//127.0.0.1:{unintended_port}/intended.mp4").into_bytes(),
            ),
        );
        // A raw HTAB is legal in a header value but a control byte in a URL.
        redirects.insert("/tab".to_string(), (302, b"/tab\there.mp4".to_vec()));
        // An invalid percent escape.
        redirects.insert("/bad-percent".to_string(), (302, b"/final%zz.mp4".to_vec()));
        // Obs-text (0x80-0xff) is not UTF-8 but is legal in a header value and
        // in a Go URL path; Go sends it percent-escaped.
        redirects.insert("/non-utf8".to_string(), (302, b"/final\xff.mp4".to_vec()));
        // Dot segments are resolved by both, so the hop stays on this origin.
        redirects.insert("/path-dots".to_string(), (302, b"/a/../final.mp4".to_vec()));
        // The pathless initial URL's Referer must be Go's URL.String(), with no
        // trailing slash.
        redirects.insert(
            "/".to_string(),
            (
                302,
                format!("http://127.0.0.1:{unintended_port}/pathless.mp4").into_bytes(),
            ),
        );
        redirects
    });

    // (path, the hop must stay on the redirecting origin)
    let cases = [
        ("/slash-backslash", true),
        ("/unc", false),
        ("/tab", true),
        ("/bad-percent", true),
        ("/non-utf8", true),
        ("/path-dots", true),
    ];
    for (path, stays_on_origin) in cases {
        let url = format!("http://127.0.0.1:{}{path}", origin.port);
        let (rust, rust_origin, rust_unintended) = observe_two_origins(
            || run_rust_child(std::slice::from_ref(&url), &[]),
            &origin,
            &unintended,
        );
        // The Go phase: only requests naming this test's own resources (the
        // two origins' ports, the initial path, or the redirect targets) are
        // Go's.
        let markers = Markers::new()
            .port(origin.port)
            .port(unintended.port)
            .path(path)
            .path("/stolen.mp4")
            .path("/intended.mp4")
            .path("/final")
            .path("/tab")
            .path("/a/../final.mp4")
            .path("/pathless.mp4");
        let (go, go_origin, go_unintended) = observe_two_origins_go(
            || run_go_redirect(&url, &[]),
            &markers,
            &origin,
            &unintended,
        );

        assert_eq!(
            rust, go,
            "{path}: Rust vs Go outcome; rust hits {rust_origin:?} / {rust_unintended:?}"
        );
        assert_eq!(
            rust_origin, go_origin,
            "{path}: the redirecting origin saw different requests"
        );
        assert_eq!(
            rust_unintended, go_unintended,
            "{path}: the second origin saw different requests"
        );
        if stays_on_origin {
            assert!(
                rust_unintended.is_empty(),
                "{path}: Rust reached the unintended host: {rust_unintended:?}"
            );
        } else {
            assert_eq!(
                rust_unintended.len(),
                1,
                "{path}: a network-path Location is Go's host change"
            );
            assert_eq!(rust_unintended[0].target, "/intended.mp4");
        }
    }

    // The slash-backslash hop must be a path on the first origin, exactly the
    // bytes Go sends, not a request to the other host.
    let url = format!("http://127.0.0.1:{}/slash-backslash", origin.port);
    let (_, rust_origin, rust_unintended) = observe_two_origins(
        || run_rust_child(std::slice::from_ref(&url), &[]),
        &origin,
        &unintended,
    );
    assert_eq!(
        rust_origin.len(),
        2,
        "slash-backslash hits: {rust_origin:?}"
    );
    assert_eq!(
        rust_origin[1].target,
        format!("/%5C127.0.0.1:{unintended_port}/stolen.mp4"),
        "a backslash must be escaped into the path, never an authority"
    );
    assert!(rust_unintended.is_empty(), "the hostile host was contacted");

    // The non-UTF-8 location is a path byte escaped as %FF, not an error.
    let url = format!("http://127.0.0.1:{}/non-utf8", origin.port);
    let (_, rust_origin, _) = observe_two_origins(
        || run_rust_child(std::slice::from_ref(&url), &[]),
        &origin,
        &unintended,
    );
    assert_eq!(rust_origin.len(), 2, "non-UTF-8 hits: {rust_origin:?}");
    assert_eq!(rust_origin[1].target, "/final%FF.mp4");

    // Pathless initial URL: Go's Referer is the previous URL.String(), which
    // keeps no path and therefore no trailing slash.
    let url = format!("http://127.0.0.1:{}", origin.port);
    let (rust, rust_origin, rust_unintended) = observe_two_origins(
        || run_rust_child(std::slice::from_ref(&url), &[]),
        &origin,
        &unintended,
    );
    let (go, go_origin, go_unintended) = observe_two_origins_go(
        || run_go_redirect(&url, &[]),
        &Markers::new()
            .port(origin.port)
            .port(unintended.port)
            .path("/pathless.mp4")
            // The first hop's target is `/`, which a dev-server probe also
            // sends; the ranged read it carries is what identifies it.
            .text("bytes=0-63"),
        &origin,
        &unintended,
    );
    assert_eq!(rust, go, "pathless: outcome");
    assert_eq!(rust, vec![(0, true, 64)], "pathless: Rust: {rust_origin:?}");
    assert_eq!(rust_origin.len(), 1, "pathless: first hop");
    assert_eq!(rust_origin[0].target, "/");
    assert_eq!(rust_origin, go_origin, "pathless: first-origin trace");
    assert_eq!(rust_unintended.len(), 1, "pathless: redirect hop");
    assert_eq!(rust_unintended[0].target, "/pathless.mp4");
    assert_eq!(
        rust_unintended[0].referer,
        format!("http://127.0.0.1:{}", origin.port),
        "a pathless URL's Referer has no trailing slash"
    );
    assert_eq!(
        rust_unintended, go_unintended,
        "pathless: second-origin trace"
    );
}

/// A backslash in the initial path is an ordinary path byte to Go. WHATWG
/// would read `/\host/path` as `//host/path` and dial the other host, so this
/// asserts the security boundary that no URL parser mix can redirect the
/// request to another origin.
#[test]
fn initial_path_backslash_stays_on_the_origin() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let origin = Origin::start(test_data(1000));
    let unintended = Origin::start(test_data(1000));

    let url = format!(
        "http://127.0.0.1:{}/\\127.0.0.1:{}/movie.mp4",
        origin.port, unintended.port
    );
    let (rust, rust_origin, rust_unintended) = observe_two_origins(
        || run_rust_child(std::slice::from_ref(&url), &[]),
        &origin,
        &unintended,
    );
    assert_eq!(rust, vec![(0, true, 64)], "rust: {rust_origin:?}");
    assert_eq!(rust_origin.len(), 1, "rust hits: {rust_origin:?}");
    assert_eq!(
        rust_origin[0].target,
        format!("/%5C127.0.0.1:{}/movie.mp4", unintended.port),
        "a backslash must stay a path byte"
    );
    assert!(
        rust_unintended.is_empty(),
        "the unintended host was contacted: {rust_unintended:?}"
    );

    let Some(_) = go_oracle_or_skip("initial_path_backslash_stays_on_the_origin") else {
        return;
    };
    let (go, go_origin, go_unintended) = observe_two_origins_go(
        || run_go_child(std::slice::from_ref(&url), &[]),
        &Markers::new().port(origin.port).path("/movie.mp4"),
        &origin,
        &unintended,
    );
    assert_eq!(go, rust, "Rust vs Go outcome");
    assert_eq!(go_origin[0].target, rust_origin[0].target);
    assert!(go_unintended.is_empty(), "Go: {go_unintended:?}");
}

/// A Go-valid request the URL crate would rewrite is written on the wire byte
/// for byte: the request line (literal and `%2e` dot segments, a raw space in
/// the query) and the Host spelling (raw case, numeric shorthand). Go is run
/// against the same origin, so the bytes are compared, not assumed.
#[test]
fn raw_direct_target_bytes_and_host_match_go() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(_) = go_oracle_or_skip("raw_direct_target_bytes_and_host_match_go") else {
        return;
    };
    let origin = Origin::start(test_data(1000));
    let cases = [
        (
            format!("http://127.0.0.1:{}/a/../movie.mp4", origin.port),
            None,
        ),
        (
            format!("http://127.0.0.1:{}/a/%2e%2e/b.mp4", origin.port),
            None,
        ),
        (format!("http://127.0.0.1:{}/p?a b", origin.port), None),
        (
            format!("http://127.1:{}/movie.mp4", origin.port),
            Some("127.1"),
        ),
        (
            format!("http://0x7f.0.0.1:{}/movie.mp4", origin.port),
            Some("0x7f.0.0.1"),
        ),
        (
            format!("http://LOCALHOST:{}/a/../movie.mp4", origin.port),
            Some("LOCALHOST"),
        ),
    ];
    for (url, dialect_host) in cases {
        // A shorthand or case spelling this host's resolver does not accept
        // would fail identically in Go (same `getaddrinfo`), so the parity
        // claim is vacuous there; skip only that case.
        if let Some(host) = dialect_host {
            if !resolves(host, origin.port) {
                continue;
            }
        }
        let before = origin.raw_len();
        let rust = run_rust_child(std::slice::from_ref(&url), &[]);
        let rust_hits = origin.raw_hits_since(before, &Client::child(rust.peers.clone()));
        assert_eq!(
            outcomes(&rust),
            vec![(0, true, 64)],
            "rust {url}: {:?}",
            rust.lines
        );
        assert_eq!(rust_hits.len(), 1, "rust hits for {url}: {rust_hits:?}");

        // The Go oracle's form: the request names this test's own target and
        // origin port, which a foreign probe's `GET /` does not.
        let markers = Markers::new()
            .port(origin.port)
            .path("/movie.mp4")
            .path("/a/")
            .path("/p?");
        let before = origin.raw_len();
        let go = run_go_child(std::slice::from_ref(&url), &[]);
        let go_hits = origin.raw_hits_since_matching(before, &markers);
        assert_eq!(outcomes(&go), outcomes(&rust), "Go outcome for {url}");
        assert_eq!(go_hits.len(), 1, "Go hits for {url}: {go_hits:?}");

        assert_eq!(
            rust_hits[0].first_line, go_hits[0].first_line,
            "request line bytes for {url}"
        );
        assert_eq!(
            rust_hits[0].header("host"),
            go_hits[0].header("host"),
            "Host bytes for {url}"
        );
    }
}

/// A redirect hop is sent with Go's target bytes too: the initial URL and the
/// `Location` both contain forms the URL crate would normalize, so both hops
/// take the raw transport. Go's redirect oracle records the same trace.
#[test]
fn raw_direct_redirect_hops_match_go() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(_) = go_redirect_oracle_or_skip("raw_direct_redirect_hops_match_go") else {
        return;
    };
    let origin = Origin::start_redirecting_with(test_data(1000), |_port| {
        let mut redirects = HashMap::new();
        redirects.insert(
            "/a/../start.mp4?token=SECRET".to_string(),
            (302, "/a/%2e%2e/final.mp4".to_string()),
        );
        redirects
    });
    let url = format!(
        "http://127.0.0.1:{}/a/../start.mp4?token=SECRET",
        origin.port
    );

    let before = origin.raw_len();
    let rust = run_rust_child(std::slice::from_ref(&url), &[]);
    let rust_hits = origin.raw_hits_since(before, &Client::child(rust.peers.clone()));
    assert_eq!(
        outcomes(&rust),
        vec![(0, true, 64)],
        "rust: {:?}",
        rust.lines
    );
    assert_eq!(rust_hits.len(), 2, "rust hops: {rust_hits:?}");
    assert_eq!(
        rust_hits[0].first_line,
        b"GET /a/../start.mp4?token=SECRET HTTP/1.1"
    );
    assert_eq!(rust_hits[1].first_line, b"GET /a/%2e%2e/final.mp4 HTTP/1.1");
    for hit in &rust_hits {
        assert_eq!(hit.header("range"), b"bytes=0-63", "{hit:?}");
    }

    // The Go oracle's form: both hops name this test's own targets.
    let markers = Markers::new()
        .port(origin.port)
        .path("/a/../start.mp4?token=SECRET")
        .path("/a/%2e%2e/final.mp4");
    let before = origin.raw_len();
    let go = run_go_redirect(&url, &[]);
    let go_hits = origin.raw_hits_since_matching(before, &markers);
    assert_eq!(outcomes(&go), outcomes(&rust), "Go outcome: {:?}", go.lines);
    assert_eq!(go_hits.len(), rust_hits.len());
    for (rust_hit, go_hit) in rust_hits.iter().zip(go_hits.iter()) {
        assert_eq!(rust_hit.first_line, go_hit.first_line);
        assert_eq!(rust_hit.header("host"), go_hit.header("host"));
        assert_eq!(rust_hit.header("range"), go_hit.header("range"));
        // Go derives the Referer from `URL.String()` of the previous hop.
        assert_eq!(rust_hit.header("referer"), go_hit.header("referer"));
    }
}

fn wire_response(head: &str, body: &[u8]) -> Vec<u8> {
    let mut out = head.as_bytes().to_vec();
    out.extend_from_slice(body);
    out
}

fn chunked_body(data: &[u8], trailer: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for part in data.chunks(32) {
        out.extend_from_slice(format!("{:x}\r\n", part.len()).as_bytes());
        out.extend_from_slice(part);
        out.extend_from_slice(b"\r\n");
    }
    out.extend_from_slice(b"0\r\n");
    out.extend_from_slice(trailer);
    out.extend_from_slice(b"\r\n");
    out
}

fn chunked_206(data: &[u8], trailer: &[u8]) -> Vec<u8> {
    let mut out = b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-63/1000\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n".to_vec();
    out.extend_from_slice(&chunked_body(data, trailer));
    out
}

/// `count` interim `103` responses of about 512 KiB each, then a final 206 with
/// `data`. Go's `maxHeaderResponseSize` is 10 MiB and applies to the interim and
/// final heads together (no `httptrace` hook is installed), so the count
/// selects whether the budget is exceeded.
fn cumulative_1xx_response(count: usize, data: &[u8]) -> Vec<u8> {
    let mut interim = b"HTTP/1.1 103 Early Hints\r\nX-Fill: ".to_vec();
    interim.extend(std::iter::repeat_n(b'a', (512 << 10) - 64));
    interim.extend_from_slice(b"\r\n\r\n");
    let mut out = Vec::with_capacity(interim.len() * count + data.len() + 128);
    for _ in 0..count {
        out.extend_from_slice(&interim);
    }
    out.extend_from_slice(
        b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-63/1000\r\nContent-Length: 64\r\nConnection: close\r\n\r\n",
    );
    out.extend_from_slice(data);
    out
}

/// `net/http/transfer.go` framing, compared with Go through a real origin
/// that sends exactly the bytes a test scripts. A malformed frame must fail
/// both clients; a valid one must yield the same 64 bytes.
#[test]
fn raw_direct_response_framing_matches_go() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(_) = go_redirect_oracle_or_skip("raw_direct_response_framing_matches_go") else {
        return;
    };
    let data = test_data(64);
    let cases: Vec<(&str, Vec<u8>, bool)> = vec![
        ("chunked", chunked_206(&data, b""), true),
        ("chunked_trailer", chunked_206(&data, b"X-Sum: 1\r\n"), true),
        // 10 bytes of a chunk, then a close without the footer or terminator.
        (
            "chunked_truncated",
            wire_response(
                "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-63/1000\r\nTransfer-Encoding: chunked\r\n\r\n",
                &{
                    let mut cut = b"a\r\n".to_vec();
                    cut.extend_from_slice(&data[..10]);
                    cut.extend_from_slice(b"\r\n");
                    cut
                },
            ),
            false,
        ),
        // Announces 64 bytes but sends 10 and closes.
        (
            "content_length_short",
            wire_response(
                "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-63/1000\r\nContent-Length: 64\r\n\r\n",
                &data[..10],
            ),
            false,
        ),
        (
            "duplicate_content_length_same",
            wire_response(
                "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-63/1000\r\nContent-Length: 64\r\nContent-Length: 64\r\n\r\n",
                &data,
            ),
            true,
        ),
        (
            "duplicate_content_length_diff",
            wire_response(
                "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-63/1000\r\nContent-Length: 64\r\nContent-Length: 63\r\n\r\n",
                &data,
            ),
            false,
        ),
        (
            "chunked_overrides_content_length",
            {
                let mut out = b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-63/1000\r\nContent-Length: 10\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n".to_vec();
                out.extend_from_slice(&chunked_body(&data, b""));
                out
            },
            true,
        ),
        (
            "unsupported_transfer_encoding",
            wire_response(
                "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-63/1000\r\nTransfer-Encoding: gzip\r\n\r\n",
                &data,
            ),
            false,
        ),
        (
            "informational_then_206",
            {
                let mut out = b"HTTP/1.1 100 Continue\r\n\r\n".to_vec();
                out.extend_from_slice(&wire_response(
                    "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-63/1000\r\nContent-Length: 64\r\nConnection: close\r\n\r\n",
                    &data,
                ));
                out
            },
            true,
        ),
        // No Content-Length and no chunked: the body ends at connection close.
        (
            "eof_delimited",
            wire_response(
                "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-63/1000\r\nConnection: close\r\n\r\n",
                &data,
            ),
            true,
        ),
        // A blank or whitespace-only chunk-size line is not the final chunk:
        // Go 1.26's parseHexUint rejects an empty value ("empty hex number for
        // chunk length"), so the 64 bytes already received do not complete a
        // response. The trailer block is present so only the size line differs.
        (
            "chunked_empty_size_line",
            {
                let mut out = b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-63/1000\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n".to_vec();
                out.extend_from_slice(b"40\r\n");
                out.extend_from_slice(&data);
                out.extend_from_slice(b"\r\n\r\n\r\n");
                out
            },
            false,
        ),
        (
            "chunked_whitespace_size_line",
            {
                let mut out = b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-63/1000\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n".to_vec();
                out.extend_from_slice(b"40\r\n");
                out.extend_from_slice(&data);
                out.extend_from_slice(b"\r\n \t\r\n\r\n");
                out
            },
            false,
        ),
        // `persistConn.readLimit` has no reset for an untraced 1xx, so interim
        // responses and the final head share one 10 MiB budget.
        (
            "interim_1xx_budget_under_10_mib",
            cumulative_1xx_response(17, &data),
            true,
        ),
        (
            "interim_1xx_budget_over_10_mib",
            cumulative_1xx_response(23, &data),
            false,
        ),
        (
            "headers_over_the_10_mib_cap",
            {
                let mut out = b"HTTP/1.1 206 Partial Content\r\nX-Fill: ".to_vec();
                out.extend(std::iter::repeat_n(b'a', (10 << 20) + 1024));
                out.extend_from_slice(b"\r\n\r\n");
                out
            },
            false,
        ),
    ];

    // A target unique to this process and case. The origin counts only
    // requests for it (`hit_count_for_target`), so a stray local client -- the
    // listener is a loopback port any process can reach, and the kernel recycles
    // port numbers between concurrent runs -- cannot be mistaken for one of the
    // two clients this case runs.
    let run = std::process::id();
    for (index, (name, response, want_ok)) in cases.into_iter().enumerate() {
        let target = format!("/a/../movie.mp4?run={run}-{index}");
        let origin =
            ScriptedOrigin::start(move |_| vec![Step::Write(response.clone()), Step::Close]);
        let url = origin.url("127.0.0.1", &target);
        // The child reports its own local addresses, so the request this case
        // counts is its own. A loopback port is a machine-wide resource: any
        // local process (or another test run handed the recycled port number)
        // can send a request to it, and that request is not evidence about the
        // client under test.
        let rust = run_rust_child(std::slice::from_ref(&url), &[]);
        assert_eq!(
            outcomes(&rust)[0].1,
            want_ok,
            "{name}: rust: {:?}",
            rust.lines
        );
        assert_eq!(
            rust.peers.len(),
            1,
            "{name}: the client under test dialled once; peers: {:?}",
            rust.peers
        );
        let client = Client::child(rust.peers.clone());
        assert_eq!(
            origin.hits_for_target(&client, &target),
            1,
            "{name}: one request from the client under test; log: {:?}",
            origin.peer_log()
        );
        // Go cannot report its own sockets, so its phase asserts that the run
        // added one request for this target.
        let before_go = origin.hit_count_for_target(&target);
        let go = run_go_redirect(&url, &[]);
        assert_eq!(outcomes(&go)[0].1, want_ok, "{name}: go: {:?}", go.lines);
        assert_eq!(outcomes(&rust)[0], outcomes(&go)[0], "{name}");
        assert_eq!(
            origin.hit_count_for_target(&target),
            before_go + 1,
            "{name}: one request per client; log: {:?}",
            origin.peer_log()
        );
    }
}

/// A hostile `Content-Range` whose range length is `math.MaxInt64` overflows
/// `want + 1` in both implementations. Go's `io.LimitReader` receives the
/// wrapped negative limit and reads nothing, so `readExact` reports
/// `io.ErrUnexpectedEOF`; the request is closed without draining the body.
/// Both transports share `readExact`, so both routes are compared with Go.
#[test]
fn hostile_content_range_matches_go_on_both_routes() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(_) = go_httpfile_oracle_or_skip("hostile_content_range_matches_go_on_both_routes")
    else {
        return;
    };
    let response = {
        let mut out = b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-9223372036854775806/9223372036854775807\r\nContent-Length: 1048576\r\nConnection: close\r\n\r\n".to_vec();
        out.extend_from_slice(&test_data(1 << 20));
        out
    };
    for (name, target) in [("reqwest", "/movie.mp4"), ("raw", "/a/../movie.mp4")] {
        let origin = ScriptedOrigin::start({
            let response = response.clone();
            move |_| vec![Step::Write(response.clone()), Step::Close]
        });
        let url = origin.url("127.0.0.1", target);

        let rust = run_rust_child(
            std::slice::from_ref(&url),
            &[("VOD_PROXY_CHILD_KINDS", "1")],
        );
        assert_eq!(
            outcomes(&rust),
            vec![(0, false, 0)],
            "{name}: rust: {:?}",
            rust.lines
        );
        assert_eq!(
            error_kinds(&rust),
            vec![(0, "unexpectedeof".to_string())],
            "{name}: rust: {:?}",
            rust.lines
        );

        let go = run_go_httpfile(std::slice::from_ref(&url), &[]);
        assert_eq!(
            outcomes(&go),
            vec![(0, false, 0)],
            "{name}: go: {:?}",
            go.lines
        );
        assert_eq!(
            error_kinds(&go),
            error_kinds(&rust),
            "{name}: Go disagrees: {:?}",
            go.lines
        );
    }
}

/// A client timeout that fires while the response body is being read is a body
/// read failure, not a request failure: Go's `readExact` sees `f.ctx.Err()`
/// nil and reports `io.ErrUnexpectedEOF`. The file Context itself ending is the
/// only case that yields the context error. Both transports share readExact, so
/// both routes run the comparison.
#[test]
fn client_timeout_mid_body_matches_go_on_both_routes() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(_) = go_httpfile_oracle_or_skip("client_timeout_mid_body_matches_go_on_both_routes")
    else {
        return;
    };
    for (name, target) in [("reqwest", "/movie.mp4"), ("raw", "/a/../movie.mp4")] {
        let origin = ScriptedOrigin::start(|_| {
            vec![
                Step::Write(
                    b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-63/1000\r\nContent-Length: 64\r\nConnection: close\r\n\r\n".to_vec(),
                ),
                Step::Sleep(Duration::from_secs(2)),
                Step::Write(test_data(64)),
                Step::Close,
            ]
        });
        let url = origin.url("127.0.0.1", target);

        let rust = run_rust_child(
            std::slice::from_ref(&url),
            &[
                ("VOD_PROXY_CHILD_TIMEOUT_MS", "250"),
                ("VOD_PROXY_CHILD_KINDS", "1"),
            ],
        );
        assert_eq!(
            error_kinds(&rust),
            vec![(0, "unexpectedeof".to_string())],
            "{name}: rust timeout: {:?}",
            rust.lines
        );
        let go = run_go_httpfile(
            std::slice::from_ref(&url),
            &[("VOD_PROXY_CHILD_TIMEOUT_MS", "250")],
        );
        assert_eq!(
            error_kinds(&go),
            error_kinds(&rust),
            "{name}: Go disagrees on a mid-body client timeout: {:?}",
            go.lines
        );

        let rust = run_rust_child(
            std::slice::from_ref(&url),
            &[
                ("VOD_PROXY_CHILD_CANCEL_MS", "250"),
                ("VOD_PROXY_CHILD_KINDS", "1"),
            ],
        );
        assert_eq!(
            error_kinds(&rust),
            vec![(0, "canceled".to_string())],
            "{name}: rust cancellation: {:?}",
            rust.lines
        );
        let go = run_go_httpfile(
            std::slice::from_ref(&url),
            &[("VOD_PROXY_CHILD_CANCEL_MS", "250")],
        );
        assert_eq!(
            error_kinds(&go),
            error_kinds(&rust),
            "{name}: Go disagrees on a mid-body cancellation: {:?}",
            go.lines
        );
    }
}

/// A body-less status must not turn following bytes into a body. `httpfile`
/// maps 204 to its status error, so this is a Rust-side framing assertion: one
/// request, no body read, no second request.
#[test]
fn raw_direct_bodyless_status_has_no_body() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let origin = ScriptedOrigin::start(|_| {
        vec![
            Step::Write(b"HTTP/1.1 204 No Content\r\n\r\n".to_vec()),
            Step::Close,
        ]
    });
    let url = origin.url("127.0.0.1", "/a/../empty.mp4");
    let rust = run_rust_child(&[url], &[]);
    assert_eq!(outcomes(&rust), vec![(0, false, 0)], "{:?}", rust.lines);
    assert_eq!(
        origin.hit_count(&Client::child(rust.peers.clone())),
        1,
        "one request from the client under test; log: {:?}",
        origin.peer_log()
    );
}

/// `http.Client.Timeout` covers the raw fallback's connect and head read: a
/// server that never answers must release the caller near the deadline, not
/// at the socket's own timeout.
#[test]
fn raw_direct_timeout_matches_go() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(_) = go_redirect_oracle_or_skip("raw_direct_timeout_matches_go") else {
        return;
    };
    let origin = ScriptedOrigin::start(|_| {
        vec![
            Step::Sleep(Duration::from_secs(3)),
            Step::Write(wire_response(
                "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-63/1000\r\nContent-Length: 64\r\n\r\n",
                &test_data(64),
            )),
            Step::Close,
        ]
    });
    let url = origin.url("127.0.0.1", "/a/../slow.mp4");

    let rust = run_rust_child(
        std::slice::from_ref(&url),
        &[("VOD_PROXY_CHILD_TIMEOUT_MS", "250")],
    );
    assert!(!outcomes(&rust)[0].1, "rust: {:?}", rust.lines);
    assert_released_promptly("rust timeout", Duration::from_millis(250), &rust, 0);

    let go = run_go_redirect(&url, &[("VOD_GO_REDIRECT_TIMEOUT_MS", "250")]);
    assert!(!outcomes(&go)[0].1, "go: {:?}", go.lines);
    assert_released_promptly("Go timeout", Duration::from_millis(250), &go, 0);
}

/// A cancelled Context releases a blocked raw request, and Go's context
/// cancellation does the same.
#[test]
fn raw_direct_cancellation_matches_go() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(_) = go_redirect_oracle_or_skip("raw_direct_cancellation_matches_go") else {
        return;
    };
    let origin = ScriptedOrigin::start(|_| {
        vec![
            Step::Sleep(Duration::from_secs(3)),
            Step::Write(wire_response(
                "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-63/1000\r\nContent-Length: 64\r\n\r\n",
                &test_data(64),
            )),
            Step::Close,
        ]
    });
    let url = origin.url("127.0.0.1", "/a/../slow.mp4");

    let rust = run_rust_child(
        std::slice::from_ref(&url),
        &[("VOD_PROXY_CHILD_CANCEL_MS", "250")],
    );
    assert!(!outcomes(&rust)[0].1, "rust: {:?}", rust.lines);
    assert_released_promptly("rust cancellation", Duration::from_millis(250), &rust, 0);

    let go = run_go_redirect(&url, &[("VOD_GO_REDIRECT_CANCEL_MS", "250")]);
    assert!(!outcomes(&go)[0].1, "go: {:?}", go.lines);
    assert_released_promptly("Go cancellation", Duration::from_millis(250), &go, 0);
}

/// An unrepresentable hop that Go sends to a proxy now goes through it: the
/// absolute form for `http`, a real `CONNECT` tunnel for `https`.
///
/// The origin name is never dialled directly. A test-injected resolver points
/// that name at a second, live observer, so the request still succeeds if the
/// implementation bypasses the proxy — and the observer's silence is what
/// proves it did not. For `https` the observer counts TCP accepts, because a
/// bypassed TLS handshake would otherwise be invisible.
#[test]
fn raw_proxied_hops_use_the_proxy_and_never_bypass_it() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let data = test_data(1000);

    // http through HTTP_PROXY.
    let origin = Origin::start(data.clone());
    let direct = ScriptedOrigin::start(raw_range_script(&data));
    let proxy = ForwardProxy::start(origin.loopback_connect());
    let url = format!(
        "http://injected-http.test:{}/a/../movie.mp4?token=SECRET",
        origin.port
    );
    let dial = format!("injected-http.test={}", direct.addr());
    let proxy_url = proxy.url_with_auth("user", "pass");
    let rust = run_rust_child(
        std::slice::from_ref(&url),
        &[
            ("VOD_PROXY_CHILD_DIAL", dial.as_str()),
            ("HTTP_PROXY", proxy_url.as_str()),
        ],
    );
    assert_eq!(
        outcomes(&rust),
        vec![(0, true, 64)],
        "rust: {:?}",
        rust.lines
    );
    let client = Client::child(rust.peers.clone());
    assert_eq!(
        direct.hit_count(&client),
        0,
        "the origin name was dialled directly past HTTP_PROXY"
    );
    let hits = proxy.hits(&client);
    assert_eq!(hits.len(), 1, "proxy hits: {hits:?}");
    assert_eq!(hits[0].method, "GET");
    assert_eq!(
        hits[0].target,
        format!(
            "http://injected-http.test:{}/a/../movie.mp4?token=SECRET",
            origin.port
        ),
        "the proxy must receive Go's absolute form"
    );
    assert_eq!(hits[0].host, format!("injected-http.test:{}", origin.port));
    assert_eq!(hits[0].authorization, "Basic dXNlcjpwYXNz");
    for line in &rust.lines {
        assert!(!line.contains("SECRET"), "child output leaks: {line}");
    }
    let origin_hits = origin.raw_hits(&client);
    assert_eq!(origin_hits.len(), 1, "{origin_hits:?}");
    assert_eq!(
        origin_hits[0].header("proxy-authorization"),
        b"",
        "a proxy credential reached the origin"
    );

    // NO_PROXY selects the direct route for the same unrepresentable target:
    // the injected resolver reaches the live observer directly and the proxy is
    // left untouched.
    let np_at = (proxy.len(), origin.raw_len());
    let rust = run_rust_child(
        std::slice::from_ref(&url),
        &[
            ("VOD_PROXY_CHILD_DIAL", dial.as_str()),
            ("HTTP_PROXY", proxy_url.as_str()),
            ("NO_PROXY", "injected-http.test"),
        ],
    );
    assert_eq!(
        outcomes(&rust),
        vec![(0, true, 64)],
        "no_proxy: {:?}",
        rust.lines
    );
    let no_proxy_client = Client::child(rust.peers.clone());
    assert_eq!(
        proxy.hits_since(np_at.0, &no_proxy_client).len(),
        0,
        "NO_PROXY still sent the hop to the proxy"
    );
    assert_eq!(
        proxy.hits(&client).len(),
        1,
        "the first hop's proxy request is still the only one"
    );
    assert_eq!(
        direct.hit_count(&no_proxy_client),
        1,
        "NO_PROXY did not go direct"
    );
    assert_eq!(
        origin.raw_hits_since(np_at.1, &no_proxy_client).len(),
        0,
        "the direct hop reached the origin instead of the observer"
    );

    // https through HTTPS_PROXY: the proxy opens the tunnel, and the origin is
    // only ever accepted through it.
    let ca = test_ca_env();
    let origin = TlsScriptedOrigin::start(
        tls_testdata::MISMATCH_PEM,
        tls_testdata::MISMATCH_KEY_PEM,
        raw_range_script(&data),
    );
    let direct = TlsScriptedOrigin::start(
        tls_testdata::MISMATCH_PEM,
        tls_testdata::MISMATCH_KEY_PEM,
        raw_range_script(&data),
    );
    let proxy = ForwardProxy::start_tunnelling(origin.addr(), HashMap::new());
    let url = origin.url("other.test", "/a/../movie.mp4?token=SECRET");
    let dial = format!("other.test={}", direct.addr());
    let proxy_url = proxy.url_with_auth("user", "pass");
    let rust = run_rust_child(
        std::slice::from_ref(&url),
        &[
            ("VOD_PROXY_CHILD_DIAL", dial.as_str()),
            ("VOD_PROXY_CHILD_CA_FILE", ca.as_str()),
            ("HTTPS_PROXY", proxy_url.as_str()),
        ],
    );
    assert_eq!(
        outcomes(&rust),
        vec![(0, true, 64)],
        "rust: {:?}",
        rust.lines
    );
    let client = Client::child(rust.peers.clone());
    assert!(
        !rust.peers.is_empty(),
        "the client under test dialled the proxy; peers: {:?}",
        rust.peers
    );
    assert_eq!(
        direct.handshakes_for(&client),
        0,
        "the https origin name was dialled directly past HTTPS_PROXY; peers: {:?}",
        rust.peers
    );
    let hits = proxy.hits(&client);
    assert_eq!(hits.len(), 1, "one CONNECT: {hits:?}");
    assert_eq!(hits[0].method, "CONNECT");
    assert_eq!(hits[0].target, format!("other.test:{}", origin.port()));
    assert_eq!(
        hits[0].host, hits[0].target,
        "CONNECT Host is the authority"
    );
    assert_eq!(hits[0].authorization, "Basic dXNlcjpwYXNz");
    let origin_hits = origin.hits(&client);
    assert_eq!(origin_hits.len(), 1, "the tunnel reached the origin once");
    assert_eq!(
        origin_hits[0].first_line,
        b"GET /a/../movie.mp4?token=SECRET HTTP/1.1"
    );
    assert_eq!(
        origin_hits[0].header("proxy-authorization"),
        b"",
        "a proxy credential crossed the tunnel into TLS"
    );
}

/// The two proxied hops this writer now speaks still never fall back to a
/// direct connection: an `https://` proxy is dialled and gets a TLS handshake
/// (so a plain-TCP server there fails inside that handshake), and a SOCKS proxy
/// is dialled and gets a greeting (so a server that refuses the methods fails).
///
/// The origin name is never dialled directly: a test-injected resolver points
/// it at a live observer, so a fallback would succeed and be visible. A closed
/// SOCKS proxy is reported as a connection error without touching the origin.
#[test]
fn raw_tls_and_socks_routes_never_bypass() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let data = test_data(1000);
    let origin = Origin::start(data.clone());
    let direct = ScriptedOrigin::start(raw_range_script(&data));
    let url = format!(
        "http://injected-http.test:{}/a/../movie.mp4?token=SECRET",
        origin.port
    );
    let dial = format!("injected-http.test={}", direct.addr());

    // An `https://` proxy that never speaks TLS: the hop reaches it (one
    // accept), fails inside the proxy handshake, and never dials the origin.
    let stalling = RejectingProxy::start_stalling();
    let proxy_url = format!("https://127.0.0.1:{}", stalling.port());
    let rust = run_rust_child(
        std::slice::from_ref(&url),
        &[
            ("VOD_PROXY_CHILD_DIAL", dial.as_str()),
            ("VOD_PROXY_CHILD_TLS_HANDSHAKE_MS", "250"),
            ("HTTP_PROXY", proxy_url.as_str()),
        ],
    );
    assert_eq!(
        outcomes(&rust),
        vec![(0, false, 0)],
        "{proxy_url}: {:?}",
        rust.lines
    );
    let client = Client::child(rust.peers.clone());
    assert_eq!(
        stalling.accept_count(&client),
        1,
        "the TLS proxy was not dialled at all"
    );
    assert_eq!(stalling.hit_count(&client), 0, "a head was sent before TLS");
    assert_eq!(
        direct.hit_count(&client),
        0,
        "an https-proxy hop fell back to a direct connection"
    );
    assert_eq!(origin.raw_hit_count(&client), 0);

    // A SOCKS proxy that refuses every authentication method: the greeting is
    // read and answered, then the request fails as Go's `*net.OpError`.
    let socks =
        SocksProxy::start_behavior(origin.loopback_connect(), None, SocksBehavior::Method(0xff));
    let proxy_url = socks.url("socks5");
    let rust = run_rust_child(
        std::slice::from_ref(&url),
        &[
            ("VOD_PROXY_CHILD_DIAL", dial.as_str()),
            ("HTTP_PROXY", proxy_url.as_str()),
        ],
    );
    assert_eq!(
        outcomes(&rust),
        vec![(0, false, 0)],
        "{proxy_url}: {:?}",
        rust.lines
    );
    let socks_client = Client::child(rust.peers.clone());
    assert_eq!(socks.greetings(&socks_client), vec![vec![5, 1, 0]]);
    assert_eq!(
        direct.hit_count(&socks_client),
        0,
        "a SOCKS hop fell back to a direct connection"
    );

    // A SOCKS proxy that is not listening: a connection error, never a direct
    // connection.
    let proxy_url = format!("socks5://127.0.0.1:{}", closed_port());
    let rust = run_rust_child(
        std::slice::from_ref(&url),
        &[
            ("VOD_PROXY_CHILD_DIAL", dial.as_str()),
            ("HTTP_PROXY", proxy_url.as_str()),
        ],
    );
    assert_eq!(
        errors_of(&rust),
        vec!["vod: http request failed: connection error".to_string()],
        "closed SOCKS proxy: {:?}",
        rust.lines
    );
    assert_eq!(
        direct.hit_count(&Client::child(rust.peers.clone())),
        0,
        "a closed SOCKS proxy fell back to a direct connection"
    );
}

/// The exact `err <text>` lines of a child run, without the Proxychild index.
fn errors_of(child: &ChildResult) -> Vec<String> {
    error_texts(child)
        .into_iter()
        .map(|(_, text)| text)
        .collect()
}

/// An `http` origin through an `https://` proxy: TLS to the proxy, then Go's
/// absolute-form request over that session, with only the proxy's own
/// credential on the hop. Both clients compared, including the empty-userinfo
/// form that still authenticates and the origin's silence about any proxy
/// credential.
#[test]
fn raw_https_proxy_forward_matches_go() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(_) = go_httpfile_oracle_or_skip("raw_https_proxy_forward_matches_go") else {
        return;
    };
    let ca = test_ca_env();
    let data = test_data(1000);
    let origin = Origin::start(data.clone());
    let double = TlsProxy::start(
        origin.loopback_connect(),
        (tls_testdata::LEAF_PEM, tls_testdata::LEAF_KEY_PEM),
        (tls_testdata::MISMATCH_PEM, tls_testdata::MISMATCH_KEY_PEM),
        raw_range_bytes(&data),
    );
    let direct = ScriptedOrigin::start(raw_range_script(&data));
    let url = format!(
        "http://injected-http.test:{}/a/../movie.mp4?token=SECRET",
        origin.port
    );
    let absolute = url.clone();
    let dial = format!("injected-http.test={}", direct.addr());
    let cases = [
        (double.url_with_auth("user", "pass"), "Basic dXNlcjpwYXNz"),
        (double.url_with_empty_userinfo(), "Basic Og=="),
        (double.url_with_auth("user", ""), "Basic dXNlcjo="),
    ];
    // Every request of this test names the origin's port or the target path.
    let markers = Markers::new()
        .port(origin.port)
        .path("/a/../movie.mp4?token=SECRET");
    for (proxy_url, want_auth) in cases {
        double.clear();
        let before_origin = origin.raw_len();
        let rust = run_rust_child(
            std::slice::from_ref(&url),
            &[
                ("VOD_PROXY_CHILD_DIAL", dial.as_str()),
                ("VOD_PROXY_CHILD_CA_FILE", ca.as_str()),
                ("HTTP_PROXY", proxy_url.as_str()),
            ],
        );
        assert_eq!(
            outcomes(&rust),
            vec![(0, true, 64)],
            "rust {proxy_url}: {:?}",
            rust.lines
        );
        let client = Client::child(rust.peers.clone());
        assert_eq!(
            direct.hit_count(&client),
            0,
            "the origin name was dialled past the TLS proxy"
        );
        let rust_proxy = double.hits(&client);
        assert_eq!(rust_proxy.len(), 1, "rust hop: {rust_proxy:?}");
        assert_eq!(rust_proxy[0].method, "GET");
        assert_eq!(rust_proxy[0].target, absolute, "rust absolute form");
        assert_eq!(rust_proxy[0].authorization, want_auth);
        assert_eq!(
            double.outer_sni(&client),
            vec![String::new()],
            "an IP-literal proxy sends no SNI"
        );
        // The origin is reached by the proxy double, which dials from this
        // process.
        let rust_origin = origin.raw_hits_since(before_origin, &Client::in_process());
        assert_eq!(rust_origin.len(), 1, "{rust_origin:?}");
        assert_eq!(
            rust_origin[0].header("proxy-authorization"),
            b"",
            "a proxy credential reached the origin behind the TLS proxy"
        );
        assert_eq!(
            rust_origin[0].first_line,
            b"GET /a/../movie.mp4?token=SECRET HTTP/1.1"
        );

        double.clear();
        let before_origin = origin.raw_len();
        let go = run_go_httpfile(
            std::slice::from_ref(&url),
            &[
                ("VOD_GO_TLS_CA_FILE", ca.as_str()),
                ("HTTP_PROXY", proxy_url.as_str()),
            ],
        );
        assert_eq!(
            outcomes(&go),
            outcomes(&rust),
            "Go {proxy_url}: {:?}",
            go.lines
        );
        let go_proxy = double.hits_matching(|hit| markers.names(&hit.target));
        assert_eq!(go_proxy.len(), 1, "Go hop: {go_proxy:?}");
        assert_eq!(
            (
                &go_proxy[0].method,
                &go_proxy[0].target,
                &go_proxy[0].authorization
            ),
            (
                &rust_proxy[0].method,
                &rust_proxy[0].target,
                &rust_proxy[0].authorization
            ),
            "proxy hop for {proxy_url}"
        );
        let go_origin = origin.raw_hits_since_matching(before_origin, &markers);
        assert_eq!(go_origin.len(), 1, "{go_origin:?}");
        assert_eq!(
            go_origin[0].header("proxy-authorization"),
            b"",
            "Go sent a proxy credential to the origin"
        );
        for line in rust.lines.iter().chain(go.lines.iter()) {
            assert!(!line.contains("SECRET"), "child output leaks: {line}");
            assert!(!line.contains("user:pass@"), "child output leaks: {line}");
        }
    }
}

/// A named `https://` proxy: the URL names it `localhost`, so the proxy's TLS
/// handshake carries that DNS name in SNI and the certificate is verified
/// against it — the identity comes from the proxy URL, not from the origin and
/// not from the dial address. The origin is a plain `http` hop forwarded by the
/// proxy, so only the proxy session is TLS. A proxy certificate for another
/// name then fails both clients as a connection error with no `CONNECT`, which
/// is the verification half of the same claim.
#[test]
fn raw_https_proxy_named_dns_sni_matches_go() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(_) = go_httpfile_oracle_or_skip("raw_https_proxy_named_dns_sni_matches_go") else {
        return;
    };
    let ca = test_ca_env();
    let data = test_data(1000);
    let origin = Origin::start(data.clone());
    let double = TlsProxy::start(
        origin.loopback_connect(),
        (tls_testdata::LEAF_PEM, tls_testdata::LEAF_KEY_PEM),
        (tls_testdata::MISMATCH_PEM, tls_testdata::MISMATCH_KEY_PEM),
        raw_range_bytes(&data),
    );
    let url = format!(
        "http://injected-http.test:{}/a/../movie.mp4?token=SECRET",
        origin.port
    );
    let proxy_url = double.url_named_with_auth("localhost", "user", "pass");

    let markers = Markers::new()
        .port(origin.port)
        .path("/a/../movie.mp4?token=SECRET");
    let before = origin.raw_len();
    let rust = run_rust_child(
        std::slice::from_ref(&url),
        &[
            ("VOD_PROXY_CHILD_CA_FILE", ca.as_str()),
            ("HTTP_PROXY", proxy_url.as_str()),
        ],
    );
    assert_eq!(
        outcomes(&rust),
        vec![(0, true, 64)],
        "rust: {:?}",
        rust.lines
    );
    let client = Client::child(rust.peers.clone());
    assert_eq!(
        double.outer_sni(&client),
        vec!["localhost".to_string()],
        "the proxy session's SNI is the proxy URL's DNS name"
    );
    let hits = double.hits(&client);
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert_eq!(hits[0].target, url, "the hop is the absolute form");
    assert_eq!(hits[0].authorization, "Basic dXNlcjpwYXNz");
    assert_eq!(
        origin.raw_hits_since(before, &Client::in_process()).len(),
        1
    );

    double.clear();
    let before = origin.raw_len();
    let go = run_go_httpfile(
        std::slice::from_ref(&url),
        &[
            ("VOD_GO_TLS_CA_FILE", ca.as_str()),
            ("VOD_GO_ERROR_TEXT", "1"),
            ("HTTP_PROXY", proxy_url.as_str()),
        ],
    );
    assert_eq!(outcomes(&go), outcomes(&rust), "Go: {:?}", go.lines);
    let go_proxy = double.hits_matching(|hit| markers.names(&hit.target));
    assert_eq!(go_proxy.len(), 1, "{go_proxy:?}");
    assert_eq!(
        (&go_proxy[0].target, &go_proxy[0].authorization),
        (&hits[0].target, &hits[0].authorization)
    );
    assert_eq!(
        origin.raw_hits_since_matching(before, &markers).len(),
        1,
        "Go's proxied hop reached the origin"
    );

    // A named proxy whose certificate is for a different name: both clients
    // verify against the URL's DNS name and fail inside the handshake, before
    // any proxy protocol byte.
    let wrong = TlsProxy::start(
        origin.loopback_connect(),
        (tls_testdata::MISMATCH_PEM, tls_testdata::MISMATCH_KEY_PEM),
        (tls_testdata::MISMATCH_PEM, tls_testdata::MISMATCH_KEY_PEM),
        raw_range_bytes(&data),
    );
    let wrong_proxy = wrong.url_named_with_auth("localhost", "user", "pass");
    let rust = run_rust_child(
        std::slice::from_ref(&url),
        &[
            ("VOD_PROXY_CHILD_CA_FILE", ca.as_str()),
            ("HTTP_PROXY", wrong_proxy.as_str()),
        ],
    );
    assert_eq!(
        errors_of(&rust),
        vec!["vod: http request failed: connection error".to_string()],
        "rust: {:?}",
        rust.lines
    );
    let go_at = wrong.accepts_len();
    let go = run_go_httpfile(
        std::slice::from_ref(&url),
        &[
            ("VOD_GO_TLS_CA_FILE", ca.as_str()),
            ("VOD_GO_ERROR_TEXT", "1"),
            ("HTTP_PROXY", wrong_proxy.as_str()),
        ],
    );
    assert_eq!(errors_of(&go), errors_of(&rust), "Go: {:?}", go.lines);
    // Each client dialled the named proxy once and sent no proxy request on
    // that connection: the handshake failed first.
    let rust_client = Client::child(rust.peers.clone());
    assert_eq!(
        wrong.hit_count(&rust_client),
        0,
        "Rust sent a proxy request before the handshake failed"
    );
    assert_eq!(
        wrong.accept_count(&rust_client),
        1,
        "Rust dialled the named proxy once"
    );
    assert!(
        wrong.hits_since_all(0).is_empty(),
        "Go sent a proxy request before the handshake failed"
    );
    assert!(
        !wrong.accept_peers_since(go_at).is_empty(),
        "Go never dialled the named proxy"
    );
    for line in rust.lines.iter().chain(go.lines.iter()) {
        assert!(!line.contains("SECRET"), "child output leaks: {line}");
        assert!(!line.contains("user:pass@"), "child output leaks: {line}");
    }
}

#[test]
fn raw_https_proxy_tunnel_matches_go() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(_) = go_httpfile_oracle_or_skip("raw_https_proxy_tunnel_matches_go") else {
        return;
    };
    let ca = test_ca_env();
    let data = test_data(1000);
    let origin = Origin::start(data.clone());
    let double = TlsProxy::start(
        origin.loopback_connect(),
        (tls_testdata::LEAF_PEM, tls_testdata::LEAF_KEY_PEM),
        (tls_testdata::MISMATCH_PEM, tls_testdata::MISMATCH_KEY_PEM),
        raw_range_bytes(&data),
    );
    let direct = TlsScriptedOrigin::start(
        tls_testdata::MISMATCH_PEM,
        tls_testdata::MISMATCH_KEY_PEM,
        raw_range_script(&data),
    );
    // `other.test` is the identity inside the tunnel (the MISMATCH leaf's SAN);
    // 8443 is only the authority the `CONNECT` names.
    let url = "https://other.test:8443/a/../movie.mp4?token=SECRET".to_string();
    let dial = format!("other.test={}", direct.addr());
    let proxy_url = double.url_with_auth("user", "pass");

    let rust = run_rust_child(
        std::slice::from_ref(&url),
        &[
            ("VOD_PROXY_CHILD_DIAL", dial.as_str()),
            ("VOD_PROXY_CHILD_CA_FILE", ca.as_str()),
            ("HTTPS_PROXY", proxy_url.as_str()),
        ],
    );
    assert_eq!(
        outcomes(&rust),
        vec![(0, true, 64)],
        "rust: {:?}",
        rust.lines
    );
    let client = Client::child(rust.peers.clone());
    assert!(
        !rust.peers.is_empty(),
        "the client under test dialled the proxy; peers: {:?}",
        rust.peers
    );
    assert_eq!(
        direct.handshakes_for(&client),
        0,
        "the origin name was dialled past the TLS proxy; peers: {:?}",
        rust.peers
    );
    let hits = double.hits(&client);
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert_eq!(hits[0].method, "CONNECT");
    assert_eq!(hits[0].target, "other.test:8443");
    assert_eq!(
        hits[0].host, "other.test:8443",
        "CONNECT Host is the authority"
    );
    assert_eq!(hits[0].authorization, "Basic dXNlcjpwYXNz");
    let inner = double.inner_hits(&client);
    assert_eq!(inner.len(), 1, "{inner:?}");
    assert_eq!(
        inner[0].first_line,
        b"GET /a/../movie.mp4?token=SECRET HTTP/1.1"
    );
    assert_eq!(inner[0].text("host"), "other.test:8443");
    assert_eq!(
        inner[0].header("proxy-authorization"),
        b"",
        "the proxy credential crossed into the origin's TLS session"
    );
    assert_eq!(
        double.outer_sni(&client),
        vec![String::new()],
        "an IP-literal proxy sends no SNI"
    );
    assert_eq!(
        double.inner_sni(&client),
        vec!["other.test".to_string()],
        "the origin session must be verified against the URL host"
    );

    double.clear();
    let go = run_go_httpfile(
        std::slice::from_ref(&url),
        &[
            ("VOD_GO_TLS_CA_FILE", ca.as_str()),
            ("HTTPS_PROXY", proxy_url.as_str()),
        ],
    );
    assert_eq!(outcomes(&go), outcomes(&rust), "Go: {:?}", go.lines);
    let markers = Markers::new()
        .port(8443)
        .path("/a/../movie.mp4?token=SECRET");
    let go_hits = double.hits_matching(|hit| markers.names(&hit.target));
    assert_eq!(go_hits.len(), 1, "{go_hits:?}");
    assert_eq!(
        (
            &go_hits[0].method,
            &go_hits[0].target,
            &go_hits[0].authorization
        ),
        (&hits[0].method, &hits[0].target, &hits[0].authorization)
    );
    let go_inner =
        double.inner_hits_matching(|hit| markers.names(&String::from_utf8_lossy(&hit.first_line)));
    assert_eq!(go_inner.len(), 1, "{go_inner:?}");
    assert_eq!(go_inner[0], inner[0], "origin request inside the tunnel");
    for line in rust.lines.iter().chain(go.lines.iter()) {
        assert!(!line.contains("SECRET"), "child output leaks: {line}");
    }
}

/// TLS inside TLS: an `https` origin reached through an `https` proxy. The body
/// is read from the inner session, and the reviewer's suspected nested-TLS
/// truncation/EOF discrepancy is pinned here against Go, cut by cut. Every
/// response is the same `206` with `Content-Range: bytes 0-63/1000`, no
/// `Content-Length` and `Connection: close`, so the body is EOF-delimited and
/// the client's 64-byte window asks for a 65th byte:
///
/// - `inner_mid_record`: a partial *inner* TLS record header, then a close.
///   Both clients report `unexpected EOF` and zero bytes: a record cut with a
///   body outstanding is never a successful short read.
/// - `short_body_clean_close`: only 32 of the 64 bytes, then a clean inner
///   boundary. Both clients report `unexpected EOF`, so a body shorter than the
///   range it announced cannot pass as a short success either.
/// - `clean_close_without_notify`: the 64 bytes, inner records whole, no
///   `close_notify` at either layer. Both clients read the 64 bytes and report
///   no error: at a record boundary Go accepts the close (`crypto/tls` turns
///   `ErrUnexpectedEOF` into `io.EOF` when its own framing is whole).
/// - `outer_mid_record`: the 64 bytes, inner records whole, then a partial
///   *outer* (tunnel) record. Go accepts this too, and the reason is the same
///   rule applied one layer down: the inner session's framing is whole, so its
///   `ErrUnexpectedEOF` becomes `io.EOF`. The port must agree rather than
///   invent a stricter rule; a cut of the inner framing is the error above.
///
/// The port's older behaviour was to consult only an EOF flag that a nested
/// session never sets (the tunnel's close arrives as an error), so
/// `clean_close_without_notify` failed here while Go succeeded. `TlsByteStream`
/// now applies Go's boundary rule at each layer.
#[test]
fn raw_https_proxy_nested_tls_truncation_matches_go() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(_) = go_httpfile_oracle_or_skip("raw_https_proxy_nested_tls_truncation_matches_go")
    else {
        return;
    };
    let ca = test_ca_env();
    let origin = Origin::start(test_data(1000));
    let data = test_data(64);
    let head = "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-63/1000\r\nConnection: close\r\n\r\n";
    let url = "https://other.test:8443/a/../movie.mp4?token=SECRET".to_string();

    for (name, body, steps, want_ok) in [
        (
            "inner_mid_record",
            &data[..],
            vec![
                // A handshake record header claiming a payload that never
                // arrives: the inner session is cut mid-record.
                Step::WireRaw(vec![0x16, 0x03, 0x03, 0x00]),
                Step::Close,
            ],
            false,
        ),
        (
            "short_body_clean_close",
            &data[..32],
            vec![Step::Close],
            false,
        ),
        (
            "clean_close_without_notify",
            &data[..],
            vec![Step::Close],
            true,
        ),
        (
            "outer_mid_record",
            &data[..],
            vec![
                // A partial *tunnel* record: the inner stream ends at a clean
                // record boundary, but the outer TLS layer was cut.
                Step::WireTcp(vec![0x17, 0x03, 0x03, 0x00]),
                Step::Close,
            ],
            true,
        ),
    ] {
        let mut steps = steps;
        steps.insert(0, Step::Write(wire_response(head, body)));
        let script = steps.clone();
        let double = TlsProxy::start_scripted(
            origin.loopback_connect(),
            (tls_testdata::LEAF_PEM, tls_testdata::LEAF_KEY_PEM),
            (tls_testdata::MISMATCH_PEM, tls_testdata::MISMATCH_KEY_PEM),
            move |_| script.clone(),
        );
        let proxy_url = double.url_with_auth("user", "pass");
        let rust = run_rust_child(
            std::slice::from_ref(&url),
            &[
                ("VOD_PROXY_CHILD_CA_FILE", ca.as_str()),
                ("VOD_PROXY_CHILD_KINDS", "1"),
                ("HTTPS_PROXY", proxy_url.as_str()),
            ],
        );
        // The hop really was TLS inside TLS: one `CONNECT` from the Rust client
        // to the proxy and the origin-form request inside the tunnel.
        let client = Client::child(rust.peers.clone());
        let hits = double.hits(&client);
        assert_eq!(hits.len(), 1, "{name}: {hits:?}");
        assert_eq!(
            (hits[0].method.as_str(), hits[0].target.as_str()),
            ("CONNECT", "other.test:8443"),
            "{name}"
        );
        assert_eq!(hits[0].authorization, "Basic dXNlcjpwYXNz", "{name}");
        let inner = double.inner_hits(&client);
        assert_eq!(inner.len(), 1, "{name}: {inner:?}");
        assert_eq!(
            inner[0].first_line, b"GET /a/../movie.mp4?token=SECRET HTTP/1.1",
            "{name}"
        );
        assert_eq!(
            inner[0].header("proxy-authorization"),
            b"",
            "{name}: the proxy credential crossed into the origin's session"
        );

        // The oracle decides what each cut means. Both clients make the same
        // request through the same double, and the body outcome must be
        // identical: no cut may become a successful short read here.
        double.clear();
        let go = run_go_httpfile(
            std::slice::from_ref(&url),
            &[
                ("VOD_GO_TLS_CA_FILE", ca.as_str()),
                ("HTTPS_PROXY", proxy_url.as_str()),
            ],
        );
        assert_eq!(outcomes(&go), outcomes(&rust), "{name}: Go: {:?}", go.lines);
        assert_eq!(
            error_kinds(&rust),
            error_kinds(&go),
            "{name}: error class, rust: {:?} go: {:?}",
            rust.lines,
            go.lines
        );
        if !want_ok {
            // Go's body read maps the inner TLS failure to io.ErrUnexpectedEOF;
            // the port's sentinel for that case is the same class.
            assert_eq!(
                error_kinds(&rust),
                vec![(0, "unexpectedeof".to_string())],
                "{name}: rust: {:?}",
                rust.lines
            );
        } else {
            assert!(error_kinds(&rust).is_empty(), "{name}: {:?}", rust.lines);
            assert!(error_kinds(&go).is_empty(), "{name}: {:?}", go.lines);
        }
        for line in rust.lines.iter().chain(go.lines.iter()) {
            assert!(
                !line.contains("SECRET"),
                "{name}: child output leaks: {line}"
            );
        }
    }
}

/// Origin and proxy credentials stay on their own hop through a TLS proxy: the
/// `CONNECT` carries the proxy's Basic value and nothing from the origin URL,
/// and the request inside the tunnel carries the origin's Basic value and no
/// proxy credential. For a forwarded `http` request both headers share the
/// request the proxy receives, and only `Authorization` is forwarded.
#[test]
fn raw_https_proxy_credentials_stay_on_their_hop() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(_) = go_httpfile_oracle_or_skip("raw_https_proxy_credentials_stay_on_their_hop")
    else {
        return;
    };
    let ca = test_ca_env();
    let data = test_data(1000);
    let origin = Origin::start(data.clone());
    let double = TlsProxy::start(
        origin.loopback_connect(),
        (tls_testdata::LEAF_PEM, tls_testdata::LEAF_KEY_PEM),
        (tls_testdata::MISMATCH_PEM, tls_testdata::MISMATCH_KEY_PEM),
        raw_range_bytes(&data),
    );
    let proxy_url = double.url_with_auth("user", "pass");

    // Tunnel: the origin's userinfo is only ever an `Authorization` inside.
    let url = "https://user:origpass@other.test:8443/a/../movie.mp4?token=SECRET".to_string();
    let rust = run_rust_child(
        std::slice::from_ref(&url),
        &[
            ("VOD_PROXY_CHILD_CA_FILE", ca.as_str()),
            ("HTTPS_PROXY", proxy_url.as_str()),
        ],
    );
    assert_eq!(
        outcomes(&rust),
        vec![(0, true, 64)],
        "rust: {:?}",
        rust.lines
    );
    let client = Client::child(rust.peers.clone());
    let hits = double.hits(&client);
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert_eq!(hits[0].method, "CONNECT");
    assert_eq!(
        hits[0].authorization, "Basic dXNlcjpwYXNz",
        "the CONNECT carries the proxy credential only"
    );
    let inner = double.inner_hits(&client);
    assert_eq!(inner.len(), 1, "{inner:?}");
    assert_eq!(
        inner[0].header("authorization"),
        b"Basic dXNlcjpvcmlncGFzcw==",
        "the origin sees its own userinfo credential"
    );
    assert_eq!(inner[0].header("proxy-authorization"), b"");
    for line in &rust.lines {
        assert!(!line.contains("origpass"), "child output leaks: {line}");
    }

    double.clear();
    let go = run_go_httpfile(
        std::slice::from_ref(&url),
        &[
            ("VOD_GO_TLS_CA_FILE", ca.as_str()),
            ("HTTPS_PROXY", proxy_url.as_str()),
        ],
    );
    assert_eq!(outcomes(&go), outcomes(&rust), "Go: {:?}", go.lines);
    let markers = Markers::new()
        .port(8443)
        .path("/a/../movie.mp4?token=SECRET");
    let go_hits = double.hits_matching(|hit| markers.names(&hit.target));
    assert_eq!(go_hits.len(), 1, "{go_hits:?}");
    assert_eq!(go_hits[0].authorization, hits[0].authorization);
    let go_inner =
        double.inner_hits_matching(|hit| markers.names(&String::from_utf8_lossy(&hit.first_line)));
    assert_eq!(go_inner.len(), 1, "{go_inner:?}");
    assert_eq!(
        go_inner[0].header("authorization"),
        inner[0].header("authorization")
    );
    assert_eq!(go_inner[0].header("proxy-authorization"), b"");

    // Forward: the proxy sees both credentials on one request, the origin
    // behind it sees only `Authorization`.
    double.clear();
    let before_origin = origin.raw_len();
    let url = format!(
        "http://user:origpass@injected-http.test:{}/a/../movie.mp4",
        origin.port
    );
    let rust = run_rust_child(
        std::slice::from_ref(&url),
        &[
            ("VOD_PROXY_CHILD_CA_FILE", ca.as_str()),
            ("HTTP_PROXY", proxy_url.as_str()),
        ],
    );
    assert_eq!(
        outcomes(&rust),
        vec![(0, true, 64)],
        "rust forward: {:?}",
        rust.lines
    );
    let client = Client::child(rust.peers.clone());
    let hits = double.hits(&client);
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert_eq!(hits[0].authorization, "Basic dXNlcjpwYXNz");
    // The origin is reached by the proxy double, which dials from this
    // process.
    let origin_hits = origin.raw_hits_since(before_origin, &Client::in_process());
    assert_eq!(origin_hits.len(), 1, "{origin_hits:?}");
    assert_eq!(
        origin_hits[0].header("authorization"),
        b"Basic dXNlcjpvcmlncGFzcw=="
    );
    assert_eq!(origin_hits[0].header("proxy-authorization"), b"");
}

/// The proxy and origin TLS identities are verified independently, and the
/// failure classes follow Go: a proxy certificate or name failure is inside
/// `dialConn`'s `proxyconnect` wrap (a connection error, before any `CONNECT`),
/// while an origin certificate or name failure inside an established tunnel is
/// the plain transport failure. A proxy that never completes a handshake ends
/// at the transport handshake bound (the timeout class).
#[test]
fn raw_https_proxy_identity_matches_go() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(_) = go_httpfile_oracle_or_skip("raw_https_proxy_identity_matches_go") else {
        return;
    };
    let ca = test_ca_env();
    let data = test_data(1000);
    let origin = Origin::start(data.clone());
    let url = "https://other.test:8443/a/../movie.mp4?token=SECRET".to_string();

    // The proxy presents a certificate for another name: the outer handshake
    // fails, in Go's proxyconnect class, and no CONNECT is ever sent.
    for (label, cert, key) in [
        (
            "name",
            tls_testdata::MISMATCH_PEM,
            tls_testdata::MISMATCH_KEY_PEM,
        ),
        (
            "trust",
            tls_testdata::UNTRUSTED_PEM,
            tls_testdata::UNTRUSTED_KEY_PEM,
        ),
    ] {
        let double = TlsProxy::start(
            origin.loopback_connect(),
            (cert, key),
            (tls_testdata::MISMATCH_PEM, tls_testdata::MISMATCH_KEY_PEM),
            raw_range_bytes(&data),
        );
        let proxy_url = double.url();
        let rust = run_rust_child(
            std::slice::from_ref(&url),
            &[
                ("VOD_PROXY_CHILD_CA_FILE", ca.as_str()),
                ("HTTPS_PROXY", proxy_url.as_str()),
            ],
        );
        let go_at = double.accepts_len();
        let go = run_go_httpfile(
            std::slice::from_ref(&url),
            &[
                ("VOD_GO_TLS_CA_FILE", ca.as_str()),
                ("VOD_GO_ERROR_TEXT", "1"),
                ("HTTPS_PROXY", proxy_url.as_str()),
            ],
        );
        assert_eq!(
            errors_of(&rust),
            vec!["vod: http request failed: connection error".to_string()],
            "{label}: rust: {:?}",
            rust.lines
        );
        assert_eq!(
            errors_of(&go),
            errors_of(&rust),
            "{label}: Go vs rust: {:?}",
            go.lines
        );
        let client = Client::child(rust.peers.clone());
        assert_eq!(
            double.hit_count(&client),
            0,
            "{label}: Rust sent a CONNECT before the handshake failed"
        );
        assert_eq!(
            double.accept_count(&client),
            1,
            "{label}: the Rust client must have dialled the proxy once"
        );
        // Go cannot report its sockets: its accept is asserted as an increment,
        // and its request count by the outcome it reported (a handshake failure
        // before any proxy byte).
        assert!(
            double.hits_since_all(go_at).is_empty(),
            "{label}: Go sent a CONNECT before the handshake failed"
        );
        assert_eq!(
            double.accept_peers_since(go_at).len(),
            1,
            "{label}: the Go client must have dialled the proxy once"
        );
    }

    // The proxy is trusted, but the origin inside the tunnel presents a
    // certificate for a name the URL does not use: the CONNECT and the outer
    // handshake succeed, and the failure is the plain transport error. This is
    // only reachable if the two identities are verified separately.
    let double = TlsProxy::start(
        origin.loopback_connect(),
        (tls_testdata::LEAF_PEM, tls_testdata::LEAF_KEY_PEM),
        (tls_testdata::MISMATCH_PEM, tls_testdata::MISMATCH_KEY_PEM),
        raw_range_bytes(&data),
    );
    let proxy_url = double.url();
    let wrong_host = "https://wrong.test:8443/a/../movie.mp4?token=SECRET".to_string();
    let rust = run_rust_child(
        std::slice::from_ref(&wrong_host),
        &[
            ("VOD_PROXY_CHILD_CA_FILE", ca.as_str()),
            ("HTTPS_PROXY", proxy_url.as_str()),
        ],
    );
    let go = run_go_httpfile(
        std::slice::from_ref(&wrong_host),
        &[
            ("VOD_GO_TLS_CA_FILE", ca.as_str()),
            ("VOD_GO_ERROR_TEXT", "1"),
            ("HTTPS_PROXY", proxy_url.as_str()),
        ],
    );
    assert_eq!(
        errors_of(&rust),
        vec!["vod: http request failed".to_string()],
        "rust: {:?}",
        rust.lines
    );
    assert_eq!(errors_of(&go), errors_of(&rust), "Go: {:?}", go.lines);
    // Both clients sent one CONNECT. The Rust client is attributed exactly; Go
    // cannot report its sockets, so its CONNECT is counted by the authority it
    // names (this test's origin port) and its nested SNI by the same rule.
    let markers = Markers::new()
        .port(8443)
        .path("/a/../movie.mp4?token=SECRET");
    let rust_client = Client::child(rust.peers.clone());
    assert_eq!(
        double.hit_count(&rust_client),
        1,
        "the Rust client sent one CONNECT"
    );
    assert_eq!(
        double.hits_matching(|hit| markers.names(&hit.target)).len(),
        2,
        "both clients sent a CONNECT"
    );
    assert_eq!(
        double.inner_sni(&rust_client),
        vec!["wrong.test".to_string()],
        "the origin session was attempted against the URL host"
    );

    // A proxy that accepts TCP and never speaks TLS ends at Go's
    // TLSHandshakeTimeout (the timeout class), still with no direct fallback.
    let stalling = RejectingProxy::start_stalling();
    let proxy_url = format!("https://127.0.0.1:{}", stalling.port());
    let rust = run_rust_child(
        std::slice::from_ref(&url),
        &[
            ("VOD_PROXY_CHILD_CA_FILE", ca.as_str()),
            ("VOD_PROXY_CHILD_TLS_HANDSHAKE_MS", "250"),
            ("HTTPS_PROXY", proxy_url.as_str()),
        ],
    );
    let go = run_go_httpfile(
        std::slice::from_ref(&url),
        &[
            ("VOD_GO_TLS_CA_FILE", ca.as_str()),
            ("VOD_GO_TLS_HANDSHAKE_MS", "250"),
            ("VOD_GO_ERROR_TEXT", "1"),
            ("HTTPS_PROXY", proxy_url.as_str()),
        ],
    );
    assert_eq!(
        errors_of(&rust),
        vec!["vod: http request timed out: context deadline exceeded".to_string()],
        "rust: {:?}",
        rust.lines
    );
    assert_eq!(errors_of(&go), errors_of(&rust), "Go: {:?}", go.lines);
    let rust_client = Client::child(rust.peers.clone());
    assert_eq!(
        stalling.hit_count(&rust_client),
        0,
        "a head was sent before TLS"
    );
}

/// SOCKS5 on the raw route, compared with Go for both spellings: the greeting,
/// the address the proxy receives (a name for remote DNS, an IPv4 literal for
/// an IP), the origin-form request through the tunnel, and the URL userinfo in
/// the SOCKS handshake rather than an HTTP header. Loopback targets still
/// bypass the proxy.
#[test]
fn raw_socks5_routes_and_remote_dns_match_go() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(_) = go_httpfile_oracle_or_skip("raw_socks5_routes_and_remote_dns_match_go") else {
        return;
    };
    let data = test_data(1000);
    let origin = Origin::start(data.clone());
    let socks = SocksProxy::start(origin.loopback_connect(), None);
    // `..` keeps the hop on the raw writer, where the SOCKS client lives.
    let url = format!(
        "http://example.test:{}/a/../movie.mp4?token=SECRET",
        origin.port
    );

    for scheme in ["socks5", "socks5h"] {
        let proxy_url = socks.url(scheme);
        socks.clear();
        let before_origin = origin.raw_len();
        let rust = run_rust_child(
            std::slice::from_ref(&url),
            &[("HTTP_PROXY", proxy_url.as_str())],
        );
        assert_eq!(
            outcomes(&rust),
            vec![(0, true, 64)],
            "{scheme}: rust: {:?}",
            rust.lines
        );
        let client = Client::child(rust.peers.clone());
        let hits = socks.hits(&client);
        assert_eq!(hits.len(), 1, "{scheme}: rust hits {hits:?}");
        assert_eq!(hits[0].atyp, 3, "{scheme}: rust must send a host name");
        assert_eq!(hits[0].addr, "example.test", "{scheme}: rust target host");
        assert_eq!(hits[0].port, origin.port, "{scheme}: rust target port");
        assert_eq!(
            socks.greetings(&client),
            vec![vec![5, 1, 0]],
            "{scheme}: rust greeting without userinfo"
        );
        // The SOCKS double opens its own connection to the origin, from this
        // process.
        let rust_origin = origin.raw_hits_since(before_origin, &Client::in_process());
        assert_eq!(rust_origin.len(), 1, "{rust_origin:?}");
        assert_eq!(
            rust_origin[0].first_line, b"GET /a/../movie.mp4?token=SECRET HTTP/1.1",
            "{scheme}: the request through SOCKS is origin-form"
        );
        assert_eq!(
            rust_origin[0].header("proxy-authorization"),
            b"",
            "{scheme}: an origin saw a proxy credential"
        );

        socks.clear();
        let before_origin = origin.raw_len();
        let go = run_go_httpfile(
            std::slice::from_ref(&url),
            &[("HTTP_PROXY", proxy_url.as_str())],
        );
        assert_eq!(
            outcomes(&go),
            outcomes(&rust),
            "{scheme}: Go: {:?}",
            go.lines
        );
        let markers = Markers::new()
            .port(origin.port)
            .text("example.test")
            .path("/a/../movie.mp4?token=SECRET");
        let go_hits =
            socks.hits_matching(|hit| markers.names(&hit.addr) || hit.port == origin.port);
        assert_eq!(go_hits.len(), 1, "{scheme}: Go hits {go_hits:?}");
        assert_eq!(
            (go_hits[0].atyp, &go_hits[0].addr, go_hits[0].port),
            (hits[0].atyp, &hits[0].addr, hits[0].port),
            "{scheme}: Go vs rust target"
        );
        let go_origin = origin.raw_hits_since_matching(before_origin, &markers);
        assert_eq!(go_origin, rust_origin, "{scheme}: origin request bytes");
    }

    // Credentials travel in the SOCKS handshake, and the greeting offers both
    // methods; a server configured for them selects username/password.
    let socks = SocksProxy::start(origin.loopback_connect(), Some(("user", "supersecret")));
    let proxy_url = socks.url_with_auth();
    let rust = run_rust_child(
        std::slice::from_ref(&url),
        &[("HTTP_PROXY", proxy_url.as_str())],
    );
    assert_eq!(
        outcomes(&rust),
        vec![(0, true, 64)],
        "auth: rust: {:?}",
        rust.lines
    );
    let client = Client::child(rust.peers.clone());
    let hits = socks.hits(&client);
    assert_eq!(hits.len(), 1, "auth: rust hits {hits:?}");
    assert_eq!(hits[0].user, "user");
    assert_eq!(hits[0].pass, "supersecret");
    assert_eq!(socks.greetings(&client), vec![vec![5, 2, 0, 2]]);
    assert!(
        !rust.lines.iter().any(|l| l.contains("supersecret")),
        "auth: rust child output leaks the proxy password"
    );

    socks.clear();
    let go = run_go_httpfile(
        std::slice::from_ref(&url),
        &[("HTTP_PROXY", proxy_url.as_str())],
    );
    assert_eq!(outcomes(&go), outcomes(&rust), "auth: Go: {:?}", go.lines);
    let markers = Markers::new()
        .port(origin.port)
        .text("example.test")
        .path("/a/../movie.mp4?token=SECRET");
    let go_hits = socks.hits_matching(|hit| markers.names(&hit.addr) || hit.port == origin.port);
    assert_eq!(go_hits.len(), 1, "auth: Go hits {go_hits:?}");
    assert_eq!(go_hits[0].user, hits[0].user);
    assert_eq!(go_hits[0].pass, hits[0].pass);
    assert!(
        !go.lines.iter().any(|l| l.contains("supersecret")),
        "auth: Go child output leaks the proxy password"
    );

    // An empty userinfo is present for Go: the greeting offers both methods,
    // but a server that selects "no authentication" gets no credential
    // exchange at all.
    for userinfo in ["", ":"] {
        let socks = SocksProxy::start(origin.loopback_connect(), None);
        let proxy_url = socks.url_with_userinfo(userinfo);
        let rust = run_rust_child(
            std::slice::from_ref(&url),
            &[("HTTP_PROXY", proxy_url.as_str())],
        );
        assert_eq!(
            outcomes(&rust),
            vec![(0, true, 64)],
            "empty {userinfo:?}: rust: {:?}",
            rust.lines
        );
        let client = Client::child(rust.peers.clone());
        assert_eq!(
            socks.greetings(&client),
            vec![vec![5, 2, 0, 2]],
            "empty {userinfo:?}: rust greeting"
        );
        let hits = socks.hits(&client);
        assert_eq!(hits.len(), 1, "empty {userinfo:?}: {hits:?}");
        assert_eq!(hits[0].user, "", "no credential exchange was expected");
        assert_eq!(hits[0].pass, "");

        socks.clear();
        let go_at = socks.greetings_len();
        let go = run_go_httpfile(
            std::slice::from_ref(&url),
            &[("HTTP_PROXY", proxy_url.as_str())],
        );
        assert_eq!(
            outcomes(&go),
            outcomes(&rust),
            "empty {userinfo:?}: Go: {:?}",
            go.lines
        );
        assert_eq!(
            socks.socks5_greetings_since(go_at),
            vec![vec![5, 2, 0, 2]],
            "empty {userinfo:?}: Go greeting"
        );
    }

    // A loopback target bypasses the SOCKS proxy entirely, on both clients.
    let direct = format!(
        "http://127.0.0.1:{}/a/../movie.mp4?token=SECRET",
        origin.port
    );
    let socks = SocksProxy::start(origin.loopback_connect(), None);
    let proxy_url = socks.url("socks5");
    let rust = run_rust_child(
        std::slice::from_ref(&direct),
        &[("HTTP_PROXY", proxy_url.as_str())],
    );
    assert_eq!(outcomes(&rust), vec![(0, true, 64)], "{:?}", rust.lines);
    let client = Client::child(rust.peers.clone());
    assert_eq!(
        socks.accept_count(&client),
        0,
        "loopback used the SOCKS proxy"
    );
    let go = run_go_httpfile(
        std::slice::from_ref(&direct),
        &[("HTTP_PROXY", proxy_url.as_str())],
    );
    assert_eq!(outcomes(&go), outcomes(&rust));
    assert_eq!(
        socks
            .hits_matching(|hit| hit.port == origin.port || hit.addr == "example.test")
            .len(),
        0,
        "loopback used the SOCKS proxy"
    );
}

/// An `https` origin behind a SOCKS tunnel: the proxy gets the name, the
/// origin's TLS session runs inside the tunnel and is verified against the URL
/// host, and the request is Go's origin-form one. A name the certificate does
/// not cover fails *after* the handshake, as the plain transport error, never as
/// a connection error and never directly.
#[test]
fn raw_socks5_https_origin_matches_go() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(_) = go_httpfile_oracle_or_skip("raw_socks5_https_origin_matches_go") else {
        return;
    };
    let ca = test_ca_env();
    let data = test_data(1000);
    let origin = TlsScriptedOrigin::start(
        tls_testdata::MISMATCH_PEM,
        tls_testdata::MISMATCH_KEY_PEM,
        raw_range_script(&data),
    );
    let socks = SocksProxy::start(origin.addr(), None);
    let proxy_url = socks.url("socks5");
    let url = origin.url("other.test", "/a/../movie.mp4?token=SECRET");

    let rust = run_rust_child(
        std::slice::from_ref(&url),
        &[
            ("VOD_PROXY_CHILD_CA_FILE", ca.as_str()),
            ("HTTPS_PROXY", proxy_url.as_str()),
        ],
    );
    assert_eq!(
        outcomes(&rust),
        vec![(0, true, 64)],
        "rust: {:?}",
        rust.lines
    );
    let client = Client::child(rust.peers.clone());
    let hits = socks.hits(&client);
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert_eq!((hits[0].atyp, hits[0].addr.as_str()), (3, "other.test"));
    let origin_hits = origin.hits(&client);
    assert_eq!(origin_hits.len(), 1, "{origin_hits:?}");
    assert_eq!(
        origin_hits[0].first_line,
        b"GET /a/../movie.mp4?token=SECRET HTTP/1.1"
    );
    assert_eq!(origin_hits[0].header("proxy-authorization"), b"");

    socks.clear();
    let go = run_go_httpfile(
        std::slice::from_ref(&url),
        &[
            ("VOD_GO_TLS_CA_FILE", ca.as_str()),
            ("HTTPS_PROXY", proxy_url.as_str()),
        ],
    );
    assert_eq!(outcomes(&go), outcomes(&rust), "Go: {:?}", go.lines);
    let markers = Markers::new()
        .port(origin.port())
        .text("other.test")
        .path("/a/../movie.mp4?token=SECRET");
    let go_hits = socks.hits_matching(|hit| markers.names(&hit.addr) || hit.port == origin.port());
    assert_eq!(go_hits.len(), 1, "{go_hits:?}");
    assert_eq!(
        (go_hits[0].atyp, &go_hits[0].addr),
        (hits[0].atyp, &hits[0].addr)
    );

    // The certificate does not cover the URL host: the SOCKS handshake and the
    // dial succeed, the TLS handshake fails, and Go reports the plain
    // transport error.
    socks.clear();
    let wrong = origin.url("wrong.test", "/a/../movie.mp4?token=SECRET");
    let rust = run_rust_child(
        std::slice::from_ref(&wrong),
        &[
            ("VOD_PROXY_CHILD_CA_FILE", ca.as_str()),
            ("HTTPS_PROXY", proxy_url.as_str()),
        ],
    );
    let go = run_go_httpfile(
        std::slice::from_ref(&wrong),
        &[
            ("VOD_GO_TLS_CA_FILE", ca.as_str()),
            ("VOD_GO_ERROR_TEXT", "1"),
            ("HTTPS_PROXY", proxy_url.as_str()),
        ],
    );
    assert_eq!(
        errors_of(&rust),
        vec!["vod: http request failed".to_string()],
        "rust: {:?}",
        rust.lines
    );
    assert_eq!(errors_of(&go), errors_of(&rust), "Go: {:?}", go.lines);
    let markers = Markers::new()
        .port(origin.port())
        .text("wrong.test")
        .path("/a/../movie.mp4?token=SECRET");
    assert_eq!(
        socks
            .hits_matching(|hit| markers.names(&hit.addr) || hit.port == origin.port())
            .len(),
        2,
        "the SOCKS negotiation must have completed for both clients"
    );
}

/// Every SOCKS protocol failure is Go's `*net.OpError` (a connection error),
/// never a fallback and never a request to the origin: a refused method list, a
/// wrong version, a non-zero reply code or reserved field, an unknown address
/// type, a truncated bound address, and rejected credentials.
#[test]
fn raw_socks5_failures_match_go() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(_) = go_httpfile_oracle_or_skip("raw_socks5_failures_match_go") else {
        return;
    };
    let data = test_data(1000);
    let origin = Origin::start(data);
    let direct = ScriptedOrigin::start(raw_range_script(&test_data(1000)));
    let url = format!(
        "http://example.test:{}/a/../movie.mp4?token=SECRET",
        origin.port
    );
    let dial = format!("example.test={}", direct.addr());
    let want = "vod: http request failed: connection error";

    let cases: [(&str, Option<(&str, &str)>, SocksBehavior); 7] = [
        ("no acceptable methods", None, SocksBehavior::Method(0xff)),
        (
            "wrong reply version",
            None,
            SocksBehavior::Reply(vec![4, 0, 0, 1, 0, 0, 0, 0, 0, 0]),
        ),
        (
            "failure reply",
            None,
            SocksBehavior::Reply(vec![5, 5, 0, 1, 0, 0, 0, 0, 0, 0]),
        ),
        (
            "non-zero reserved field",
            None,
            SocksBehavior::Reply(vec![5, 0, 1, 1, 0, 0, 0, 0, 0, 0]),
        ),
        (
            "unknown address type",
            None,
            SocksBehavior::Reply(vec![5, 0, 0, 9]),
        ),
        (
            "truncated bound address",
            None,
            SocksBehavior::Reply(vec![5, 0, 0, 1, 0, 0]),
        ),
        (
            "rejected credentials",
            Some(("user", "wrong")),
            SocksBehavior::Normal,
        ),
    ];
    for (label, auth, behavior) in cases {
        let socks = SocksProxy::start_behavior(origin.loopback_connect(), auth, behavior);
        let proxy_url = match auth {
            Some(_) => socks.url_with_userinfo("user:right"),
            None => socks.url("socks5"),
        };
        let before = origin.raw_len();
        let rust = run_rust_child(
            std::slice::from_ref(&url),
            &[
                ("VOD_PROXY_CHILD_DIAL", dial.as_str()),
                ("HTTP_PROXY", proxy_url.as_str()),
            ],
        );
        assert_eq!(
            errors_of(&rust),
            vec![want.to_string()],
            "{label}: rust: {:?}",
            rust.lines
        );
        let client = Client::child(rust.peers.clone());
        assert_eq!(
            origin.raw_hits_since(before, &Client::in_process()).len()
                + origin.raw_hits(&client).len(),
            0,
            "{label}: the origin was reached"
        );
        assert_eq!(
            direct.hit_count(&client),
            0,
            "{label}: the failure fell back to a direct connection"
        );

        let go = run_go_httpfile(
            std::slice::from_ref(&url),
            &[
                ("VOD_GO_ERROR_TEXT", "1"),
                ("HTTP_PROXY", proxy_url.as_str()),
            ],
        );
        assert_eq!(
            errors_of(&go),
            errors_of(&rust),
            "{label}: Go: {:?}",
            go.lines
        );
        assert_eq!(
            origin.raw_hits_since(before, &Client::in_process()).len()
                + origin
                    .raw_hits_since_matching(before, &Markers::new().port(origin.port))
                    .len(),
            0,
            "{label}: Go reached the origin"
        );
    }
}

/// A stalled SOCKS negotiation ends at the request deadline (Go sets it as the
/// socket deadline) and a cancellation ends it as canceled; neither falls back
/// and neither waits for the dial timeout.
#[test]
fn raw_socks5_deadline_and_cancel_match_go() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(_) = go_httpfile_oracle_or_skip("raw_socks5_deadline_and_cancel_match_go") else {
        return;
    };
    let data = test_data(1000);
    let origin = Origin::start(data);
    let url = format!(
        "http://example.test:{}/a/../movie.mp4?token=SECRET",
        origin.port
    );
    let direct = ScriptedOrigin::start(raw_range_script(&test_data(1000)));
    let dial = format!("example.test={}", direct.addr());

    let socks = SocksProxy::start_behavior(origin.loopback_connect(), None, SocksBehavior::Stall);
    let proxy_url = socks.url("socks5");
    let rust = run_rust_child(
        std::slice::from_ref(&url),
        &[
            ("VOD_PROXY_CHILD_DIAL", dial.as_str()),
            ("VOD_PROXY_CHILD_TIMEOUT_MS", "300"),
            ("HTTP_PROXY", proxy_url.as_str()),
        ],
    );
    let go = run_go_httpfile(
        std::slice::from_ref(&url),
        &[
            ("VOD_GO_ERROR_TEXT", "1"),
            ("VOD_PROXY_CHILD_TIMEOUT_MS", "300"),
            ("HTTP_PROXY", proxy_url.as_str()),
        ],
    );
    assert_eq!(
        errors_of(&rust),
        vec!["vod: http request timed out: context deadline exceeded".to_string()],
        "rust: {:?}",
        rust.lines
    );
    assert_eq!(errors_of(&go), errors_of(&rust), "Go: {:?}", go.lines);
    assert_released_promptly(
        "the stalled negotiation",
        Duration::from_millis(300),
        &rust,
        0,
    );
    let client = Client::child(rust.peers.clone());
    assert_eq!(
        direct.hit_count(&client),
        0,
        "the deadline fell back to a direct dial"
    );
    assert_eq!(origin.raw_hit_count(&client), 0);

    let socks = SocksProxy::start_behavior(
        origin.loopback_connect(),
        None,
        SocksBehavior::StallBeforeGreeting,
    );
    let proxy_url = socks.url("socks5");
    let rust = run_rust_child(
        std::slice::from_ref(&url),
        &[
            ("VOD_PROXY_CHILD_DIAL", dial.as_str()),
            ("VOD_PROXY_CHILD_CANCEL_MS", "100"),
            ("HTTP_PROXY", proxy_url.as_str()),
        ],
    );
    let go = run_go_httpfile(
        std::slice::from_ref(&url),
        &[
            ("VOD_GO_ERROR_TEXT", "1"),
            ("VOD_PROXY_CHILD_CANCEL_MS", "100"),
            ("HTTP_PROXY", proxy_url.as_str()),
        ],
    );
    assert_eq!(
        errors_of(&rust),
        vec!["vod: http request canceled: context canceled".to_string()],
        "rust: {:?}",
        rust.lines
    );
    assert_eq!(errors_of(&go), errors_of(&rust), "Go: {:?}", go.lines);
    assert_released_promptly(
        "the canceled negotiation",
        Duration::from_millis(100),
        &rust,
        0,
    );
    assert_eq!(
        direct.hit_count(&Client::child(rust.peers.clone())),
        0,
        "the cancel fell back to a direct dial"
    );
}

/// A redirect that leaves a TLS proxy hop recomputes both the route and the
/// credential for the new hop: the first `CONNECT` carries the `HTTPS_PROXY`
/// credential, the second hop is forwarded through the plain `HTTP_PROXY` with
/// *its* credential, and neither credential reaches the origin.
#[test]
fn raw_https_proxy_redirect_recomputes_credentials() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(_) = go_httpfile_oracle_or_skip("raw_https_proxy_redirect_recomputes_credentials")
    else {
        return;
    };
    let ca = test_ca_env();
    let data = test_data(1000);
    let origin = Origin::start(data.clone());
    let plain = ForwardProxy::start(origin.loopback_connect());
    let redirect = format!("http://injected-http.test:{}/b/../movie.mp4", origin.port);
    let double = TlsProxy::start(
        origin.loopback_connect(),
        (tls_testdata::LEAF_PEM, tls_testdata::LEAF_KEY_PEM),
        (tls_testdata::MISMATCH_PEM, tls_testdata::MISMATCH_KEY_PEM),
        move |_| {
            format!("HTTP/1.1 302 Found\r\nLocation: {redirect}\r\nContent-Length: 0\r\n\r\n")
                .into_bytes()
        },
    );
    let observer = ScriptedOrigin::start(raw_range_script(&data));
    let url = "https://other.test:8443/a/../movie.mp4?token=SECRET".to_string();
    let dial = format!("injected-http.test={}", observer.addr());
    let https_proxy = double.url_with_auth("user", "https");
    let http_proxy = plain.url_with_auth("user", "http");

    let run = |proxy_url: &str, https_proxy: &str, http_proxy: &str| {
        run_rust_child(
            std::slice::from_ref(&url),
            &[
                ("VOD_PROXY_CHILD_DIAL", proxy_url),
                ("VOD_PROXY_CHILD_CA_FILE", ca.as_str()),
                ("HTTP_PROXY", http_proxy),
                ("HTTPS_PROXY", https_proxy),
            ],
        )
    };
    let rust = run(dial.as_str(), https_proxy.as_str(), http_proxy.as_str());
    assert_eq!(
        outcomes(&rust),
        vec![(0, true, 64)],
        "rust: {:?}",
        rust.lines
    );
    let client = Client::child(rust.peers.clone());
    let tls_hits = double.hits(&client);
    assert_eq!(tls_hits.len(), 1, "{tls_hits:?}");
    assert_eq!(tls_hits[0].method, "CONNECT");
    assert_eq!(tls_hits[0].authorization, "Basic dXNlcjpodHRwcw==");
    let plain_hits = plain.hits(&client);
    assert_eq!(plain_hits.len(), 1, "{plain_hits:?}");
    assert_eq!(plain_hits[0].method, "GET");
    assert_eq!(plain_hits[0].authorization, "Basic dXNlcjpodHRw");
    assert_eq!(
        observer.hit_count(&client),
        0,
        "the redirect target was dialled directly"
    );
    for line in &rust.lines {
        assert!(!line.contains("SECRET"), "child output leaks: {line}");
    }

    double.clear();
    plain.clear();
    let go = run_go_httpfile(
        &[url],
        &[
            ("VOD_GO_TLS_CA_FILE", ca.as_str()),
            ("HTTP_PROXY", http_proxy.as_str()),
            ("HTTPS_PROXY", https_proxy.as_str()),
        ],
    );
    assert_eq!(outcomes(&go), outcomes(&rust), "Go: {:?}", go.lines);
    let markers = Markers::new()
        .port(8443)
        .port(origin.port)
        .path("/a/../movie.mp4?token=SECRET")
        .path("/b/../movie.mp4");
    assert_eq!(
        double.hits_matching(|hit| markers.names(&hit.target)),
        tls_hits,
        "Go TLS proxy hop"
    );
    assert_eq!(
        plain.hits_matching(|hit| markers.names(&hit.target)),
        plain_hits,
        "Go plain proxy hop"
    );
}

/// The forward route compared with the Go implementation: the absolute-form
/// target, `Host` and `Proxy-Authorization` the proxy receives, and the
/// origin-form request the origin behind it receives. Every userinfo shape Go
/// accepts is covered, including the empty one that still authenticates.
#[test]
fn raw_forward_proxy_absolute_form_matches_go() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(_) = go_httpfile_oracle_or_skip("raw_forward_proxy_absolute_form_matches_go") else {
        return;
    };
    let data = test_data(1000);
    let origin = Origin::start(data);
    let proxy = ForwardProxy::start(origin.loopback_connect());
    let host = "injected-http.test";
    let url = format!("http://{host}:{}/a/../movie.mp4?token=SECRET", origin.port);
    let absolute = format!("http://{host}:{}/a/../movie.mp4?token=SECRET", origin.port);
    let cases = [
        // `http://@proxy`: present but empty userinfo.
        (proxy.url_with_empty_userinfo(), "Basic Og=="),
        (proxy.url_with_auth("", ""), "Basic Og=="),
        // No password at all: Go's `Password()` is "", so `user:`.
        (proxy.url_with_auth("user", ""), "Basic dXNlcjo="),
        (proxy.url_with_auth("user", "pass"), "Basic dXNlcjpwYXNz"),
    ];
    // The proxy forwards the *normalised* path (`..` resolved by its URL
    // parse), so the origin sees `/movie.mp4?token=SECRET`.
    let markers = Markers::new()
        .port(origin.port)
        .path("/movie.mp4?token=SECRET");
    for (proxy_url, want_auth) in cases {
        let env = [("HTTP_PROXY", proxy_url.as_str())];

        let before_origin = origin.raw_len();
        let rust = run_rust_child(std::slice::from_ref(&url), &env);
        assert_eq!(
            outcomes(&rust),
            vec![(0, true, 64)],
            "rust {proxy_url}: {:?}",
            rust.lines
        );
        let rust_client = Client::child(rust.peers.clone());
        let rust_proxy = proxy.hits(&rust_client);
        // The origin is reached by the proxy double, which dials from this
        // process.
        let rust_origin = origin.raw_hits_since(before_origin, &Client::in_process());
        assert_eq!(rust_proxy.len(), 1, "rust hop: {rust_proxy:?}");
        assert_eq!(rust_proxy[0].target, absolute, "rust absolute form");
        assert_eq!(rust_proxy[0].authorization, want_auth);
        assert_eq!(rust_origin.len(), 1, "{rust_origin:?}");

        let before = proxy.len();
        let before_origin = origin.raw_len();
        let go = run_go_httpfile(std::slice::from_ref(&url), &env);
        assert_eq!(
            outcomes(&go),
            outcomes(&rust),
            "Go {proxy_url}: {:?}",
            go.lines
        );
        let go_proxy = proxy.hits_since_matching(before, &markers);
        let go_origin = origin.raw_hits_since_matching(before_origin, &markers);
        assert_eq!(go_proxy.len(), 1, "Go hop: {go_proxy:?}");
        assert_eq!(
            (
                &rust_proxy[0].method,
                &rust_proxy[0].target,
                &rust_proxy[0].host,
                &rust_proxy[0].authorization
            ),
            (
                &go_proxy[0].method,
                &go_proxy[0].target,
                &go_proxy[0].host,
                &go_proxy[0].authorization
            ),
            "proxy hop for {proxy_url}"
        );
        for name in ["host", "user-agent", "range", "proxy-authorization"] {
            assert_eq!(
                rust_origin[0].header(name),
                go_origin[0].header(name),
                "{name} at the origin for {proxy_url}"
            );
        }
        assert_eq!(
            rust_origin[0].header("proxy-authorization"),
            b"",
            "the proxy credential reached the origin"
        );
        for line in rust.lines.iter().chain(go.lines.iter()) {
            assert!(!line.contains("SECRET"), "child output leaks: {line}");
            assert!(!line.contains("user:pass@"), "child output leaks: {line}");
        }
    }

    // Origin credentials travel as `Authorization` on the forwarded request,
    // separate from the proxy credential: the proxy strips its own header and
    // only the origin ever sees the URL userinfo's Basic auth.
    let url = format!(
        "http://user:pass@injected-http.test:{}/a/../movie.mp4?token=SECRET",
        origin.port
    );
    let proxy_url = proxy.url();
    let env = [("HTTP_PROXY", proxy_url.as_str())];
    let before = proxy.len();
    let before_origin = origin.raw_len();
    let rust = run_rust_child(std::slice::from_ref(&url), &env);
    assert_eq!(
        outcomes(&rust),
        vec![(0, true, 64)],
        "rust origin userinfo: {:?}",
        rust.lines
    );
    let rust_client = Client::child(rust.peers.clone());
    let rust_proxy = proxy.hits_since(before, &rust_client);
    let rust_origin = origin.raw_hits_since(before_origin, &Client::in_process());
    assert_eq!(rust_proxy.len(), 1, "{rust_proxy:?}");
    assert_eq!(
        rust_proxy[0].authorization, "",
        "the proxy URL has no userinfo, so the hop carries no proxy credential"
    );
    assert_eq!(rust_origin.len(), 1, "{rust_origin:?}");
    assert_eq!(
        rust_origin[0].header("authorization"),
        b"Basic dXNlcjpwYXNz",
        "the origin userinfo must survive the forward hop"
    );
    assert_eq!(rust_origin[0].header("proxy-authorization"), b"");
    let before = proxy.len();
    let before_origin = origin.raw_len();
    let go = run_go_httpfile(std::slice::from_ref(&url), &env);
    assert_eq!(outcomes(&go), outcomes(&rust), "Go: {:?}", go.lines);
    let go_proxy = proxy.hits_since_matching(before, &markers);
    let go_origin = origin.raw_hits_since_matching(before_origin, &markers);
    assert_eq!(
        (
            rust_proxy[0].target.clone(),
            rust_proxy[0].authorization.clone()
        ),
        (
            go_proxy[0].target.clone(),
            go_proxy[0].authorization.clone()
        )
    );
    assert_eq!(
        (
            rust_origin[0].header("authorization").to_vec(),
            rust_origin[0].header("proxy-authorization").to_vec()
        ),
        (
            go_origin[0].header("authorization").to_vec(),
            go_origin[0].header("proxy-authorization").to_vec()
        ),
        "origin credentials must match Go"
    );
    for line in rust.lines.iter().chain(go.lines.iter()) {
        assert!(!line.contains("SECRET"), "child output leaks: {line}");
        assert!(!line.contains("user:pass@"), "child output leaks: {line}");
    }
}

/// The `CONNECT` route compared with Go: the exact authority, `Host` and
/// `User-Agent` the proxy receives, Go's `Proxy-Authorization` for every
/// userinfo shape, and the origin-form request the origin receives inside the
/// tunnel with no proxy header. The certificate is verified against the origin
/// name on the far side of the tunnel, so a proxy can never substitute its own
/// identity.
#[test]
fn raw_connect_tunnel_matches_go() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(_) = go_httpfile_oracle_or_skip("raw_connect_tunnel_matches_go") else {
        return;
    };
    let data = test_data(1000);
    let ca = test_ca_env();
    let origin = TlsScriptedOrigin::start(
        tls_testdata::MISMATCH_PEM,
        tls_testdata::MISMATCH_KEY_PEM,
        raw_range_script(&data),
    );
    let proxy = ForwardProxy::start_tunnelling(origin.addr(), HashMap::new());
    let url = origin.url("other.test", "/a/../movie.mp4?token=SECRET");
    let authority = format!("other.test:{}", origin.port());
    let cases = [
        (proxy.url_with_empty_userinfo(), "Basic Og=="),
        (proxy.url_with_auth("", ""), "Basic Og=="),
        (proxy.url_with_auth("user", "pass"), "Basic dXNlcjpwYXNz"),
    ];
    for (proxy_url, want_auth) in cases {
        let env = [
            ("HTTPS_PROXY", proxy_url.as_str()),
            ("VOD_PROXY_CHILD_CA_FILE", ca.as_str()),
            ("VOD_GO_TLS_CA_FILE", ca.as_str()),
        ];

        let before = proxy.len();
        let before_origin = origin.len();
        let rust = run_rust_child(std::slice::from_ref(&url), &env);
        assert_eq!(
            outcomes(&rust),
            vec![(0, true, 64)],
            "rust {proxy_url}: {:?}",
            rust.lines
        );
        let rust_client = Client::child(rust.peers.clone());
        let rust_proxy = proxy.hits_since(before, &rust_client);
        let rust_origin = origin.hits_since(before_origin, &Client::in_process());
        assert_eq!(rust_proxy.len(), 1, "rust CONNECT: {rust_proxy:?}");
        assert_eq!(rust_proxy[0].method, "CONNECT");
        assert_eq!(rust_proxy[0].target, authority);
        assert_eq!(rust_proxy[0].host, authority);
        assert_eq!(rust_proxy[0].authorization, want_auth);
        assert_eq!(rust_origin.len(), 1, "{rust_origin:?}");
        assert_eq!(
            rust_origin[0].first_line,
            b"GET /a/../movie.mp4?token=SECRET HTTP/1.1"
        );
        assert_eq!(rust_origin[0].header("host"), authority.as_bytes());
        assert_eq!(
            rust_origin[0].header("proxy-authorization"),
            b"",
            "the proxy credential crossed the tunnel into TLS"
        );

        let before = proxy.len();
        let before_origin = origin.len();
        let go = run_go_httpfile(std::slice::from_ref(&url), &env);
        assert_eq!(
            outcomes(&go),
            outcomes(&rust),
            "Go {proxy_url}: {:?}",
            go.lines
        );
        let markers = Markers::new()
            .port(origin.port())
            .text("other.test")
            .path("/a/../movie.mp4?token=SECRET");
        let go_proxy = proxy.hits_since_matching(before, &markers);
        let go_origin = origin.hits_since_matching(before_origin, &markers);
        assert_eq!(go_proxy.len(), 1, "Go CONNECT: {go_proxy:?}");
        assert_eq!(
            (
                &rust_proxy[0].target,
                &rust_proxy[0].host,
                &rust_proxy[0].authorization
            ),
            (
                &go_proxy[0].target,
                &go_proxy[0].host,
                &go_proxy[0].authorization
            ),
            "CONNECT for {proxy_url}"
        );
        // The origin request inside the tunnel, byte for byte, including the
        // default User-Agent Go writes and the range this source sets.
        for name in ["host", "user-agent", "range", "proxy-authorization"] {
            assert_eq!(
                rust_origin[0].header(name),
                go_origin[0].header(name),
                "{name} inside the tunnel for {proxy_url}"
            );
        }
        assert_eq!(rust_origin[0].header("user-agent"), b"Go-http-client/1.1");
        for line in rust.lines.iter().chain(go.lines.iter()) {
            assert!(!line.contains("SECRET"), "child output leaks: {line}");
            assert!(!line.contains("user:pass@"), "child output leaks: {line}");
        }
    }

    // Origin credentials stay inside the tunnel: with no userinfo on the proxy
    // URL the CONNECT carries no credential at all, the proxy never sees the
    // origin's Basic auth, and the request inside TLS carries it exactly as
    // Go's `Client.send` adds it.
    let url = format!(
        "https://user:pass@other.test:{}/a/../movie.mp4?token=SECRET",
        origin.port()
    );
    let proxy_url = proxy.url();
    let env = [
        ("HTTPS_PROXY", proxy_url.as_str()),
        ("VOD_PROXY_CHILD_CA_FILE", ca.as_str()),
        ("VOD_GO_TLS_CA_FILE", ca.as_str()),
    ];
    let before_origin = origin.len();
    let rust = run_rust_child(std::slice::from_ref(&url), &env);
    assert_eq!(
        outcomes(&rust),
        vec![(0, true, 64)],
        "rust tunnel userinfo: {:?}",
        rust.lines
    );
    let rust_client = Client::child(rust.peers.clone());
    let rust_proxy = proxy.hits(&rust_client);
    let rust_origin = origin.hits_since(before_origin, &Client::in_process());
    assert_eq!(rust_proxy.len(), 1, "{rust_proxy:?}");
    assert_eq!(
        rust_proxy[0].authorization, "",
        "the origin credential must not appear on the CONNECT"
    );
    assert_eq!(rust_origin.len(), 1, "{rust_origin:?}");
    assert_eq!(
        rust_origin[0].header("authorization"),
        b"Basic dXNlcjpwYXNz",
        "the origin userinfo must arrive inside the tunnel"
    );
    assert_eq!(rust_origin[0].header("proxy-authorization"), b"");
    let before = proxy.len();
    let before_origin = origin.len();
    let go = run_go_httpfile(std::slice::from_ref(&url), &env);
    assert_eq!(outcomes(&go), outcomes(&rust), "Go: {:?}", go.lines);
    let markers = Markers::new()
        .port(origin.port())
        .text("other.test")
        .path("/a/../movie.mp4?token=SECRET");
    let go_proxy = proxy.hits_since_matching(before, &markers);
    let go_origin = origin.hits_since_matching(before_origin, &markers);
    assert_eq!(
        (&rust_proxy[0].target, &rust_proxy[0].authorization),
        (&go_proxy[0].target, &go_proxy[0].authorization)
    );
    assert_eq!(
        (
            rust_origin[0].header("authorization").to_vec(),
            rust_origin[0].header("proxy-authorization").to_vec()
        ),
        (
            go_origin[0].header("authorization").to_vec(),
            go_origin[0].header("proxy-authorization").to_vec()
        ),
        "tunnel credentials must match Go"
    );
    for line in rust.lines.iter().chain(go.lines.iter()) {
        assert!(!line.contains("SECRET"), "child output leaks: {line}");
        assert!(!line.contains("user:pass@"), "child output leaks: {line}");
    }
}

/// Refusals and malformed answers on the proxy hop are the same transport
/// failure class and text as Go's, and the origin is never reached.
///
/// For a plain `http` hop a `407` is an ordinary response, so both clients
/// report the status; for a `CONNECT` it is a transport failure. A `CONNECT`
/// answer with an unsupported `Transfer-Encoding` is a framing error (Go's
/// `ReadResponse` validates the body framing before the status), and an interim
/// `1xx` is the final answer to `CONNECT` because `http.ReadResponse` does not
/// skip one.
#[test]
fn raw_proxy_refusals_match_go() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(_) = go_httpfile_oracle_or_skip("raw_proxy_refusals_match_go") else {
        return;
    };
    let data = test_data(1000);
    let ca = test_ca_env();

    // A 407 to the absolute-form forward request.
    let origin = Origin::start(data.clone());
    let proxy = RejectingProxy::start(
        b"HTTP/1.1 407 Proxy Authentication Required\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
    );
    let url = format!(
        "http://injected-http.test:{}/a/../movie.mp4?token=SECRET",
        origin.port
    );
    let proxy_url = proxy.url_with_auth("user", "pass");
    let env = [
        ("HTTP_PROXY", proxy_url.as_str()),
        ("VOD_GO_ERROR_TEXT", "1"),
    ];
    let rust = run_rust_child(std::slice::from_ref(&url), &env);
    assert_eq!(outcomes(&rust), vec![(0, false, 0)], "{:?}", rust.lines);
    let client = Client::child(rust.peers.clone());
    assert_eq!(
        origin.hit_count(&client),
        0,
        "the origin was reached past the 407"
    );
    let hits = proxy.hits(&client);
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert_eq!(hits[0].method, "GET");
    assert_eq!(hits[0].authorization, "Basic dXNlcjpwYXNz");
    let go = run_go_httpfile(std::slice::from_ref(&url), &env);
    assert_eq!(outcomes(&go), outcomes(&rust), "Go: {:?}", go.lines);
    assert_eq!(error_texts(&rust), error_texts(&go), "407 forward response");
    assert_eq!(
        error_texts(&rust),
        vec![(0, "vod: remote returned status 407".to_string())]
    );

    // A 407 to CONNECT, a malformed CONNECT framing, and an interim answer.
    let origin = TlsScriptedOrigin::start(
        tls_testdata::MISMATCH_PEM,
        tls_testdata::MISMATCH_KEY_PEM,
        raw_range_script(&data),
    );
    let url = origin.url("other.test", "/a/../movie.mp4?token=SECRET");
    for (response, want_text) in [
        (
            &b"HTTP/1.1 407 Proxy Authentication Required\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"[..],
            "vod: http request failed",
        ),
        (
            &b"HTTP/1.1 200 Connection established\r\nTransfer-Encoding: gzip\r\n\r\n"[..],
            "vod: http request failed",
        ),
        (
            &b"HTTP/1.1 100 Continue\r\nContent-Length: 0\r\n\r\n"[..],
            "vod: http request failed",
        ),
    ] {
        let proxy = RejectingProxy::start(response);
        let proxy_url = proxy.url();
        let env = [
            ("HTTPS_PROXY", proxy_url.as_str()),
            ("VOD_PROXY_CHILD_CA_FILE", ca.as_str()),
            ("VOD_GO_TLS_CA_FILE", ca.as_str()),
            ("VOD_GO_ERROR_TEXT", "1"),
        ];
        let rust = run_rust_child(std::slice::from_ref(&url), &env);
        assert_eq!(
            outcomes(&rust),
            vec![(0, false, 0)],
            "rust {}: {:?}",
            String::from_utf8_lossy(response),
            rust.lines
        );
        let client = Client::child(rust.peers.clone());
        let hits = proxy.hits(&client);
        assert_eq!(hits.len(), 1, "one CONNECT: {hits:?}");
        assert_eq!(hits[0].method, "CONNECT");
        assert_eq!(hits[0].target, format!("other.test:{}", origin.port()));
        assert_eq!(
            error_texts(&rust),
            vec![(0, want_text.to_string())],
            "rust text for {}",
            String::from_utf8_lossy(response)
        );

        let go = run_go_httpfile(std::slice::from_ref(&url), &env);
        assert_eq!(outcomes(&go), outcomes(&rust), "Go: {:?}", go.lines);
        assert_eq!(
            error_texts(&go),
            error_texts(&rust),
            "Go text for {}",
            String::from_utf8_lossy(response)
        );
    }
    assert_eq!(
        origin.hit_count(&Client::child(rust.peers.clone())),
        0,
        "a request head was written after a refused CONNECT"
    );
}

/// The origin's certificate is what the tunnel verifies: an untrusted chain
/// fails before a request head, exactly as Go fails, and the proxy's own
/// connection is not authenticated in its place.
#[test]
fn raw_connect_certificate_failure_matches_go() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(_) = go_httpfile_oracle_or_skip("raw_connect_certificate_failure_matches_go") else {
        return;
    };
    let data = test_data(1000);
    let ca = test_ca_env();
    let origin = TlsScriptedOrigin::start(
        tls_testdata::UNTRUSTED_PEM,
        tls_testdata::UNTRUSTED_KEY_PEM,
        raw_range_script(&data),
    );
    let proxy = ForwardProxy::start_tunnelling(origin.addr(), HashMap::new());
    let url = origin.url("other.test", "/a/../movie.mp4?token=SECRET");
    let proxy_url = proxy.url();
    let env = [
        ("HTTPS_PROXY", proxy_url.as_str()),
        ("VOD_PROXY_CHILD_CA_FILE", ca.as_str()),
        ("VOD_GO_TLS_CA_FILE", ca.as_str()),
        ("VOD_GO_ERROR_TEXT", "1"),
    ];
    let rust = run_rust_child(std::slice::from_ref(&url), &env);
    assert_eq!(outcomes(&rust), vec![(0, false, 0)], "{:?}", rust.lines);
    // The origin is reached through the tunnel, so its peer is the proxy's own
    // upstream socket: that is the set the handshake has to come from.
    let upstreams = proxy.upstream_peers();
    let tunnelled = Client::child(upstreams.clone());
    assert_eq!(
        origin.handshakes_for(&tunnelled),
        1,
        "the tunnel reached the origin; upstreams: {upstreams:?}, accepts: {:?}",
        origin.accepts()
    );
    assert_eq!(
        origin.hit_count(&tunnelled),
        0,
        "a request head passed a bad chain"
    );
    for line in &rust.lines {
        assert!(!line.contains("SECRET"), "child output leaks: {line}");
    }
    let go = run_go_httpfile(std::slice::from_ref(&url), &env);
    assert_eq!(outcomes(&go), outcomes(&rust), "Go: {:?}", go.lines);
    assert_eq!(
        error_texts(&go),
        error_texts(&rust),
        "a certificate failure is the plain transport failure"
    );
    assert_eq!(
        error_texts(&rust),
        vec![(0, "vod: http request failed".to_string())]
    );
    assert_eq!(
        origin
            .hits_since_matching(
                0,
                &Markers::new()
                    .text("other.test")
                    .path("/a/../movie.mp4?token=SECRET")
            )
            .len(),
        0,
        "Go wrote a request head"
    );

    // Without the test root the production path is the platform verifier, the
    // same one the direct route uses: an origin chain the host does not trust
    // must fail there as well, so a proxy can never let a tunnel bypass trust.
    let rust_env = [("HTTPS_PROXY", proxy_url.as_str())];
    let rust = run_rust_child(std::slice::from_ref(&url), &rust_env);
    assert_eq!(
        outcomes(&rust),
        vec![(0, false, 0)],
        "production: {:?}",
        rust.lines
    );
    assert_eq!(
        error_texts(&rust),
        vec![(0, "vod: http request failed".to_string())]
    );
    let go_env = [
        ("HTTPS_PROXY", proxy_url.as_str()),
        ("VOD_GO_ERROR_TEXT", "1"),
    ];
    let go = run_go_httpfile(std::slice::from_ref(&url), &go_env);
    assert_eq!(
        outcomes(&go),
        outcomes(&rust),
        "Go production: {:?}",
        go.lines
    );
    assert_eq!(error_texts(&go), error_texts(&rust));
    assert_eq!(
        origin
            .hits_since_matching(
                0,
                &Markers::new()
                    .text("other.test")
                    .path("/a/../movie.mp4?token=SECRET")
            )
            .len(),
        0,
        "a request head passed the platform trust"
    );
}

/// Every redirect hop is routed again from the new URL, so the proxy and its
/// credential follow the scheme: the `http` hop uses `HTTP_PROXY`, the `https`
/// hop `HTTPS_PROXY`, and neither origin sees a proxy header. Both directions
/// are covered, with Go's `Referer` rule (none on https->http).
#[test]
fn raw_redirect_hops_reroute_and_recompute_proxy_auth() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(_) = go_redirect_oracle_or_skip("raw_redirect_hops_reroute_and_recompute_proxy_auth")
    else {
        return;
    };
    let data = test_data(1000);
    let ca = test_ca_env();

    // http -> https, both hops unrepresentable.
    let tls = TlsScriptedOrigin::start(
        tls_testdata::MISMATCH_PEM,
        tls_testdata::MISMATCH_KEY_PEM,
        raw_range_script(&data),
    );
    let location = format!("https://other.test:{}/a/%2e%2e/final.mp4", tls.port());
    let plain = Origin::start_redirecting_with(data.clone(), |_| {
        let mut redirects = HashMap::new();
        // The test proxy parses the absolute form, so it forwards the
        // normalized path; the redirect is keyed by what it forwards.
        redirects.insert(
            "/start.mp4?token=SECRET".to_string(),
            (302, location.clone()),
        );
        redirects
    });
    let http_proxy = ForwardProxy::start(plain.loopback_connect());
    let https_proxy = ForwardProxy::start_tunnelling(tls.addr(), HashMap::new());
    let http_proxy_url = http_proxy.url_with_auth("httpuser", "httppass");
    let https_proxy_url = https_proxy.url_with_auth("tlsuser", "tlspass");
    let url = format!("http://a.test:{}/a/../start.mp4?token=SECRET", plain.port);
    let env = [
        ("HTTP_PROXY", http_proxy_url.as_str()),
        ("HTTPS_PROXY", https_proxy_url.as_str()),
        ("VOD_PROXY_CHILD_CA_FILE", ca.as_str()),
    ];

    let before_plain = plain.raw_len();
    let before_tls = tls.len();
    let rust = run_rust_child(std::slice::from_ref(&url), &env);
    assert_eq!(
        outcomes(&rust),
        vec![(0, true, 64)],
        "rust: {:?}",
        rust.lines
    );
    let client = Client::child(rust.peers.clone());
    let rust_plain = plain.raw_hits_since(before_plain, &Client::in_process());
    let rust_tls = tls.hits_since(before_tls, &Client::in_process());
    let rust_http_proxy = http_proxy.hits(&client);
    let rust_https_proxy = https_proxy.hits(&client);
    assert_eq!(rust_http_proxy.len(), 1, "{rust_http_proxy:?}");
    assert_eq!(rust_http_proxy[0].method, "GET");
    assert_eq!(
        rust_http_proxy[0].authorization,
        "Basic aHR0cHVzZXI6aHR0cHBhc3M="
    );
    assert_eq!(rust_https_proxy.len(), 1, "{rust_https_proxy:?}");
    assert_eq!(rust_https_proxy[0].method, "CONNECT");
    assert_eq!(
        rust_https_proxy[0].authorization,
        "Basic dGxzdXNlcjp0bHNwYXNz"
    );
    assert_eq!(rust_plain.len(), 1, "{rust_plain:?}");
    assert_eq!(rust_plain[0].header("proxy-authorization"), b"");
    assert_eq!(rust_tls.len(), 1, "{rust_tls:?}");
    assert_eq!(rust_tls[0].first_line, b"GET /a/%2e%2e/final.mp4 HTTP/1.1");
    assert_eq!(rust_tls[0].header("proxy-authorization"), b"");
    assert_eq!(rust_tls[0].header("range"), b"bytes=0-63");

    let before_plain = plain.raw_len();
    let before_tls = tls.len();
    let before_http_proxy = http_proxy.len();
    let before_https_proxy = https_proxy.len();
    let markers = Markers::new()
        .port(plain.port)
        .port(tls.port())
        .path("/start.mp4?token=SECRET")
        .path("/a/../start.mp4?token=SECRET")
        .path("/a/%2e%2e/final.mp4");
    let go = run_go_redirect(&url, &env);
    assert_eq!(outcomes(&go), outcomes(&rust), "Go: {:?}", go.lines);
    let go_plain = plain.raw_hits_since_matching(before_plain, &markers);
    let go_tls = tls.hits_since_matching(before_tls, &markers);
    let go_http_proxy = http_proxy.hits_since_matching(before_http_proxy, &markers);
    let go_https_proxy = https_proxy.hits_since_matching(before_https_proxy, &markers);
    assert_eq!(go_http_proxy.len(), 1, "{go_http_proxy:?}");
    assert_eq!(go_https_proxy.len(), 1, "{go_https_proxy:?}");
    for (name, rust_value, go_value) in [
        (
            "http proxy hop",
            format!(
                "{} {} [{}]",
                rust_http_proxy[0].method,
                rust_http_proxy[0].target,
                rust_http_proxy[0].authorization
            ),
            format!(
                "{} {} [{}]",
                go_http_proxy[0].method, go_http_proxy[0].target, go_http_proxy[0].authorization
            ),
        ),
        (
            "https proxy hop",
            format!(
                "{} {} [{}]",
                rust_https_proxy[0].method,
                rust_https_proxy[0].target,
                rust_https_proxy[0].authorization
            ),
            format!(
                "{} {} [{}]",
                go_https_proxy[0].method, go_https_proxy[0].target, go_https_proxy[0].authorization
            ),
        ),
        (
            "plain request",
            String::from_utf8_lossy(&rust_plain[0].first_line).into_owned(),
            String::from_utf8_lossy(&go_plain[0].first_line).into_owned(),
        ),
        (
            "plain referer",
            String::from_utf8_lossy(rust_plain[0].header("referer")).into_owned(),
            String::from_utf8_lossy(go_plain[0].header("referer")).into_owned(),
        ),
        (
            "tunnel request",
            String::from_utf8_lossy(&rust_tls[0].first_line).into_owned(),
            String::from_utf8_lossy(&go_tls[0].first_line).into_owned(),
        ),
        (
            "tunnel referer",
            String::from_utf8_lossy(rust_tls[0].header("referer")).into_owned(),
            String::from_utf8_lossy(go_tls[0].header("referer")).into_owned(),
        ),
    ] {
        assert_eq!(rust_value, go_value, "{name} differs from Go");
    }
    assert_eq!(go_plain[0].header("proxy-authorization"), b"");
    assert_eq!(go_tls[0].header("proxy-authorization"), b"");
    for line in rust.lines.iter().chain(go.lines.iter()) {
        assert!(!line.contains("SECRET"), "child output leaks: {line}");
    }

    // https -> http: the first hop tunnels with the https proxy's credential,
    // the second is forwarded with the http proxy's, and no Referer is sent on
    // the downgrade.
    let plain = Origin::start(data.clone());
    let location = format!("http://b.test:{}/b/../final.mp4", plain.port);
    let redirect_head = format!(
        "HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    );
    let tls = TlsScriptedOrigin::start(
        tls_testdata::MISMATCH_PEM,
        tls_testdata::MISMATCH_KEY_PEM,
        move |_| vec![Step::Write(redirect_head.clone().into_bytes()), Step::Close],
    );
    let http_proxy = ForwardProxy::start(plain.loopback_connect());
    let https_proxy = ForwardProxy::start_tunnelling(tls.addr(), HashMap::new());
    let http_proxy_url = http_proxy.url_with_auth("httpuser", "httppass");
    let https_proxy_url = https_proxy.url_with_auth("tlsuser", "tlspass");
    let url = tls.url("other.test", "/a/../start.mp4?token=SECRET");
    let env = [
        ("HTTP_PROXY", http_proxy_url.as_str()),
        ("HTTPS_PROXY", https_proxy_url.as_str()),
        ("VOD_PROXY_CHILD_CA_FILE", ca.as_str()),
    ];

    let before_plain = plain.len();
    let rust = run_rust_child(std::slice::from_ref(&url), &env);
    assert_eq!(
        outcomes(&rust),
        vec![(0, true, 64)],
        "rust downgrade: {:?}",
        rust.lines
    );
    let client = Client::child(rust.peers.clone());
    let rust_plain = plain.hits_since(before_plain, &Client::in_process());
    assert_eq!(rust_plain.len(), 1, "{rust_plain:?}");
    assert_eq!(
        rust_plain[0].referer, "",
        "Go sends no Referer on an https->http hop"
    );
    assert_eq!(rust_plain[0].proxy_authorization, "");
    let rust_http_proxy = http_proxy.hits(&client);
    assert_eq!(rust_http_proxy.len(), 1, "{rust_http_proxy:?}");
    assert_eq!(
        rust_http_proxy[0].authorization,
        "Basic aHR0cHVzZXI6aHR0cHBhc3M="
    );
    assert_eq!(
        https_proxy.hits(&client).len(),
        1,
        "one CONNECT from the Rust client; peers {:?} log {:?}",
        rust.peers,
        https_proxy.all_hits()
    );
    assert_eq!(
        https_proxy.hits(&client)[0].authorization,
        "Basic dGxzdXNlcjp0bHNwYXNz"
    );

    let before_plain = plain.len();
    let before_http_proxy = http_proxy.len();
    let markers = Markers::new()
        .port(plain.port)
        .port(tls.port())
        .path("/a/../start.mp4?token=SECRET")
        .path("/b/../final.mp4")
        .path("/final.mp4");
    let go = run_go_redirect(&url, &env);
    assert_eq!(
        outcomes(&go),
        outcomes(&rust),
        "Go downgrade: {:?}",
        go.lines
    );
    let go_plain = plain.hits_since_matching(before_plain, &markers);
    assert_eq!(go_plain.len(), 1, "{go_plain:?}");
    assert_eq!(
        (rust_plain[0].target.clone(), rust_plain[0].referer.clone()),
        (go_plain[0].target.clone(), go_plain[0].referer.clone()),
        "the forwarded hop must match Go"
    );
    let go_http_proxy = http_proxy.hits_since_matching(before_http_proxy, &markers);
    assert_eq!(go_http_proxy.len(), 1, "{go_http_proxy:?}");
    assert_eq!(
        (
            &rust_http_proxy[0].target,
            &rust_http_proxy[0].authorization
        ),
        (&go_http_proxy[0].target, &go_http_proxy[0].authorization)
    );
}

/// `Client.Timeout` and a caller cancellation cover the `CONNECT` exchange,
/// as Go's one-minute `testHookProxyConnectTimeout` bound is itself capped by
/// the request context. A proxy that accepts and never answers must therefore
/// end in Go's timeout or cancellation class on both sides, with no origin
/// connection.
#[test]
fn raw_proxy_timeout_and_cancel_match_go() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(_) = go_httpfile_oracle_or_skip("raw_proxy_timeout_and_cancel_match_go") else {
        return;
    };
    let data = test_data(1000);

    for (timeout, cancel) in [(Some(150u64), None), (None, Some(80u64))] {
        let origin = TlsScriptedOrigin::start(
            tls_testdata::MISMATCH_PEM,
            tls_testdata::MISMATCH_KEY_PEM,
            raw_range_script(&data),
        );
        let proxy = RejectingProxy::start_stalling();
        let url = origin.url("other.test", "/a/../movie.mp4?token=SECRET");
        let proxy_url = proxy.url();
        let timeout_text;
        let cancel_text;
        let mut env: Vec<(&str, &str)> = vec![
            ("HTTPS_PROXY", proxy_url.as_str()),
            ("VOD_PROXY_CHILD_KINDS", "1"),
        ];
        if let Some(ms) = timeout {
            timeout_text = ms.to_string();
            env.push(("VOD_PROXY_CHILD_TIMEOUT_MS", timeout_text.as_str()));
        }
        if let Some(ms) = cancel {
            cancel_text = ms.to_string();
            env.push(("VOD_PROXY_CHILD_CANCEL_MS", cancel_text.as_str()));
        }

        let configured = Duration::from_millis(timeout.or(cancel).expect("one bound"));
        let rust = run_rust_child(std::slice::from_ref(&url), &env);
        assert_eq!(outcomes(&rust), vec![(0, false, 0)], "{:?}", rust.lines);
        assert_released_promptly("the CONNECT exchange", configured, &rust, 0);
        let client = Client::child(rust.peers.clone());
        assert_eq!(proxy.hit_count(&client), 1, "the CONNECT was written");
        assert_eq!(
            origin.handshakes_for(&client),
            0,
            "the tunnel reached the origin; accepts: {:?}",
            origin.accepts()
        );

        let go = run_go_httpfile(std::slice::from_ref(&url), &env);
        assert_eq!(outcomes(&go), outcomes(&rust), "Go: {:?}", go.lines);
        assert_eq!(error_kinds(&go), error_kinds(&rust), "class");
        let want = if timeout.is_some() {
            "deadline"
        } else {
            "canceled"
        };
        assert_eq!(
            error_kinds(&rust),
            vec![(0, want.to_string())],
            "rust class: {:?}",
            rust.lines
        );
    }
}

/// Response framing through a forward proxy is the same reader as the direct
/// route: the proxy only relays bytes, so the same malformed and valid frames
/// must agree with Go.
#[test]
fn raw_forward_proxy_framing_matches_go() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(_) = go_redirect_oracle_or_skip("raw_forward_proxy_framing_matches_go") else {
        return;
    };
    let data = test_data(64);
    let cases: Vec<(&str, Vec<u8>, bool)> = vec![
        ("chunked", chunked_206(&data, b""), true),
        ("chunked_trailer", chunked_206(&data, b"X-Sum: 1\r\n"), true),
        (
            "chunked_truncated",
            wire_response(
                "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-63/1000\r\nTransfer-Encoding: chunked\r\n\r\n",
                &{
                    let mut cut = b"a\r\n".to_vec();
                    cut.extend_from_slice(&data[..10]);
                    cut.extend_from_slice(b"\r\n");
                    cut
                },
            ),
            false,
        ),
        (
            "unsupported_transfer_encoding",
            wire_response(
                "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-63/1000\r\nTransfer-Encoding: gzip\r\n\r\n",
                &data,
            ),
            false,
        ),
        (
            "informational_then_206",
            {
                let mut out = b"HTTP/1.1 100 Continue\r\n\r\n".to_vec();
                out.extend_from_slice(&wire_response(
                    "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-63/1000\r\nContent-Length: 64\r\nConnection: close\r\n\r\n",
                    &data,
                ));
                out
            },
            true,
        ),
        (
            "eof_delimited",
            wire_response(
                "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-63/1000\r\nConnection: close\r\n\r\n",
                &data,
            ),
            true,
        ),
    ];
    for (name, response, want_ok) in cases {
        let origin =
            ScriptedOrigin::start(move |_| vec![Step::Write(response.clone()), Step::Close]);
        let proxy = ForwardProxy::start(origin.addr());
        let url = format!("http://framing.test:{}/a/../movie.mp4", origin.port());
        let proxy_url = proxy.url();
        let env = [("HTTP_PROXY", proxy_url.as_str())];
        let rust = run_rust_child(std::slice::from_ref(&url), &env);
        assert_eq!(
            outcomes(&rust)[0].1,
            want_ok,
            "{name}: rust: {:?}",
            rust.lines
        );
        let client = Client::child(rust.peers.clone());
        assert_eq!(
            proxy.hit_count(&client),
            1,
            "{name}: one request from the Rust client"
        );
        let at = proxy.len();
        let markers = Markers::new().port(origin.port()).path("/a/../movie.mp4");
        let go = run_go_redirect(&url, &env);
        assert_eq!(outcomes(&go)[0].1, want_ok, "{name}: go: {:?}", go.lines);
        assert_eq!(outcomes(&rust)[0], outcomes(&go)[0], "{name}");
        assert_eq!(
            proxy.hits_since_matching(at, &markers).len(),
            1,
            "{name}: one request from the Go client"
        );
    }
}

/// Go's `Request.write` emits the transport's `Proxy-Authorization` after the
/// sorted request headers, not inside them: `transportRequest.extraHeaders`
/// (which also carries `Accept-Encoding`/`Connection` when the transport adds
/// them) is written after `Header.writeSubset`. The refetch here carries both
/// `If-Match` and `Range`, so the two rules are visible together — the request
/// headers sorted, then the proxy credential. The exact head bytes are
/// compared with the shipped Go implementation, not only the decoded fields,
/// because the whole point is their order on the wire.
#[test]
fn raw_forward_proxy_header_bytes_match_go() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(_) = go_httpfile_oracle_or_skip("raw_forward_proxy_header_bytes_match_go") else {
        return;
    };
    let data = test_data(64);
    let url = "http://injected-http.test:8080/a/../movie.mp4?token=SECRET".to_string();

    let rust_origin = ScriptedOrigin::start(two_window_script(data.clone()));
    let rust_proxy = format!("http://user:pass@127.0.0.1:{}", rust_origin.port());
    let rust = run_rust_child(
        std::slice::from_ref(&url),
        &[("HTTP_PROXY", rust_proxy.as_str())],
    );
    assert_eq!(
        outcomes(&rust),
        vec![(0, true, 64)],
        "rust: {:?}",
        rust.lines
    );
    let client = Client::child(rust.peers.clone());
    let rust_heads = rust_origin.raw_heads(&client);
    assert_eq!(
        rust_heads.len(),
        2,
        "open plus one refetch, got {rust_heads:?}"
    );

    let go_origin = ScriptedOrigin::start(two_window_script(data));
    let go_proxy = format!("http://user:pass@127.0.0.1:{}", go_origin.port());
    let go = run_go_httpfile(
        std::slice::from_ref(&url),
        &[("HTTP_PROXY", go_proxy.as_str())],
    );
    assert_eq!(outcomes(&go), outcomes(&rust), "Go: {:?}", go.lines);
    let markers = Markers::new()
        .port(go_origin.port())
        .path("/a/../movie.mp4?token=SECRET");
    let go_heads = go_origin
        .entries_matching(&markers)
        .into_iter()
        .map(|entry| entry.head)
        .collect::<Vec<_>>();
    assert_eq!(go_heads.len(), 2, "Go open plus one refetch: {go_heads:?}");

    assert_eq!(rust_heads[0], go_heads[0], "open request head");
    assert_eq!(rust_heads[1], go_heads[1], "refetch request head");

    // Pin the order itself, so a Go behaviour change (or a port that merges
    // the credential into the sorted set) fails even if both sides moved.
    let refetch = String::from_utf8(rust_heads[1].clone()).expect("an ASCII head");
    let if_match = refetch.find("\r\nIf-Match: \"v1\"\r\n").expect("If-Match");
    let range = refetch.find("\r\nRange: bytes=0-63\r\n").expect("Range");
    let credential = refetch
        .find("\r\nProxy-Authorization: Basic dXNlcjpwYXNz\r\n")
        .expect("Proxy-Authorization");
    assert!(
        if_match < range && range < credential,
        "sorted headers must precede the transport credential: {refetch:?}"
    );
    assert_eq!(
        refetch.matches("\r\nProxy-Authorization:").count(),
        1,
        "{refetch:?}"
    );
    for line in rust.lines.iter().chain(go.lines.iter()) {
        assert!(!line.contains("SECRET"), "child output leaks: {line}");
        assert!(!line.contains("user:pass@"), "child output leaks: {line}");
    }
}

/// The CA file both children load: one file per test process, so Go and Rust
/// verify against identical bytes.
fn test_ca_file() -> PathBuf {
    static CELL: OnceLock<(tempfile::TempDir, PathBuf)> = OnceLock::new();
    let (_, path) = CELL.get_or_init(|| {
        let dir = tempfile::tempdir().expect("CA temp dir");
        let path = dir.path().join("ca.pem");
        std::fs::write(&path, tls_testdata::CA_PEM).expect("write test CA");
        (dir, path)
    });
    path.clone()
}

fn test_ca_env() -> String {
    test_ca_file().to_str().expect("CA path").to_string()
}

/// The CA of the 397-day platform-policy-valid chain, for the production-path
/// `SSL_CERT_FILE` test. A separate file per process, as `test_ca_file` is.
fn platform_ca_file() -> PathBuf {
    static CELL: OnceLock<(tempfile::TempDir, PathBuf)> = OnceLock::new();
    let (_, path) = CELL.get_or_init(|| {
        let dir = tempfile::tempdir().expect("platform CA temp dir");
        let path = dir.path().join("platform-ca.pem");
        std::fs::write(&path, tls_testdata::PLATFORM_CA_PEM).expect("write platform test CA");
        (dir, path)
    });
    path.clone()
}

fn platform_ca_env() -> String {
    platform_ca_file()
        .to_str()
        .expect("platform CA path")
        .to_string()
}

/// A CA that did *not* sign the leaf these tests serve: injecting it as the
/// client's only root makes certificate verification fail deterministically, on
/// any platform, for both implementations.
fn other_ca_file() -> PathBuf {
    static CELL: OnceLock<(tempfile::TempDir, PathBuf)> = OnceLock::new();
    let (_, path) = CELL.get_or_init(|| {
        let dir = tempfile::tempdir().expect("other CA temp dir");
        let path = dir.path().join("other-ca.pem");
        std::fs::write(&path, tls_testdata::OTHER_CA_PEM).expect("write other test CA");
        (dir, path)
    });
    path.clone()
}

fn other_ca_env() -> String {
    other_ca_file().to_str().expect("other CA path").to_string()
}

/// Two TLS origins on one port number, one per loopback family: what a name
/// that resolves to `[::1]` and `127.0.0.1` reaches.
///
/// The port comes from the IPv6 listener and the IPv4 one takes the same number,
/// which macOS permits because the addresses differ. A number the IPv4 side
/// cannot have is retried with a fresh one.
fn dual_stack_tls_origins(
    cert_pem: &str,
    key_pem: &str,
    script: Arc<dyn Fn(&RawHit) -> Vec<Step> + Send + Sync>,
) -> (TlsScriptedOrigin, TlsScriptedOrigin) {
    for _ in 0..64 {
        let Ok(v6) = TcpListener::bind("[::1]:0") else {
            continue;
        };
        let port = v6.local_addr().unwrap().port();
        let Ok(v4) = TcpListener::bind(("127.0.0.1", port)) else {
            continue;
        };
        let config = tls_server_config(cert_pem, key_pem);
        return (
            TlsScriptedOrigin::from_listener(v6, Some(config.clone()), Some(script.clone())),
            TlsScriptedOrigin::from_listener(v4, Some(config), Some(script)),
        );
    }
    panic!("no port number bindable on both loopback families");
}

/// A direct `https` hop the URL crate cannot represent is terminated by the
/// raw transport with rustls and the controlled CA: certificate and hostname
/// verification succeed, the certificate is not accepted by accident, and the
/// request line and Host bytes equal Go's for literal/`%2e` dot segments and a
/// raw query byte. Go's own `httpfile` runs through the same origin.
#[test]
fn raw_direct_https_trusted_cert_matches_go() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(_) = go_httpfile_oracle_or_skip("raw_direct_https_trusted_cert_matches_go") else {
        return;
    };
    let ca = test_ca_env();
    let origin = TlsScriptedOrigin::start(
        tls_testdata::LEAF_PEM,
        tls_testdata::LEAF_KEY_PEM,
        raw_range_script(&test_data(1000)),
    );
    let rust_env = [
        ("VOD_PROXY_CHILD_CA_FILE", ca.as_str()),
        ("VOD_PROXY_CHILD_KINDS", "1"),
    ];
    let go_env = [("VOD_GO_TLS_CA_FILE", ca.as_str())];

    for (host, target) in [
        ("localhost", "/a/../movie.mp4?token=SECRET"),
        ("localhost", "/a/%2e%2e/b.mp4"),
        ("localhost", "/p?a b"),
        // An IP literal is verified against the certificate's IP SANs and sends
        // no SNI, exactly as Go's crypto/tls does.
        ("127.0.0.1", "/a/../movie.mp4"),
    ] {
        let url = origin.url(host, target);
        let rust_at = origin.len();
        let rust = run_rust_child(std::slice::from_ref(&url), &rust_env);
        assert_eq!(
            outcomes(&rust),
            vec![(0, true, 64)],
            "rust {url}: {:?}",
            rust.lines
        );
        let client = Client::child(rust.peers.clone());
        let rust_hits = origin.hits_since(rust_at, &client);
        assert_eq!(rust_hits.len(), 1, "rust hits for {url}: {rust_hits:?}");
        assert_eq!(
            rust_hits[0].first_line,
            format!("GET {target} HTTP/1.1").as_bytes(),
            "request line bytes for {url}"
        );
        assert_eq!(
            rust_hits[0].text("host"),
            format!("{host}:{}", origin.port()),
            "Host bytes for {url}"
        );
        assert_eq!(rust_hits[0].header("range"), b"bytes=0-63");
        assert_eq!(
            rust_hits[0].header("proxy-authorization"),
            b"",
            "the origin must never receive a proxy credential"
        );
        for line in &rust.lines {
            assert!(
                !line.contains("SECRET"),
                "child output leaks the bearer URL: {line}"
            );
        }

        let before = origin.len();
        let go = run_go_httpfile(std::slice::from_ref(&url), &go_env);
        assert_eq!(
            outcomes(&go),
            outcomes(&rust),
            "Go outcome for {url}: {:?}",
            go.lines
        );
        let markers = Markers::new().port(origin.port()).path(target);
        let go_hits = origin.hits_since_matching(before, &markers);
        assert_eq!(go_hits.len(), 1, "Go hits for {url}: {go_hits:?}");
        assert_eq!(
            rust_hits[0].first_line, go_hits[0].first_line,
            "request line bytes for {url}"
        );
        assert_eq!(
            rust_hits[0].header("host"),
            go_hits[0].header("host"),
            "Host bytes for {url}"
        );
        assert_eq!(
            rust_hits[0].header("user-agent"),
            go_hits[0].header("user-agent")
        );
        assert_eq!(rust_hits[0].header("range"), go_hits[0].header("range"));
    }

    // URL userinfo becomes an Authorization header on the TLS request, exactly
    // as Go's `Client.send` does, and never appears in the request target.
    let url = format!(
        "https://user:pass@localhost:{}/a/../auth.mp4",
        origin.port()
    );
    let rust_at = origin.len();
    let rust = run_rust_child(std::slice::from_ref(&url), &rust_env);
    assert_eq!(outcomes(&rust), vec![(0, true, 64)], "{:?}", rust.lines);
    let client = Client::child(rust.peers.clone());
    let rust_hits = origin.hits_since(rust_at, &client);
    assert_eq!(rust_hits.len(), 1, "{rust_hits:?}");
    assert_eq!(rust_hits[0].first_line, b"GET /a/../auth.mp4 HTTP/1.1");
    assert_eq!(rust_hits[0].header("authorization"), b"Basic dXNlcjpwYXNz");

    let before = origin.len();
    let go = run_go_httpfile(std::slice::from_ref(&url), &go_env);
    assert_eq!(outcomes(&go), outcomes(&rust), "Go: {:?}", go.lines);
    let markers = Markers::new().port(origin.port()).path("/a/../auth.mp4");
    let go_hits = origin.hits_since_matching(before, &markers);
    assert_eq!(go_hits.len(), 1, "{go_hits:?}");
    assert_eq!(
        rust_hits[0].header("authorization"),
        go_hits[0].header("authorization")
    );
    assert_eq!(rust_hits[0].first_line, go_hits[0].first_line);
}

/// A certificate the client does not trust (a valid leaf under another CA) is
/// rejected by both clients before a request head is written.
#[test]
fn raw_direct_https_untrusted_cert_matches_go() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(_) = go_httpfile_oracle_or_skip("raw_direct_https_untrusted_cert_matches_go") else {
        return;
    };
    let ca = test_ca_env();
    let origin = TlsScriptedOrigin::start(
        tls_testdata::UNTRUSTED_PEM,
        tls_testdata::UNTRUSTED_KEY_PEM,
        raw_range_script(&test_data(1000)),
    );
    let url = origin.url("localhost", "/a/../movie.mp4?token=SECRET");
    // No KINDS: the child prints the error text so it can be compared exactly.
    let rust = run_rust_child(
        std::slice::from_ref(&url),
        &[("VOD_PROXY_CHILD_CA_FILE", ca.as_str())],
    );
    assert_eq!(outcomes(&rust), vec![(0, false, 0)], "{:?}", rust.lines);
    assert_eq!(
        origin.hit_count(&Client::child(rust.peers.clone())),
        0,
        "a request head passed an untrusted certificate"
    );
    for line in &rust.lines {
        assert!(
            !line.contains("SECRET"),
            "child output leaks the URL: {line}"
        );
    }

    let go = run_go_httpfile(
        &[url],
        &[
            ("VOD_GO_TLS_CA_FILE", ca.as_str()),
            ("VOD_GO_ERROR_TEXT", "1"),
        ],
    );
    assert_eq!(outcomes(&go), outcomes(&rust), "Go outcome: {:?}", go.lines);
    // A certificate failure is not a `*net.OpError` in Go, so both clients
    // must report the plain transport error, not "...: connection error".
    assert_eq!(
        error_texts(&go),
        error_texts(&rust),
        "both clients must report the same certificate failure"
    );
    assert_eq!(
        error_texts(&rust),
        vec![(0, "vod: http request failed".to_string())]
    );
    assert_eq!(
        origin
            .hits_since_matching(
                0,
                &Markers::new()
                    .port(origin.port())
                    .path("/a/../movie.mp4?token=SECRET")
            )
            .len(),
        0,
        "Go wrote a request head"
    );
}

/// A trusted certificate for a different name fails hostname verification in
/// both clients: TLS verification is against the dialled host, not merely
/// against a chain the trust store accepts. The URL host here is an IP literal
/// and the certificate has only a DNS SAN, so an IP request cannot match it.
#[test]
fn raw_direct_https_host_mismatch_matches_go() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(_) = go_httpfile_oracle_or_skip("raw_direct_https_host_mismatch_matches_go") else {
        return;
    };
    let ca = test_ca_env();
    let origin = TlsScriptedOrigin::start(
        tls_testdata::MISMATCH_PEM,
        tls_testdata::MISMATCH_KEY_PEM,
        raw_range_script(&test_data(1000)),
    );
    let url = origin.url("127.0.0.1", "/a/../movie.mp4");
    let rust = run_rust_child(
        std::slice::from_ref(&url),
        &[("VOD_PROXY_CHILD_CA_FILE", ca.as_str())],
    );
    assert_eq!(outcomes(&rust), vec![(0, false, 0)], "{:?}", rust.lines);
    assert_eq!(
        origin.hit_count(&Client::child(rust.peers.clone())),
        0,
        "a request head passed a host mismatch"
    );

    let go = run_go_httpfile(
        &[url],
        &[
            ("VOD_GO_TLS_CA_FILE", ca.as_str()),
            ("VOD_GO_ERROR_TEXT", "1"),
        ],
    );
    assert_eq!(outcomes(&go), outcomes(&rust), "Go outcome: {:?}", go.lines);
    // A hostname mismatch is not a `*net.OpError` in Go either.
    assert_eq!(error_texts(&go), error_texts(&rust));
    assert_eq!(
        error_texts(&rust),
        vec![(0, "vod: http request failed".to_string())]
    );
    assert_eq!(
        origin
            .hits_since_matching(
                0,
                &Markers::new().port(origin.port()).path("/a/../movie.mp4")
            )
            .len(),
        0,
        "Go wrote a request head"
    );
}

/// The production `https` configuration uses the platform verifier. On Apple
/// (and Windows) that verifier ignores `SSL_CERT_FILE`, exactly as Go's
/// platform trust evaluation and reqwest's rustls route do, so a CA placed only
/// in that variable must not widen trust. The child runs the real
/// `HttpClient::new()` (no `VOD_PROXY_CHILD_CA_FILE`), and the origin is signed
/// by a CA that is *not* installed on the host: the request must fail before a
/// request head, and Go's platform verifier must fail the same way.
///
/// The chain here is the 397-day `PLATFORM_*` leaf, not the 10-year one used by
/// the injected-root tests: it satisfies Apple's subscriber-validity policy, so
/// the failure cannot be blamed on the platform's certificate policy. If
/// `SSL_CERT_FILE` were honoured, this chain would verify; it does not, which
/// is the whole assertion.
///
/// The origin is a loopback port any local process can reach, so neither its
/// accept count nor its TLS handshake count says who connected: a foreign TLS
/// client that dialled the same port number sends a ClientHello too. The
/// contract is therefore stated over what *can* be attributed. The Rust child
/// reports the local address of every connection it completes, and exactly one
/// handshake from those peers, with no request head from any of them, is the
/// assertion. Go's oracle cannot report its sockets, so its phase asserts that
/// its run added a handshake and wrote no request head.
///
/// No environment mutation: `SSL_CERT_FILE` is set only in the subprocess.
#[cfg(any(target_vendor = "apple", windows))]
#[test]
fn production_raw_https_does_not_trust_ssl_cert_file() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(_) = go_httpfile_oracle_or_skip("production_raw_https_does_not_trust_ssl_cert_file")
    else {
        return;
    };
    let ca = platform_ca_env();
    let origin = TlsScriptedOrigin::start(
        tls_testdata::PLATFORM_LEAF_PEM,
        tls_testdata::PLATFORM_LEAF_KEY_PEM,
        raw_range_script(&test_data(1000)),
    );
    let url = origin.url("localhost", "/a/../movie.mp4?token=SECRET");
    // No CA-file seam: this is the shipped configuration. The child reports the
    // local address of every connection it completes, so the handshake this
    // test counts is the client's own: the origin is a loopback port any local
    // process can reach, and neither an accept count nor a TLS ClientHello tells
    // the client under test apart from a foreign TLS client that dialled the
    // same port number.
    let rust = run_rust_child(
        std::slice::from_ref(&url),
        &[("SSL_CERT_FILE", ca.as_str())],
    );
    assert_eq!(outcomes(&rust), vec![(0, false, 0)], "{:?}", rust.lines);
    assert_eq!(
        error_texts(&rust),
        vec![(0, "vod: http request failed".to_string())],
        "{:?}",
        rust.lines
    );
    let client = Client::child(rust.peers.clone());
    assert_eq!(
        origin.requests_for(&client),
        0,
        "SSL_CERT_FILE added a CA the platform verifier must ignore"
    );
    // The handshake attempt proves the platform verifier was built and the
    // failure is certificate verification, not a pre-dial configuration
    // failure. One dial by the client under test, so exactly one handshake.
    assert_eq!(
        rust.peers.len(),
        1,
        "the client under test dialled once; peers: {:?}",
        rust.peers
    );
    assert_eq!(
        origin.handshakes_for(&client),
        1,
        "the production configuration never started a TLS handshake; accepts: {:?}, foreign: {:?}",
        origin.accepts(),
        origin.foreign_accepts(&client)
    );

    // Go cannot report its own sockets, so its phase asserts an increment: the
    // oracle's handshake is what the run added, whatever else reaches the port.
    let before_go = origin.accepts().len();
    let go = run_go_httpfile(
        &[url],
        &[("SSL_CERT_FILE", ca.as_str()), ("VOD_GO_ERROR_TEXT", "1")],
    );
    assert_eq!(outcomes(&go), outcomes(&rust), "Go: {:?}", go.lines);
    assert_eq!(error_texts(&go), error_texts(&rust), "Go: {:?}", go.lines);
    assert_eq!(
        origin
            .hits_since_matching(
                0,
                &Markers::new()
                    .port(origin.port())
                    .path("/a/../movie.mp4?token=SECRET")
            )
            .len(),
        0,
        "Go wrote a request head"
    );
    let go_accepts = origin.accepts();
    assert!(
        go_accepts[before_go..].iter().any(|a| a.tls),
        "Go's platform verifier did not start a TLS handshake; new accepts: {:?}",
        &go_accepts[before_go..]
    );

    // Control: the same origin and chain succeed when the CA is trusted
    // through the test seam, so the failure above is the ignored variable and
    // not a certificate this suite cannot validate.
    let rust = run_rust_child(
        &[origin.url("localhost", "/a/../movie.mp4")],
        &[("VOD_PROXY_CHILD_CA_FILE", ca.as_str())],
    );
    assert_eq!(outcomes(&rust), vec![(0, true, 64)], "{:?}", rust.lines);
    assert_eq!(
        origin.requests_for(&Client::child(rust.peers.clone())),
        1,
        "the trusted chain must be used; peers: {:?}",
        rust.peers
    );
}

/// A TLS failure does not move the dial to the next address.
///
/// Go's `net.Dialer` walks the resolver's addresses only while the *dial* fails,
/// and a fresh `net/http` connection never retries a failed handshake
/// (`persistConn.shouldRetryRequest` is false for `!pc.isReused()`). So when a
/// name resolves to both loopback families and the first address completes TCP
/// and then fails certificate verification, there is exactly one handshake and
/// it is on that address.
///
/// This is the property a flaky handshake count cannot establish: the origin
/// here is one port number on `[::1]` *and* `127.0.0.1`, so a client that moved
/// on after a handshake failure would handshake the second origin too. The
/// certificate is signed by a CA neither client is given, so both fail
/// verification deterministically on any platform. The client under test also
/// reports every connection it completes, which keeps the count attributable:
/// only its own sockets are evidence about it.
#[test]
fn raw_https_tls_failure_does_not_try_the_next_address() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(_) = go_httpfile_oracle_or_skip("raw_https_tls_failure_does_not_try_the_next_address")
    else {
        return;
    };
    let ca = other_ca_env();
    let script: Arc<dyn Fn(&RawHit) -> Vec<Step> + Send + Sync> =
        Arc::new(raw_range_script(&test_data(1000)));
    let (v6, v4) =
        dual_stack_tls_origins(tls_testdata::LEAF_PEM, tls_testdata::LEAF_KEY_PEM, script);
    assert_eq!(v6.port(), v4.port());
    let url = format!(
        "https://localhost:{}/a/../movie.mp4?token=SECRET",
        v6.port()
    );

    let rust = run_rust_child(
        std::slice::from_ref(&url),
        &[("VOD_PROXY_CHILD_CA_FILE", ca.as_str())],
    );
    assert_eq!(outcomes(&rust), vec![(0, false, 0)], "{:?}", rust.lines);
    assert_eq!(
        error_texts(&rust),
        vec![(0, "vod: http request failed".to_string())],
        "{:?}",
        rust.lines
    );
    let client = Client::child(rust.peers.clone());
    assert_eq!(
        rust.peers.len(),
        1,
        "one dial: a TLS failure must not advance the address list; peers: {:?}",
        rust.peers
    );
    assert_eq!(
        v6.handshakes_for(&client) + v4.handshakes_for(&client),
        1,
        "one handshake, on the first address; [::1]: {:?}, 127.0.0.1: {:?}",
        v6.accepts(),
        v4.accepts()
    );
    assert_eq!(
        v6.requests_for(&client) + v4.requests_for(&client),
        0,
        "an unverified address must never see a request"
    );

    // Go is the oracle and cannot report its sockets, so its phase asserts what
    // the run added: one handshake across the two addresses, and no request.
    let before = v6.accepts().len() + v4.accepts().len();
    let go = run_go_httpfile(
        &[url],
        &[
            ("VOD_GO_TLS_CA_FILE", ca.as_str()),
            ("VOD_GO_ERROR_TEXT", "1"),
        ],
    );
    assert_eq!(outcomes(&go), outcomes(&rust), "Go: {:?}", go.lines);
    assert_eq!(error_texts(&go), error_texts(&rust), "Go: {:?}", go.lines);
    let go_accepts = v6.accepts().len() + v4.accepts().len();
    assert_eq!(
        go_accepts,
        before + 1,
        "Go: one handshake, on the first address; [::1]: {:?}, 127.0.0.1: {:?}",
        v6.accepts(),
        v4.accepts()
    );
    assert_eq!(
        v6.hits_since_matching(
            0,
            &Markers::new()
                .port(v6.port())
                .path("/a/../movie.mp4?token=SECRET")
        )
        .len()
            + v4.hits_since_matching(
                0,
                &Markers::new()
                    .port(v4.port())
                    .path("/a/../movie.mp4?token=SECRET")
            )
            .len(),
        0,
        "Go wrote a request head after a failed verification"
    );
}

/// On Linux the platform verifier is webpki over `rustls-native-certs`, which
/// honours `SSL_CERT_FILE` exactly as Go's `crypto/x509` root loader does. This
/// is the opposite of the Apple/Windows assertion above and is deliberate: the
/// goal is parity with the platform policy, not one fixed policy. The test is
/// compiled for Linux but cannot run on the macOS host this tree was verified
/// on.
#[cfg(all(unix, not(target_vendor = "apple"), not(target_os = "android")))]
#[test]
fn production_raw_https_honors_ssl_cert_file_on_linux() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(_) = go_httpfile_oracle_or_skip("production_raw_https_honors_ssl_cert_file_on_linux")
    else {
        return;
    };
    let ca = platform_ca_env();
    let origin = TlsScriptedOrigin::start(
        tls_testdata::PLATFORM_LEAF_PEM,
        tls_testdata::PLATFORM_LEAF_KEY_PEM,
        raw_range_script(&test_data(1000)),
    );
    let url = origin.url("localhost", "/a/../movie.mp4");
    let rust = run_rust_child(
        std::slice::from_ref(&url),
        &[("SSL_CERT_FILE", ca.as_str())],
    );
    assert_eq!(outcomes(&rust), vec![(0, true, 64)], "{:?}", rust.lines);
    assert_eq!(
        origin.hit_count(&Client::child(rust.peers.clone())),
        1,
        "the Rust client's request"
    );

    let at = origin.len();
    let markers = Markers::new().port(origin.port()).path("/a/../movie.mp4");
    let go = run_go_httpfile(&[url], &[("SSL_CERT_FILE", ca.as_str())]);
    assert_eq!(outcomes(&go), outcomes(&rust), "Go: {:?}", go.lines);
    assert_eq!(
        origin.hits_since_matching(at, &markers).len(),
        1,
        "Go's request"
    );
}

/// Go's `net.IP.Equal` equates an IPv4 address with its IPv4-mapped IPv6
/// form, so `[::ffff:127.0.0.1]` verifies against an `IP:127.0.0.1` SAN. The
/// trusted leaf here has exactly that SAN; the control is the same origin
/// reached as `127.0.0.1`. Both clients must succeed and record one request.
#[test]
fn raw_direct_https_ipv4_mapped_ipv6_identity_matches_go() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(_) =
        go_httpfile_oracle_or_skip("raw_direct_https_ipv4_mapped_ipv6_identity_matches_go")
    else {
        return;
    };
    let ca = test_ca_env();
    let origin = TlsScriptedOrigin::start(
        tls_testdata::LEAF_PEM,
        tls_testdata::LEAF_KEY_PEM,
        raw_range_script(&test_data(1000)),
    );
    let rust_env = [
        ("VOD_PROXY_CHILD_CA_FILE", ca.as_str()),
        ("VOD_PROXY_CHILD_KINDS", "1"),
    ];
    let go_env = [("VOD_GO_TLS_CA_FILE", ca.as_str())];

    // The mapped literal, then the plain IPv4 control.
    for host in ["[::ffff:127.0.0.1]", "127.0.0.1"] {
        let url = origin.url(host, "/a/../movie.mp4");
        let rust_at = origin.len();
        let rust = run_rust_child(std::slice::from_ref(&url), &rust_env);
        assert_eq!(
            outcomes(&rust),
            vec![(0, true, 64)],
            "rust {host}: {:?}",
            rust.lines
        );
        let rust_hits = origin.hits_since(rust_at, &Client::child(rust.peers.clone()));
        assert_eq!(rust_hits.len(), 1, "rust hits for {host}: {rust_hits:?}");

        let before = origin.len();
        let go = run_go_httpfile(std::slice::from_ref(&url), &go_env);
        assert_eq!(
            outcomes(&go),
            outcomes(&rust),
            "Go outcome for {host}: {:?}",
            go.lines
        );
        let markers = Markers::new().port(origin.port()).path("/a/../movie.mp4");
        let go_hits = origin.hits_since_matching(before, &markers);
        assert_eq!(go_hits.len(), 1, "Go hits for {host}: {go_hits:?}");
        assert_eq!(rust_hits[0].first_line, go_hits[0].first_line);
        assert_eq!(rust_hits[0].header("host"), go_hits[0].header("host"));
    }
}

/// A TLS handshake that never completes ends at the request deadline, and a
/// cancelled file Context releases it sooner; Go does the same, with the same
/// error classes (`deadline`, then `canceled`).
#[test]
fn raw_direct_https_handshake_timeout_and_cancel_match_go() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(_) =
        go_httpfile_oracle_or_skip("raw_direct_https_handshake_timeout_and_cancel_match_go")
    else {
        return;
    };
    let ca = test_ca_env();
    let origin = TlsScriptedOrigin::start_stalling();
    let url = origin.url("localhost", "/a/../movie.mp4");

    let rust = run_rust_child(
        std::slice::from_ref(&url),
        &[
            ("VOD_PROXY_CHILD_CA_FILE", ca.as_str()),
            ("VOD_PROXY_CHILD_TIMEOUT_MS", "250"),
        ],
    );
    assert_released_promptly(
        "rust handshake timeout",
        Duration::from_millis(250),
        &rust,
        0,
    );
    assert_eq!(outcomes(&rust), vec![(0, false, 0)], "{:?}", rust.lines);
    assert_eq!(
        error_texts(&rust),
        vec![(
            0,
            "vod: http request timed out: context deadline exceeded".to_string()
        )],
        "{:?}",
        rust.lines
    );

    let go = run_go_httpfile(
        std::slice::from_ref(&url),
        &[
            ("VOD_GO_TLS_CA_FILE", ca.as_str()),
            ("VOD_PROXY_CHILD_TIMEOUT_MS", "250"),
            ("VOD_GO_ERROR_TEXT", "1"),
        ],
    );
    assert_eq!(error_texts(&go), error_texts(&rust), "Go: {:?}", go.lines);

    let rust = run_rust_child(
        std::slice::from_ref(&url),
        &[
            ("VOD_PROXY_CHILD_CA_FILE", ca.as_str()),
            ("VOD_PROXY_CHILD_CANCEL_MS", "150"),
        ],
    );
    assert_released_promptly(
        "rust cancelling handshake",
        Duration::from_millis(150),
        &rust,
        0,
    );
    assert_eq!(outcomes(&rust), vec![(0, false, 0)], "{:?}", rust.lines);
    assert_eq!(
        error_texts(&rust),
        vec![(
            0,
            "vod: http request canceled: context canceled".to_string()
        )],
        "{:?}",
        rust.lines
    );

    let go = run_go_httpfile(
        &[url],
        &[
            ("VOD_GO_TLS_CA_FILE", ca.as_str()),
            ("VOD_PROXY_CHILD_CANCEL_MS", "150"),
            ("VOD_GO_ERROR_TEXT", "1"),
        ],
    );
    assert_eq!(error_texts(&go), error_texts(&rust), "Go: {:?}", go.lines);
}

/// Go's `DefaultTransport.TLSHandshakeTimeout` is a `net.Error` with
/// `Timeout() == true`, so `httpfile.transportError` maps it to
/// `context.DeadlineExceeded` — the deadline text, not the plain transport
/// failure. The Go oracle's transport is shortened to the same 250 ms bound,
/// which exercises Go's real `tlsHandshakeTimeoutError` path without waiting
/// ten seconds; the Rust child's bound is the test-only seam.
#[test]
fn raw_direct_https_transport_handshake_timeout_matches_go() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(_) =
        go_httpfile_oracle_or_skip("raw_direct_https_transport_handshake_timeout_matches_go")
    else {
        return;
    };
    let ca = test_ca_env();
    let origin = TlsScriptedOrigin::start_stalling();
    let url = origin.url("localhost", "/a/../movie.mp4");

    let rust = run_rust_child(
        std::slice::from_ref(&url),
        &[
            ("VOD_PROXY_CHILD_CA_FILE", ca.as_str()),
            ("VOD_PROXY_CHILD_TLS_HANDSHAKE_MS", "250"),
        ],
    );
    assert_released_promptly(
        "rust transport handshake bound",
        Duration::from_millis(250),
        &rust,
        0,
    );
    assert_eq!(outcomes(&rust), vec![(0, false, 0)], "{:?}", rust.lines);
    assert_eq!(
        error_texts(&rust),
        vec![(
            0,
            "vod: http request timed out: context deadline exceeded".to_string()
        )],
        "the transport bound must use the deadline class: {:?}",
        rust.lines
    );

    let go = run_go_httpfile(
        &[url],
        &[
            ("VOD_GO_TLS_CA_FILE", ca.as_str()),
            ("VOD_GO_TLS_HANDSHAKE_MS", "250"),
            ("VOD_GO_ERROR_TEXT", "1"),
        ],
    );
    assert_eq!(
        error_texts(&go),
        error_texts(&rust),
        "Go transport bound: {:?}",
        go.lines
    );
    assert_eq!(
        origin.hit_count(&Client::child(rust.peers.clone())),
        0,
        "a handshake reached a request head"
    );
}

/// A redirect chain whose hops are all raw `https` requests: both request lines
/// and the forwarded headers must match Go, and the redirected body must frame
/// exactly as it does over plain TCP.
#[test]
fn raw_direct_https_redirect_hops_match_go() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(_) = go_httpfile_oracle_or_skip("raw_direct_https_redirect_hops_match_go") else {
        return;
    };
    let ca = test_ca_env();
    let data = test_data(1000);
    let origin = TlsScriptedOrigin::start(
        tls_testdata::LEAF_PEM,
        tls_testdata::LEAF_KEY_PEM,
        move |hit| {
            if hit
                .first_line
                .ends_with(b"GET /a/../start.mp4?token=SECRET HTTP/1.1")
            {
                vec![Step::Write(
                    b"HTTP/1.1 302 Found\r\nLocation: /a/%2e%2e/final.mp4\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
                )]
            } else {
                raw_range_script(&data)(hit)
            }
        },
    );
    let url = origin.url("localhost", "/a/../start.mp4?token=SECRET");

    let rust_env = [
        ("VOD_PROXY_CHILD_CA_FILE", ca.as_str()),
        ("VOD_PROXY_CHILD_KINDS", "1"),
    ];
    let rust = run_rust_child(std::slice::from_ref(&url), &rust_env);
    assert_eq!(outcomes(&rust), vec![(0, true, 64)], "{:?}", rust.lines);
    let rust_hits = origin.hits(&Client::child(rust.peers.clone()));
    assert_eq!(rust_hits.len(), 2, "rust hops: {rust_hits:?}");
    assert_eq!(
        rust_hits[0].first_line,
        b"GET /a/../start.mp4?token=SECRET HTTP/1.1"
    );
    assert_eq!(rust_hits[1].first_line, b"GET /a/%2e%2e/final.mp4 HTTP/1.1");

    let before = origin.len();
    let markers = Markers::new()
        .port(origin.port())
        .path("/a/../start.mp4?token=SECRET")
        .path("/a/%2e%2e/final.mp4");
    let go = run_go_httpfile(&[url], &[("VOD_GO_TLS_CA_FILE", ca.as_str())]);
    assert_eq!(outcomes(&go), outcomes(&rust), "Go: {:?}", go.lines);
    let go_hits = origin.hits_since_matching(before, &markers);
    assert_eq!(go_hits.len(), rust_hits.len());
    for (rust_hit, go_hit) in rust_hits.iter().zip(go_hits.iter()) {
        assert_eq!(rust_hit.first_line, go_hit.first_line);
        assert_eq!(rust_hit.header("host"), go_hit.header("host"));
        assert_eq!(rust_hit.header("range"), go_hit.header("range"));
        assert_eq!(rust_hit.header("referer"), go_hit.header("referer"));
        assert_eq!(rust_hit.header("proxy-authorization"), b"");
    }
}

/// `transfer.go`'s framing still decides a TLS response: chunked and short
/// bodies succeed or fail identically over rustls and over Go's TLS stack.
#[test]
fn raw_direct_https_response_framing_matches_go() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(_) = go_httpfile_oracle_or_skip("raw_direct_https_response_framing_matches_go") else {
        return;
    };
    let ca = test_ca_env();
    let data = test_data(64);
    let cases: [(&str, Vec<u8>, bool); 3] = [
        ("chunked", chunked_206(&data, b""), true),
        (
            "content_length_short",
            wire_response(
                "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-63/1000\r\nContent-Length: 64\r\n\r\n",
                &data[..10],
            ),
            false,
        ),
        (
            "eof_delimited",
            wire_response(
                "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-63/1000\r\nConnection: close\r\n\r\n",
                &data,
            ),
            true,
        ),
    ];
    for (name, response, ok) in cases {
        let origin = TlsScriptedOrigin::start(
            tls_testdata::LEAF_PEM,
            tls_testdata::LEAF_KEY_PEM,
            move |_| vec![Step::Write(response.clone())],
        );
        let url = origin.url("localhost", "/a/../movie.mp4");
        let rust = run_rust_child(
            std::slice::from_ref(&url),
            &[
                ("VOD_PROXY_CHILD_CA_FILE", ca.as_str()),
                ("VOD_PROXY_CHILD_KINDS", "1"),
            ],
        );
        let go = run_go_httpfile(&[url], &[("VOD_GO_TLS_CA_FILE", ca.as_str())]);
        assert_eq!(outcomes(&go), outcomes(&rust), "{name}: Go {:?}", go.lines);
        assert_eq!(
            outcomes(&rust),
            vec![(0, ok, if ok { 64 } else { 0 })],
            "{name}: {:?}",
            rust.lines
        );
    }
}

/// A close **between** TLS records and a close **inside** one are the same
/// `UnexpectedEof` to rustls; Go's `crypto/tls` reports `io.EOF` for the first
/// and `io.ErrUnexpectedEOF` for the second. An EOF-delimited body whose exact
/// bytes arrive before the cut is where the old blanket mapping overclaimed:
/// it completed while Go failed. The on-wire record tracker now keeps the
/// distinction. The clean control is byte-identical apart from the partial
/// record, so the pair isolates the framing rule.
#[test]
fn raw_direct_https_truncated_record_matches_go() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(_) = go_httpfile_oracle_or_skip("raw_direct_https_truncated_record_matches_go") else {
        return;
    };
    let ca = test_ca_env();
    let data = test_data(64);
    // No Content-Length or Transfer-Encoding: the body ends at connection
    // close. `want + 1` still asks for a 65th byte, so both clients read past
    // the 64 payload bytes and hit the cut record.
    let head = "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-63/1000\r\nConnection: close\r\n\r\n";
    let response = wire_response(head, &data);
    let rust_env = [("VOD_PROXY_CHILD_CA_FILE", ca.as_str())];
    let go_env = [
        ("VOD_GO_TLS_CA_FILE", ca.as_str()),
        ("VOD_GO_ERROR_TEXT", "1"),
    ];

    for (name, steps, want_ok) in [
        (
            "clean_boundary",
            vec![Step::Write(response.clone()), Step::Close],
            true,
        ),
        (
            "mid_record",
            vec![
                Step::Write(response),
                // One partial TLS record header: a handshake record claiming
                // a payload that never arrives.
                Step::WireRaw(vec![0x16, 0x03, 0x03, 0x00]),
                Step::Close,
            ],
            false,
        ),
    ] {
        let script = steps.clone();
        let origin = TlsScriptedOrigin::start(
            tls_testdata::LEAF_PEM,
            tls_testdata::LEAF_KEY_PEM,
            move |_| script.clone(),
        );
        let url = origin.url("localhost", "/a/../movie.mp4");
        let rust = run_rust_child(std::slice::from_ref(&url), &rust_env);
        assert_eq!(
            outcomes(&rust),
            vec![(0, want_ok, if want_ok { 64 } else { 0 })],
            "{name}: rust: {:?}",
            rust.lines
        );
        let go = run_go_httpfile(std::slice::from_ref(&url), &go_env);
        assert_eq!(outcomes(&go), outcomes(&rust), "{name}: Go {:?}", go.lines);
        if want_ok {
            assert!(error_texts(&rust).is_empty(), "{name}: {:?}", rust.lines);
            assert!(error_texts(&go).is_empty(), "{name}: {:?}", go.lines);
        } else {
            // Go's `readExact` maps the body error to `io.ErrUnexpectedEOF`;
            // the port's sentinel has the same text.
            assert_eq!(
                error_texts(&rust),
                vec![(0, "unexpected EOF".to_string())],
                "{name}: {:?}",
                rust.lines
            );
            assert_eq!(
                error_texts(&go),
                error_texts(&rust),
                "{name}: {:?}",
                go.lines
            );
        }
    }
}

#[test]
fn redirect_limit_matches_go() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(_) = go_redirect_oracle_or_skip("redirect_limit_matches_go") else {
        return;
    };
    let origin = Origin::start_redirecting_with(test_data(1000), |port| {
        let mut redirects = HashMap::new();
        // Nine redirects then the ranged response: ten requests, allowed.
        for i in 0..9 {
            redirects.insert(
                format!("/ok{i}"),
                (302, format!("http://127.0.0.1:{port}/ok{}", i + 1)),
            );
        }
        // Ten redirects: the last one is not followed.
        for i in 0..10 {
            redirects.insert(
                format!("/stop{i}"),
                (302, format!("http://127.0.0.1:{port}/stop{}", i + 1)),
            );
        }
        redirects
    });
    let proxy = ForwardProxy::start(origin.loopback_connect());
    let tls = TlsOrigin::start(test_data(1000));

    let markers = Markers::new().port(origin.port).path("/ok").path("/stop");
    let url = format!("http://127.0.0.1:{}/ok0", origin.port);
    let (rust, _go) = observe_both(&url, &[], &markers, &proxy, &origin, &tls);
    assert_eq!(rust.outcome, (0, true, 64), "9 redirects: {:?}", rust.lines);
    assert_eq!(rust.plain.len(), 10, "9 redirects: ten requests");

    let url = format!("http://127.0.0.1:{}/stop0", origin.port);
    let (rust, go) = observe_both(&url, &[], &markers, &proxy, &origin, &tls);
    assert_eq!(
        rust.outcome,
        (0, false, 0),
        "10 redirects: Rust: {:?}",
        rust.lines
    );
    assert_eq!(
        go.outcome,
        (0, false, 0),
        "10 redirects: Go: {:?}",
        go.lines
    );
    assert_eq!(rust.plain.len(), 10, "10 redirects: ten requests, not 11");
    assert_eq!(go.plain.len(), 10, "10 redirects: Go makes ten requests");
}

#[test]
fn redirect_timeout_and_cancellation_span_all_hops() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(_) = go_redirect_oracle_or_skip("redirect_timeout_and_cancellation_span_all_hops")
    else {
        return;
    };
    // Every hop answers after 120 ms and redirects again, so a timeout that
    // reset per hop would run the whole chain instead of stopping near 250 ms.
    let origin =
        Origin::start_slow_redirecting_with(test_data(1000), Duration::from_millis(120), |port| {
            let mut redirects = HashMap::new();
            for i in 0..40 {
                redirects.insert(
                    format!("/slow{i}"),
                    (302, format!("http://127.0.0.1:{port}/slow{}", i + 1)),
                );
            }
            redirects
        });
    let url = format!("http://127.0.0.1:{}/slow0", origin.port);

    let markers = Markers::new().port(origin.port).path("/slow");
    // http.Client.Timeout: Rust's deadline must span the chain like Go's.
    let rust_at = origin.len();
    let rust = run_rust_child(
        std::slice::from_ref(&url),
        &[("VOD_PROXY_CHILD_TIMEOUT_MS", "250")],
    );
    let rust_hits = origin
        .hits_since(rust_at, &Client::child(rust.peers.clone()))
        .len();
    assert_eq!(
        outcomes(&rust),
        vec![(0, false, 0)],
        "timeout: Rust: {:?}",
        rust.lines
    );
    let before = origin.len();
    let go = run_go_redirect(&url, &[("VOD_GO_REDIRECT_TIMEOUT_MS", "250")]);
    let go_hits = origin.hits_since_matching(before, &markers).len();
    assert_eq!(
        outcomes(&go),
        vec![(0, false, 0)],
        "timeout: Go: {:?}",
        go.lines
    );
    assert_released_promptly(
        "timeout: Rust, whose per-hop timeout must not reset",
        Duration::from_millis(250),
        &rust,
        0,
    );
    assert_released_promptly("timeout: Go", Duration::from_millis(250), &go, 0);
    assert!(
        (1..=5).contains(&rust_hits),
        "timeout: Rust reached {rust_hits} hops; it should stop near the deadline"
    );
    assert!(
        (1..=5).contains(&go_hits),
        "timeout: Go reached {go_hits} hops"
    );

    // Context cancellation, not a client timeout: the caller's cancel must
    // release the chain, and the error must be the context one.
    let rust_at = origin.len();
    let rust = run_rust_child(
        std::slice::from_ref(&url),
        &[("VOD_PROXY_CHILD_CANCEL_MS", "250")],
    );
    let rust_hits = origin
        .hits_since(rust_at, &Client::child(rust.peers.clone()))
        .len();
    assert_eq!(
        outcomes(&rust),
        vec![(0, false, 0)],
        "cancel: Rust: {:?}",
        rust.lines
    );
    assert!(
        rust.lines.iter().any(|l| l.contains("canceled")),
        "cancel: Rust did not report a context cancellation: {:?}",
        rust.lines
    );
    let before = origin.len();
    let go = run_go_redirect(&url, &[("VOD_GO_REDIRECT_CANCEL_MS", "250")]);
    let go_hits = origin.hits_since_matching(before, &markers).len();
    assert_eq!(
        outcomes(&go),
        vec![(0, false, 0)],
        "cancel: Go: {:?}",
        go.lines
    );
    assert!(
        (1..=5).contains(&rust_hits),
        "cancel: Rust reached {rust_hits} hops"
    );
    assert!(
        (1..=5).contains(&go_hits),
        "cancel: Go reached {go_hits} hops"
    );
}

#[test]
fn cgi_refuses_http_proxy() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(_) = go_oracle_or_skip("cgi_refuses_http_proxy") else {
        return;
    };
    let data = test_data(1000);
    let origin = Origin::start(data);
    let proxy = ForwardProxy::start(origin.loopback_connect());
    let url = origin.url("example.test");
    let proxy_url = proxy.url();
    let env = [
        ("HTTP_PROXY", proxy_url.as_str()),
        ("REQUEST_METHOD", "GET"),
    ];

    let rust = run_rust_child(std::slice::from_ref(&url), &env);
    assert_eq!(
        outcomes(&rust),
        vec![(0, false, 0)],
        "Rust: {:?}",
        rust.lines
    );
    assert!(
        rust.lines[0].ends_with("err vod: http request failed"),
        "Rust: refusal must be Go's plain transport error, got {:?}",
        rust.lines[0]
    );
    let client = Client::child(rust.peers.clone());
    assert_eq!(proxy.hits(&client).len(), 0, "Rust: CGI used HTTP_PROXY");
    assert_eq!(origin.hit_count(&client), 0, "Rust: CGI went direct");

    let at = (proxy.len(), origin.len());
    let go = run_go_child(&[url], &env);
    assert_eq!(outcomes(&go), vec![(0, false, 0)], "Go: {:?}", go.lines);
    let markers = Markers::new().port(origin.port).path("/movie.mp4");
    assert_eq!(
        proxy.hits_since_matching(at.0, &markers).len(),
        0,
        "Go: CGI used HTTP_PROXY"
    );
    assert_eq!(
        origin.hits_since_matching(at.1, &markers).len(),
        0,
        "Go: CGI went direct"
    );

    // The same refusal on the raw route: an unrepresentable target takes the
    // wire writer, and CGI must stop it there too.
    let raw_url = format!(
        "http://example.test:{}/a/../movie.mp4?token=SECRET",
        origin.port
    );
    let raw_at = (proxy.len(), origin.len());
    let rust = run_rust_child(std::slice::from_ref(&raw_url), &env);
    assert_eq!(
        outcomes(&rust),
        vec![(0, false, 0)],
        "Rust raw: {:?}",
        rust.lines
    );
    assert!(
        rust.lines[0].ends_with("err vod: http request failed"),
        "Rust raw: refusal must be Go's plain transport error, got {:?}",
        rust.lines[0]
    );
    let client = Client::child(rust.peers.clone());
    assert_eq!(
        proxy.hits_since(raw_at.0, &client).len(),
        0,
        "Rust raw: CGI used HTTP_PROXY"
    );
    assert_eq!(
        origin.hits_since(raw_at.1, &client).len(),
        0,
        "Rust raw: CGI went direct"
    );

    let at = (proxy.len(), origin.len());
    let go = run_go_child(&[raw_url], &env);
    assert_eq!(outcomes(&go), vec![(0, false, 0)], "Go raw: {:?}", go.lines);
    let markers = Markers::new()
        .port(origin.port)
        .path("/a/../movie.mp4?token=SECRET");
    assert_eq!(
        proxy.hits_since_matching(at.0, &markers).len(),
        0,
        "Go raw: CGI used HTTP_PROXY"
    );
    assert_eq!(
        origin.hits_since_matching(at.1, &markers).len(),
        0,
        "Go raw: CGI went direct"
    );
}

#[test]
fn https_to_http_redirect_refuses_cgi_proxy_on_the_hop() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    if go_redirect_oracle_or_skip("https_to_http_redirect_refuses_cgi_proxy_on_the_hop").is_none() {
        return;
    }
    let data = test_data(1000);
    let plain = Origin::start(data);
    let proxy = ForwardProxy::start(plain.loopback_connect());
    // The TLS origin answers the first HTTPS request with a redirect to a
    // plain-HTTP loopback origin. Loopback matters: a buggy client that treats
    // the refusal as "no proxy" would connect directly and succeed.
    let location = format!("http://127.0.0.1:{}/movie.mp4?token=SECRET", plain.port);
    let tls = TlsRedirectOrigin::start(location);
    let url = tls.url();

    let proxy_url = proxy.url();
    let cgi_env = [
        ("HTTP_PROXY", proxy_url.as_str()),
        ("REQUEST_METHOD", "GET"),
        ("VOD_PROXY_CHILD_INSECURE", "1"),
    ];

    // CGI: the first (https) hop is direct because HTTPS_PROXY is unset; the
    // redirected (http) hop finds HTTP_PROXY + REQUEST_METHOD and must be
    // refused before a connection is made. Neither the plain origin nor the
    // proxy may see it.
    let rust = run_rust_child(std::slice::from_ref(&url), &cgi_env);
    assert_eq!(
        outcomes(&rust),
        vec![(0, false, 0)],
        "CGI redirect: Rust: {:?}",
        rust.lines
    );
    let client = Client::child(rust.peers.clone());
    assert_eq!(
        plain.hit_count(&client),
        0,
        "CGI redirect: Rust followed the hop"
    );
    assert_eq!(
        proxy.hits(&client).len(),
        0,
        "CGI redirect: Rust used HTTP_PROXY"
    );
    assert_eq!(
        tls.hit_count(&client),
        1,
        "CGI redirect: Rust first hop; lines {:?}",
        rust.lines
    );

    let markers = Markers::new()
        .port(plain.port)
        .port(tls.port)
        .path("/movie.mp4?token=SECRET");
    let at = (plain.len(), proxy.len(), tls.len());
    let go = run_go_redirect(&url, &cgi_env);
    assert_eq!(
        outcomes(&go),
        vec![(0, false, 0)],
        "CGI redirect: Go: {:?}",
        go.lines
    );
    assert_eq!(
        plain.hits_since_matching(at.0, &markers).len(),
        0,
        "CGI redirect: Go followed the hop"
    );
    assert_eq!(
        proxy.hits_since_matching(at.1, &markers).len(),
        0,
        "CGI redirect: Go used HTTP_PROXY"
    );
    assert_eq!(
        tls.hits_since_matching(at.2, &markers).len(),
        1,
        "CGI redirect: Go first hop"
    );

    // Control: without REQUEST_METHOD the same chain succeeds. The hop is a
    // loopback address, so it bypasses the proxy and hits the origin direct.
    let env = [
        ("HTTP_PROXY", proxy_url.as_str()),
        ("VOD_PROXY_CHILD_INSECURE", "1"),
    ];
    let control_at = plain.len();
    let rust = run_rust_child(std::slice::from_ref(&url), &env);
    assert_eq!(
        outcomes(&rust),
        vec![(0, true, 64)],
        "control redirect: Rust: {:?}",
        rust.lines
    );
    let client = Client::child(rust.peers.clone());
    assert_eq!(
        plain.hits_since(control_at, &client).len(),
        1,
        "control redirect: Rust hop"
    );
    let at = (plain.len(), proxy.len());
    let go = run_go_redirect(&url, &env);
    assert_eq!(
        outcomes(&go),
        vec![(0, true, 64)],
        "control redirect: Go: {:?}",
        go.lines
    );
    assert_eq!(
        plain.hits_since_matching(at.0, &markers).len(),
        1,
        "control redirect: Go hop"
    );
    assert_eq!(
        proxy.hits_since_matching(at.1, &markers).len(),
        0,
        "control redirect: loopback used proxy"
    );

    // CGI plus a value Go's parseProxy rejects entirely: the http hop has no
    // proxy to refuse, so Go goes direct. Refusing here would be the
    // fail-closed difference this port must not have.
    let malformed_direct = [
        ("HTTP_PROXY", "%zz"),
        ("REQUEST_METHOD", "GET"),
        ("VOD_PROXY_CHILD_INSECURE", "1"),
    ];
    let malformed_at = plain.len();
    let rust = run_rust_child(std::slice::from_ref(&url), &malformed_direct);
    assert_eq!(
        outcomes(&rust),
        vec![(0, true, 64)],
        "CGI + malformed-direct: Rust: {:?}",
        rust.lines
    );
    let client = Client::child(rust.peers.clone());
    assert_eq!(
        plain.hits_since(malformed_at, &client).len(),
        1,
        "CGI + malformed-direct: Rust must go direct"
    );
    let at = plain.len();
    let go = run_go_redirect(&url, &malformed_direct);
    assert_eq!(
        outcomes(&go),
        vec![(0, true, 64)],
        "CGI + malformed-direct: Go: {:?}",
        go.lines
    );
    assert_eq!(
        plain.hits_since_matching(at, &markers).len(),
        1,
        "CGI + malformed-direct: Go must go direct"
    );

    // CGI plus a value Go parses but cannot dial: the hop still fails.
    let malformed_error = [
        ("HTTP_PROXY", " socks "),
        ("REQUEST_METHOD", "GET"),
        ("VOD_PROXY_CHILD_INSECURE", "1"),
    ];
    let hostless_at = plain.len();
    let rust = run_rust_child(std::slice::from_ref(&url), &malformed_error);
    assert_eq!(
        outcomes(&rust),
        vec![(0, false, 0)],
        "CGI + hostless proxy: Rust: {:?}",
        rust.lines
    );
    let go = run_go_redirect(&url, &malformed_error);
    assert_eq!(
        outcomes(&go),
        vec![(0, false, 0)],
        "CGI + hostless proxy: Go: {:?}",
        go.lines
    );
    assert_eq!(
        plain
            .hits_since(hostless_at, &Client::child(rust.peers.clone()))
            .len(),
        0,
        "CGI + hostless proxy reached the origin"
    );

    // The CGI refusal is checked before NO_PROXY, so a matching bypass does
    // not make the hop direct.
    let no_proxy_env = [
        ("HTTP_PROXY", proxy_url.as_str()),
        ("NO_PROXY", "*"),
        ("REQUEST_METHOD", "GET"),
        ("VOD_PROXY_CHILD_INSECURE", "1"),
    ];
    let no_proxy_at = plain.len();
    let rust = run_rust_child(std::slice::from_ref(&url), &no_proxy_env);
    assert_eq!(
        outcomes(&rust),
        vec![(0, false, 0)],
        "CGI + NO_PROXY: Rust: {:?}",
        rust.lines
    );
    assert_eq!(
        plain
            .hits_since_matching(no_proxy_at, &Markers::new().port(plain.port).port(tls.port))
            .len(),
        0,
        "CGI + NO_PROXY: Rust reached the origin"
    );
    let go = run_go_redirect(&url, &no_proxy_env);
    assert_eq!(
        outcomes(&go),
        vec![(0, false, 0)],
        "CGI + NO_PROXY: Go: {:?}",
        go.lines
    );
    assert_eq!(
        plain
            .hits_since_matching(no_proxy_at, &Markers::new().port(plain.port).port(tls.port))
            .len(),
        0,
        "CGI + NO_PROXY reached the origin"
    );
}

#[test]
fn malformed_proxy_values_match_go_direct_or_error() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(_) = go_oracle_or_skip("malformed_proxy_values_match_go_direct_or_error") else {
        return;
    };
    let Some(ip) = non_loopback_ipv4() else {
        eprintln!("skipping malformed_proxy_values_match_go_direct_or_error: no non-loopback IPv4");
        return;
    };
    let origin = Origin::start(test_data(1000));
    // Not loopback: the localhost/loopback bypass must not mask the decision.
    let url = format!("http://{ip}:{}/movie.mp4?token=SECRET", origin.port);
    if TcpStream::connect((ip, origin.port)).is_err() {
        eprintln!("skipping malformed_proxy_values_match_go_direct_or_error: {ip} unreachable");
        return;
    }

    // Go's parseProxy rejects these (invalid percent escape or a control
    // character in both parses), config.init ignores the error, and the client
    // connects directly. This port must do the same: refusing here would be a
    // deliberate difference from Go.
    let direct = [
        "%",
        "%zz",
        "abc%",
        "abc%2",
        "http://proxy.example/%zz",
        "\u{1}",
        "http://pro\u{1}xy:80",
    ];
    let markers = Markers::new()
        .port(origin.port)
        .path("/movie.mp4?token=SECRET");
    for value in direct {
        let env = [("HTTP_PROXY", value)];
        let rust_at = origin.len();
        let rust = run_rust_child(std::slice::from_ref(&url), &env);
        assert_eq!(
            outcomes(&rust),
            vec![(0, true, 64)],
            "HTTP_PROXY={value:?}: Rust did not connect directly: {:?}",
            rust.lines
        );
        assert_eq!(
            origin
                .hits_since(rust_at, &Client::child(rust.peers.clone()))
                .len(),
            1,
            "HTTP_PROXY={value:?}: the Rust request must reach the origin once"
        );
        let at = origin.len();
        let go = run_go_child(std::slice::from_ref(&url), &env);
        assert_eq!(
            outcomes(&go),
            vec![(0, true, 64)],
            "HTTP_PROXY={value:?}: Go oracle: {:?}",
            go.lines
        );
        assert_eq!(
            origin.hits_since_matching(at, &markers).len(),
            1,
            "HTTP_PROXY={value:?}: Go's request must reach the origin once"
        );
    }

    // These parse to a URL (often hostless) in Go, so its transport attempts a
    // connection to ":" and fails. They must fail here too, never go direct.
    let failed = [
        " socks ",
        "   ",
        "proxy.example:abc",
        "a:b:c",
        "//proxy.example:80",
    ];
    for value in failed {
        let env = [("HTTP_PROXY", value)];
        let rust_at = origin.len();
        let rust = run_rust_child(std::slice::from_ref(&url), &env);
        assert_eq!(
            outcomes(&rust),
            vec![(0, false, 0)],
            "HTTP_PROXY={value:?}: Rust should fail like Go: {:?}",
            rust.lines
        );
        assert_eq!(
            origin
                .hits_since(rust_at, &Client::child(rust.peers.clone()))
                .len(),
            0,
            "HTTP_PROXY={value:?}: Rust went direct"
        );
        let at = origin.len();
        let go = run_go_child(std::slice::from_ref(&url), &env);
        assert_eq!(
            outcomes(&go),
            vec![(0, false, 0)],
            "HTTP_PROXY={value:?}: Go oracle: {:?}",
            go.lines
        );
        assert_eq!(
            origin.hits_since_matching(at, &markers).len(),
            0,
            "HTTP_PROXY={value:?}: Go went direct"
        );
    }

    // The same values on the raw route: an unrepresentable target is written
    // by the wire writer, and a parsed-but-undialable proxy is still a
    // connection failure there, never a direct request.
    let raw_url = format!("http://{ip}:{}/a/../movie.mp4?token=SECRET", origin.port);
    let raw_markers = Markers::new()
        .port(origin.port)
        .path("/a/../movie.mp4?token=SECRET");
    for value in failed {
        let env = [("HTTP_PROXY", value)];
        let rust = run_rust_child(std::slice::from_ref(&raw_url), &env);
        assert_eq!(
            outcomes(&rust),
            vec![(0, false, 0)],
            "raw HTTP_PROXY={value:?}: Rust should fail like Go: {:?}",
            rust.lines
        );
        let at = origin.len();
        let go = run_go_child(std::slice::from_ref(&raw_url), &env);
        assert_eq!(
            outcomes(&go),
            vec![(0, false, 0)],
            "raw HTTP_PROXY={value:?}: Go oracle: {:?}",
            go.lines
        );
        assert_eq!(
            origin.hits_since_matching(at, &raw_markers).len(),
            0,
            "raw HTTP_PROXY={value:?}: a raw hop went direct past an undialable proxy"
        );
    }
}

#[test]
fn non_http_proxy_schemes_are_plain_http_proxies() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(_) = go_oracle_or_skip("non_http_proxy_schemes_are_plain_http_proxies") else {
        return;
    };
    let origin = Origin::start(test_data(1000));
    let proxy = ForwardProxy::start(origin.loopback_connect());
    let url = origin.url("example.test");

    // Go's transport special-cases only socks5/socks5h. socks4, socks4a and
    // any other scheme with an explicit port go to the proxy as plain HTTP
    // (absolute-form GET, CONNECT for https). reqwest accepts only http,
    // https and socks URLs, so the port has to map these back to http.
    for scheme in ["socks4", "socks4a", "ftp"] {
        let proxy_url = format!("{scheme}://127.0.0.1:{}", proxy.port);
        let env = [("HTTP_PROXY", proxy_url.as_str())];
        proxy.clear();

        let at = proxy.len();
        let rust = run_rust_child(std::slice::from_ref(&url), &env);
        assert_eq!(
            outcomes(&rust),
            vec![(0, true, 64)],
            "{scheme}: Rust: {:?}",
            rust.lines
        );
        let client = Client::child(rust.peers.clone());
        let hits = proxy.hits_since(at, &client);
        assert_eq!(hits.len(), 1, "{scheme}: Rust proxy hits {hits:?}");
        assert_eq!(hits[0].method, "GET");
        assert!(
            hits[0].target.starts_with("http://example.test:"),
            "{scheme}: Rust target {:?}",
            hits[0].target
        );

        let at = proxy.len();
        let markers = Markers::new()
            .port(origin.port)
            .path("/movie.mp4?token=SECRET");
        let go = run_go_child(std::slice::from_ref(&url), &env);
        assert_eq!(
            outcomes(&go),
            vec![(0, true, 64)],
            "{scheme}: Go: {:?}",
            go.lines
        );
        let go_hits = proxy.hits_since_matching(at, &markers);
        assert_eq!(go_hits.len(), 1, "{scheme}: Go proxy hits {go_hits:?}");
        assert_eq!(go_hits[0].target, hits[0].target, "{scheme}: target");
    }

    // Without an explicit port those schemes have no default in Go: it dials
    // "host:" and fails. reqwest would assume 80, so this must be refused.
    let env = [("HTTP_PROXY", "ftp://127.0.0.1")];
    let at = origin.len();
    let rust = run_rust_child(std::slice::from_ref(&url), &env);
    assert_eq!(
        outcomes(&rust),
        vec![(0, false, 0)],
        "ftp without a port: Rust: {:?}",
        rust.lines
    );
    assert_eq!(
        origin
            .hits_since(at, &Client::child(rust.peers.clone()))
            .len(),
        0,
        "ftp without a port: the Rust hop went direct"
    );
    let at = origin.len();
    let go = run_go_child(&[url], &env);
    assert_eq!(
        outcomes(&go),
        vec![(0, false, 0)],
        "ftp without a port: Go: {:?}",
        go.lines
    );
    assert_eq!(
        origin
            .hits_since_matching(at, &Markers::new().port(origin.port).path("/movie.mp4"))
            .len(),
        0,
        "ftp without a port: the Go hop went direct"
    );
}

#[test]
fn transport_errors_are_redacted() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(_) = go_oracle_or_skip("transport_errors_are_redacted") else {
        return;
    };
    let origin = Origin::start(test_data(1000));
    let proxy_url = format!("http://user:supersecret@127.0.0.1:{}", closed_port());
    let url = origin.url("example.test");
    let env = [("HTTP_PROXY", proxy_url.as_str()), ("REQUEST_METHOD", "")];

    let rust = run_rust_child(std::slice::from_ref(&url), &env);
    assert_eq!(
        outcomes(&rust),
        vec![(0, false, 0)],
        "Rust: {:?}",
        rust.lines
    );
    let line = &rust.lines[0];
    assert!(
        line.contains("vod: http request failed"),
        "Rust: unexpected error text {line:?}"
    );
    for secret in [
        "supersecret",
        "user",
        "127.0.0.1",
        "example.test",
        "SECRET",
        "token=",
    ] {
        assert!(
            !line.contains(secret),
            "Rust: transport error leaks {secret:?}: {line}"
        );
    }

    // Go fails too; its raw text is not compared (httpfile drops it).
    let go = run_go_child(&[url], &env);
    assert_eq!(outcomes(&go), vec![(0, false, 0)], "Go: {:?}", go.lines);
}

#[test]
fn proxy_environment_is_read_once() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(_) = go_oracle_or_skip("proxy_environment_is_read_once") else {
        return;
    };
    let data = test_data(1000);
    let origin = Origin::start(data);
    let proxy = ForwardProxy::start(origin.loopback_connect());
    // Two different hosts so the second request cannot reuse a pooled
    // connection or a per-host decision: it must consult the proxy snapshot.
    let urls = vec![origin.url("example.test"), origin.url("example2.test")];
    let proxy_url = proxy.url();
    let env = [("HTTP_PROXY", proxy_url.as_str())];

    let rust = run_rust_child_env(&urls, &env, Some("*"));
    assert_eq!(
        outcomes(&rust),
        vec![(0, true, 64), (1, true, 64)],
        "Rust: {:?}",
        rust.lines
    );
    assert_eq!(
        proxy.hits(&Client::child(rust.peers.clone())).len(),
        2,
        "Rust re-read the environment after the first request"
    );

    let at = proxy.len();
    let markers = Markers::new()
        .port(origin.port)
        .text("example.test")
        .text("example2.test")
        .path("/movie.mp4?token=SECRET");
    let go = run_go_child_env(&urls, &env, Some("*"));
    assert_eq!(
        outcomes(&go),
        vec![(0, true, 64), (1, true, 64)],
        "Go: {:?}",
        go.lines
    );
    assert_eq!(
        proxy.hits_since_matching(at, &markers).len(),
        2,
        "Go re-read the environment after the first request"
    );
}

fn run_rust_child_env(urls: &[String], env: &[(&str, &str)], mutate: Option<&str>) -> ChildResult {
    let mut all: Vec<(&str, &str)> = env.to_vec();
    if let Some(m) = mutate {
        all.push(("VOD_PROXY_CHILD_MUTATE", m));
    }
    run_rust_child(urls, &all)
}

fn run_go_child_env(urls: &[String], env: &[(&str, &str)], mutate: Option<&str>) -> ChildResult {
    let oracle = go_oracle("fetch", GO_FETCH).expect("Go oracle");
    let mut cmd = Command::new(oracle);
    cmd.arg(urls.join(","))
        .env_clear()
        .envs(env.iter().map(|(k, v)| (k.to_string(), v.to_string())));
    if let Some(m) = mutate {
        cmd.arg(m);
    }
    let output = cmd.output().expect("run the Go child");
    ChildResult {
        lines: child_lines(&output.stdout),
        clock: child_clock_lines(&output.stdout),
        success: output.status.success(),
        peers: Vec::new(),
    }
}

// ---------------------------------------------------------------------------
// HTTP/2 on the ordinary (reqwest) route
//
// Go's DefaultTransport offers ALPN `h2, http/1.1` to an https origin and uses
// h2 when it is selected. These tests host that origin locally and drive both
// the shipped Go httpfile and this port's ordinary route, so a false "h2 is
// available" claim cannot survive: an h2-only origin refuses a client that
// offers only http/1.1. The exact-target raw transport is not involved and
// keeps its own HTTP/1.1-only ALPN.
// ---------------------------------------------------------------------------

/// The ordinary route negotiates h2, does real ranged reads (window cache,
/// a refill, a read larger than the window and a tail read that ends at EOF),
/// and carries the URL userinfo as Authorization. Both clients read identical
/// bytes and every origin hit is an HTTP/2 request.
#[test]
fn h2_tls_origin_range_reads_and_auth_match_go() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(_) = go_httpfile_oracle_or_skip("h2_tls_origin_range_reads_and_auth_match_go") else {
        return;
    };
    let data = test_data(1000);
    let origin = H2Origin::start(
        data.clone(),
        tls_testdata::LEAF_PEM,
        tls_testdata::LEAF_KEY_PEM,
        &["h2"],
        |_| H2Reply::Range,
    );
    let ca = test_ca_env();
    let client = HttpClient::new_with_test_roots(vec![test_root_der()]);
    let url = format!(
        "https://user:pass@127.0.0.1:{}/movie.mp4?token=SECRET",
        origin.port
    );
    let plan = [(0i64, 64i64), (80, 64), (400, 200), (-64, 64)];
    let expected = expected_reads(&data, &plan);

    let ctx = Context::background();
    let f = match open(&ctx, &url, Some(&client), &[with_window(64)]) {
        Ok(f) => f,
        Err(e) => panic!("Rust open over h2: {e}"),
    };
    let rust = planned_reads(f.as_ref(), &plan);
    let _ = f.close();
    let rust_hits = origin.hits(&Client::in_process());
    assert_eq!(rust, expected, "Rust h2 reads");

    let at = origin.len();
    let go = run_go_httpfile(
        std::slice::from_ref(&url),
        &[
            ("VOD_GO_TLS_CA_FILE", ca.as_str()),
            ("VOD_GO_READS", "0:64,80:64,400:200,-64:64"),
        ],
    );
    let go_reads = go_child_reads(&go);
    assert_eq!(go_reads, expected, "Go h2 reads: {:?}", go.lines);
    let markers = Markers::new()
        .port(origin.port)
        .path("/movie.mp4?token=SECRET");
    let go_hits = &origin.hits_since_matching(at, &markers);

    // 4 requests per client: open, the refill at 80, the over-window read at
    // 400 and the tail read at 936 (the first read is served by the window).
    assert_eq!(rust_hits.len(), 4, "Rust h2 origin hits: {rust_hits:?}");
    assert_eq!(go_hits.len(), 4, "Go h2 origin hits: {go_hits:?}");
    assert_h2_hits(&rust_hits);
    assert_h2_hits(go_hits);

    for hits in [&rust_hits, go_hits] {
        assert_eq!(hits[0].header("range"), "bytes=0-63");
        assert_eq!(hits[0].header("if-match"), "", "open sent If-Match");
        assert_eq!(hits[1].header("range"), "bytes=80-143");
        assert_eq!(hits[2].header("range"), "bytes=400-599");
        assert_eq!(hits[3].header("range"), "bytes=936-999");
        for hit in &hits[1..] {
            assert_eq!(
                hit.header("if-match"),
                "\"v1\"",
                "a refill did not forward the strong ETag over h2: {hit:?}"
            );
        }
    }

    // Known residual, pinned so it cannot drift silently: Go's HTTP/2
    // transport supplies `Go-http-client/2.0` when the request has no explicit
    // User-Agent, while reqwest has one fixed client-level UA matching Go's
    // HTTP/1 default (`Go-http-client/1.1`). The UA is written before ALPN is
    // known, so reqwest cannot choose it per negotiated protocol.
    for hit in &rust_hits {
        assert_eq!(hit.header("user-agent"), "Go-http-client/1.1", "{hit:?}");
    }
    for hit in go_hits {
        assert_eq!(hit.header("user-agent"), "Go-http-client/2.0", "{hit:?}");
    }
}

/// A redirect is followed over h2: both hops are HTTP/2 requests and both
/// clients end with the final origin's bytes.
#[test]
fn h2_tls_origin_redirects_match_go() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(_) = go_httpfile_oracle_or_skip("h2_tls_origin_redirects_match_go") else {
        return;
    };
    let data = test_data(1000);
    let final_origin = H2Origin::start(
        data.clone(),
        tls_testdata::LEAF_PEM,
        tls_testdata::LEAF_KEY_PEM,
        &["h2"],
        |_| H2Reply::Range,
    );
    let location = final_origin.url("127.0.0.1", "/final.mp4?token=SECRET");
    let start_origin = H2Origin::start(
        Vec::new(),
        tls_testdata::LEAF_PEM,
        tls_testdata::LEAF_KEY_PEM,
        &["h2"],
        move |hit| {
            if hit.target.starts_with("/start.mp4") {
                H2Reply::Redirect(location.clone())
            } else {
                H2Reply::Range
            }
        },
    );
    let ca = test_ca_env();
    let client = HttpClient::new_with_test_roots(vec![test_root_der()]);
    let url = start_origin.url("127.0.0.1", "/start.mp4?token=SECRET");
    let plan = [(0i64, 64i64)];

    let ctx = Context::background();
    let f = match open(&ctx, &url, Some(&client), &[with_window(64)]) {
        Ok(f) => f,
        Err(e) => panic!("Rust open over an h2 redirect: {e}"),
    };
    let rust = planned_reads(f.as_ref(), &plan);
    let _ = f.close();
    let rust_start_hits = start_origin.hits(&Client::in_process());
    let rust_final_hits = final_origin.hits(&Client::in_process());
    assert_eq!(rust, expected_reads(&data, &plan), "Rust h2 redirect read");

    let start_at = start_origin.len();
    let final_at = final_origin.len();
    let go = run_go_httpfile(
        std::slice::from_ref(&url),
        &[
            ("VOD_GO_TLS_CA_FILE", ca.as_str()),
            ("VOD_GO_READS", "0:64"),
        ],
    );
    assert_eq!(
        go_child_reads(&go),
        expected_reads(&data, &plan),
        "Go h2 redirect read: {:?}",
        go.lines
    );
    let go_start_hits = &start_origin.hits_since_matching(
        start_at,
        &Markers::new()
            .port(start_origin.port)
            .path("/start.mp4?token=SECRET"),
    );
    let go_final_hits = &final_origin.hits_since_matching(
        final_at,
        &Markers::new()
            .port(final_origin.port)
            .path("/final.mp4?token=SECRET"),
    );

    for hits in [&rust_start_hits, go_start_hits] {
        assert_eq!(hits.len(), 1, "start origin hits: {hits:?}");
        assert_eq!(hits[0].alpn, "h2", "{hits:?}");
        assert_eq!(hits[0].version, "HTTP/2.0", "{hits:?}");
        assert_eq!(hits[0].target, "/start.mp4?token=SECRET");
        assert_eq!(hits[0].header("range"), "bytes=0-63");
    }
    for hits in [&rust_final_hits, go_final_hits] {
        assert_eq!(hits.len(), 1, "final origin hits: {hits:?}");
        assert_eq!(hits[0].alpn, "h2", "{hits:?}");
        assert_eq!(hits[0].version, "HTTP/2.0", "{hits:?}");
        assert_eq!(hits[0].target, "/final.mp4?token=SECRET");
        assert_eq!(hits[0].header("range"), "bytes=0-63");
    }
}

/// An origin that offers only http/1.1 still works: offering h2 does not cost
/// HTTP/1 compatibility, and both clients negotiate down to it. This is the
/// control for the h2-only tests, which would fail a client that cannot speak
/// h2 at all.
#[test]
fn tls_origin_without_h2_still_uses_http1_match_go() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(_) = go_httpfile_oracle_or_skip("tls_origin_without_h2_still_uses_http1_match_go")
    else {
        return;
    };
    let data = test_data(1000);
    let origin = H2Origin::start(
        data.clone(),
        tls_testdata::LEAF_PEM,
        tls_testdata::LEAF_KEY_PEM,
        &["http/1.1"],
        |_| H2Reply::Range,
    );
    let ca = test_ca_env();
    let client = HttpClient::new_with_test_roots(vec![test_root_der()]);
    let url = format!(
        "https://user:pass@127.0.0.1:{}/movie.mp4?token=SECRET",
        origin.port
    );
    let plan = [(0i64, 64i64), (80, 64)];
    let expected = expected_reads(&data, &plan);

    let ctx = Context::background();
    let f = match open(&ctx, &url, Some(&client), &[with_window(64)]) {
        Ok(f) => f,
        Err(e) => panic!("Rust open over an h1-only TLS origin: {e}"),
    };
    let rust = planned_reads(f.as_ref(), &plan);
    let _ = f.close();
    let rust_hits = origin.hits(&Client::in_process());
    assert_eq!(rust, expected, "Rust h1 reads");

    let at = origin.len();
    let go = run_go_httpfile(
        std::slice::from_ref(&url),
        &[
            ("VOD_GO_TLS_CA_FILE", ca.as_str()),
            ("VOD_GO_READS", "0:64,80:64"),
        ],
    );
    assert_eq!(go_child_reads(&go), expected, "Go h1 reads: {:?}", go.lines);
    let go_hits = &origin.hits_since_matching(
        at,
        &Markers::new()
            .port(origin.port)
            .path("/movie.mp4?token=SECRET"),
    );

    assert_eq!(rust_hits.len(), 2, "Rust h1 origin hits: {rust_hits:?}");
    assert_eq!(go_hits.len(), 2, "Go h1 origin hits: {go_hits:?}");
    for hits in [&rust_hits, go_hits] {
        assert_eq!(hits[0].header("range"), "bytes=0-63");
        assert_eq!(hits[1].header("range"), "bytes=80-143");
    }
    for hit in rust_hits.iter().chain(go_hits) {
        assert_eq!(hit.alpn, "http/1.1", "{hit:?}");
        assert_eq!(hit.version, "HTTP/1.1", "{hit:?}");
        assert_eq!(
            hit.header("user-agent"),
            "Go-http-client/1.1",
            "the HTTP/1.1 user agent is the shared default: {hit:?}"
        );
        assert_eq!(
            hit.header("authorization"),
            "Basic dXNlcjpwYXNz",
            "URL userinfo did not become Authorization over h1: {hit:?}"
        );
    }
}

/// `http.Client.Timeout` is a deadline over the h2 response head too: a server
/// that accepts the stream and never answers is a timeout on both clients, not
/// a hang.
#[test]
fn h2_tls_origin_deadline_matches_go() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(_) = go_httpfile_oracle_or_skip("h2_tls_origin_deadline_matches_go") else {
        return;
    };
    let origin = H2Origin::start(
        test_data(1000),
        tls_testdata::LEAF_PEM,
        tls_testdata::LEAF_KEY_PEM,
        &["h2"],
        |_| H2Reply::Stall,
    );
    let ca = test_ca_env();
    let client = HttpClient::new_with_test_roots(vec![test_root_der()])
        .with_test_timeout(Duration::from_millis(250));
    let url = origin.url("127.0.0.1", "/movie.mp4?token=SECRET");
    let ctx = Context::background();

    let started = Instant::now();
    let err = match open(&ctx, &url, Some(&client), &[with_window(64)]) {
        Ok(_) => panic!("Rust open over a stalled h2 origin succeeded"),
        Err(e) => e,
    };
    assert_eq!(error_kind(&err), "deadline", "Rust: {err}");
    let bound = crate::test_support::prompt_bound(Duration::from_millis(250));
    assert!(
        started.elapsed() < bound,
        "Rust h2 timeout took {:?}, past {bound:?}",
        started.elapsed()
    );
    let rust_hits = origin.count(&Client::in_process());
    assert_eq!(rust_hits, 1, "Rust did not send exactly one h2 request");

    let at = origin.len();
    let go = run_go_httpfile(
        std::slice::from_ref(&url),
        &[
            ("VOD_GO_TLS_CA_FILE", ca.as_str()),
            ("VOD_PROXY_CHILD_TIMEOUT_MS", "250"),
        ],
    );
    assert_eq!(
        error_kinds(&go),
        vec![(0, "deadline".to_string())],
        "Go h2 timeout: {:?}",
        go.lines
    );
    let markers = Markers::new()
        .port(origin.port)
        .path("/movie.mp4?token=SECRET");
    let go_hits = origin.hits_since_matching(at, &markers);
    assert_eq!(go_hits.len(), 1, "Go h2 request count: {go_hits:?}");
    assert_h2_stalled(&go_hits);
}

fn assert_h2_stalled(hits: &[H2Hit]) {
    for hit in hits {
        assert_eq!(hit.alpn, "h2", "stalled hit was not h2: {hit:?}");
        assert_eq!(
            hit.version, "HTTP/2.0",
            "stalled hit was not an HTTP/2 request: {hit:?}"
        );
        assert_eq!(hit.header("range"), "bytes=0-63");
    }
}

/// h2 survives a CONNECT tunnel: the ordinary route reaches the origin through
/// a plain HTTPS proxy, negotiates h2 inside the tunnel, and keeps both the
/// proxy credential on the tunnel and the origin credential inside it.
#[test]
fn h2_tls_origin_through_connect_proxy_matches_go() {
    // Spawns Go-oracle/Rust-child processes and test servers: one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(_) = go_httpfile_oracle_or_skip("h2_tls_origin_through_connect_proxy_matches_go")
    else {
        return;
    };
    let data = test_data(1000);
    let origin = H2Origin::start(
        data.clone(),
        tls_testdata::MISMATCH_PEM,
        tls_testdata::MISMATCH_KEY_PEM,
        &["h2"],
        |_| H2Reply::Range,
    );
    let proxy = ForwardProxy::start_tunnelling(origin.addr(), HashMap::new());
    let ca = test_ca_env();
    let url = format!(
        "https://user:pass@other.test:{}/movie.mp4?token=SECRET",
        origin.port
    );
    let proxy_url = proxy.url();

    let at = (proxy.len(), origin.len());
    let rust = run_rust_child(
        std::slice::from_ref(&url),
        &[
            ("VOD_PROXY_CHILD_CA_FILE", ca.as_str()),
            ("HTTPS_PROXY", proxy_url.as_str()),
        ],
    );
    assert_eq!(
        outcomes(&rust),
        vec![(0, true, 64)],
        "Rust: {:?}",
        rust.lines
    );
    let client = Client::child(rust.peers.clone());
    let rust_proxy_hits = proxy.hits_since(at.0, &client);
    // The origin is reached through the proxy's tunnel, which the test process
    // opens.
    let rust_origin_hits = origin.hits_since(at.1, &Client::in_process());

    let go_at = (proxy.len(), origin.len());
    let go = run_go_httpfile(
        std::slice::from_ref(&url),
        &[
            ("VOD_GO_TLS_CA_FILE", ca.as_str()),
            ("HTTPS_PROXY", proxy_url.as_str()),
        ],
    );
    assert_eq!(outcomes(&go), vec![(0, true, 64)], "Go: {:?}", go.lines);
    let markers = Markers::new()
        .port(origin.port)
        .text("other.test")
        .path("/movie.mp4?token=SECRET");
    let go_proxy_hits = &proxy.hits_since_matching(go_at.0, &markers);
    let go_origin_hits = &origin.hits_since_matching(go_at.1, &markers);

    for hits in [&rust_proxy_hits, go_proxy_hits] {
        assert_eq!(hits.len(), 1, "proxy hits: {hits:?}");
        assert_eq!(hits[0].method, "CONNECT");
        assert_eq!(
            hits[0].target,
            format!("other.test:{}", origin.port),
            "CONNECT authority"
        );
        assert_eq!(hits[0].authorization, "", "a proxy credential was invented");
    }
    for hits in [&rust_origin_hits, go_origin_hits] {
        assert_eq!(hits.len(), 1, "origin hits: {hits:?}");
        let hit = &hits[0];
        assert_eq!(hit.alpn, "h2", "{hit:?}");
        assert_eq!(hit.version, "HTTP/2.0", "{hit:?}");
        assert_eq!(hit.target, "/movie.mp4?token=SECRET");
        assert_eq!(hit.header("range"), "bytes=0-63");
        assert_eq!(
            hit.header("authorization"),
            "Basic dXNlcjpwYXNz",
            "origin credentials did not survive the tunnel: {hit:?}"
        );
        assert_eq!(
            hit.header("proxy-authorization"),
            "",
            "proxy credentials leaked onto the h2 origin request: {hit:?}"
        );
    }
    // The User-Agent residual (see the range test) is visible through the
    // tunnel too: reqwest's fixed h1 spelling versus Go's h2 default.
    assert_eq!(
        rust_origin_hits[0].header("user-agent"),
        "Go-http-client/1.1"
    );
    assert_eq!(go_origin_hits[0].header("user-agent"), "Go-http-client/2.0");
}

// ---------------------------------------------------------------------------
// Go oracles
// ---------------------------------------------------------------------------

const GO_DECIDE: &str = r#"
package main

import (
	"fmt"
	"net/http"
	"os"
)

// Print httpproxy's decision for one URL as fields the Rust test can compare.
// The environment is this process's, so each case gets a fresh process and a
// fresh envProxyOnce.
func main() {
	req, err := http.NewRequest("GET", os.Args[1], nil)
	if err != nil {
		fmt.Println("badreq")
		return
	}
	u, err := http.ProxyFromEnvironment(req)
	if err != nil {
		fmt.Println("err")
		return
	}
	if u == nil {
		fmt.Println("nil")
		return
	}
	port := u.Port()
	if port == "" {
		switch u.Scheme {
		case "http":
			port = "80"
		case "https":
			port = "443"
		case "socks5":
			port = "1080"
		}
	}
	user, pass := "-", "-"
	if u.User != nil {
		user = u.User.Username()
		if p, ok := u.User.Password(); ok {
			pass = p
		}
	}
	fmt.Printf("url|%s|%s|%s|%s|%s\n", u.Scheme, u.Hostname(), port, user, pass)
}
"#;

const GO_FETCH: &str = r#"
package main

import (
	"fmt"
	"io"
	"net/http"
	"os"
	"strings"
)

// Get one or more URLs with http.DefaultClient (a zero-value Transport, so
// ProxyFromEnvironment). An optional second argument is set as NO_PROXY after
// the first request: the cached environment must ignore it.
func main() {
	urls := strings.Split(os.Args[1], ",")
	mutate := ""
	if len(os.Args) > 2 {
		mutate = os.Args[2]
	}
	for i, u := range urls {
		if i == 1 && mutate != "" {
			os.Setenv("NO_PROXY", mutate)
		}
		resp, err := http.Get(u)
		if err != nil {
			fmt.Printf("PROXYCHILD %d err %v\n", i, err)
			continue
		}
		body, readErr := io.ReadAll(io.LimitReader(resp.Body, 64))
		resp.Body.Close()
		if readErr != nil {
			fmt.Printf("PROXYCHILD %d err %v\n", i, readErr)
			continue
		}
		fmt.Printf("PROXYCHILD %d ok %d\n", i, len(body))
	}
}
"#;

const GO_REDIRECT: &str = r#"
package main

import (
	"context"
	"crypto/tls"
	"fmt"
	"io"
	"net/http"
	"os"
	"strconv"
	"time"
)

// Get one URL with a client that trusts the test's self-signed TLS origin.
// Proxy handling is still http.Transport's default ProxyFromEnvironment, so
// every redirect hop goes through the real oracle. The request is the shaped
// one httpfile makes (a ranged GET), so the headers a redirect forwards can be
// compared with the port's.
func main() {
	c := &http.Client{Transport: &http.Transport{
		Proxy:           http.ProxyFromEnvironment,
		TLSClientConfig: &tls.Config{InsecureSkipVerify: true},
	}}
	if s := os.Getenv("VOD_GO_REDIRECT_TIMEOUT_MS"); s != "" {
		ms, err := strconv.Atoi(s)
		if err == nil {
			c.Timeout = time.Duration(ms) * time.Millisecond
		}
	}
	ctx := context.Background()
	if s := os.Getenv("VOD_GO_REDIRECT_CANCEL_MS"); s != "" {
		ms, err := strconv.Atoi(s)
		if err == nil {
			var cancel context.CancelFunc
			ctx, cancel = context.WithCancel(ctx)
			defer cancel()
			time.AfterFunc(time.Duration(ms)*time.Millisecond, cancel)
		}
	}
	req, err := http.NewRequestWithContext(ctx, "GET", os.Args[1], nil)
	if err != nil {
		fmt.Printf("PROXYCHILD 0 err %v\n", err)
		return
	}
	req.Header.Set("Range", "bytes=0-63")
	start := time.Now()
	resp, err := c.Do(req)
	if err != nil {
		fmt.Printf("PROXYCHILD 0 err %v\n", err)
		fmt.Printf("PROXYCLOCK 0 %d\n", time.Since(start).Milliseconds())
		return
	}
	body, readErr := io.ReadAll(io.LimitReader(resp.Body, 64))
	resp.Body.Close()
	if readErr != nil {
		fmt.Printf("PROXYCHILD 0 err %v\n", readErr)
		fmt.Printf("PROXYCLOCK 0 %d\n", time.Since(start).Milliseconds())
		return
	}
	fmt.Printf("PROXYCHILD 0 ok %d\n", len(body))
	fmt.Printf("PROXYCLOCK 0 %d\n", time.Since(start).Milliseconds())
}
"#;

fn go_available() -> bool {
    Command::new("go")
        .arg("version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

const GO_HTTPFILE: &str = r#"
package main

import (
	"context"
	"crypto/tls"
	"crypto/x509"
	"errors"
	"fmt"
	"io"
	"net/http"
	"os"
	"strconv"
	"strings"
	"time"

	"vodoracle/internal/source/httpfile"
)

// Drive the repository's own Go httpfile through the protocol the Rust child
// uses. Error lines carry the class, not the text, because Go's and this port's
// transport diagnostics are worded differently by design.
func errorKind(err error) string {
	switch {
	case errors.Is(err, io.ErrUnexpectedEOF):
		return "unexpectedeof"
	case errors.Is(err, context.DeadlineExceeded):
		return "deadline"
	case errors.Is(err, context.Canceled):
		return "canceled"
	default:
		return "other"
	}
}

func main() {
	c := &http.Client{}
	// Error lines carry the exact text (which httpfile already redacts) when
	// VOD_GO_ERROR_TEXT is set, for tests that pin the wording as well as the
	// class.
	text := os.Getenv("VOD_GO_ERROR_TEXT") != ""
	errLine := func(i int, err error) string {
		if text {
			return fmt.Sprintf("PROXYCHILD %d err %v\n", i, err)
		}
		return fmt.Sprintf("PROXYCHILD %d err %s\n", i, errorKind(err))
	}
	// The raw-https parity tests trust exactly the CA in this file, matching the
	// Rust child's test-only root store. Without it, the transport keeps its
	// default (platform) roots, as Go's DefaultTransport does. The
	// TLSHandshakeTimeout knob reproduces Go's 10 s DefaultTransport bound
	// without waiting ten seconds; it is the same code path (httpError with
	// Timeout() true).
	//
	// Clone http.DefaultTransport rather than spelling a fresh Transport: the
	// default has ForceAttemptHTTP2 set, and a hand-built Transport with a
	// non-nil TLSClientConfig conservatively disables HTTP/2. The h2 oracle must
	// expose Go's real default ALPN (`h2, http/1.1`), not a downgraded one.
	caFile := os.Getenv("VOD_GO_TLS_CA_FILE")
	handshakeMS := os.Getenv("VOD_GO_TLS_HANDSHAKE_MS")
	if caFile != "" || handshakeMS != "" {
		transport := http.DefaultTransport.(*http.Transport).Clone()
		if caFile != "" {
			pem, err := os.ReadFile(caFile)
			if err != nil {
				fmt.Printf("PROXYCHILD 0 err other\n")
				return
			}
			pool := x509.NewCertPool()
			if !pool.AppendCertsFromPEM(pem) {
				fmt.Printf("PROXYCHILD 0 err other\n")
				return
			}
			transport.TLSClientConfig = &tls.Config{RootCAs: pool}
		}
		if handshakeMS != "" {
			if ms, err := strconv.Atoi(handshakeMS); err == nil {
				transport.TLSHandshakeTimeout = time.Duration(ms) * time.Millisecond
			}
		}
		c.Transport = transport
	}
	if s := os.Getenv("VOD_PROXY_CHILD_TIMEOUT_MS"); s != "" {
		if ms, err := strconv.Atoi(s); err == nil {
			c.Timeout = time.Duration(ms) * time.Millisecond
		}
	}
	ctx := context.Background()
	if s := os.Getenv("VOD_PROXY_CHILD_CANCEL_MS"); s != "" {
		if ms, err := strconv.Atoi(s); err == nil {
			var cancel context.CancelFunc
			ctx, cancel = context.WithCancel(ctx)
			defer cancel()
			time.AfterFunc(time.Duration(ms)*time.Millisecond, cancel)
		}
	}
	// An optional read plan overrides the single 64-byte read. Each entry is
	// `off:len`; a negative offset counts from the end. The Rust child has the
	// same plan so a ranged-read test can compare exact bytes over h1 or h2.
	var plan [][2]int64
	if spec := os.Getenv("VOD_GO_READS"); spec != "" {
		for _, item := range strings.Split(spec, ",") {
			offS, lenS, ok := strings.Cut(item, ":")
			if !ok {
				continue
			}
			off, err1 := strconv.ParseInt(offS, 10, 64)
			length, err2 := strconv.ParseInt(lenS, 10, 64)
			if err1 != nil || err2 != nil || length < 0 {
				continue
			}
			plan = append(plan, [2]int64{off, length})
		}
	}
	if len(plan) == 0 {
		plan = [][2]int64{{0, 64}}
	}
	specPresent := os.Getenv("VOD_GO_READS") != ""
	readErrKind := func(err error) string {
		switch {
		case err == nil:
			return "-"
		case errors.Is(err, io.EOF):
			return "eof"
		case errors.Is(err, context.DeadlineExceeded):
			return "deadline"
		case errors.Is(err, context.Canceled):
			return "canceled"
		default:
			return "other"
		}
	}
	for i, u := range strings.Split(os.Args[1], ",") {
		start := time.Now()
		func() {
			f, err := httpfile.Open(ctx, u, c, httpfile.WithWindow(64))
			if err != nil {
				fmt.Print(errLine(i, err))
				return
			}
			if !specPresent {
				// The original protocol, unchanged for every existing test.
				buf := make([]byte, 64)
				n, readErr := f.ReadAt(buf, 0)
				f.Close()
				if readErr != nil {
					fmt.Print(errLine(i, readErr))
					return
				}
				fmt.Printf("PROXYCHILD %d ok %d false\n", i, n)
				return
			}
			first := 0
			failed := false
			for j, r := range plan {
				off := r[0]
				if off < 0 {
					off += f.Size()
				}
				buf := make([]byte, r[1])
				n, readErr := f.ReadAt(buf, off)
				kind := readErrKind(readErr)
				fmt.Printf("READCHILD %d read %d %d %x %s\n", i, off, n, buf[:n], kind)
				if j == 0 {
					first = n
				}
				if kind != "-" && kind != "eof" {
					fmt.Print(errLine(i, readErr))
					failed = true
					break
				}
			}
			f.Close()
			if !failed {
				fmt.Printf("PROXYCHILD %d ok %d false\n", i, first)
			}
		}()
		fmt.Printf("PROXYCLOCK %d %d\n", i, time.Since(start).Milliseconds())
	}
}
"#;

/// The `go` directive for the oracle module, derived from the installed
/// toolchain (`go1.26.2` -> `1.26`). Build-time `GODEBUG` defaults, such as
/// `urlstrictcolons=1` for a `go 1.26` module, follow this directive; building
/// outside a module would use the old defaults and disagree with the Go the
/// port targets.
fn go_module_go_directive() -> Option<String> {
    let output = Command::new("go")
        .args(["env", "GOVERSION"])
        .output()
        .ok()?;
    let version = String::from_utf8(output.stdout).ok()?;
    let mut parts = version.trim().trim_start_matches("go").split('.');
    let major = parts.next()?;
    let minor = parts.next()?;
    if major.parse::<u32>().is_err() || minor.parse::<u32>().is_err() {
        return None;
    }
    Some(format!("{major}.{minor}"))
}

/// Build a stdlib-only Go oracle once per test process. None without Go.
fn go_oracle(name: &str, source: &str) -> Option<PathBuf> {
    static DECIDE: OnceLock<Option<PathBuf>> = OnceLock::new();
    static FETCH: OnceLock<Option<PathBuf>> = OnceLock::new();
    static REDIRECT: OnceLock<Option<PathBuf>> = OnceLock::new();
    let cell = match name {
        "decide" => &DECIDE,
        "redirect" => &REDIRECT,
        _ => &FETCH,
    };
    cell.get_or_init(|| {
        if !go_available() {
            return None;
        }
        let directive = go_module_go_directive()?;
        // A local module keeps the stdlib build offline and makes the
        // toolchain's per-module GODEBUG defaults apply.
        let dir = tempfile::Builder::new()
            .prefix("vod-proxy-oracle-")
            .tempdir()
            .ok()?;
        std::fs::write(
            dir.path().join("go.mod"),
            format!("module vodproxyoracle\n\ngo {directive}\n"),
        )
        .ok()?;
        let file = dir.path().join("main.go");
        std::fs::write(&file, source).ok()?;
        let bin = dir.path().join(name);
        let output = Command::new("go")
            .args(["build", "-o"])
            .arg(&bin)
            .arg(&file)
            .env("GOTOOLCHAIN", "local")
            .current_dir(dir.path())
            .output()
            .ok()?;
        if !output.status.success() {
            eprintln!(
                "go build of the {name} oracle failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            return None;
        }
        // Keep the binary for the rest of the test process.
        Some(dir.keep().join(name))
    })
    .clone()
}

/// The Go `httpfile` oracle is the repository's own Go package, copied from
/// `internal/source/` into a self-contained stdlib-only module (its one
/// in-module import is rewritten to the temp module path). That makes the
/// cross-check the shipped implementation rather than a paraphrase, and needs
/// no network: the repository's third-party modules are never imported.
fn go_httpfile_oracle() -> Option<PathBuf> {
    static CELL: OnceLock<Option<PathBuf>> = OnceLock::new();
    CELL.get_or_init(|| {
        if !go_available() {
            return None;
        }
        let directive = go_module_go_directive()?;
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(".");
        let source = std::fs::read_to_string(root.join("internal/source/source.go")).ok()?;
        let httpfile =
            std::fs::read_to_string(root.join("internal/source/httpfile/httpfile.go")).ok()?;
        let httpfile = httpfile.replace(
            "\"github.com/kownip/vod/internal/source\"",
            "\"vodoracle/internal/source\"",
        );
        let dir = tempfile::Builder::new()
            .prefix("vod-httpfile-oracle-")
            .tempdir()
            .ok()?;
        std::fs::create_dir_all(dir.path().join("internal/source/httpfile")).ok()?;
        std::fs::write(
            dir.path().join("go.mod"),
            format!("module vodoracle\n\ngo {directive}\n"),
        )
        .ok()?;
        std::fs::write(dir.path().join("internal/source/source.go"), source).ok()?;
        std::fs::write(
            dir.path().join("internal/source/httpfile/httpfile.go"),
            httpfile,
        )
        .ok()?;
        std::fs::write(dir.path().join("main.go"), GO_HTTPFILE).ok()?;
        let bin = dir.path().join("httpfile");
        let output = Command::new("go")
            .args(["build", "-o"])
            .arg(&bin)
            .arg(".")
            .env("GOTOOLCHAIN", "local")
            .env("GOPROXY", "off")
            .current_dir(dir.path())
            .output()
            .ok()?;
        if !output.status.success() {
            eprintln!(
                "go build of the httpfile oracle failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            return None;
        }
        Some(dir.keep().join("httpfile"))
    })
    .clone()
}

/// `VOD_REQUIRE_GO_ORACLE=1` makes an unavailable oracle a failure instead of
/// a skip, so a run can assert that the Go cross-check actually happened.
fn require_go_oracle() -> bool {
    std::env::var_os("VOD_REQUIRE_GO_ORACLE")
        .map(|v| !v.is_empty() && v != "0")
        .unwrap_or(false)
}

fn fail_or_skip(test: &str, oracle: &str) -> Option<PathBuf> {
    if require_go_oracle() {
        panic!("{test}: the {oracle} Go oracle is unavailable and VOD_REQUIRE_GO_ORACLE is set");
    }
    eprintln!("skipping {test}: no {oracle} Go oracle");
    None
}

fn go_oracle_or_skip(test: &str) -> Option<PathBuf> {
    match go_oracle("fetch", GO_FETCH) {
        Some(bin) => Some(bin),
        None => fail_or_skip(test, "fetch"),
    }
}

/// The redirect tests use the second Go child (TLS-trusting, real redirect
/// loop). A fetch-oracle gate would let them panic on a missing redirect
/// oracle, or silently skip the wrong dependency.
fn go_redirect_oracle_or_skip(test: &str) -> Option<PathBuf> {
    match go_oracle("redirect", GO_REDIRECT) {
        Some(bin) => Some(bin),
        None => fail_or_skip(test, "redirect"),
    }
}

/// The Go `httpfile` oracle is the shipped Go implementation; a missing Go tree
/// or toolchain is a skip unless `VOD_REQUIRE_GO_ORACLE=1`.
fn go_httpfile_oracle_or_skip(test: &str) -> Option<PathBuf> {
    match go_httpfile_oracle() {
        Some(bin) => Some(bin),
        None => fail_or_skip(test, "httpfile"),
    }
}
