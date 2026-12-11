// Derived from InfiniDysk (MIT), https://github.com/infinidysk/infinidysk crates/nntp/tests/pool.rs at aef7af05. See LICENSES/infinidysk-MIT.txt.
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

use super::pool_with;
use crate::nntp::downloads::Downloads;
use crate::nntp::pool::PoolConfig;

const DOWNLOADS: usize = 64;

fn config(max_connections: usize, pipeline_depth: usize, idle_timeout: Duration) -> PoolConfig {
    PoolConfig {
        max_connections,
        pipeline_depth,
        idle_timeout,
        min_connections: 0,
    }
}

#[tokio::test]
async fn connects_that_succeed_after_a_refusal_raise_the_limit_again() {
    // Answers STAT, except that the first command on any connection drops it.
    async fn serve(stream: TcpStream, dropped: Arc<AtomicBool>) {
        let mut stream = BufReader::new(stream);
        stream.get_mut().write_all(b"200 ready\r\n").await.unwrap();
        let mut line = String::new();
        while stream.read_line(&mut line).await.unwrap_or(0) > 0 {
            if !dropped.swap(true, Ordering::SeqCst) {
                return;
            }
            stream
                .get_mut()
                .write_all(b"223 0 <a@test>\r\n")
                .await
                .unwrap();
            line.clear();
        }
    }

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let accepted = Arc::new(AtomicUsize::new(0));
    let dropped = Arc::new(AtomicBool::new(false));
    let server = tokio::spawn({
        let (accepted, dropped) = (Arc::clone(&accepted), Arc::clone(&dropped));
        async move {
            let mut pending = Vec::new();
            for _ in 0..4 {
                pending.push(listener.accept().await.unwrap().0);
                accepted.fetch_add(1, Ordering::SeqCst);
            }
            // One is refused while the other three are still waiting for their greeting.
            let mut refused = pending.remove(0);
            refused
                .write_all(b"502 too many connections\r\n")
                .await
                .unwrap();
            let _ = refused.read(&mut [0]).await;
            for stream in pending {
                tokio::spawn(serve(stream, Arc::clone(&dropped)));
            }
            loop {
                let stream = listener.accept().await.unwrap().0;
                accepted.fetch_add(1, Ordering::SeqCst);
                tokio::spawn(serve(stream, Arc::clone(&dropped)));
            }
        }
    });
    let pool = pool_with(
        port,
        config(4, 2, Duration::from_secs(30)),
        Downloads::new(DOWNLOADS, 0),
    );

    let wait = Duration::from_secs(3);
    tokio::time::timeout(wait, pool.prewarm(4)).await.unwrap();
    // One of the three connections drops; the request is retried on another.
    tokio::time::timeout(wait, pool.stat("a@test"))
        .await
        .unwrap()
        .unwrap();
    tokio::time::timeout(wait, pool.prewarm(3)).await.unwrap();
    server.abort();
    assert_eq!(
        accepted.load(Ordering::SeqCst),
        5,
        "three connects succeeded, so the dropped one is replaced"
    );
}
