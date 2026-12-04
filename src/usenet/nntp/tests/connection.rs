// Derived from InfiniDysk (MIT), https://github.com/infinidysk/infinidysk crates/nntp/tests/loopback.rs at aef7af05. See LICENSES/infinidysk-MIT.txt.
use std::time::{Duration, Instant};

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

use super::provider;
use crate::usenet::nntp::connection::{Connection, Endpoint};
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
