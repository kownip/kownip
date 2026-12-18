//! The line of active jobs of a built-in Usenet downloader: at most `active_jobs`
//! work together (from the start of the check through the download), the others wait in
//! the order they were added, also after a restart, and a job holds no place while it
//! waits for the providers.
//!
//! A job is held at the loopback server's article of its post, so the test knows when it
//! runs and ends it when it wants. The tests wait on the engine's change signal, never on
//! the clock.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use futures_util::FutureExt as _;
use tokio::sync::oneshot;

use super::engine_usenet::{
    JobState, UsenetEngine, UsenetRuntime, UsenetRuntimes, QUEUED_DOWNLOAD_STEP, QUEUED_STEP,
    WAITING_STEP,
};
use super::usenet_testkit::{
    account, downloader, mkv, nzb_of, posted, Article, LoopbackServer, ARTICLE,
};
use super::{ActiveJobs, DownloadItem, ItemStatus, Verify};

/// One job's post: its NZB and the signals of its held article.
struct Held {
    xml: Vec<u8>,
    arrived: Option<oneshot::Receiver<()>>,
    release: Option<oneshot::Sender<()>>,
}

/// An NZB and the ids of its articles.
type Posted = (Vec<u8>, Vec<String>);

/// The articles of `count` posts of `len` bytes, and each one's NZB and article ids.
fn posts(count: usize, len: usize) -> (Vec<Article>, Vec<Posted>) {
    let mut articles = Vec::new();
    let mut each = Vec::new();
    for i in 0..count {
        let post = posted(&format!("job{i}"), "movie.mkv", &mkv(len), 0);
        let ids = post.articles.iter().map(|a| a.message_id.clone()).collect();
        each.push((nzb_of(std::slice::from_ref(&post)), ids));
        articles.extend(post.articles);
    }
    (articles, each)
}

/// Holds article `n` of every post on `nntp`.
fn hold(nntp: &LoopbackServer, each: &[(Vec<u8>, Vec<String>)], n: usize) -> Vec<Held> {
    each.iter()
        .map(|(xml, ids)| {
            let (arrived, release) = nntp.hold_article(&ids[n]);
            Held {
                xml: xml.clone(),
                arrived: Some(arrived),
                release: Some(release),
            }
        })
        .collect()
}

impl Held {
    /// Resolves when the job asked for its held article.
    async fn arrive(&mut self) {
        let arrived = self.arrived.take().expect("not awaited twice");
        within(arrived).await.expect("the server is up");
    }

    /// Whether the job has asked for its held article yet.
    fn has_arrived(&mut self) -> bool {
        let arrived = self.arrived.as_mut().expect("not awaited yet");
        arrived.now_or_never().is_some_and(|r| r.is_ok())
    }

    /// Lets the held article through, so the job goes on.
    fn release(&mut self) {
        let _ = self.release.take().expect("released once").send(());
    }
}

/// `f`, ending a test that would hang.
async fn within<F: std::future::Future>(f: F) -> F::Output {
    tokio::time::timeout(Duration::from_secs(60), f)
        .await
        .expect("in time")
}

/// Starts downloader "dl" in `folder` with `active_jobs`, or changes the running one.
/// A held article blocks its connection: there is room for every held job.
async fn run(runtimes: &UsenetRuntimes, port: u16, active_jobs: ActiveJobs) -> Arc<UsenetRuntime> {
    let mut config = downloader("dl", vec![account("news", port, 32, 0)]);
    config.active_jobs = active_jobs;
    runtimes.ensure(&config).await.expect("it runs")
}

fn runtimes(folder: &Path) -> UsenetRuntimes {
    UsenetRuntimes::new(folder.to_path_buf())
}

fn add(engine: &Arc<UsenetEngine>, name: &str, xml: &[u8]) -> String {
    engine
        .add(xml, name, "kownip", false, Verify::Full)
        .expect("the job is added")
}

fn item(engine: &UsenetEngine, id: &str) -> Option<DownloadItem> {
    engine.items("kownip").into_iter().find(|i| i.id == id)
}

fn step(engine: &UsenetEngine, id: &str) -> Option<String> {
    item(engine, id).and_then(|i| i.step)
}

/// Whether the job waits for a place to be checked.
fn queued(engine: &UsenetEngine, id: &str) -> bool {
    step(engine, id).as_deref() == Some(QUEUED_STEP)
}

/// Resolves when `ready` holds, read again after every change the engine signals. The
/// receiver is made before the first read, so no change is lost.
async fn until(engine: &UsenetEngine, mut ready: impl FnMut() -> bool) {
    let mut changes = engine.changes();
    within(async {
        while !ready() {
            changes.changed().await.expect("the engine is up");
        }
    })
    .await;
}

/// The job completes.
async fn completes(engine: &UsenetEngine, id: &str) {
    until(engine, || {
        item(engine, id)
            .is_some_and(|i| matches!(i.status, ItemStatus::Completed | ItemStatus::Failed))
    })
    .await;
    let item = item(engine, id).expect("the job is listed");
    assert_eq!(item.status, ItemStatus::Completed, "{:?}", item.message);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn at_most_the_limit_are_active_in_the_order_added_and_a_higher_limit_starts_the_rest() {
    let (articles, each) = posts(4, ARTICLE);
    let nntp = LoopbackServer::start(articles).await.unwrap();
    let port = nntp.addr().port();
    let mut held = hold(&nntp, &each, 0);
    let folder = tempfile::tempdir().unwrap();
    let runtimes = runtimes(folder.path());
    let runtime = run(&runtimes, port, ActiveJobs::Two).await;
    let engine = runtime.engine();

    let ids: Vec<String> = held
        .iter()
        .enumerate()
        .map(|(i, h)| add(engine, &format!("Episode.{i}"), &h.xml))
        .collect();
    held[0].arrive().await;
    held[1].arrive().await;
    // The first two run; the others wait, and say so on both lists.
    assert!(!queued(engine, &ids[0]) && !queued(engine, &ids[1]));
    assert!(queued(engine, &ids[2]) && queued(engine, &ids[3]));
    assert!(!held[2].has_arrived() && !held[3].has_arrived());
    let jobs = runtime.snapshot().await.jobs;
    let states: Vec<JobState> = jobs.iter().map(|j| j.state).collect();
    assert_eq!(
        states,
        [
            JobState::Checking,
            JobState::Checking,
            JobState::Waiting,
            JobState::Waiting
        ]
    );
    assert_eq!(jobs[2].step.as_deref(), Some(QUEUED_STEP));

    // The third starts when one ends, before the fourth.
    held[0].release();
    held[2].arrive().await;
    assert!(!queued(engine, &ids[2]) && queued(engine, &ids[3]));
    assert!(!held[3].has_arrived());

    // A higher limit starts the next one without a restart.
    run(&runtimes, port, ActiveJobs::All).await;
    held[3].arrive().await;
    assert!(!queued(engine, &ids[3]));

    for h in held.iter_mut().skip(1) {
        h.release();
    }
    for id in &ids {
        completes(engine, id).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_lower_limit_lets_active_jobs_finish_and_holds_the_next_ones() {
    let (articles, each) = posts(5, ARTICLE);
    let nntp = LoopbackServer::start(articles).await.unwrap();
    let port = nntp.addr().port();
    let mut held = hold(&nntp, &each, 0);
    let folder = tempfile::tempdir().unwrap();
    let runtimes = runtimes(folder.path());
    let runtime = run(&runtimes, port, ActiveJobs::Four).await;
    let engine = runtime.engine();

    let mut ids: Vec<String> = (0..4)
        .map(|i| add(engine, &format!("Episode.{i}"), &held[i].xml))
        .collect();
    for h in held.iter_mut().take(4) {
        h.arrive().await;
    }
    run(&runtimes, port, ActiveJobs::One).await;
    ids.push(add(engine, "Episode.4", &held[4].xml));
    assert!(queued(engine, &ids[4]));

    // Three of the four running jobs end; one still runs, so the limit of one holds.
    for i in 0..3 {
        held[i].release();
        completes(engine, &ids[i]).await;
    }
    assert!(queued(engine, &ids[4]));
    assert!(!held[4].has_arrived());

    held[3].release();
    held[4].arrive().await;
    assert!(!queued(engine, &ids[4]));
    held[4].release();
    for id in &ids {
        completes(engine, id).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn removing_a_waiting_job_and_a_running_job_keeps_the_count_right() {
    let (articles, each) = posts(4, ARTICLE);
    let nntp = LoopbackServer::start(articles).await.unwrap();
    let mut held = hold(&nntp, &each, 0);
    let folder = tempfile::tempdir().unwrap();
    let runtimes = runtimes(folder.path());
    let runtime = run(&runtimes, nntp.addr().port(), ActiveJobs::One).await;
    let engine = runtime.engine();

    let running = add(engine, "Episode.0", &held[0].xml);
    held[0].arrive().await;
    let removed = add(engine, "Episode.1", &held[1].xml);
    let next = add(engine, "Episode.2", &held[2].xml);
    assert!(queued(engine, &removed) && queued(engine, &next));

    // A waiting job that is removed leaves the line; the running one keeps its place.
    within(engine.remove(&removed, true)).await.unwrap();
    assert!(item(engine, &removed).is_none());
    assert!(queued(engine, &next));
    assert!(!held[2].has_arrived());

    // A running job that is removed frees its place for the next in line, once.
    within(engine.remove(&running, true)).await.unwrap();
    held[2].arrive().await;
    assert!(!held[1].has_arrived(), "the removed job never runs");
    let last = add(engine, "Episode.3", &held[3].xml);
    assert!(queued(engine, &last), "one job runs: the limit is full");
    assert!(!held[3].has_arrived());

    held[2].release();
    held[3].arrive().await;
    held[3].release();
    for id in [&next, &last] {
        completes(engine, id).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_wait_for_the_providers_frees_the_place() {
    let (_, each) = posts(2, ARTICLE);
    let closed_port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let folder = tempfile::tempdir().unwrap();
    let runtimes = runtimes(folder.path());
    let runtime = run(&runtimes, closed_port, ActiveJobs::One).await;
    let engine = runtime.engine();
    engine.set_retry_delays(vec![Duration::from_secs(600)]);

    let first = add(engine, "Episode.0", &each[0].0);
    let second = add(engine, "Episode.1", &each[1].0);
    // The limit is one. Both reach the wait for the providers, so the first gave its
    // place up when its check found them unavailable.
    until(engine, || {
        [&first, &second]
            .iter()
            .all(|id| step(engine, id).as_deref() == Some(WAITING_STEP))
    })
    .await;
    within(runtimes.close()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn jobs_go_on_after_a_restart_in_the_order_they_were_added() {
    let (articles, each) = posts(4, ARTICLE);
    let nntp = LoopbackServer::start(articles).await.unwrap();
    let port = nntp.addr().port();
    let folder = tempfile::tempdir().unwrap();

    // The first run saves four unfinished jobs: the first check is held, then it stops.
    let first_run = runtimes(folder.path());
    let (asked, _kept) = nntp.hold_article(&each[0].1[0]);
    let runtime = run(&first_run, port, ActiveJobs::One).await;
    let ids: Vec<String> = each
        .iter()
        .enumerate()
        .map(|(i, (xml, _))| add(runtime.engine(), &format!("Episode.{i}"), xml))
        .collect();
    within(asked).await.unwrap();
    within(first_run.close()).await;
    drop(runtime);

    // The second run takes up all four. One is active at a time, and they come in the
    // order they were added, whatever order the folder lists.
    let mut held = hold(&nntp, &each, 0);
    let second_run = runtimes(folder.path());
    let runtime = run(&second_run, port, ActiveJobs::One).await;
    let engine = runtime.engine();
    for turn in 0..held.len() {
        held[turn].arrive().await;
        for (later, id) in ids.iter().enumerate().skip(turn + 1) {
            assert!(
                queued(engine, id),
                "job {later} waits while job {turn} runs"
            );
            assert!(!held[later].has_arrived());
        }
        assert!(!queued(engine, &ids[turn]));
        held[turn].release();
    }
    for id in &ids {
        completes(engine, id).await;
    }
}

/// Three articles per post: the header check reads the first and the last, only the
/// download reads the middle one.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_job_keeps_its_place_through_its_download_also_after_a_restart() {
    let (articles, each) = posts(2, 3 * ARTICLE);
    let nntp = LoopbackServer::start(articles).await.unwrap();
    let port = nntp.addr().port();
    let mut held = hold(&nntp, &each, 1);
    let folder = tempfile::tempdir().unwrap();
    let first_run = runtimes(folder.path());
    let runtime = run(&first_run, port, ActiveJobs::One).await;
    let engine = runtime.engine();

    let first = add(engine, "Episode.0", &held[0].xml);
    let second = add(engine, "Episode.1", &held[1].xml);
    held[0].arrive().await;
    let status = |engine: &UsenetEngine, id: &str| item(engine, id).expect("listed").status;
    assert_eq!(status(engine, &first), ItemStatus::Downloading);
    assert!(queued(engine, &second), "its check has not started");

    // With room for both, both download.
    run(&first_run, port, ActiveJobs::Two).await;
    held[1].arrive().await;
    assert_eq!(status(engine, &second), ItemStatus::Downloading);
    within(first_run.close()).await;
    drop(runtime);

    // After a restart with room for one, the second waits to go on with its download.
    let mut held = hold(&nntp, &each, 1);
    let second_run = runtimes(folder.path());
    let runtime = run(&second_run, port, ActiveJobs::One).await;
    let engine = runtime.engine();
    held[0].arrive().await;
    assert_eq!(status(engine, &first), ItemStatus::Downloading);
    assert_eq!(status(engine, &second), ItemStatus::Queued);
    assert_eq!(step(engine, &second).as_deref(), Some(QUEUED_DOWNLOAD_STEP));
    let jobs = runtime.snapshot().await.jobs;
    assert_eq!(jobs[1].state, JobState::Waiting);
    assert_eq!(jobs[1].step.as_deref(), Some(QUEUED_DOWNLOAD_STEP));
    assert!(!held[1].has_arrived());

    held[0].release();
    held[1].arrive().await;
    assert_eq!(status(engine, &second), ItemStatus::Downloading);
    held[1].release();
    for id in [&first, &second] {
        completes(engine, id).await;
    }
}
