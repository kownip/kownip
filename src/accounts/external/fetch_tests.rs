use std::collections::HashMap;

use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;

use super::*;

/// Names to addresses, for tests; an unknown name does not resolve.
struct Names(HashMap<&'static str, IpAddr>);

#[async_trait::async_trait]
impl Lookup for Names {
    async fn lookup(&self, host: &str) -> std::io::Result<Vec<IpAddr>> {
        match self.0.get(host) {
            Some(ip) => Ok(vec![*ip]),
            None => Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "no such name",
            )),
        }
    }
}

fn names(pairs: &[(&'static str, &str)]) -> Arc<dyn Lookup> {
    Arc::new(Names(
        pairs
            .iter()
            .map(|(name, ip)| (*name, ip.parse().unwrap()))
            .collect(),
    ))
}

fn loopback() -> Arc<dyn Lookup> {
    names(&[("auth.test", "127.0.0.1"), ("keys.test", "127.0.0.1")])
}

/// Answers every connection on 127.0.0.1 with `answer` (raw HTTP), or
/// with nothing at all when `answer` is empty.
async fn server(answer: Vec<u8>) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut tcp, _)) = listener.accept().await {
            let answer = answer.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let _ = tcp.read(&mut buf).await;
                if answer.is_empty() {
                    tokio::time::sleep(Duration::from_secs(30)).await;
                    return;
                }
                let _ = tcp.write_all(&answer).await;
            });
        }
    });
    port
}

fn ok(body: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

fn get(url: &str) -> http::Request<Vec<u8>> {
    http::Request::get(url).body(Vec::new()).unwrap()
}

async fn fetch(client: &ProviderClient, url: &str) -> Result<http::Response<Vec<u8>>, FetchError> {
    client.send(get(url)).await
}

#[tokio::test]
async fn a_home_network_issuer_over_plain_http_works_with_the_switch() {
    let port = server(ok("{}")).await;
    let issuer = format!("http://auth.test:{port}");
    let client = ProviderClient::with_lookup(&issuer, true, None, loopback()).unwrap();
    let answer = fetch(&client, &format!("{issuer}/x")).await.unwrap();
    assert_eq!(answer.status(), 200);
    assert_eq!(answer.body(), b"{}");
    // An IP literal on the home network works the same.
    let issuer = format!("http://127.0.0.1:{port}");
    let client = ProviderClient::with_lookup(&issuer, true, None, loopback()).unwrap();
    assert!(fetch(&client, &format!("{issuer}/x")).await.is_ok());
}

#[tokio::test]
async fn http_issuer_needs_the_switch() {
    let port = server(ok("{}")).await;
    let issuer = format!("http://auth.test:{port}");
    let client = ProviderClient::with_lookup(&issuer, false, None, loopback()).unwrap();
    assert_eq!(
        fetch(&client, &format!("{issuer}/x")).await.unwrap_err(),
        FetchError::InsecureHttp
    );
}

#[tokio::test]
async fn http_is_only_for_the_issuers_own_host() {
    let port = server(ok("{}")).await;
    let issuer = format!("http://auth.test:{port}");
    let client = ProviderClient::with_lookup(&issuer, true, None, loopback()).unwrap();
    for url in [
        format!("http://keys.test:{port}/x"),
        // Another port of the same host is another server.
        "http://auth.test:1/x".to_string(),
    ] {
        assert_eq!(
            fetch(&client, &url).await.unwrap_err(),
            FetchError::InsecureHttp,
            "{url}"
        );
    }
}

#[tokio::test]
async fn http_public_address_is_refused() {
    let issuer = "http://auth.test";
    let public = names(&[("auth.test", "203.0.113.5")]);
    let client = ProviderClient::with_lookup(issuer, true, None, public).unwrap();
    assert_eq!(
        fetch(&client, "http://auth.test/x").await.unwrap_err(),
        FetchError::RefusedAddress
    );
    let client = ProviderClient::with_lookup("http://203.0.113.5", true, None, loopback()).unwrap();
    assert_eq!(
        fetch(&client, "http://203.0.113.5/x").await.unwrap_err(),
        FetchError::RefusedAddress
    );
}

#[tokio::test]
async fn link_local_address_is_refused_even_for_the_issuer() {
    let metadata = names(&[("auth.test", "169.254.169.254")]);
    let client = ProviderClient::with_lookup("https://auth.test", false, None, metadata).unwrap();
    assert_eq!(
        fetch(&client, "https://auth.test/x").await.unwrap_err(),
        FetchError::RefusedAddress
    );
    let client =
        ProviderClient::with_lookup("https://169.254.169.254", false, None, loopback()).unwrap();
    assert_eq!(
        fetch(&client, "https://169.254.169.254/x")
            .await
            .unwrap_err(),
        FetchError::RefusedAddress
    );
}

#[tokio::test]
async fn other_hosts_must_be_public() {
    let lookup = names(&[("auth.test", "192.168.1.10"), ("keys.test", "10.0.0.1")]);
    let client = ProviderClient::with_lookup("https://auth.test", false, None, lookup).unwrap();
    for url in ["https://keys.test/jwks", "https://127.0.0.1/jwks"] {
        assert_eq!(
            fetch(&client, url).await.unwrap_err(),
            FetchError::RefusedAddress,
            "{url}"
        );
    }
}

#[tokio::test]
async fn resolver_checks_connect_addresses() {
    // A name that does not resolve is dns, not a refusal.
    let client = ProviderClient::with_lookup("https://auth.test", false, None, names(&[])).unwrap();
    assert_eq!(
        fetch(&client, "https://auth.test/x").await.unwrap_err(),
        FetchError::Dns
    );
}

#[tokio::test]
async fn redirects_are_not_followed() {
    let redirect =
        b"HTTP/1.1 302 Found\r\nlocation: http://169.254.169.254/\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
            .to_vec();
    let port = server(redirect).await;
    let issuer = format!("http://auth.test:{port}");
    let client = ProviderClient::with_lookup(&issuer, true, None, loopback()).unwrap();
    let answer = fetch(&client, &format!("{issuer}/x")).await.unwrap();
    assert_eq!(answer.status(), 302);
}

#[tokio::test]
async fn large_answers_are_refused() {
    let big = "x".repeat(MAX_BODY + 1);
    let port = server(ok(&big)).await;
    let issuer = format!("http://auth.test:{port}");
    let client = ProviderClient::with_lookup(&issuer, true, None, loopback()).unwrap();
    assert_eq!(
        fetch(&client, &format!("{issuer}/x")).await.unwrap_err(),
        FetchError::TooLarge
    );
    // Without a length the cap holds while reading.
    let chunked = format!(
        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\nconnection: close\r\n\r\n{big}"
    );
    let port = server(chunked.into_bytes()).await;
    let issuer = format!("http://auth.test:{port}");
    let client = ProviderClient::with_lookup(&issuer, true, None, loopback()).unwrap();
    assert_eq!(
        fetch(&client, &format!("{issuer}/x")).await.unwrap_err(),
        FetchError::TooLarge
    );
}

#[tokio::test]
async fn slow_provider_times_out() {
    let port = server(Vec::new()).await;
    let issuer = format!("http://auth.test:{port}");
    let client =
        ProviderClient::with_timeout(&issuer, true, None, loopback(), Duration::from_millis(200))
            .unwrap();
    assert_eq!(
        fetch(&client, &format!("{issuer}/x")).await.unwrap_err(),
        FetchError::Timeout
    );
}

/// A test certificate authority and a certificate for `auth.test` it issued.
fn certificates() -> (String, CertificateDer<'static>, PrivateKeyDer<'static>) {
    let mut params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
    params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    params
        .distinguished_name
        .push(rcgen::DnType::CommonName, "Home CA");
    let ca =
        rcgen::CertifiedIssuer::self_signed(params, rcgen::KeyPair::generate().unwrap()).unwrap();
    let key = rcgen::KeyPair::generate().unwrap();
    let cert = rcgen::CertificateParams::new(vec!["auth.test".to_owned()])
        .unwrap()
        .signed_by(&key, &*ca)
        .unwrap();
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der()));
    (pem(ca.der()), cert.der().clone(), key)
}

/// `der` as a PEM certificate (rcgen's own needs a feature moss leaves off).
fn pem(der: &[u8]) -> String {
    use base64::Engine as _;
    let text = base64::engine::general_purpose::STANDARD.encode(der);
    let lines: Vec<&str> = text
        .as_bytes()
        .chunks(64)
        .map(|c| std::str::from_utf8(c).expect("base64 is ascii"))
        .collect();
    format!(
        "-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----\n",
        lines.join("\n")
    )
}

/// An https server on 127.0.0.1 that presents `cert` and answers `{}`.
async fn tls_server(cert: CertificateDer<'static>, key: PrivateKeyDer<'static>) -> u16 {
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(vec![cert], key)
    .unwrap();
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((tcp, _)) = listener.accept().await {
            let acceptor = acceptor.clone();
            tokio::spawn(async move {
                let Ok(mut stream) = acceptor.accept(tcp).await else {
                    return;
                };
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf).await;
                let _ = stream.write_all(&ok("{}")).await;
                let _ = stream.shutdown().await;
            });
        }
    });
    port
}

#[tokio::test]
async fn private_ca_provider_works() {
    let (ca, cert, key) = certificates();
    let port = tls_server(cert, key).await;
    let issuer = format!("https://auth.test:{port}");
    let trusted = ProviderClient::with_lookup(&issuer, false, Some(&ca), loopback()).unwrap();
    let answer = fetch(&trusted, &format!("{issuer}/x")).await.unwrap();
    assert_eq!(answer.status(), 200);
    let untrusted = ProviderClient::with_lookup(&issuer, false, None, loopback()).unwrap();
    assert_eq!(
        fetch(&untrusted, &format!("{issuer}/x")).await.unwrap_err(),
        FetchError::Tls
    );
}

#[test]
fn ca_certificates_must_parse() {
    let (ca, _, _) = certificates();
    assert_eq!(parse_ca_cert(&ca).unwrap().len(), 1);
    for bad in [
        "",
        "hello",
        "-----BEGIN CERTIFICATE-----\nnot base64\n-----END CERTIFICATE-----\n",
    ] {
        assert!(parse_ca_cert(bad).is_err(), "{bad}");
    }
}

#[test]
fn address_classes() {
    for ip in [
        "169.254.169.254",
        "224.0.0.1",
        "255.255.255.255",
        "0.0.0.0",
        "fe80::1",
        "::",
        "::ffff:169.254.1.1",
        // 169.254.169.254 inside the other IPv6 forms that reach IPv4.
        "::ffff:0:a9fe:a9fe",
        "64:ff9b::a9fe:a9fe",
        "2002:a9fe:a9fe::1",
        // Teredo: server 203.0.113.5, client 169.254.169.254 (inverted).
        "2001:0:cb00:7105::5601:5601",
    ] {
        assert!(never(ip.parse().unwrap()), "{ip}");
    }
    for ip in [
        "192.168.1.10",
        "10.0.0.1",
        "100.64.0.1",
        "127.0.0.1",
        "::1",
        "fd00::1",
    ] {
        let ip: IpAddr = ip.parse().unwrap();
        assert!(home_network(ip) && !never(ip), "{ip}");
    }
    assert!(!home_network("203.0.113.5".parse().unwrap()));
}
