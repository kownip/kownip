// Derived from InfiniDysk (MIT), https://github.com/infinidysk/infinidysk crates/nntp/tests/pool.rs at aef7af05. See LICENSES/infinidysk-MIT.txt.
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinSet;

use super::{eventually, pool, pool_with, ARTICLE_SIZE};
use crate::usenet::nntp::downloads::Downloads;
use crate::usenet::nntp::pool::{health_reserve, Command, Pool, PoolConfig, Tag};
use crate::usenet::nntp::{Error, Workload};
use crate::usenet::testkit::{Corpus, Impairment, LoopbackServer};

const DOWNLOADS: usize = 64;

/// Fetches every article concurrently and checks each lands at its offset.
async fn fetch_all(pool: &Arc<Pool>, corpus: &Arc<Corpus>) {
    let mut tasks = JoinSet::new();
    for index in 0..corpus.articles.len() {
        let (pool, corpus) = (Arc::clone(pool), Arc::clone(corpus));
        tasks.spawn(async move {
            let body = pool.body(&corpus.articles[index].message_id).await.unwrap();
            let start = index * ARTICLE_SIZE;
            assert_eq!(body.offset, start as u64);
            assert_eq!(body.data, corpus.data[start..start + ARTICLE_SIZE]);
        });
    }
    while let Some(task) = tasks.join_next().await {
        task.unwrap();
    }
}

fn config(max_connections: usize, pipeline_depth: usize, idle_timeout: Duration) -> PoolConfig {
    PoolConfig {
        max_connections,
        pipeline_depth,
        idle_timeout,
        min_connections: 0,
    }
}

#[tokio::test]
async fn pool_stays_within_limits_and_survives_cancellation() {
    let corpus = Arc::new(Corpus::generate(1025, 48, ARTICLE_SIZE));
    let server = LoopbackServer::start(corpus.articles.clone())
        .await
        .unwrap();
    let downloads = Downloads::new(DOWNLOADS, 0);
    let config = config(3, 4, Duration::from_millis(200));
    let pool = Arc::new(pool_with(
        server.addr().port(),
        config,
        Arc::clone(&downloads),
    ));

    // Abandon requests at every stage; the connection must stay in sync.
    for wait in [0, 1, 2, 5] {
        let id = &corpus.articles[wait].message_id;
        let _ = tokio::time::timeout(Duration::from_micros(wait as u64 * 50), pool.body(id)).await;
    }
    fetch_all(&pool, &corpus).await;

    assert!(server.peak_connections() <= config.max_connections);
    assert_eq!(downloads.available_permits(), DOWNLOADS);
    eventually(config.idle_timeout * 10, "idle connections close", || {
        server.open_connections() == 0
    })
    .await;
    fetch_all(&pool, &corpus).await;
}

#[tokio::test]
async fn pool_pipelines_requests_on_each_connection() {
    let corpus = Arc::new(Corpus::generate(1025, 4, ARTICLE_SIZE));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let accepted = Arc::new(AtomicUsize::new(0));
    // Answers the first BODY after 200 ms, then nothing until the other three are in:
    // only a client that sends them without waiting for each reply gets an answer.
    tokio::spawn({
        let (corpus, accepted) = (Arc::clone(&corpus), Arc::clone(&accepted));
        async move {
            while let Ok((stream, _)) = listener.accept().await {
                accepted.fetch_add(1, Ordering::SeqCst);
                let corpus = Arc::clone(&corpus);
                tokio::spawn(async move {
                    let (read, mut write) = stream.into_split();
                    write.write_all(b"200 ready\r\n").await.unwrap();
                    let mut lines = BufReader::new(read).lines();
                    for batch in [1, 3] {
                        let mut ids = Vec::new();
                        while ids.len() < batch {
                            let line = lines.next_line().await.unwrap().unwrap();
                            let id = line.trim_start_matches("BODY <").trim_end_matches('>');
                            ids.push(id.to_owned());
                        }
                        if batch == 1 {
                            tokio::time::sleep(Duration::from_millis(200)).await;
                        }
                        for id in ids {
                            let article = corpus.articles.iter().find(|a| a.message_id == id);
                            let head = format!("222 0 <{id}> body follows\r\n");
                            write.write_all(head.as_bytes()).await.unwrap();
                            write.write_all(&article.unwrap().wire).await.unwrap();
                        }
                    }
                    while lines.next_line().await.unwrap_or(None).is_some() {}
                });
            }
        }
    });
    let downloads = Downloads::new(DOWNLOADS, 0);
    let pool = Arc::new(pool_with(
        port,
        config(1, 4, Duration::from_secs(5)),
        Arc::clone(&downloads),
    ));
    pool.prewarm(1).await;

    tokio::time::timeout(Duration::from_secs(5), fetch_all(&pool, &corpus))
        .await
        .expect("three requests were in flight on the one connection");
    assert_eq!(accepted.load(Ordering::SeqCst), 1);
    assert_eq!(downloads.available_permits(), DOWNLOADS);
}

#[tokio::test]
async fn pool_retries_requests_lost_to_dropped_connections() {
    let corpus = Arc::new(Corpus::generate(1025, 24, ARTICLE_SIZE));
    let server = LoopbackServer::start_dropping(corpus.articles.clone(), 5)
        .await
        .unwrap();
    let downloads = Downloads::new(DOWNLOADS, 0);
    let pool = Arc::new(pool(&server, 4, 4, Arc::clone(&downloads)));

    fetch_all(&pool, &corpus).await;
    assert_eq!(downloads.available_permits(), DOWNLOADS);
}

#[tokio::test]
async fn pool_prewarms_up_to_its_limit_and_keeps_its_warm_floor() {
    let corpus = Arc::new(Corpus::generate(1025, 8, ARTICLE_SIZE));
    let server = LoopbackServer::start(corpus.articles.clone())
        .await
        .unwrap();
    let downloads = Downloads::new(DOWNLOADS, 0);
    let config = PoolConfig {
        min_connections: 2,
        ..config(4, 2, Duration::from_millis(100))
    };
    let pool = Arc::new(pool_with(
        server.addr().port(),
        config,
        Arc::clone(&downloads),
    ));

    pool.prewarm(10).await;
    pool.prewarm(10).await;
    assert_eq!(server.open_connections(), 4);
    fetch_all(&pool, &corpus).await;
    assert_eq!(server.peak_connections(), 4);

    // Past several idle timeouts the floor survives on keepalives and still serves.
    eventually(
        config.idle_timeout * 10,
        "the pool shrinks to its floor",
        || server.open_connections() == 2,
    )
    .await;
    tokio::time::sleep(config.idle_timeout * 3).await;
    assert_eq!(server.open_connections(), 2, "the floor stays open");
    pool.stat(&corpus.articles[0].message_id).await.unwrap();
    assert!(matches!(
        pool.stat("missing@test").await,
        Err(Error::NotFound)
    ));
}

#[tokio::test]
async fn pool_shares_live_connections_when_the_provider_refuses_more() {
    let corpus = Arc::new(Corpus::generate(1025, 48, ARTICLE_SIZE));
    let server = LoopbackServer::start_limited(corpus.articles.clone(), 2)
        .await
        .unwrap();
    let downloads = Downloads::new(DOWNLOADS, 0);
    let pool = Arc::new(pool(&server, 6, 2, Arc::clone(&downloads)));

    fetch_all(&pool, &corpus).await;
    assert_eq!(downloads.available_permits(), DOWNLOADS);
    let (_, _, _, limit) = pool.connect_status();
    assert!(
        limit < 6,
        "a 502 shrinks the limit to the connections held: {limit}"
    );
}

#[tokio::test]
async fn connects_that_never_reach_the_provider_do_not_shrink_the_pool() {
    let corpus = Arc::new(Corpus::generate(1025, 48, ARTICLE_SIZE));
    let server = LoopbackServer::start(corpus.articles.clone())
        .await
        .unwrap();
    let downloads = Downloads::new(DOWNLOADS, 0);
    let config = config(4, 2, Duration::from_secs(10));
    let pool = Arc::new(pool_with(
        server.addr().port(),
        config,
        Arc::clone(&downloads),
    ));
    pool.prewarm(2).await;

    // New connects are refused at TCP; the two open connections carry every request.
    server.refuse().await;
    fetch_all(&pool, &corpus).await;
    assert_eq!(server.peak_connections(), 2);

    server.resume().await.unwrap();
    // The connect backoff (1 s) must end before the pool opens more.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    fetch_all(&pool, &corpus).await;
    assert_eq!(
        server.peak_connections(),
        config.max_connections,
        "the pool opens its full limit once the backoff ends"
    );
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

#[tokio::test]
async fn cold_start_requests_wait_for_their_own_connection_rather_than_queue() {
    let corpus = Arc::new(Corpus::generate(1025, 2, ARTICLE_SIZE));
    let response = Duration::from_millis(300);
    let impairment = Impairment {
        handshake_delay: Duration::from_millis(50),
        response_delay: response,
        ..Impairment::default()
    };
    let server = LoopbackServer::start_impaired(corpus.articles.clone(), impairment)
        .await
        .unwrap();
    let pool = Arc::new(pool(&server, 2, 2, Downloads::new(DOWNLOADS, 0)));

    // A stream's prewarm holds every slot while the first segments are requested.
    let prewarm = tokio::spawn({
        let pool = Arc::clone(&pool);
        async move { pool.prewarm(2).await }
    });
    eventually(Duration::from_secs(1), "the prewarm connects", || {
        server.peak_connections() == 2
    })
    .await;
    let started = std::time::Instant::now();
    let (a, b) = tokio::join!(
        pool.body(&corpus.articles[0].message_id),
        pool.body(&corpus.articles[1].message_id),
    );
    a.unwrap();
    b.unwrap();
    prewarm.await.unwrap();
    assert!(
        started.elapsed() < response * 2,
        "one request queued behind the other: {:?}",
        started.elapsed()
    );
}

/// Request slots for one pool as a [`Client`](crate::usenet::nntp::Client) sizes them.
fn downloads_for(max_connections: usize, pipeline_depth: usize) -> Arc<Downloads> {
    Downloads::new(
        max_connections * pipeline_depth,
        health_reserve(max_connections) * pipeline_depth,
    )
}

async fn fetch(pool: &Pool, workload: Workload, message_id: &str) -> bool {
    pool.fetch(Command::Body, message_id, &Tag::new(workload))
        .await
        .is_ok()
}

#[tokio::test]
async fn health_checks_finish_while_the_download_queue_saturates_the_pool() {
    let corpus = Arc::new(Corpus::generate(1025, 48, ARTICLE_SIZE));
    let server = LoopbackServer::start(corpus.articles.clone())
        .await
        .unwrap();
    let (max_connections, depth) = (4, 1);
    let downloads = downloads_for(max_connections, depth);
    let pool = Arc::new(pool(
        &server,
        max_connections,
        depth,
        Arc::clone(&downloads),
    ));

    // Every queue request hangs on the provider until released, so the queue holds
    // every slot and connection it may use, with a long line waiting behind them.
    let releases: Vec<_> = (0..40)
        .map(|i| server.hold_article(&corpus.articles[i].message_id).1)
        .collect();
    let finished = Arc::new(AtomicUsize::new(0));
    let mut queue = JoinSet::new();
    for index in 0..40 {
        let (pool, corpus, finished) = (
            Arc::clone(&pool),
            Arc::clone(&corpus),
            Arc::clone(&finished),
        );
        queue.spawn(async move {
            let ok = fetch(&pool, Workload::Queue, &corpus.articles[index].message_id).await;
            finished.fetch_add(1, Ordering::SeqCst);
            ok
        });
    }
    eventually(Duration::from_secs(5), "the queue fills its share", || {
        server.body_commands() >= 2 && !downloads.can_acquire(Workload::Queue, 1)
    })
    .await;

    let health = tokio::time::timeout(
        Duration::from_secs(5),
        fetch(&pool, Workload::Health, &corpus.articles[47].message_id),
    )
    .await
    .expect("the health check does not wait for the download queue");
    assert!(health);
    assert_eq!(
        finished.load(Ordering::SeqCst),
        0,
        "the queue is still stuck"
    );

    for release in releases {
        release.send(()).unwrap();
    }
    while let Some(done) = queue.join_next().await {
        assert!(done.unwrap());
    }
    assert!(server.peak_connections() <= max_connections);
    assert_eq!(downloads.available_permits(), max_connections * depth);
}

#[tokio::test]
async fn mixed_workloads_never_open_more_than_the_maximum() {
    let corpus = Arc::new(Corpus::generate(1025, 48, ARTICLE_SIZE));
    let impairment = Impairment {
        response_delay: Duration::from_millis(20),
        ..Impairment::default()
    };
    for max_connections in [1, 2, 4, 16] {
        let server = LoopbackServer::start_impaired(corpus.articles.clone(), impairment)
            .await
            .unwrap();
        let depth = 2;
        let downloads = downloads_for(max_connections, depth);
        let pool = Arc::new(pool(
            &server,
            max_connections,
            depth,
            Arc::clone(&downloads),
        ));
        let mut tasks = JoinSet::new();
        for index in 0..corpus.articles.len() {
            let workload = Workload::ALL[index % Workload::ALL.len()];
            let (pool, corpus) = (Arc::clone(&pool), Arc::clone(&corpus));
            tasks.spawn(
                async move { fetch(&pool, workload, &corpus.articles[index].message_id).await },
            );
        }
        while let Some(done) = tasks.join_next().await {
            assert!(
                done.unwrap(),
                "every request completes ({max_connections} connections)"
            );
        }
        assert!(
            server.peak_connections() <= max_connections,
            "{} connections open, limit {max_connections}",
            server.peak_connections()
        );
        assert_eq!(downloads.available_permits(), max_connections * depth);
    }
}
