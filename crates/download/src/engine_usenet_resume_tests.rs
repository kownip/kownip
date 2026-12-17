//! A built-in Usenet download stopped mid-file goes on after a restart: the files it
//! finished are not fetched again, the file in progress goes on from its checkpoint,
//! and its progress starts where it stopped. A removed or failed job still deletes its
//! partial file.
//!
//! The job holds two files: the first is whole when the download stops in the second.
//! The run after the restart asks a fresh loopback server, so its per-article BODY
//! counts are what the resumed download fetched.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use super::engine_usenet::{safe, JobState, Pause, UsenetRuntime, UsenetRuntimes};
use super::usenet_testkit::{
    account, downloader, nzb_of, posted, Article, LoopbackServer, Posted, ARTICLE,
};
use super::Verify;

/// Articles of the first file and of the second.
const FIRST: usize = 8;
const SECOND: usize = 100;
/// The article of the second file the first run waits at.
const HELD: usize = 80;
const JOB: &str = "Show.S01";
const FIRST_NAME: &str = "Show.S01E01.mkv";
const SECOND_NAME: &str = "Show.S01E02.mkv";

/// `len` bytes behind a Matroska signature, in a pattern of `seed`.
fn video(len: usize, seed: u32) -> Vec<u8> {
    let mut data: Vec<u8> = (0..len as u32)
        .map(|i| ((i * 13 + seed * 7) % 241) as u8)
        .collect();
    data[..4].copy_from_slice(&[0x1A, 0x45, 0xDF, 0xA3]);
    data
}

/// The two files of the job, posted.
struct Post {
    nzb: Vec<u8>,
    first: Posted,
    second: Posted,
    first_data: Vec<u8>,
    second_data: Vec<u8>,
}

impl Post {
    fn new(prefix: &str) -> Post {
        let first_data = video(FIRST * ARTICLE, 1);
        let second_data = video(SECOND * ARTICLE, 2);
        let files = [
            posted(
                &format!("{prefix}a"),
                FIRST_NAME,
                &first_data,
                1_700_000_000,
            ),
            posted(
                &format!("{prefix}b"),
                SECOND_NAME,
                &second_data,
                1_700_000_000,
            ),
        ];
        let nzb = nzb_of(&files);
        let [first, second] = files;
        Post {
            nzb,
            first,
            second,
            first_data,
            second_data,
        }
    }

    /// Every article, less those of the second file at `missing`.
    fn served(&self, missing: &[usize]) -> Vec<Article> {
        let second = self
            .second
            .articles
            .iter()
            .enumerate()
            .filter(|(i, _)| !missing.contains(i))
            .map(|(_, a)| a.clone());
        self.first.articles.iter().cloned().chain(second).collect()
    }
}

/// The saved checkpoint of a job.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Kept {
    file: String,
    offset: u64,
    articles: u64,
}

fn job_file(folder: &Path, id: &str) -> PathBuf {
    folder
        .join(".jobs")
        .join(safe("dl"))
        .join(format!("{id}.json"))
}

fn saved(folder: &Path, id: &str) -> serde_json::Value {
    serde_json::from_slice(&std::fs::read(job_file(folder, id)).expect("the job is saved"))
        .expect("the job is JSON")
}

fn kept(folder: &Path, id: &str) -> Option<Kept> {
    let job = saved(folder, id);
    let c = job.get("checkpoint").filter(|c| !c.is_null())?;
    Some(Kept {
        file: c["file"].as_str().unwrap().to_string(),
        offset: c["offset"].as_u64().unwrap(),
        articles: c["articles"].as_u64().unwrap(),
    })
}

fn target(folder: &Path, name: &str) -> PathBuf {
    folder.join("kownip").join(JOB).join(name)
}

fn partial(folder: &Path) -> PathBuf {
    target(folder, SECOND_NAME).with_extension("kownip-partial")
}

/// Notified each time a job of `runtimes` completes or fails.
fn settled(runtimes: &UsenetRuntimes) -> Arc<tokio::sync::Notify> {
    let settled = Arc::new(tokio::sync::Notify::new());
    let hook = Arc::clone(&settled);
    runtimes.on_settled(move || hook.notify_one());
    settled
}

/// `f`, failing the test if it takes over 30 s.
async fn within<T>(f: impl std::future::Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(30), f)
        .await
        .expect("did not happen in time")
}

/// A job stopped by a graceful halt in its second file.
struct Halted {
    folder: tempfile::TempDir,
    post: Post,
    id: String,
    kept: Kept,
}

/// Downloads the job until the second file's read-ahead asks for article [`HELD`],
/// then stops the downloaders as the server does when it stops
/// ([`UsenetRuntimes::close`]). The read-ahead (64 articles) asks for [`HELD`] once
/// the download has read past article `HELD - 64` of the second file.
async fn halted(prefix: &str) -> Halted {
    let post = Post::new(prefix);
    let nntp = LoopbackServer::start(post.served(&[])).await.unwrap();
    let folder = tempfile::tempdir().unwrap();
    let runtimes = UsenetRuntimes::new(folder.path().to_path_buf());
    let runtime = runtimes
        .ensure(&downloader(
            "dl",
            vec![account("news", nntp.addr().port(), 4, 0)],
        ))
        .await
        .unwrap();
    let (arrived, release) = nntp.hold_article(&post.second.articles[HELD].message_id);
    let id = runtime
        .engine()
        .add(&post.nzb, JOB, "kownip", false, Verify::Header)
        .unwrap();
    within(arrived).await.unwrap();
    within(runtimes.close()).await;
    let _ = release.send(());

    let job = saved(folder.path(), &id);
    assert_eq!(job["state"], "downloading");
    let files: Vec<&str> = job["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f[0].as_str().unwrap())
        .collect();
    assert_eq!(files, [FIRST_NAME, SECOND_NAME]);
    let kept = kept(folder.path(), &id).expect("the halt saved a checkpoint");
    Halted {
        folder,
        post,
        id,
        kept,
    }
}

/// Starts downloader "dl" on `folder` again, on a fresh server with `articles`; paused
/// when `paused`.
async fn restart(
    folder: &Path,
    articles: Vec<Article>,
    paused: bool,
) -> (
    UsenetRuntimes,
    Arc<UsenetRuntime>,
    LoopbackServer,
    Arc<tokio::sync::Notify>,
) {
    let nntp = LoopbackServer::start(articles).await.unwrap();
    let runtimes = UsenetRuntimes::new(folder.to_path_buf());
    let settled = settled(&runtimes);
    let mut config = downloader("dl", vec![account("news", nntp.addr().port(), 4, 0)]);
    config.pause = paused.then_some(Pause::Indefinite);
    let runtime = runtimes.ensure(&config).await.unwrap();
    (runtimes, runtime, nntp, settled)
}

/// What the resumed run asked `nntp` for: no article of the first file, none of the
/// second before `from` (an article), each after it once.
fn asked_from(nntp: &LoopbackServer, post: &Post, from: usize) {
    for (i, a) in post.first.articles.iter().enumerate() {
        assert_eq!(
            nntp.body_commands_for(&a.message_id),
            0,
            "article {i} of the finished file was fetched again"
        );
    }
    for (i, a) in post.second.articles.iter().enumerate() {
        let want = usize::from(i >= from);
        assert_eq!(
            nntp.body_commands_for(&a.message_id),
            want,
            "article {i} of the second file (resumed from article {from})"
        );
    }
}

/// The job's files are whole and exact.
fn downloaded(folder: &Path, post: &Post) {
    assert_eq!(
        std::fs::read(target(folder, FIRST_NAME)).unwrap(),
        post.first_data
    );
    assert_eq!(
        std::fs::read(target(folder, SECOND_NAME)).unwrap(),
        post.second_data
    );
    assert!(!partial(folder).exists());
}

/// The article of the second file that `offset` starts.
fn article_at(offset: u64) -> usize {
    assert_eq!(offset % ARTICLE as u64, 0, "reads end at article ends");
    (offset / ARTICLE as u64) as usize
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_halted_download_goes_on_from_its_checkpoint_after_a_restart() {
    let Halted {
        folder,
        post,
        id,
        kept,
    } = halted("resume").await;
    let folder = folder.path();

    // The halt kept the first file whole and the second to its checkpoint, the
    // articles read for it with it.
    assert_eq!(kept.file, SECOND_NAME);
    let from = article_at(kept.offset);
    assert!(from > 0 && from <= HELD, "{kept:?}");
    assert_eq!(kept.articles, from as u64);
    assert_eq!(
        std::fs::read(target(folder, FIRST_NAME)).unwrap(),
        post.first_data
    );
    let held = std::fs::read(partial(folder)).unwrap();
    assert!(held.len() as u64 >= kept.offset);
    assert_eq!(
        held[..kept.offset as usize],
        post.second_data[..kept.offset as usize]
    );

    // After the restart the job starts where it stopped: its progress, before it
    // reads anything (the downloader starts paused).
    let (_runtimes, runtime, nntp, settled) = restart(folder, post.served(&[]), true).await;
    within(runtime.wait_parked(1)).await;
    let snapshot = runtime.snapshot().await;
    let [job] = snapshot.jobs.as_slice() else {
        panic!("one job: {:?}", snapshot.jobs)
    };
    assert_eq!(job.id, id);
    assert_eq!(job.state, JobState::Waiting);
    let total = (FIRST + SECOND) * ARTICLE;
    assert_eq!(job.total_bytes, Some(total as u64));
    assert_eq!(
        job.remaining_bytes,
        Some(total as u64 - (FIRST * ARTICLE) as u64 - kept.offset)
    );
    assert_eq!(job.articles_done, (FIRST + from) as u64);

    runtime.set_pause(None);
    within(settled.notified()).await;
    let snapshot = runtime.snapshot().await;
    let job = &snapshot.jobs[0];
    assert_eq!(job.state, JobState::Completed, "{:?}", job.message);
    assert_eq!(job.articles_done, (FIRST + SECOND) as u64);
    downloaded(folder, &post);
    asked_from(&nntp, &post, from);
}

/// A job whose download was in the second file when its process crashed, with a
/// checkpoint every 4 articles: the disk as it was at a moment the download ran,
/// before any stop. `verify` is the job's check.
async fn crashed(prefix: &str, verify: Verify) -> Halted {
    let post = Post::new(prefix);
    let nntp = LoopbackServer::start(post.served(&[])).await.unwrap();
    let folder = tempfile::tempdir().unwrap();
    let runtimes = UsenetRuntimes::new(folder.path().to_path_buf());
    let runtime = runtimes
        .ensure(&downloader(
            "dl",
            vec![account("news", nntp.addr().port(), 4, 0)],
        ))
        .await
        .unwrap();
    runtime.engine().set_checkpoint_bytes(4 * ARTICLE as u64);
    let (arrived, release) = nntp.hold_article(&post.second.articles[HELD].message_id);
    let id = runtime
        .engine()
        .add(&post.nzb, JOB, "kownip", false, verify)
        .unwrap();
    within(arrived).await.unwrap();
    // What a crash now leaves: the job file, then the partial file. The partial only
    // grows, and holds what the job file's checkpoint names before it is saved.
    let job = std::fs::read(job_file(folder.path(), &id)).unwrap();
    let written = std::fs::read(partial(folder.path())).unwrap();
    within(runtimes.close()).await;
    let _ = release.send(());
    std::fs::write(job_file(folder.path(), &id), job).unwrap();
    std::fs::write(partial(folder.path()), written).unwrap();

    let kept = kept(folder.path(), &id).expect("a checkpoint was saved on the way");
    assert_eq!(kept.file, SECOND_NAME);
    assert_eq!(kept.offset % (4 * ARTICLE) as u64, 0, "{kept:?}");
    assert!(kept.offset > 0, "{kept:?}");
    Halted {
        folder,
        post,
        id,
        kept,
    }
}

/// Resumes `job` and checks it completes exact, fetching only the articles of the
/// second file from its checkpoint on.
async fn resumes_exact(job: &Halted) {
    let folder = job.folder.path();
    let (_runtimes, runtime, nntp, settled) = restart(folder, job.post.served(&[]), false).await;
    within(settled.notified()).await;
    let snapshot = runtime.snapshot().await;
    assert_eq!(
        snapshot.jobs[0].state,
        JobState::Completed,
        "{:?}",
        snapshot.jobs[0].message
    );
    downloaded(folder, &job.post);
    asked_from(&nntp, &job.post, article_at(job.kept.offset));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn after_a_crash_the_bytes_written_past_the_checkpoint_are_cut_off() {
    let job = crashed("crash-tail", Verify::Full).await;
    // What the crash left past the checkpoint ends in a torn article.
    let partial = partial(job.folder.path());
    let end = job.kept.offset as usize + ARTICLE + 100;
    std::fs::write(&partial, &job.post.second_data[..end]).unwrap();
    resumes_exact(&job).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn after_a_crash_garbage_past_the_checkpoint_is_not_kept() {
    let job = crashed("crash-garbage", Verify::Header).await;
    let partial = partial(job.folder.path());
    let mut left = job.post.second_data[..job.kept.offset as usize].to_vec();
    left.extend(std::iter::repeat_n(0xAB, 3 * ARTICLE + 5));
    std::fs::write(&partial, left).unwrap();
    resumes_exact(&job).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_partial_shorter_than_its_checkpoint_starts_its_file_again() {
    let job = halted("short").await;
    let folder = job.folder.path();
    let partial = partial(folder);
    let short = std::fs::read(&partial).unwrap()[..job.kept.offset as usize - 100].to_vec();
    std::fs::write(&partial, short).unwrap();

    let (_runtimes, runtime, nntp, settled) = restart(folder, job.post.served(&[]), false).await;
    within(settled.notified()).await;
    assert_eq!(runtime.snapshot().await.jobs[0].state, JobState::Completed);
    downloaded(folder, &job.post);
    asked_from(&nntp, &job.post, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_job_saved_without_a_checkpoint_loads_and_starts_its_file_again() {
    let job = halted("old-format").await;
    let folder = job.folder.path();
    // A job saved before checkpoints were kept.
    let mut old = saved(folder, &job.id);
    old.as_object_mut().unwrap().remove("checkpoint");
    std::fs::write(job_file(folder, &job.id), serde_json::to_vec(&old).unwrap()).unwrap();

    let (_runtimes, runtime, nntp, settled) = restart(folder, job.post.served(&[]), true).await;
    within(runtime.wait_parked(1)).await;
    let snapshot = runtime.snapshot().await;
    assert_eq!(snapshot.jobs[0].id, job.id);
    assert_eq!(
        snapshot.jobs[0].remaining_bytes,
        Some((SECOND * ARTICLE) as u64)
    );
    runtime.set_pause(None);
    within(settled.notified()).await;
    assert_eq!(runtime.snapshot().await.jobs[0].state, JobState::Completed);
    downloaded(folder, &job.post);
    asked_from(&nntp, &job.post, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_resumed_job_removed_keeping_its_files_deletes_its_partial() {
    let job = halted("remove-keep").await;
    let folder = job.folder.path();
    assert!(partial(folder).exists(), "the halt keeps the partial");

    let (_runtimes, runtime, _nntp, _settled) = restart(folder, job.post.served(&[]), true).await;
    within(runtime.wait_parked(1)).await;
    within(runtime.engine().remove(&job.id, false))
        .await
        .unwrap();
    assert!(!partial(folder).exists());
    assert!(!job_file(folder, &job.id).exists());
    // The files it finished stay.
    assert_eq!(
        std::fs::read(target(folder, FIRST_NAME)).unwrap(),
        job.post.first_data
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_resumed_job_removed_with_its_files_deletes_its_folder() {
    let job = halted("remove-all").await;
    let folder = job.folder.path();
    assert!(partial(folder).exists(), "the halt keeps the partial");

    let (_runtimes, runtime, _nntp, _settled) = restart(folder, job.post.served(&[]), true).await;
    within(runtime.wait_parked(1)).await;
    within(runtime.engine().remove(&job.id, true))
        .await
        .unwrap();
    assert!(!folder.join("kownip").join(JOB).exists());
    assert!(!job_file(folder, &job.id).exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_deleted_downloader_deletes_the_partials_its_halt_kept() {
    let job = halted("retire").await;
    let folder = job.folder.path();
    assert!(partial(folder).exists(), "the halt keeps the partial");

    let (runtimes, runtime, _nntp, _settled) = restart(folder, job.post.served(&[]), true).await;
    within(runtime.wait_parked(1)).await;
    within(runtimes.remove("dl")).await;
    assert!(!partial(folder).exists());
    assert!(!job_file(folder, &job.id).exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_resumed_job_that_fails_deletes_its_partial() {
    let job = halted("fail").await;
    let folder = job.folder.path();
    let from = article_at(job.kept.offset);

    // An article after the checkpoint is gone from the provider.
    let gone = SECOND - 5;
    let (_runtimes, runtime, nntp, settled) =
        restart(folder, job.post.served(&[gone]), false).await;
    within(settled.notified()).await;
    let snapshot = runtime.snapshot().await;
    assert_eq!(snapshot.jobs[0].state, JobState::Failed);
    assert!(!partial(folder).exists());
    let saved = saved(folder, &job.id);
    assert_eq!(saved["state"], "failed");
    assert!(saved["checkpoint"].is_null());
    // It went on from its checkpoint before it failed.
    for a in &job.post.second.articles[..from] {
        assert_eq!(nntp.body_commands_for(&a.message_id), 0);
    }
}
