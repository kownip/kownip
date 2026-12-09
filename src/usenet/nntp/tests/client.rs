// Derived from InfiniDysk (MIT), https://github.com/infinidysk/infinidysk crates/nntp/tests/client.rs and crates/nntp/src/client.rs at aef7af05. See LICENSES/infinidysk-MIT.txt.
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

use super::{eventually, new_client, options, provider, slot, Recorder, ARTICLE_SIZE};
use crate::usenet::nntp::breaker::Outcome as Verdict;
use crate::usenet::nntp::metrics::{Metrics, Outcome, Reason};
use crate::usenet::nntp::pool::health_reserve;
use crate::usenet::nntp::{
    Body, BodyOpts, Client, ClientOptions, Error, Progress, Provider, Stage, Workload,
};
use crate::usenet::testkit::{encode, post, Article, Corpus, Impairment, LoopbackServer};
use crate::usenet::yenc::crc32;

async fn body(client: &Client, id: &str) -> Result<Body, Error> {
    client.body(id, Workload::Stream, BodyOpts::default()).await
}

fn port(server: &LoopbackServer) -> u16 {
    server.addr().port()
}

/// A port nothing listens on.
async fn dead_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .await
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// The article with one digit of its `pcrc32` flipped, so it decodes with a CRC mismatch.
fn corrupted(article: &Article) -> Article {
    let mut article = article.clone();
    let at = article
        .wire
        .windows(7)
        .position(|w| w == b"pcrc32=")
        .unwrap()
        + 7;
    article.wire[at] = if article.wire[at] == b'0' { b'1' } else { b'0' };
    article
}

#[tokio::test]
async fn primaries_are_asked_before_backups_and_a_430_moves_to_the_next_provider() {
    let corpus = Corpus::generate(1025, 4, ARTICLE_SIZE);
    let backup = LoopbackServer::start(corpus.articles.clone())
        .await
        .unwrap();
    let primary = LoopbackServer::start(corpus.articles[..2].to_vec())
        .await
        .unwrap();
    let second = LoopbackServer::start([]).await.unwrap();
    // The backup is listed first and has the lowest priority number: neither matters.
    let (client, recorder) = new_client(
        [
            Provider {
                backup: true,
                ..provider(port(&backup), 0)
            },
            provider(port(&second), 2),
            provider(port(&primary), 1),
        ],
        options(2),
    );

    for (index, article) in corpus.articles.iter().enumerate() {
        let got = body(&client, &article.message_id).await.unwrap();
        let start = index * ARTICLE_SIZE;
        assert_eq!(got.data, corpus.data[start..start + ARTICLE_SIZE]);
    }
    assert_eq!(
        primary.body_commands(),
        4,
        "every article went to the primary first"
    );
    assert_eq!(
        second.body_commands(),
        2,
        "then to the next primary on a 430"
    );
    assert_eq!(backup.body_commands(), 2, "and only then to the backup");
    let rescues = recorder.rescues();
    assert_eq!(rescues.len(), 2);
    assert!(rescues
        .iter()
        .all(|(from, to, reason)| *from == port(&primary).to_string()
            && *to == port(&backup).to_string()
            && *reason == Outcome::NotFound));
}

#[tokio::test]
async fn repaired_bodies_and_stat_use_no_provider_or_request_slot() {
    let server = LoopbackServer::start([]).await.unwrap();
    let (client, _) = new_client([provider(port(&server), 0)], options(2));
    client.set_repairs(Box::new(|id| {
        (id == "repair@loopback").then(|| {
            Box::pin(async {
                Ok(Some(Body {
                    data: bytes::Bytes::from_static(b"repaired"),
                    offset: 100,
                    file_size: 200,
                    part: Some(2),
                    total: Some(3),
                }))
            }) as crate::usenet::nntp::RepairFuture<'_>
        })
    }));
    let available = client.free_permits();
    let at = |begin| BodyOpts {
        begin: Some(begin),
        ..BodyOpts::default()
    };
    let got = client
        .body("repair@loopback", Workload::Stream, at(100))
        .await
        .unwrap();
    assert_eq!(got.data.as_ref(), b"repaired");
    let got = client
        .hedge("repair@loopback", Workload::Stream, at(100))
        .await
        .unwrap();
    assert_eq!(got.data.as_ref(), b"repaired");
    client
        .stat("repair@loopback", Workload::Health)
        .await
        .unwrap();
    assert!(client.may_repair("repair@loopback"));
    assert!(!client.may_repair("other@loopback"));
    assert_eq!(server.body_commands() + server.stat_commands(), 0);
    assert_eq!(client.free_permits(), available);
    assert!(client
        .body("repair@loopback", Workload::Stream, at(101))
        .await
        .is_err());
}

#[tokio::test]
async fn a_cancelled_local_lookup_never_holds_up_provider_reads() {
    let corpus = Corpus::generate(1025, 1, ARTICLE_SIZE);
    let server = LoopbackServer::start(corpus.articles.clone())
        .await
        .unwrap();
    let (client, _) = new_client(
        [Provider {
            max_connections: 1,
            ..provider(port(&server), 0)
        }],
        options(1),
    );
    let client = Arc::new(client);
    let started = Arc::new(tokio::sync::Notify::new());
    let notify = Arc::clone(&started);
    client.set_repairs(Box::new(move |id| {
        if id != "waiting@loopback" {
            return None;
        }
        let notify = Arc::clone(&notify);
        Some(Box::pin(async move {
            notify.notify_one();
            std::future::pending().await
        }))
    }));
    let waiting = {
        let client = Arc::clone(&client);
        tokio::spawn(async move { body(&client, "waiting@loopback").await })
    };
    started.notified().await;
    let got = tokio::time::timeout(
        Duration::from_secs(3),
        body(&client, &corpus.articles[0].message_id),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(got.data.as_ref(), corpus.data);
    waiting.abort();
    assert!(waiting.await.unwrap_err().is_cancelled());
    assert_eq!(client.free_permits(), 1);
    assert_eq!(server.body_commands(), 1);
}

#[tokio::test]
async fn an_unexpected_reply_keeps_its_text_without_control_characters() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (read, mut write) = stream.into_split();
        write.write_all(b"200 ready\r\n").await.unwrap();
        let mut lines = BufReader::new(read).lines();
        while lines.next_line().await.unwrap().is_some() {
            write
                .write_all(b"500 Too many \x1b[31mconnections\r\n")
                .await
                .unwrap();
        }
    });
    let (client, _) = new_client([provider(port, 0)], options(1));
    let Err(Error::Status { code, reply }) = body(&client, "a@test").await else {
        panic!("an unexpected reply fails with its status")
    };
    assert_eq!((code, &*reply), (500, "Too many [31mconnections"));
}

#[tokio::test]
async fn a_400_reply_is_retried_on_a_fresh_connection() {
    let corpus = Corpus::generate(1025, 1, ARTICLE_SIZE);
    let article = corpus.articles[0].clone();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let accepts = Arc::new(AtomicUsize::new(0));
    let accepted = Arc::clone(&accepts);
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            // The first session ends: 400 to the next command, then close.
            let first = accepted.fetch_add(1, Ordering::SeqCst) == 0;
            let wire = article.wire.clone();
            let id = article.message_id.clone();
            tokio::spawn(async move {
                let (read, mut write) = stream.into_split();
                write.write_all(b"200 ready\r\n").await.unwrap();
                let mut lines = BufReader::new(read).lines();
                while lines.next_line().await.unwrap().is_some() {
                    if first {
                        write.write_all(b"400 session ends\r\n").await.unwrap();
                        return;
                    }
                    let head = format!("222 0 <{id}> body follows\r\n");
                    write.write_all(head.as_bytes()).await.unwrap();
                    write.write_all(&wire).await.unwrap();
                }
            });
        }
    });
    let (client, recorder) = new_client([provider(port, 0)], options(2));

    let got = body(&client, &corpus.articles[0].message_id).await.unwrap();
    assert_eq!(got.data, corpus.data);
    assert_eq!(accepts.load(Ordering::SeqCst), 2);
    let attempts = recorder.attempts(port, Workload::Stream);
    assert_eq!(attempts[..7], [1, 0, 0, 0, 0, 0, 1]);
}

#[tokio::test]
async fn client_fails_over_and_reports_misses_conclusively() {
    let corpus = Corpus::generate(1025, 8, ARTICLE_SIZE);
    let full = LoopbackServer::start(corpus.articles.clone())
        .await
        .unwrap();
    let empty = LoopbackServer::start([]).await.unwrap();
    let dead = dead_port().await;

    let (client, recorder) = new_client(
        [
            provider(dead, 0),
            provider(port(&empty), 0),
            provider(port(&full), 1),
        ],
        options(2),
    );
    for (index, article) in corpus.articles.iter().enumerate() {
        let got = body(&client, &article.message_id).await.unwrap();
        let start = index * ARTICLE_SIZE;
        assert_eq!(got.data, corpus.data[start..start + ARTICLE_SIZE]);
    }
    client
        .stat(&corpus.articles[0].message_id, Workload::Health)
        .await
        .unwrap();
    // The dead provider's circuit is open, so a miss everywhere else is inconclusive.
    assert!(matches!(
        body(&client, "missing@test").await,
        Err(Error::Unavailable)
    ));
    let states = client.providers();
    assert!(recorder.connect_failures(dead) >= 1);
    assert!(!states[0].connected);
    assert!(
        states[0]
            .connect_error
            .as_deref()
            .is_some_and(|e| e.starts_with("Could not reach the server")),
        "{:?}",
        states[0].connect_error
    );
    assert!(states[1].connected && states[1].connect_error.is_none());
    assert_eq!(recorder.total(dead, Workload::Stream), 0);
    assert_eq!(
        recorder.attempts(port(&empty), Workload::Stream)[..3],
        [0, 9, 0]
    );
    // The health check skipped the provider that just lacked the article.
    assert_eq!(recorder.total(port(&empty), Workload::Health), 0);
    assert_eq!(client.missing_hits(), 1);
    assert_eq!(
        recorder.attempts(port(&full), Workload::Stream)[..3],
        [8, 1, 0]
    );
    assert_eq!(recorder.bytes(port(&full)), corpus.data.len() as u64);
    assert_eq!(
        recorder.attempts(port(&full), Workload::Health)[..3],
        [1, 0, 0]
    );

    let (client, recorder) = new_client(
        [provider(port(&empty), 0), provider(port(&full), 1)],
        options(2),
    );
    assert!(matches!(
        body(&client, "missing@test").await,
        Err(Error::NotFound)
    ));
    // A repeat miss is answered without asking anyone.
    let asked = || {
        recorder.total(port(&empty), Workload::Stream)
            + recorder.total(port(&full), Workload::Stream)
    };
    let before = asked();
    assert!(matches!(
        body(&client, "missing@test").await,
        Err(Error::NotFound)
    ));
    assert_eq!(asked(), before);
    assert_eq!(client.missing_hits(), 2);
    // An article the NZB never listed is missing without asking anyone.
    assert!(matches!(body(&client, "").await, Err(Error::NotFound)));
    assert_eq!(asked(), before);

    // New providers forget the misses; without providers nothing is proven missing.
    client.replace([]).unwrap();
    assert!(matches!(
        body(&client, &corpus.articles[0].message_id).await,
        Err(Error::Unavailable)
    ));
    client
        .replace([provider(port(&empty), 0), provider(port(&full), 1)])
        .unwrap();
    assert!(matches!(
        body(&client, "missing@test").await,
        Err(Error::NotFound)
    ));
    assert_eq!(asked(), before + 2, "both providers were asked again");

    client.replace([provider(port(&full), 0)]).unwrap();
    body(&client, &corpus.articles[0].message_id).await.unwrap();
    // A caller that leaves mid-request still completes exactly once, as cancelled.
    tokio::select! {
        biased;
        _ = body(&client, &corpus.articles[1].message_id) => panic!("answered on first poll"),
        () = std::future::ready(()) => {}
    }
    let attempts = || recorder.attempts(port(&full), Workload::Stream);
    eventually(Duration::from_secs(5), "the abandoned request ends", || {
        attempts()[slot(Outcome::Cancelled)] > 0
    })
    .await;
    assert_eq!(attempts()[..3], [1, 2, 1]);
    eventually(Duration::from_secs(5), "every slot is free", || {
        client.free_permits() == 4
    })
    .await;
}

#[tokio::test]
async fn only_failures_the_caller_sees_count_as_failed() {
    let corpus = Arc::new(Corpus::generate(1025, 8, ARTICLE_SIZE));
    let server = LoopbackServer::start_dropping(corpus.articles.clone(), 5)
        .await
        .unwrap();
    let (client, recorder) = new_client(
        [Provider {
            max_connections: 1,
            ..provider(port(&server), 0)
        }],
        options(4),
    );
    let client = Arc::new(client);

    let mut tasks = tokio::task::JoinSet::new();
    for article in &corpus.articles {
        let (client, id) = (Arc::clone(&client), article.message_id.clone());
        tasks.spawn(async move { body(&client, &id).await.map(|_| ()) });
    }
    while let Some(task) = tasks.join_next().await {
        task.unwrap().unwrap();
    }
    // The requests pipelined behind the one that hit the drop were re-sent, not failed.
    let attempts = recorder.attempts(port(&server), Workload::Stream);
    assert_eq!(attempts[..6], [8, 0, 0, 0, 0, 1]);
    assert_eq!(
        recorder.failed(port(&server), Workload::Stream),
        0,
        "the drop was retried; no caller saw it"
    );

    // A provider that drops every request fails the caller once, after its retries.
    let broken = LoopbackServer::start_dropping(corpus.articles.clone(), 0)
        .await
        .unwrap();
    let (client, recorder) = new_client([provider(port(&broken), 0)], options(2));
    assert!(body(&client, &corpus.articles[0].message_id).await.is_err());
    let attempts = recorder.attempts(port(&broken), Workload::Stream);
    assert_eq!(
        (
            attempts[slot(Outcome::NotRetrieved(Reason::Network))],
            recorder.failed(port(&broken), Workload::Stream)
        ),
        (3, 1)
    );
}

#[derive(Clone, Copy, Debug)]
enum Kind {
    Dropping,
    Refusing,
    Corrupt,
    Missing,
    Full,
}

async fn start(kind: Kind, corpus: &Corpus) -> LoopbackServer {
    let articles = corpus.articles.clone();
    match kind {
        Kind::Dropping => LoopbackServer::start_dropping(articles, 0).await,
        Kind::Refusing => LoopbackServer::start_limited(articles, 0).await,
        Kind::Corrupt => LoopbackServer::start([corrupted(&articles[0])]).await,
        Kind::Missing => LoopbackServer::start([]).await,
        Kind::Full => LoopbackServer::start(articles).await,
    }
    .unwrap()
}

#[tokio::test]
async fn a_corrupt_copy_is_damage_only_when_no_provider_failed() {
    use Kind::{Corrupt, Dropping, Full, Missing, Refusing};
    type Check = fn(&Result<Vec<u8>, Error>, &[u8]) -> bool;
    let corpus = Corpus::generate(1025, 1, ARTICLE_SIZE);
    let id = &corpus.articles[0].message_id;
    let cases: [(&[Kind], Check); 7] = [
        (&[Corrupt], |r, _| {
            matches!(r, Err(Error::CrcMismatch { .. }))
        }),
        (&[Missing, Corrupt], |r, _| {
            matches!(r, Err(Error::CrcMismatch { .. }))
        }),
        (&[Dropping, Corrupt], |r, _| {
            matches!(r, Err(Error::Unavailable))
        }),
        (&[Refusing, Corrupt], |r, _| {
            matches!(r, Err(Error::Unavailable))
        }),
        (&[Corrupt, Dropping], |r, _| matches!(r, Err(Error::Closed))),
        (&[Corrupt, Refusing], |r, _| {
            matches!(r, Err(Error::Status { code: 502, .. }))
        }),
        (&[Dropping, Corrupt, Full], |r, data| {
            r.as_deref().ok() == Some(data)
        }),
    ];
    for (kinds, check) in cases {
        let mut servers = Vec::new();
        for &kind in kinds {
            servers.push(start(kind, &corpus).await);
        }
        let providers = (0..)
            .zip(&servers)
            .map(|(priority, s)| provider(port(s), priority));
        let (client, recorder) = new_client(providers, options(2));

        let result = body(&client, id).await.map(|b| b.data.to_vec());
        assert!(
            check(&result, &corpus.data),
            "{kinds:?}: {:?}",
            result.map(|d| d.len())
        );
        let corrupt = kinds.iter().position(|k| matches!(k, Corrupt)).unwrap();
        assert_eq!(servers[corrupt].body_commands(), 1, "{kinds:?}");
        let rescued = matches!(kinds.last(), Some(Full));
        assert_eq!(recorder.rescues().len(), usize::from(rescued), "{kinds:?}");
        assert_eq!(client.free_permits(), 2 * 2 * kinds.len(), "{kinds:?}");
    }
}

#[tokio::test]
async fn a_corrupt_copy_is_not_final_while_a_provider_was_skipped() {
    let corpus = Corpus::generate(1025, 1, 1024);
    let bad = LoopbackServer::start([corrupted(&corpus.articles[0])])
        .await
        .unwrap();
    let skipped = LoopbackServer::start(corpus.articles.clone())
        .await
        .unwrap();
    let (client, _) = new_client(
        [provider(port(&skipped), 0), provider(port(&bad), 0)],
        options(1),
    );
    assert!(client.with_breaker(0, |b| b.attempt(true).unwrap().finish(Verdict::Fatal)));

    let result = body(&client, &corpus.articles[0].message_id).await;
    assert!(
        matches!(result, Err(Error::Unavailable)),
        "{:?}",
        result.err()
    );
    assert_eq!(bad.body_commands(), 1);
}

#[tokio::test]
async fn a_stat_probe_closes_without_resetting_the_back_off() {
    let corpus = Corpus::generate(1025, 1, 1024);
    let server = LoopbackServer::start(corpus.articles.clone())
        .await
        .unwrap();
    let (client, _) = new_client([provider(port(&server), 0)], options(1));
    let trip = || client.with_breaker(0, |b| b.attempt(true).unwrap().finish(Verdict::Fatal));

    assert!(trip());
    client.with_breaker(0, |b| b.lapse());
    client
        .stat(&corpus.articles[0].message_id, Workload::Health)
        .await
        .unwrap();
    assert!(!client.with_breaker(0, |b| b.is_open()));
    assert!(trip());
    assert!(client.with_breaker(0, |b| b.open_for().unwrap() > Duration::from_secs(60)));
}

#[tokio::test]
async fn a_tripped_provider_is_probed_once_its_cooldown_ends() {
    let corpus = Corpus::generate(1025, 1, 1024);
    let peer = LoopbackServer::start(corpus.articles.clone())
        .await
        .unwrap();
    let tripped = LoopbackServer::start(corpus.articles.clone())
        .await
        .unwrap();
    let (client, _) = new_client(
        [provider(port(&peer), 0), provider(port(&tripped), 0)],
        options(1),
    );
    assert!(client.with_breaker(1, |b| b.attempt(true).unwrap().finish(Verdict::Fatal)));
    client.with_breaker(1, |b| b.lapse());

    body(&client, &corpus.articles[0].message_id).await.unwrap();
    assert_eq!((tripped.body_commands(), peer.body_commands()), (1, 0));
    assert!(!client.with_breaker(1, |b| b.is_open()));
}

#[tokio::test]
async fn three_failures_trip_the_breaker_and_requests_skip_the_provider() {
    let corpus = Corpus::generate(1025, 4, 1024);
    let broken = LoopbackServer::start_dropping(corpus.articles.clone(), 0)
        .await
        .unwrap();
    let healthy = LoopbackServer::start(corpus.articles.clone())
        .await
        .unwrap();
    let (client, recorder) = new_client(
        [provider(port(&broken), 0), provider(port(&healthy), 1)],
        options(1),
    );
    // Failures closer than 2 s count once; three spaced ones trip.
    for _ in 0..3 {
        client.with_breaker(0, |b| b.attempt(false).unwrap().finish(Verdict::Failure));
        client.with_breaker(0, |b| b.backdate(Duration::from_secs(3)));
    }
    assert!(client.with_breaker(0, |b| b.is_open()));
    for article in &corpus.articles {
        body(&client, &article.message_id).await.unwrap();
    }
    assert_eq!(broken.body_commands(), 0, "the open circuit was skipped");
    assert_eq!(recorder.attempts(port(&healthy), Workload::Stream)[0], 4);
}

#[tokio::test]
async fn a_stream_read_gives_up_without_a_request_slot() {
    let corpus = Corpus::generate(1025, 1, 1024);
    let server = LoopbackServer::start(corpus.articles.clone())
        .await
        .unwrap();
    let recorder = Arc::new(Recorder::default());
    let client = Client::build(
        [Provider {
            max_connections: 1,
            ..provider(port(&server), 0)
        }],
        options(1),
        recorder as Arc<dyn Metrics>,
        Duration::from_millis(100),
    )
    .unwrap();
    let held = client.downloads().acquire(Workload::Queue, 1).await;
    assert!(client.with_breaker(0, |b| b.attempt(true).unwrap().finish(Verdict::Fatal)));
    client.with_breaker(0, |b| b.lapse());

    let result = body(&client, &corpus.articles[0].message_id).await;
    assert!(matches!(result, Err(Error::Unavailable)));
    assert!(
        client.with_breaker(0, |b| b.probe_due()),
        "the probe recorded nothing and freed its slot"
    );
    drop(held);
}

#[tokio::test]
async fn a_probe_waits_with_a_bounded_admission_like_playback() {
    let corpus = Corpus::generate(1025, 1, 1024);
    let server = LoopbackServer::start(corpus.articles.clone())
        .await
        .unwrap();
    let recorder = Arc::new(Recorder::default());
    let client = Client::build(
        [Provider {
            max_connections: 1,
            ..provider(port(&server), 0)
        }],
        options(1),
        recorder as Arc<dyn Metrics>,
        Duration::from_millis(100),
    )
    .unwrap();
    let held = client.downloads().acquire(Workload::Queue, 1).await;
    let started = Instant::now();
    let result = client
        .body(
            &corpus.articles[0].message_id,
            Workload::Probe,
            BodyOpts::default(),
        )
        .await;
    assert!(
        matches!(result, Err(Error::Unavailable)),
        "{:?}",
        result.err()
    );
    assert!(started.elapsed() < Duration::from_secs(2));
    drop(held);
    client
        .body(
            &corpus.articles[0].message_id,
            Workload::Probe,
            BodyOpts::default(),
        )
        .await
        .unwrap();
}

fn timed(port: u16, timeout: Duration) -> (ClientOptions, Provider) {
    (
        ClientOptions {
            timeout,
            ..options(1)
        },
        provider(port, 0),
    )
}

#[tokio::test]
async fn a_cold_hung_handshake_counts_against_the_provider_for_playback() {
    let corpus = Corpus::generate(1025, 1, 1024);
    let id = &corpus.articles[0].message_id;
    // Accepts and never greets.
    let hung =
        LoopbackServer::start_hanging(corpus.articles.clone(), 0, usize::MAX, Duration::ZERO)
            .await
            .unwrap();
    let (hung_options, hung_provider) = timed(port(&hung), Duration::from_millis(300));
    let recorder = Arc::new(Recorder::default());
    let client = Client::build(
        [hung_provider],
        hung_options,
        Arc::clone(&recorder) as Arc<dyn Metrics>,
        Duration::from_millis(100),
    )
    .unwrap();

    let started = Instant::now();
    let result = body(&client, id).await;
    assert!(matches!(result, Err(Error::Timeout)), "{:?}", result.err());
    // Its own connect ran to the endpoint timeout, past the 100 ms admission wait.
    assert!(started.elapsed() >= Duration::from_millis(300));
    assert_eq!(recorder.connect_failures(port(&hung)), 1);
    assert_eq!(client.providers()[0].connecting, 0);
    assert!(client.with_breaker(0, |b| b.is_open()));
    assert_eq!(client.free_permits(), 2);

    // A connect admitted just before the deadline may finish after it.
    let slow = LoopbackServer::start_impaired(
        corpus.articles.clone(),
        Impairment {
            handshake_delay: Duration::from_millis(800),
            ..Impairment::default()
        },
    )
    .await
    .unwrap();
    let recorder = Arc::new(Recorder::default());
    let client = Client::build(
        [Provider {
            max_connections: 1,
            ..provider_for(&slow)
        }],
        options(1),
        Arc::clone(&recorder) as Arc<dyn Metrics>,
        Duration::from_millis(500),
    )
    .unwrap();
    let held = client.downloads().acquire(Workload::Queue, 1).await;
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(100)).await;
        drop(held);
    });
    let got = body(&client, id).await;
    assert!(got.is_ok(), "{:?}", got.err());
    assert_eq!(got.unwrap().data, corpus.data);
    assert_eq!(recorder.connect_failures(port(&slow)), 0);
    assert!(!client.with_breaker(0, |b| b.is_open()));
}

fn provider_for(server: &LoopbackServer) -> Provider {
    provider(port(server), 0)
}

#[tokio::test]
async fn client_fails_over_from_a_wrong_part() {
    let corpus = Corpus::generate(1025, 2, ARTICLE_SIZE);
    // This provider answers the first article's id with the second part.
    let mut swapped = corpus.articles[1].clone();
    swapped
        .message_id
        .clone_from(&corpus.articles[0].message_id);
    let wrong = LoopbackServer::start([swapped]).await.unwrap();
    let full = LoopbackServer::start(corpus.articles.clone())
        .await
        .unwrap();
    let (client, _) = new_client(
        [provider(port(&wrong), 0), provider(port(&full), 1)],
        options(2),
    );
    let id = &corpus.articles[0].message_id;

    let at_start = BodyOpts {
        begin: Some(0),
        ..BodyOpts::default()
    };
    let got = client.body(id, Workload::Stream, at_start).await.unwrap();
    assert_eq!(got.data, corpus.data[..ARTICLE_SIZE]);
    // Without an expected offset the wrong part is taken as is.
    let got = body(&client, id).await.unwrap();
    assert_eq!(got.offset, ARTICLE_SIZE as u64);
}

/// Answers every BODY with `chunks`, written 100 ms apart so each arrives as its own
/// read; counts the connections it accepts.
async fn raw_body_server(chunks: Vec<Vec<u8>>) -> (u16, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let chunks = Arc::new(chunks);
    let accepted = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&accepted);
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            count.fetch_add(1, Ordering::SeqCst);
            stream.set_nodelay(true).unwrap();
            let chunks = Arc::clone(&chunks);
            tokio::spawn(async move {
                let (read, mut write) = stream.into_split();
                write.write_all(b"200 ready\r\n").await.unwrap();
                let mut lines = BufReader::new(read).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    if !line.starts_with("BODY ") {
                        write.write_all(b"500 unsupported\r\n").await.unwrap();
                        continue;
                    }
                    for (index, chunk) in chunks.iter().enumerate() {
                        if index > 0 {
                            tokio::time::sleep(Duration::from_millis(100)).await;
                        }
                        write.write_all(chunk).await.unwrap();
                        write.flush().await.unwrap();
                    }
                }
            });
        }
    });
    (port, accepted)
}

/// `data` yEnc-encoded and the terminator, with no `=yend`.
fn trailerless(head: &[u8], data: &[u8]) -> Vec<u8> {
    [head, &encode(data, 128), b"\r\n.\r\n"].concat()
}

const REPLY: &[u8] = b"222 0 <a@test> body follows\r\n";

#[tokio::test]
async fn short_trailerless_body_fails_over() {
    let data = b"abcdefgh";
    let head = [REPLY, b"=ybegin line=128 size=8 name=x\r\n"].concat();
    let (short, _) = raw_body_server(vec![trailerless(&head, &data[..4])]).await;
    let full = LoopbackServer::start(post("t", "x", data, data.len()))
        .await
        .unwrap();
    let (client, _) = new_client([provider(short, 0), provider(port(&full), 1)], options(2));
    let got = body(&client, "t-0@loopback").await.unwrap();
    assert_eq!(&*got.data, data);
    assert_eq!(client.free_permits(), 8);
}

#[tokio::test]
async fn a_complete_trailerless_part_with_a_split_header_is_kept() {
    let first = [REPLY, b"=ybegin part=1 line=128 size=100 name=x\r\n=yp"].concat();
    let rest = trailerless(b"art begin=1 end=4\r\n", b"abcd");
    let (port, _) = raw_body_server(vec![first, rest]).await;
    let (client, _) = new_client([provider(port, 0)], options(2));
    let got = body(&client, "a@test").await.unwrap();
    assert_eq!(&*got.data, b"abcd");
}

/// Asks for `begin` twice on one connection: a wrong offset fails before any byte
/// reaches progress, and the connection still reads the next reply.
async fn check_identity(chunks: Vec<Vec<u8>>, data: &[u8], begin: u64, wrong: u64) {
    let (port, accepted) = raw_body_server(chunks).await;
    let (client, _) = new_client(
        [Provider {
            max_connections: 1,
            ..provider(port, 0)
        }],
        options(1),
    );
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let progress = Progress {
        tx,
        wanted: Arc::new(AtomicBool::new(true)),
    };
    let opts = |begin| BodyOpts {
        begin: Some(begin),
        progress: Some(progress.clone()),
        ..BodyOpts::default()
    };

    assert!(
        client
            .body("a@test", Workload::Stream, opts(wrong))
            .await
            .is_err(),
        "offset {wrong} is another part"
    );
    assert!(rx.try_recv().is_err(), "nothing of another part is sent");
    let got = client
        .body("a@test", Workload::Stream, opts(begin))
        .await
        .unwrap();
    assert_eq!((&*got.data, got.offset), (data, begin));
    assert_eq!(
        accepted.load(Ordering::SeqCst),
        1,
        "the same connection read the next reply"
    );
}

#[tokio::test]
async fn fragmented_part_headers_preserve_identity_checks() {
    let corpus = Corpus::generate(1025, 2, ARTICLE_SIZE);
    let data = &corpus.data[ARTICLE_SIZE..];
    let (begin, size) = (ARTICLE_SIZE as u64, corpus.data.len());
    let head = [
        REPLY,
        format!("=ybegin part=2 total=2 line=128 size={size} name=x\r\n").as_bytes(),
    ]
    .concat();
    let part = format!("=ypart begin={} end={size}\r\n", begin + 1);
    let tail = [
        &encode(data, 128)[..],
        format!(
            "\r\n=yend size={} part=2 pcrc32={:08x}\r\n.\r\n",
            data.len(),
            crc32(0, data)
        )
        .as_bytes(),
    ]
    .concat();

    let contiguous = vec![[&head[..], part.as_bytes(), &tail].concat()];
    check_identity(contiguous, data, begin, 0).await;
    // The `=ypart` line split after `=yp`, so the first read cannot see it.
    let split = vec![
        [&head[..], b"=yp"].concat(),
        [&part.as_bytes()[3..], &tail].concat(),
    ];
    check_identity(split, data, begin, 0).await;

    // No `=ypart`: the offset is 0, checked at the first decoded byte.
    let data = b"abcdefgh";
    let crc = crc32(0, data);
    let whole = vec![
        [
            REPLY,
            b"=ybegin line=128 size=8 name=x\r\n",
            &encode(data, 128),
            b"\r\n=ye",
        ]
        .concat(),
        format!("nd size=8 crc32={crc:08x}\r\n.\r\n").into_bytes(),
    ];
    check_identity(whole, data, 0, 5).await;

    // An empty article never decodes a byte, but its offset is still checked.
    let empty = [
        REPLY,
        b"=ybegin line=128 size=0 name=x\r\n=yend size=0\r\n.\r\n",
    ]
    .concat();
    check_identity(vec![empty], b"", 0, 5).await;
}

#[tokio::test]
async fn a_complete_trailerless_article_is_kept() {
    let head = [REPLY, b"=ybegin line=128 size=8 name=x\r\n"].concat();
    let (port, _) = raw_body_server(vec![trailerless(&head, b"abcdefgh")]).await;
    let (client, _) = new_client([provider(port, 0)], options(2));
    let got = body(&client, "a@test").await.unwrap();
    assert_eq!(&*got.data, b"abcdefgh");
}

#[tokio::test]
async fn progress_copies_nothing_until_wanted_then_sends_from_the_start() {
    const SIZE: usize = 256 * 1024;
    let corpus = Corpus::generate(1025, 1, SIZE);
    // A second per article, written a quarter second apart.
    let impairment = Impairment {
        bandwidth: Some(SIZE as u64),
        ..Impairment::default()
    };
    let server = LoopbackServer::start_impaired(corpus.articles.clone(), impairment)
        .await
        .unwrap();
    let (client, _) = new_client([provider(port(&server), 0)], options(2));
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let progress = Progress {
        tx,
        wanted: Arc::new(AtomicBool::new(false)),
    };
    let (stage_tx, mut stage) = tokio::sync::watch::channel(Stage::Queued);
    let opts = BodyOpts {
        progress: Some(progress.clone()),
        stage: Some(Arc::new(stage_tx)),
        ..BodyOpts::default()
    };
    let id = &corpus.articles[0].message_id;

    let fetch = client.body(id, Workload::Stream, opts);
    let arm = async {
        stage
            .wait_for(|stage| *stage == Stage::Transfer)
            .await
            .unwrap();
        // Part of the body is in by now: the server sends a quarter of it per 250 ms.
        tokio::time::sleep(Duration::from_millis(300)).await;
        let quiet = rx.is_empty();
        progress.wanted.store(true, Ordering::Relaxed);
        quiet
    };
    let (got, quiet) = tokio::join!(fetch, arm);
    let got = got.unwrap();
    assert!(quiet, "nothing is sent before it is wanted");
    let mut streamed = Vec::new();
    while let Ok((at, chunk)) = rx.try_recv() {
        assert_eq!(at, streamed.len(), "each chunk starts where the last ended");
        streamed.extend_from_slice(&chunk);
    }
    assert!(streamed == got.data, "the chunks add up to the whole body");
    assert_eq!(*stage.borrow(), Stage::Done);
}

#[tokio::test]
async fn bodies_drained_after_the_caller_left_reach_the_sink() {
    let corpus = Corpus::generate(1025, 1, ARTICLE_SIZE);
    let id = corpus.articles[0].message_id.clone();
    let server = LoopbackServer::start(corpus.articles.clone())
        .await
        .unwrap();
    let (client, _) = new_client([provider(port(&server), 0)], options(2));
    let seen = Arc::new(Mutex::new(Vec::new()));
    client.set_sink(Box::new({
        let seen = Arc::clone(&seen);
        move |id, _, body, drained| {
            seen.lock()
                .unwrap()
                .push((id.to_owned(), body.data.len(), drained));
        }
    }));

    let (arrived, release) = server.hold_article(&id);
    let read = body(&client, &id);
    let left = tokio::select! {
        _ = read => false,
        _ = arrived => true,
    };
    assert!(left, "the caller leaves while the reply is pending");
    release.send(()).unwrap();
    eventually(
        Duration::from_secs(5),
        "the drained body reaches the sink",
        || !seen.lock().unwrap().is_empty(),
    )
    .await;
    assert_eq!(*seen.lock().unwrap(), [(id, ARTICLE_SIZE, true)]);
}

#[tokio::test]
async fn a_stalled_stream_read_fails_over_without_retrying() {
    let corpus = Corpus::generate(1025, 1, ARTICLE_SIZE);
    let stalled =
        LoopbackServer::start_stalling(corpus.articles.clone(), 0, Duration::from_secs(60))
            .await
            .unwrap();
    let backup = LoopbackServer::start(corpus.articles.clone())
        .await
        .unwrap();
    let timeout = Duration::from_millis(300);
    let (client, _) = new_client(
        [provider(port(&stalled), 0), provider(port(&backup), 1)],
        ClientOptions {
            timeout,
            ..options(1)
        },
    );

    let started = Instant::now();
    body(&client, &corpus.articles[0].message_id).await.unwrap();
    assert!(started.elapsed() < timeout * 2, "{:?}", started.elapsed());
    assert_eq!((stalled.body_commands(), backup.body_commands()), (1, 1));
}

/// A provider whose new handshakes hang once one connection is open, that connection
/// busy with a BODY held for 600 ms, and a healthy backup one level down.
async fn hung_connects(
    corpus: &Corpus,
) -> (
    LoopbackServer,
    LoopbackServer,
    Arc<Client>,
    tokio::task::JoinHandle<Result<(), Error>>,
) {
    let flaky =
        LoopbackServer::start_hanging(corpus.articles.clone(), 1, 1, Duration::from_millis(600))
            .await
            .unwrap();
    let backup = LoopbackServer::start(corpus.articles.clone())
        .await
        .unwrap();
    // Three connections, so a download-queue request may still open a second one
    // beside the health check reserve.
    let (client, _) = new_client(
        [
            Provider {
                max_connections: 3,
                ..provider(port(&flaky), 0)
            },
            provider(port(&backup), 1),
        ],
        ClientOptions {
            timeout: Duration::from_secs(1),
            ..options(2)
        },
    );
    let client = Arc::new(client);
    body(&client, &corpus.articles[0].message_id).await.unwrap();
    let busy = tokio::spawn({
        let (client, id) = (Arc::clone(&client), corpus.articles[1].message_id.clone());
        async move { body(&client, &id).await.map(|_| ()) }
    });
    eventually(
        Duration::from_secs(1),
        "the held BODY reaches the server",
        || flaky.body_commands() == 2,
    )
    .await;
    (flaky, backup, client, busy)
}

#[tokio::test]
async fn a_hung_new_connection_does_not_stall_playback() {
    let corpus = Corpus::generate(1025, 3, ARTICLE_SIZE);
    let (_flaky, backup, client, busy) = hung_connects(&corpus).await;

    let started = Instant::now();
    body(&client, &corpus.articles[2].message_id).await.unwrap();
    assert!(
        started.elapsed() < Duration::from_millis(900),
        "{:?}",
        started.elapsed()
    );
    busy.await.unwrap().unwrap();
    assert_eq!(
        backup.body_commands(),
        0,
        "pipelined on the live connection"
    );
}

#[tokio::test]
async fn a_request_waiting_on_a_hung_connect_fails_over() {
    let corpus = Corpus::generate(1025, 3, ARTICLE_SIZE);
    let (flaky, backup, client, busy) = hung_connects(&corpus).await;

    client
        .body(
            &corpus.articles[2].message_id,
            Workload::Queue,
            BodyOpts::default(),
        )
        .await
        .unwrap();
    busy.await.unwrap().unwrap();
    assert_eq!((flaky.body_commands(), backup.body_commands()), (2, 1));
}

#[tokio::test]
async fn a_hedge_waits_for_an_idle_connection_instead_of_pipelining() {
    // At 2 MB/s per connection: a 2 MB article holds one connection ~1 s, 400 KB the
    // other ~0.2 s.
    let article = |size, id: &str| {
        let mut article = Corpus::generate(1025, 1, size).articles.remove(0);
        article.message_id = id.to_owned();
        article
    };
    let small = Corpus::generate(1025, 1, ARTICLE_SIZE);
    let impairment = Impairment {
        bandwidth: Some(2_000_000),
        ..Impairment::default()
    };
    let articles = [
        article(2_000_000, "slow@loopback"),
        article(400_000, "short@loopback"),
        small.articles[0].clone(),
    ];
    let server = LoopbackServer::start_impaired(articles, impairment)
        .await
        .unwrap();
    let (client, _) = new_client([provider(port(&server), 0)], options(2));
    let client = Arc::new(client);
    let mut busy = tokio::task::JoinSet::new();
    for (count, id) in [(1, "slow@loopback"), (2, "short@loopback")] {
        let client = Arc::clone(&client);
        busy.spawn(async move { body(&client, id).await.map(drop) });
        eventually(
            Duration::from_secs(1),
            "the BODY reaches the server",
            || server.body_commands() == count,
        )
        .await;
    }

    let started = Instant::now();
    client
        .hedge(
            &small.articles[0].message_id,
            Workload::Stream,
            BodyOpts::default(),
        )
        .await
        .unwrap();
    assert!(
        started.elapsed() < Duration::from_millis(600),
        "queued behind the slow article: {:?}",
        started.elapsed()
    );
    while let Some(task) = busy.join_next().await {
        task.unwrap().unwrap();
    }
}

#[tokio::test]
async fn a_large_article_takes_more_request_slots() {
    let large = Corpus::generate(1025, 1, 2_500_000);
    let impairment = Impairment {
        bandwidth: Some(2_000_000),
        ..Impairment::default()
    };
    let server = LoopbackServer::start_impaired(large.articles.clone(), impairment)
        .await
        .unwrap();
    let (client, _) = new_client(
        [Provider {
            max_connections: 1,
            ..provider(port(&server), 0)
        }],
        options(8),
    );
    let client = Arc::new(client);
    let fetch = tokio::spawn({
        let (client, id) = (Arc::clone(&client), large.articles[0].message_id.clone());
        let opts = BodyOpts {
            size: Some(2_500_000),
            ..BodyOpts::default()
        };
        async move { client.body(&id, Workload::Stream, opts).await.map(drop) }
    });
    eventually(
        Duration::from_secs(1),
        "the BODY reaches the server",
        || server.body_commands() == 1,
    )
    .await;
    assert_eq!(client.free_permits(), 8 - 3, "one slot per started MB");
    fetch.await.unwrap().unwrap();
    assert_eq!(client.free_permits(), 8);
}

#[tokio::test]
async fn playback_finds_a_connection_background_work_leaves_free() {
    let large = Corpus::generate(1025, 1, 4_000_000);
    let small = Corpus::generate(1025, 1, ARTICLE_SIZE);
    for (max_connections, workload) in [(4, Workload::Queue), (10, Workload::Health)] {
        let ids: Vec<_> = (0..max_connections + 2)
            .map(|index| format!("background-{index}@loopback"))
            .collect();
        let mut articles = vec![small.articles[0].clone()];
        for id in &ids {
            let mut article = large.articles[0].clone();
            article.message_id.clone_from(id);
            articles.push(article);
        }
        let impairment = Impairment {
            bandwidth: Some(2_000_000),
            ..Impairment::default()
        };
        let server = LoopbackServer::start_impaired(articles, impairment)
            .await
            .unwrap();
        let (client, _) = new_client(
            [Provider {
                max_connections,
                ..provider(port(&server), 0)
            }],
            options(2),
        );
        let client = Arc::new(client);
        let mut busy = tokio::task::JoinSet::new();
        for id in &ids {
            let (client, id) = (Arc::clone(&client), id.clone());
            busy.spawn(async move {
                client
                    .body(&id, workload, BodyOpts::default())
                    .await
                    .map(drop)
            });
        }
        eventually(
            Duration::from_millis(600),
            "every background request is busy",
            || client.providers()[0].busy == ids.len(),
        )
        .await;
        assert_eq!(client.free_permits(), max_connections * 2 - ids.len());
        let background_connections = client.providers()[0].live;

        let started = Instant::now();
        let received = body(&client, &small.articles[0].message_id).await.unwrap();
        let elapsed = started.elapsed();
        assert!(
            elapsed < Duration::from_millis(600),
            "playback queued behind background BODYs: {elapsed:?}"
        );
        assert_eq!(received.data, small.data);
        // One slot stays free for playback; the download queue also leaves the health
        // check reserve.
        let reserve = if workload == Workload::Queue {
            health_reserve(max_connections)
        } else {
            0
        };
        assert_eq!(background_connections, max_connections - 1 - reserve);
        tokio::time::timeout(Duration::from_secs(15), async {
            while let Some(task) = busy.join_next().await {
                task.unwrap().unwrap();
            }
        })
        .await
        .unwrap();
    }
}

#[tokio::test]
async fn pipelined_requests_count_once_per_connection() {
    let corpus = Corpus::generate(1025, 4, 2_000_000);
    let impairment = Impairment {
        bandwidth: Some(2_000_000),
        ..Impairment::default()
    };
    let server = LoopbackServer::start_impaired(corpus.articles.clone(), impairment)
        .await
        .unwrap();
    // Three connections: the download queue leaves one to health checks.
    let (client, _) = new_client(
        [Provider {
            max_connections: 3,
            ..provider(port(&server), 0)
        }],
        options(2),
    );
    let client = Arc::new(client);
    let mut busy = tokio::task::JoinSet::new();
    for article in &corpus.articles {
        let (client, id) = (Arc::clone(&client), article.message_id.clone());
        busy.spawn(async move {
            client
                .body(&id, Workload::Queue, BodyOpts::default())
                .await
                .map(drop)
        });
    }
    eventually(Duration::from_secs(1), "both connections transfer", || {
        server.body_commands() == 2 && client.providers()[0].busy == 4
    })
    .await;

    let state = &client.providers()[0];
    assert_eq!((state.busy, state.active, state.live), (4, 2, 2));
    while let Some(task) = busy.join_next().await {
        task.unwrap().unwrap();
    }
}

#[tokio::test]
async fn warm_keeps_the_floor_only_on_closed_circuits() {
    let servers = [
        LoopbackServer::start([]).await.unwrap(),
        LoopbackServer::start([]).await.unwrap(),
        LoopbackServer::start([]).await.unwrap(),
    ];
    let floored = |server: &LoopbackServer, priority, floor| Provider {
        max_connections: 4,
        min_connections: floor,
        ..provider(port(server), priority)
    };
    let (client, _) = new_client(
        [
            floored(&servers[0], 0, 2),
            floored(&servers[1], 0, 2),
            floored(&servers[2], 1, 0),
        ],
        options(2),
    );
    let open = || servers.each_ref().map(LoopbackServer::open_connections);
    assert!(client.with_breaker(1, |b| b.attempt(true).unwrap().finish(Verdict::Fatal)));

    client.warm().await;
    eventually(Duration::from_secs(1), "the floor opens", || {
        open() == [2, 0, 0]
    })
    .await;
}

#[tokio::test]
async fn background_connects_that_fail_are_counted_without_a_trip() {
    let dead = dead_port().await;
    let (client, recorder) = new_client(
        [Provider {
            min_connections: 2,
            ..provider(dead, 0)
        }],
        options(2),
    );

    client.warm().await;
    assert_eq!(
        (recorder.connect_failures(dead), recorder.trips(dead)),
        (2, 0)
    );
    assert!(client.providers()[0].open_for.is_none());
}

#[tokio::test]
async fn requests_during_the_connect_backoff_count_one_connect_failure() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let accepts = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&accepts);
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            counted.fetch_add(1, Ordering::SeqCst);
            let _ = stream.write_all(b"502 service unavailable\r\n").await;
        }
    });
    let (client, recorder) = new_client([provider(port, 0)], options(2));

    for _ in 0..21 {
        assert!(body(&client, "a@test").await.is_err());
    }
    assert_eq!(accepts.load(Ordering::SeqCst), 1);
    assert_eq!(recorder.connect_failures(port), 1);
    assert_eq!(
        recorder.failed(port, Workload::Stream),
        21,
        "every caller still saw its failure"
    );
    assert_eq!(recorder.trips(port), 1, "a 502 trips the breaker at once");
}

/// A provider for `server` with a warm floor.
fn kept(server: &LoopbackServer, max: usize, floor: usize) -> Provider {
    Provider {
        max_connections: max,
        min_connections: floor,
        ..provider(port(server), 0)
    }
}

async fn open_now(server: &LoopbackServer, want: usize) {
    eventually(
        Duration::from_secs(1),
        "the server sees the connections",
        || server.open_connections() == want,
    )
    .await;
}

/// Starts a read of article `index` that the server holds until released.
async fn held_read(
    client: &Arc<Client>,
    server: &LoopbackServer,
    corpus: &Corpus,
    index: usize,
) -> (
    tokio::task::JoinHandle<Result<(), Error>>,
    tokio::sync::oneshot::Sender<()>,
) {
    let id = corpus.articles[index].message_id.clone();
    let (arrived, release) = server.hold_article(&id);
    let reader = Arc::clone(client);
    let read = tokio::spawn(async move { body(&reader, &id).await.map(drop) });
    arrived.await.unwrap();
    (read, release)
}

#[tokio::test]
async fn a_replaced_pools_busy_connection_counts_against_the_new_limit() {
    let corpus = Corpus::generate(7, 32, 16 * 1024);
    let impairment = Impairment {
        response_delay: Duration::from_millis(20),
        ..Default::default()
    };
    let server = LoopbackServer::start_impaired(corpus.articles.clone(), impairment)
        .await
        .unwrap();
    let (client, _) = new_client([kept(&server, 4, 2)], options(2));
    let client = Arc::new(client);
    client.warm().await;
    open_now(&server, 2).await;
    let (read, release) = held_read(&client, &server, &corpus, 0).await;

    client.replace([kept(&server, 4, 2)]).unwrap();
    open_now(&server, 1).await;
    client.warm().await;
    let mut burst = tokio::task::JoinSet::new();
    for article in &corpus.articles[1..] {
        let (client, id) = (Arc::clone(&client), article.message_id.clone());
        burst.spawn(async move { body(&client, &id).await.map(drop) });
    }
    while let Some(done) = burst.join_next().await {
        done.unwrap().unwrap();
    }
    release.send(()).unwrap();
    read.await.unwrap().unwrap();

    assert_eq!(server.peak_connections(), 4, "old and new together");
    // The old one closed after its read; the new pool's 3 wait out their idle timeout.
    open_now(&server, 3).await;
}

#[tokio::test]
async fn a_replaced_pool_closes_its_idle_connections_at_once() {
    let corpus = Corpus::generate(8, 2, 16 * 1024);
    let server = LoopbackServer::start(corpus.articles.clone())
        .await
        .unwrap();
    let (client, _) = new_client([kept(&server, 4, 2)], options(2));
    let client = Arc::new(client);
    client.warm().await;
    open_now(&server, 2).await;
    let (read, release) = held_read(&client, &server, &corpus, 0).await;

    // The old pool lives on for the read, but keeps nothing idle: no keepalives.
    client.replace([kept(&server, 4, 0)]).unwrap();
    open_now(&server, 1).await;
    // The busy one closes once its read is done.
    release.send(()).unwrap();
    read.await.unwrap().unwrap();
    open_now(&server, 0).await;
}

#[tokio::test]
async fn a_removed_provider_reopens_nothing_and_closes_after_its_read() {
    let corpus = Corpus::generate(9, 2, 16 * 1024);
    let server = LoopbackServer::start(corpus.articles.clone())
        .await
        .unwrap();
    let (client, _) = new_client([kept(&server, 4, 2)], options(2));
    let client = Arc::new(client);
    client.warm().await;
    open_now(&server, 2).await;
    let (read, release) = held_read(&client, &server, &corpus, 0).await;

    client.replace([]).unwrap();
    open_now(&server, 1).await;
    client.warm().await;
    open_now(&server, 1).await;
    release.send(()).unwrap();
    read.await.unwrap().unwrap();
    open_now(&server, 0).await;
    assert_eq!(server.peak_connections(), 2);
}

#[tokio::test]
async fn a_provider_removed_and_added_again_still_counts_its_old_connections() {
    let corpus = Corpus::generate(10, 2, 16 * 1024);
    let server = LoopbackServer::start(corpus.articles.clone())
        .await
        .unwrap();
    let (client, _) = new_client([kept(&server, 1, 0)], options(1));
    let client = Arc::new(client);
    let (read, release) = held_read(&client, &server, &corpus, 0).await;

    client.replace([]).unwrap();
    client.replace([kept(&server, 1, 0)]).unwrap();
    let (reader, id) = (Arc::clone(&client), corpus.articles[1].message_id.clone());
    let second = tokio::spawn(async move { body(&reader, &id).await.map(drop) });
    // Time for the second read to open a connection, if the pool lets it.
    tokio::time::sleep(Duration::from_millis(300)).await;
    let peak = server.peak_connections();

    release.send(()).unwrap();
    read.await.unwrap().unwrap();
    second.await.unwrap().unwrap();
    assert_eq!(peak, 1, "max_connections is 1 and the old read holds it");
}
