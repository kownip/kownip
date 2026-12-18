//! Password-protected posts through the engine: the password from the NZB or from the
//! name opens the archive, is kept with the release, and is never shown.

use std::path::Path;
use std::sync::Arc;

use super::engine_usenet::{UsenetEngine, UsenetRuntimes};
use super::usenet_testkit::{account, downloader, nzb_of, posted, LoopbackServer, Posted};
use super::{DownloadItem, ItemStatus, Verify};

const PASSWORD: &str = "secret";

/// The content of `Movie.mkv` in the encrypted fixtures.
fn movie() -> Vec<u8> {
    let mut data: Vec<u8> = (0..9_001u32)
        .map(|i| 7u8.wrapping_add(((i * 13 + i / 251) % 241) as u8))
        .collect();
    data[..4].copy_from_slice(&[0x1A, 0x45, 0xDF, 0xA3]);
    data
}

/// A post of an encrypted 7z archive, headers included, and its NZB with the password
/// in its head when `meta`.
async fn encrypted_post(meta: bool) -> (LoopbackServer, Vec<u8>) {
    let archive = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../usenet/src/archive/testdata/movie-encrypted-headers.7z"
    ))
    .unwrap();
    let files: [Posted; 1] = [posted("pw", "movie.7z", &archive, 1_700_000_000)];
    let mut nzb = String::from_utf8(nzb_of(&files)).unwrap();
    if meta {
        nzb = nzb.replace(
            "<nzb>",
            &format!("<nzb><head><meta type=\"password\">{PASSWORD}</meta></head>"),
        );
    }
    let [post] = files;
    let server = LoopbackServer::start(post.articles).await.unwrap();
    (server, nzb.into_bytes())
}

async fn engine_on(folder: &Path, server: &LoopbackServer) -> (UsenetRuntimes, Arc<UsenetEngine>) {
    let runtimes = UsenetRuntimes::new(folder.to_path_buf());
    let account = account("news", server.addr().port(), 4, 0);
    let runtime = runtimes
        .ensure(&downloader("dl", vec![account]))
        .await
        .unwrap();
    let engine = Arc::clone(runtime.engine());
    (runtimes, engine)
}

async fn settled(engine: &UsenetEngine, id: &str) -> DownloadItem {
    let mut changes = engine.changes();
    loop {
        changes.borrow_and_update();
        let item = engine
            .items("kownip")
            .into_iter()
            .find(|i| i.id == id)
            .expect("the job is listed");
        if matches!(item.status, ItemStatus::Completed | ItemStatus::Failed) {
            return item;
        }
        changes.changed().await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_password_of_the_nzb_or_of_the_name_opens_the_post_and_is_kept() {
    for (meta, name) in [
        (true, "The.Movie.2021"),
        (false, "The.Movie.2021{{secret}}"),
    ] {
        let (server, nzb) = encrypted_post(meta).await;
        let folder = tempfile::tempdir().unwrap();
        let (runtimes, engine) = engine_on(folder.path(), &server).await;
        let id = engine
            .add(&nzb, name, "kownip", false, Verify::Full)
            .unwrap();
        let item = settled(&engine, &id).await;
        assert_eq!(item.status, ItemStatus::Completed, "{:?}", item.message);
        // Neither the name nor the folder holds the password.
        assert_eq!(item.title, "The.Movie.2021");
        let dir = folder.path().join("kownip/The.Movie.2021");
        assert_eq!(item.output_path.as_deref(), dir.to_str());
        assert_eq!(std::fs::read(dir.join("Movie.mkv")).unwrap(), movie());
        assert!(!format!("{:?}", engine.release(&id)).contains(PASSWORD));

        // A restart keeps the password with the release.
        runtimes.stop("dl").await;
        drop((runtimes, engine));
        let (_runtimes, engine) = engine_on(folder.path(), &server).await;
        let release = engine.release(&id).expect("the release is kept");
        assert_eq!(release.passwords.reveal().collect::<Vec<_>>(), [PASSWORD]);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_missing_or_wrong_password_fails_the_job_for_good() {
    for name in ["The.Movie.2021", "The.Movie.2021{{mistaken}}"] {
        let (server, nzb) = encrypted_post(false).await;
        let folder = tempfile::tempdir().unwrap();
        let (_runtimes, engine) = engine_on(folder.path(), &server).await;
        let id = engine
            .add(&nzb, name, "kownip", true, Verify::Header)
            .unwrap();
        let item = settled(&engine, &id).await;
        assert_eq!(item.status, ItemStatus::Failed);
        assert!(!item.retryable, "the poller blocklists it");
        let message = item.message.unwrap();
        assert!(message.contains("encrypted"), "{message}");
        assert!(!message.contains("mistaken"), "{message}");
    }
}
