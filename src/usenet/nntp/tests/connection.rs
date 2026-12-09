// Derived from InfiniDysk (MIT), https://github.com/infinidysk/infinidysk crates/nntp/tests/loopback.rs at aef7af05. See LICENSES/infinidysk-MIT.txt.
use std::sync::Arc;
use std::time::{Duration, Instant};

use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

use super::provider;
use crate::usenet::nntp::connection::{Connection, Endpoint};
use crate::usenet::nntp::tls;
use crate::usenet::nntp::{Error, Secret};
use crate::usenet::testkit::{Article, Corpus, LoopbackServer};

const ARTICLE_SIZE: usize = 64 * 1024;

fn endpoint(port: u16, password: &str, timeout: Duration) -> Endpoint {
    let provider = crate::usenet::nntp::Provider {
        user: "user".to_owned(),
        secret: Secret::new(password.to_owned()),
        ..provider(port, 0)
    };
    Endpoint::new(&provider, timeout).unwrap()
}

fn corpus_with_corrupt_crc() -> (Corpus, Vec<Article>) {
    let corpus = Corpus::generate(1025, 3, ARTICLE_SIZE);
    let mut corrupt = corpus.articles[0].clone();
    corrupt.message_id = "corrupt@loopback".into();
    let at = corrupt
        .wire
        .windows(7)
        .position(|w| w == b"pcrc32=")
        .unwrap()
        + 7;
    corrupt.wire[at] = if corrupt.wire[at] == b'0' { b'1' } else { b'0' };
    let mut articles = corpus.articles.clone();
    articles.push(corrupt);
    (corpus, articles)
}

#[tokio::test]
async fn pipelined_bodies_over_plain_tcp() {
    let (corpus, articles) = corpus_with_corrupt_crc();
    let server = LoopbackServer::start(articles).await.unwrap();
    let endpoint = endpoint(server.addr().port(), "pass", Duration::from_secs(5));
    let mut conn = Connection::connect(&endpoint).await.unwrap();

    conn.send_body("missing@loopback").unwrap();
    conn.send_body("corrupt@loopback").unwrap();
    for article in &corpus.articles {
        conn.send_body(&article.message_id).unwrap();
    }
    conn.flush().await.unwrap();

    let missing = conn.read_body().await.unwrap_err();
    assert!(matches!(missing, Error::NotFound), "{missing:?}");
    let corrupt = conn.read_body().await.unwrap_err();
    assert!(matches!(corrupt, Error::CrcMismatch { .. }), "{corrupt:?}");
    assert!(missing.is_connection_reusable() && corrupt.is_connection_reusable());

    for index in 0..corpus.articles.len() {
        let body = conn.read_body().await.unwrap();
        let start = index * ARTICLE_SIZE;
        assert_eq!(body.offset, start as u64);
        assert_eq!(body.file_size, corpus.data.len() as u64);
        assert_eq!(body.data, corpus.data[start..start + ARTICLE_SIZE]);
    }
    assert_eq!(conn.pending(), 0);
}

#[tokio::test]
async fn rejected_login_explains_itself() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (read, mut write) = stream.into_split();
        write.write_all(b"200 ready\r\n").await.unwrap();
        let mut lines = BufReader::new(read).lines();
        while let Some(line) = lines.next_line().await.unwrap() {
            let reply: &[u8] = if line.contains("PASS") {
                b"481 Authentication failed\r\n"
            } else {
                b"381 Password required\r\n"
            };
            write.write_all(reply).await.unwrap();
        }
    });
    let endpoint = endpoint(port, "wrong", Duration::from_secs(5));
    let Err(error) = Connection::connect(&endpoint).await else {
        panic!("a rejected login fails the connect")
    };
    assert!(
        matches!(error, Error::AuthRejected { code: 481, .. }),
        "{error:?}"
    );
    assert_eq!(
        error.connect_problem(),
        "The server rejected the username or password: 481 Authentication failed"
    );
}

#[tokio::test]
async fn a_handshake_ends_by_the_connect_deadline() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    // Each step answers inside the 500 ms read timeout, but PASS is never answered.
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (read, mut write) = stream.into_split();
        let mut read = BufReader::new(read);
        tokio::time::sleep(Duration::from_millis(400)).await;
        write.write_all(b"200 ready\r\n").await.unwrap();
        let mut line = String::new();
        read.read_line(&mut line).await.unwrap();
        assert!(line.starts_with("AUTHINFO USER "));
        tokio::time::sleep(Duration::from_millis(400)).await;
        let _ = write.write_all(b"381 password required\r\n").await;
        // The client gives up: the rest of the stream ends, PASS or not.
        let mut rest = Vec::new();
        let _ = read.read_to_end(&mut rest).await;
    });
    let endpoint = endpoint(port, "pass", Duration::from_millis(500));

    let started = Instant::now();
    let result = Connection::connect(&endpoint).await;
    let elapsed = started.elapsed();
    assert!(matches!(result, Err(Error::Timeout)), "{:?}", result.err());
    // Per step this took 400 + 400 + 500 ms.
    assert!(elapsed < Duration::from_millis(1000), "{elapsed:?}");
    tokio::time::timeout(Duration::from_secs(5), server)
        .await
        .expect("the partial connection is closed")
        .unwrap();
}

#[test]
fn the_secret_never_shows_in_debug_output() {
    let provider = crate::usenet::nntp::Provider {
        secret: Secret::new("hunter2".to_owned()),
        ..provider(119, 0)
    };
    assert!(!format!("{provider:?}").contains("hunter2"));
}

/// A test certificate authority named `name`.
fn authority(name: &str) -> rcgen::CertifiedIssuer<'static, rcgen::KeyPair> {
    let mut params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
    params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    params
        .distinguished_name
        .push(rcgen::DnType::CommonName, name);
    rcgen::CertifiedIssuer::self_signed(params, rcgen::KeyPair::generate().unwrap()).unwrap()
}

/// A server certificate for `name` issued by `ca`, with its key.
fn server_certificate(
    ca: &rcgen::CertifiedIssuer<'static, rcgen::KeyPair>,
    name: &str,
) -> (CertificateDer<'static>, PrivateKeyDer<'static>) {
    let key = rcgen::KeyPair::generate().unwrap();
    let cert = rcgen::CertificateParams::new(vec![name.to_owned()])
        .unwrap()
        .signed_by(&key, &**ca)
        .unwrap();
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der()));
    (cert.der().clone(), key)
}

/// An NNTP server over implicit TLS on `127.0.0.1` that presents `cert` and answers
/// DATE and QUIT. A connection whose handshake fails is dropped.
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
                let Ok(stream) = acceptor.accept(tcp).await else {
                    return;
                };
                let (read, mut write) = tokio::io::split(stream);
                write.write_all(b"200 ready\r\n").await.unwrap();
                let mut lines = BufReader::new(read).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let reply: &[u8] = match line.as_str() {
                        "DATE" => b"111 20261209000000\r\n",
                        "QUIT" => b"205 bye\r\n",
                        _ => b"500 what\r\n",
                    };
                    write.write_all(reply).await.unwrap();
                }
            });
        }
    });
    port
}

/// Connects over TLS to `127.0.0.1:port`, trusting only `ca`.
async fn connect_tls(
    port: u16,
    ca: &rcgen::CertifiedIssuer<'static, rcgen::KeyPair>,
) -> Result<Connection, Error> {
    let provider = crate::usenet::nntp::Provider {
        tls: true,
        ..provider(port, 0)
    };
    let mut roots = rustls::RootCertStore::empty();
    roots.add(ca.der().clone()).unwrap();
    let endpoint = Endpoint::with_tls(&provider, Duration::from_secs(5), || {
        tls::client_config_with(roots)
    })
    .unwrap();
    Connection::connect(&endpoint).await
}

/// The certificate problem that ended a TLS connect.
fn certificate_error(result: Result<Connection, Error>) -> rustls::CertificateError {
    let Err(Error::Io(error)) = result else {
        panic!("the handshake must fail on the certificate");
    };
    match error
        .get_ref()
        .and_then(|e| e.downcast_ref::<rustls::Error>())
    {
        Some(rustls::Error::InvalidCertificate(problem)) => problem.clone(),
        other => panic!("not a certificate error: {other:?} ({error})"),
    }
}

#[tokio::test]
async fn tls_handshake_with_a_trusted_certificate() {
    let ca = authority("kownip test CA");
    let (cert, key) = server_certificate(&ca, "127.0.0.1");
    let port = tls_server(cert, key).await;
    let mut conn = connect_tls(port, &ca).await.unwrap();
    conn.keepalive().await.unwrap();
}

#[tokio::test]
async fn tls_refuses_a_certificate_from_an_unknown_issuer() {
    let (trusted, other) = (authority("kownip test CA"), authority("another CA"));
    let (cert, key) = server_certificate(&other, "127.0.0.1");
    let port = tls_server(cert, key).await;
    assert_eq!(
        certificate_error(connect_tls(port, &trusted).await),
        rustls::CertificateError::UnknownIssuer
    );
}

#[tokio::test]
async fn tls_refuses_a_certificate_for_another_name() {
    let ca = authority("kownip test CA");
    let (cert, key) = server_certificate(&ca, "news.example.test");
    let port = tls_server(cert, key).await;
    let problem = certificate_error(connect_tls(port, &ca).await);
    assert!(
        matches!(
            problem,
            rustls::CertificateError::NotValidForName
                | rustls::CertificateError::NotValidForNameContext { .. }
        ),
        "{problem:?}"
    );
}
