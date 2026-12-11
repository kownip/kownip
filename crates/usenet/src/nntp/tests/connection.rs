// Derived from InfiniDysk (MIT), https://github.com/infinidysk/infinidysk crates/nntp/tests/loopback.rs at aef7af05. See LICENSES/infinidysk-MIT.txt.
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

use super::provider;
use crate::nntp::connection::{Connection, Endpoint};
use crate::nntp::{Error, Secret};

fn endpoint(port: u16, password: &str, timeout: Duration) -> Endpoint {
    let provider = crate::nntp::Provider {
        user: "user".to_owned(),
        secret: Secret::new(password.to_owned()),
        ..provider(port, 0)
    };
    Endpoint::new(&provider, timeout).unwrap()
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
