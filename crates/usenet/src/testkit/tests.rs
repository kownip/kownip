use std::sync::Arc;
use std::time::{Duration, Instant};

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::aws_lc_rs;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, SignatureScheme};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;

use super::{post, Impairment, LoopbackServer};
use crate::nntp::{BodyOpts, Workload};

async fn read_body_reply<R: tokio::io::AsyncBufRead + Unpin>(lines: &mut R) -> Vec<u8> {
    let mut header = String::new();
    lines.read_line(&mut header).await.unwrap();
    assert!(header.starts_with("222 "), "{header:?}");
    let mut out = Vec::new();
    loop {
        let mut line = Vec::new();
        let n = lines.read_until(b'\n', &mut line).await.unwrap();
        assert!(n > 0, "unexpected EOF in BODY");
        out.extend_from_slice(&line);
        if line == b".\r\n" {
            return out;
        }
    }
}

#[tokio::test]
async fn counters_hold_and_stall_track_requests() {
    let articles = post("t", "file.bin", b"hello-world", 1024);
    let id = articles[0].message_id.clone();
    let server = LoopbackServer::start(articles.clone()).await.unwrap();
    assert_eq!(server.body_commands(), 0);
    assert_eq!(server.stat_commands(), 0);

    let (arrived, release) = server.hold_article(&id);
    let client = super::client(&[&server], 1);

    let fetch = {
        let client = Arc::clone(&client);
        let id = id.clone();
        tokio::spawn(async move {
            client
                .body(&id, Workload::Stream, BodyOpts::default())
                .await
        })
    };

    arrived.await.unwrap();
    assert_eq!(server.body_commands(), 1);
    release.send(()).unwrap();
    assert_eq!(fetch.await.unwrap().unwrap().data.as_ref(), b"hello-world");

    client.stat(&id, Workload::Probe).await.unwrap();
    assert_eq!(server.stat_commands(), 1);

    server.stall_article(&id, 1, Duration::from_millis(40));
    assert_eq!(server.stalled(&id), 0);
    let start = Instant::now();
    client
        .body(&id, Workload::Stream, BodyOpts::default())
        .await
        .unwrap();
    assert!(start.elapsed() >= Duration::from_millis(30));
    assert_eq!(server.stalled(&id), 1);

    // Second request is not stalled because `times` was 1.
    client
        .body(&id, Workload::Stream, BodyOpts::default())
        .await
        .unwrap();
    assert_eq!(server.stalled(&id), 1);
    assert_eq!(server.body_commands(), 3);
}

#[tokio::test]
async fn start_impaired_delays_handshake_and_body() {
    let articles = post("imp", "file.bin", b"payload", 1024);
    let id = articles[0].message_id.clone();
    let impairment = Impairment {
        handshake_delay: Duration::from_millis(25),
        response_delay: Duration::from_millis(25),
        bandwidth: None,
        slow_start: None,
    };
    let server = LoopbackServer::start_impaired(articles, impairment)
        .await
        .unwrap();
    let client = super::client(&[&server], 1);
    let start = Instant::now();
    let body = client
        .body(&id, Workload::Stream, BodyOpts::default())
        .await
        .unwrap();
    assert_eq!(body.data.as_ref(), b"payload");
    assert!(start.elapsed() >= Duration::from_millis(40));
}

#[tokio::test]
async fn start_limited_rejects_excess_connections_with_502() {
    let server = LoopbackServer::start_limited([], 1).await.unwrap();
    let mut first = BufReader::new(TcpStream::connect(server.addr()).await.unwrap());
    let mut line = String::new();
    first.read_line(&mut line).await.unwrap();
    assert!(line.starts_with("200 "), "{line:?}");

    let mut second = BufReader::new(TcpStream::connect(server.addr()).await.unwrap());
    let mut rejected = String::new();
    second.read_line(&mut rejected).await.unwrap();
    assert!(rejected.starts_with("502 "), "{rejected:?}");
}

#[tokio::test]
async fn start_dropping_closes_after_configured_bodies() {
    let articles = post("drop", "file.bin", b"abcdef", 1024);
    let id = articles[0].message_id.clone();
    let server = LoopbackServer::start_dropping(articles, 1).await.unwrap();

    let stream = TcpStream::connect(server.addr()).await.unwrap();
    let (r, mut w) = stream.into_split();
    let mut lines = BufReader::new(r);
    let mut greeting = String::new();
    lines.read_line(&mut greeting).await.unwrap();
    assert!(greeting.starts_with("200 "));

    w.write_all(format!("BODY <{id}>\r\n").as_bytes())
        .await
        .unwrap();
    let _ = read_body_reply(&mut lines).await;

    w.write_all(format!("BODY <{id}>\r\n").as_bytes())
        .await
        .unwrap();
    let mut next = String::new();
    let n = lines.read_line(&mut next).await.unwrap();
    assert_eq!(n, 0, "expected connection close, got {next:?}");
}

#[tokio::test]
async fn start_stalling_and_midway_delay_nth_body() {
    let articles = post("st", "file.bin", &[7u8; 256], 512);
    let id = articles[0].message_id.clone();

    let server = LoopbackServer::start_stalling(articles.clone(), 0, Duration::from_millis(40))
        .await
        .unwrap();
    let client = super::client(&[&server], 1);
    let start = Instant::now();
    client
        .body(&id, Workload::Stream, BodyOpts::default())
        .await
        .unwrap();
    assert!(start.elapsed() >= Duration::from_millis(30));

    let midway = LoopbackServer::start_stalling_midway(articles, 0, Duration::from_millis(40))
        .await
        .unwrap();
    let client = super::client(&[&midway], 1);
    let start = Instant::now();
    let body = client
        .body(&id, Workload::Stream, BodyOpts::default())
        .await
        .unwrap();
    assert_eq!(body.data.as_ref(), &[7u8; 256]);
    assert!(start.elapsed() >= Duration::from_millis(30));
}

#[tokio::test]
async fn refuse_and_resume_toggle_listening() {
    let server = LoopbackServer::start([]).await.unwrap();
    let addr = server.addr();

    server.refuse().await;
    assert!(TcpStream::connect(addr).await.is_err());

    server.resume().await.unwrap();
    let mut stream = BufReader::new(TcpStream::connect(addr).await.unwrap());
    let mut greeting = String::new();
    stream.read_line(&mut greeting).await.unwrap();
    assert!(greeting.starts_with("200 "), "{greeting:?}");
}

#[derive(Debug)]
struct AcceptAnyCert;

impl ServerCertVerifier for AcceptAnyCert {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        aws_lc_rs::default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

#[tokio::test]
async fn start_tls_accepts_tls_connections() {
    let articles = post("tls", "file.bin", b"secret-bytes", 1024);
    let id = articles[0].message_id.clone();
    let server = LoopbackServer::start_tls(articles).await.unwrap();

    let config = ClientConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(AcceptAnyCert))
        .with_no_client_auth();
    let connector = TlsConnector::from(Arc::new(config));

    let tcp = TcpStream::connect(server.addr()).await.unwrap();
    let tls = connector
        .connect(ServerName::try_from("localhost").unwrap(), tcp)
        .await
        .unwrap();
    let (r, mut w) = tokio::io::split(tls);
    let mut lines = BufReader::new(r);

    let mut greeting = String::new();
    lines.read_line(&mut greeting).await.unwrap();
    assert!(greeting.starts_with("200 "), "{greeting:?}");

    w.write_all(format!("STAT <{id}>\r\nBODY <{id}>\r\nQUIT\r\n").as_bytes())
        .await
        .unwrap();
    let mut stat = String::new();
    lines.read_line(&mut stat).await.unwrap();
    assert!(stat.starts_with("223 "), "{stat:?}");

    let body_wire = read_body_reply(&mut lines).await;
    assert!(!body_wire.is_empty());

    let mut quit = String::new();
    lines.read_line(&mut quit).await.unwrap();
    assert!(quit.starts_with("205 "), "{quit:?}");
}
