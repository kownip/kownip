//! Posts the engine cannot read straight out of their articles: compressed archives, and
//! posts with articles missing that their PAR2 files repair. The job ends with the files
//! to import alone in its folder, or fails with nothing there.

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use md5::{Digest, Md5};
use sevenz_rust2::encoder_options::{AesEncoderOptions, Lzma2Options};
use sevenz_rust2::{ArchiveEntry, ArchiveWriter, Password};

use super::engine_usenet::{UsenetEngine, UsenetRuntimes};
use super::usenet_testkit::{
    account, downloader, nzb_of, posted, Article, LoopbackServer, Posted, ARTICLE,
};
use super::{DownloadItem, ItemStatus, Verify};

const JOB: &str = "The.Movie.2021.1080p.WEB-DL";
/// The slices of the test PAR2 sets.
const SLICE: usize = 8 << 10;

/// `len` bytes behind a Matroska signature that pack to about 7/8.
fn movie(len: usize) -> Vec<u8> {
    let mut state = 0x9e37_79b9_u32;
    let mut data: Vec<u8> = (0..len)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            (state & 0x7f) as u8
        })
        .collect();
    data[..4].copy_from_slice(&[0x1A, 0x45, 0xDF, 0xA3]);
    data
}

fn compressed(name: &str, data: &[u8]) -> Vec<u8> {
    locked(name, data, None)
}

/// [`compressed`], encrypted with `password`.
fn locked(name: &str, data: &[u8], password: Option<&str>) -> Vec<u8> {
    let mut writer = ArchiveWriter::new(Cursor::new(Vec::new())).unwrap();
    let mut methods = vec![Lzma2Options::from_level(1).into()];
    if let Some(password) = password {
        methods.insert(0, AesEncoderOptions::new(Password::new(password)).into());
    }
    writer.set_content_methods(methods);
    let entry = ArchiveEntry::new_file(name);
    writer.push_archive_entry(entry, Some(data)).unwrap();
    let bytes = writer.finish().unwrap().into_inner();
    assert!(bytes.len() < data.len());
    bytes
}

/// PAR2's GF(2^16) product.
fn mul(a: u16, b: u16) -> u16 {
    let (mut a, mut b, mut product) = (u32::from(a), b, 0);
    while b != 0 {
        if b & 1 != 0 {
            product ^= a;
        }
        a <<= 1;
        if a & 0x1_0000 != 0 {
            a ^= 0x1_100b;
        }
        b >>= 1;
    }
    u16::try_from(product).unwrap()
}

fn pow(base: u16, exponent: u32) -> u16 {
    (0..exponent).fold(1, |product, _| mul(product, base))
}

/// The constant of input slice `n`: the n-th power of 2 that has the field's full order.
fn constant(n: usize) -> u16 {
    let logs = (1u32..).filter(|l| [3, 5, 17, 257].iter().all(|p| l % p != 0));
    pow(2, logs.into_iter().nth(n).unwrap())
}

fn packet(set: [u8; 16], kind: &[u8; 16], body: &[u8]) -> Vec<u8> {
    let mut tail = set.to_vec();
    tail.extend_from_slice(kind);
    tail.extend_from_slice(body);
    let mut packet = b"PAR2\0PKT".to_vec();
    packet.extend_from_slice(&(32 + tail.len() as u64).to_le_bytes());
    packet.extend_from_slice(&Md5::digest(&tail));
    packet.extend_from_slice(&tail);
    packet
}

/// The PAR2 set of one file: its index, and a volume of `recovery` slices.
fn par2(name: &str, data: &[u8], recovery: u32) -> (Vec<u8>, Vec<u8>) {
    let mut name = name.as_bytes().to_vec();
    name.resize(name.len().next_multiple_of(4), 0);
    let start = Md5::digest(&data[..data.len().min(16 << 10)]);
    let length = (data.len() as u64).to_le_bytes();
    let mut id = start.to_vec();
    id.extend_from_slice(&length);
    id.extend_from_slice(&name);
    let id = Md5::digest(&id);
    let mut main = (SLICE as u64).to_le_bytes().to_vec();
    main.extend_from_slice(&1u32.to_le_bytes());
    main.extend_from_slice(&id);
    let set: [u8; 16] = Md5::digest(&main).into();
    let mut file = id.to_vec();
    file.extend_from_slice(&Md5::digest(data));
    file.extend_from_slice(&start);
    file.extend_from_slice(&length);
    file.extend_from_slice(&name);
    let slices: Vec<Vec<u8>> = data
        .chunks(SLICE)
        .map(|slice| {
            let mut slice = slice.to_vec();
            slice.resize(SLICE, 0);
            slice
        })
        .collect();
    let mut sums = id.to_vec();
    for slice in &slices {
        sums.extend_from_slice(&Md5::digest(slice));
        sums.extend_from_slice(&crc32(slice).to_le_bytes());
    }
    let index = [
        packet(set, b"PAR 2.0\0Main\0\0\0\0", &main),
        packet(set, b"PAR 2.0\0FileDesc", &file),
        packet(set, b"PAR 2.0\0IFSC\0\0\0\0", &sums),
    ]
    .concat();
    let constants: Vec<u16> = (0..slices.len()).map(constant).collect();
    let mut volume = Vec::new();
    for exponent in 0..recovery {
        let mut sum = vec![0u16; SLICE / 2];
        for (slice, &constant) in slices.iter().zip(&constants) {
            let factor = pow(constant, exponent);
            for (sum, word) in sum.iter_mut().zip(slice.chunks(2)) {
                *sum ^= mul(u16::from_le_bytes([word[0], word[1]]), factor);
            }
        }
        let mut body = exponent.to_le_bytes().to_vec();
        body.extend(sum.iter().flat_map(|word| word.to_le_bytes()));
        volume.extend(packet(set, b"PAR 2.0\0RecvSlic", &body));
    }
    (index, volume)
}

fn crc32(data: &[u8]) -> u32 {
    !data.iter().fold(!0, |crc: u32, &byte| {
        (0..8).fold(crc ^ u32::from(byte), |crc, _| {
            (crc >> 1) ^ (0xedb8_8320 & (crc & 1).wrapping_neg())
        })
    })
}

/// A file called `name`, posted with the PAR2 set made of it, `recovery` slices strong.
struct Post {
    files: Vec<Posted>,
}

impl Post {
    fn new(prefix: &str, name: &str, data: &[u8], recovery: u32) -> Post {
        let date = 1_700_000_000;
        let mut files = vec![posted(&format!("{prefix}a"), name, data, date)];
        if recovery > 0 {
            let (index, volume) = par2(name, data, recovery);
            files.push(posted(&format!("{prefix}i"), "set.par2", &index, date));
            let name = format!("set.vol0+{recovery}.par2");
            files.push(posted(&format!("{prefix}v"), &name, &volume, date));
        }
        Post { files }
    }

    fn nzb(&self) -> Vec<u8> {
        nzb_of(&self.files)
    }

    /// Every article, less those of the first file at `missing`.
    fn served(&self, missing: &[usize]) -> Vec<Article> {
        let first = self.files[0].articles.iter().enumerate();
        let first = first.filter(|(i, _)| !missing.contains(i));
        let rest = self.files[1..].iter().flat_map(|file| &file.articles);
        first.map(|(_, a)| a).chain(rest).cloned().collect()
    }
}

async fn engine_on(folder: &Path, server: &LoopbackServer) -> (UsenetRuntimes, Arc<UsenetEngine>) {
    let runtimes = UsenetRuntimes::new(folder.to_path_buf());
    let account = account("news", server.addr().port(), 4, 0);
    let config = downloader("dl", vec![account]);
    let engine = Arc::clone(runtimes.ensure(&config).await.unwrap().engine());
    (runtimes, engine)
}

async fn settled(engine: &UsenetEngine, id: &str) -> DownloadItem {
    let mut changes = engine.changes();
    let ended = async {
        loop {
            changes.borrow_and_update();
            let mut items = engine.items("kownip").into_iter();
            let item = items.find(|i| i.id == id).expect("the job is listed");
            if matches!(item.status, ItemStatus::Completed | ItemStatus::Failed) {
                return item;
            }
            changes.changed().await.unwrap();
        }
    };
    tokio::time::timeout(Duration::from_secs(60), ended)
        .await
        .expect("the job did not end")
}

/// The files of the job's folder, by name.
fn downloaded(folder: &Path) -> Vec<(String, Vec<u8>)> {
    let Ok(entries) = std::fs::read_dir(folder.join("kownip").join(JOB)) else {
        return Vec::new();
    };
    entries
        .map(|entry| entry.unwrap())
        .map(|e| {
            (
                e.file_name().into_string().unwrap(),
                std::fs::read(e.path()).unwrap(),
            )
        })
        .collect()
}

fn work_dir(folder: &Path, id: &str) -> PathBuf {
    folder.join(".jobs/dl").join(format!("{id}.work"))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_compressed_archive_is_unpacked_in_download_mode_only() {
    let data = movie(60_000);
    let post = Post::new("c", "a.7z", &compressed("Movie.2021.mkv", &data), 0);
    let server = LoopbackServer::start(post.served(&[])).await.unwrap();
    let folder = tempfile::tempdir().unwrap();
    let (_runtimes, engine) = engine_on(folder.path(), &server).await;
    let id = engine
        .add(&post.nzb(), JOB, "kownip", false, Verify::Header)
        .unwrap();
    let item = settled(&engine, &id).await;
    assert_eq!(item.status, ItemStatus::Completed, "{:?}", item.message);
    assert_eq!(item.total_bytes, Some(60_000));
    let found = downloaded(folder.path());
    assert!(found == [("Movie.2021.mkv".to_owned(), data)]);
    let release = engine.release(&id).unwrap();
    assert_eq!(release.files.len(), 1);

    let streamed = engine
        .add(&post.nzb(), "Other", "kownip", true, Verify::Header)
        .unwrap();
    let item = settled(&engine, &streamed).await;
    assert_eq!(item.status, ItemStatus::Failed);
    assert!(item.message.unwrap().contains("cannot be streamed"));
    engine.remove(&id, true).await.unwrap();
    assert!(downloaded(folder.path()).is_empty());
    assert!(!work_dir(folder.path(), &id).exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_password_of_a_compressed_archive_opens_it_and_is_kept() {
    let data = movie(40_000);
    let archive = locked("Movie.2021.mkv", &data, Some("secret"));
    let post = Post::new("p", "a.7z", &archive, 0);
    let server = LoopbackServer::start(post.served(&[])).await.unwrap();
    let folder = tempfile::tempdir().unwrap();
    let (_runtimes, engine) = engine_on(folder.path(), &server).await;
    for (password, opens) in [("mistaken", false), ("secret", true)] {
        let name = format!("{JOB}{{{{{password}}}}}");
        let id = engine
            .add(&post.nzb(), &name, "kownip", false, Verify::Header)
            .unwrap();
        let item = settled(&engine, &id).await;
        let found = downloaded(folder.path());
        if opens {
            assert_eq!(item.status, ItemStatus::Completed, "{:?}", item.message);
            assert!(found == [("Movie.2021.mkv".to_owned(), data.clone())]);
            let kept = engine.release(&id).unwrap().passwords;
            assert_eq!(kept.reveal().collect::<Vec<_>>(), [password]);
        } else {
            assert_eq!(item.status, ItemStatus::Failed);
            assert!(!item.message.unwrap().contains(password));
            assert!(found.is_empty());
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn missing_articles_are_repaired_also_when_the_download_finds_them() {
    let data = movie(80 * ARTICLE);
    let archive = compressed("Movie.2021.mkv", &data[..10 * ARTICLE]);
    for (prefix, name, post_data, missing, expected) in [
        // The check reads the first and the last articles; the download finds the rest.
        ("m", "Movie.2021.mkv", &data, vec![50, 51], data.as_slice()),
        // A whole start missing: the check finds it.
        ("n", "Movie.2021.mkv", &data, vec![0, 50], data.as_slice()),
        ("o", "a.7z", &archive, vec![3], &data[..10 * ARTICLE]),
    ] {
        let post = Post::new(prefix, name, post_data, 4);
        let server = LoopbackServer::start(post.served(&missing)).await.unwrap();
        let folder = tempfile::tempdir().unwrap();
        let (_runtimes, engine) = engine_on(folder.path(), &server).await;
        let id = engine
            .add(&post.nzb(), JOB, "kownip", false, Verify::Header)
            .unwrap();
        let item = settled(&engine, &id).await;
        assert_eq!(item.status, ItemStatus::Completed, "{:?}", item.message);
        let found = downloaded(folder.path());
        assert!(found == [("Movie.2021.mkv".to_owned(), expected.to_vec())]);
    }
}

/// An article chooses its place in the file. One far past the end is a lost one: the
/// file on disk does not grow to it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_article_past_the_end_of_its_file_is_repaired_as_a_lost_one() {
    let data = movie(10 * ARTICLE);
    let post = Post::new("x", "a.7z", &compressed("Movie.2021.mkv", &data), 4);
    let mut articles = post.served(&[]);
    let wire = &articles[3].wire;
    let line = |begin: u64| {
        format!(
            "=ypart begin={begin} end={}\r\n",
            begin + ARTICLE as u64 - 1
        )
    };
    let (real, far) = (line(3 * ARTICLE as u64 + 1), line((1 << 60) + 1));
    let at = wire.windows(real.len()).position(|w| w == real.as_bytes());
    let at = at.expect("the article says where it is");
    let moved = [&wire[..at], far.as_bytes(), &wire[at + real.len()..]].concat();
    articles[3].wire = moved;
    let server = LoopbackServer::start(articles).await.unwrap();
    let folder = tempfile::tempdir().unwrap();
    let (_runtimes, engine) = engine_on(folder.path(), &server).await;
    let id = engine
        .add(&post.nzb(), JOB, "kownip", false, Verify::Header)
        .unwrap();
    let item = settled(&engine, &id).await;
    assert_eq!(item.status, ItemStatus::Completed, "{:?}", item.message);
    assert!(downloaded(folder.path()) == [("Movie.2021.mkv".to_owned(), data)]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_post_the_par2_files_cannot_repair_fails_and_leaves_nothing() {
    // The last article is one short slice; every other one is two.
    let data = movie(80 * ARTICLE + 100);
    let post = Post::new("f", "Movie.2021.mkv", &data, 2);
    for (missing, reason) in [
        (vec![50, 80], "3 PAR2 blocks needed, 2 available"),
        (vec![50, 51], "more than the PAR2 files"),
    ] {
        let server = LoopbackServer::start(post.served(&missing)).await.unwrap();
        let folder = tempfile::tempdir().unwrap();
        let (_runtimes, engine) = engine_on(folder.path(), &server).await;
        let id = engine
            .add(&post.nzb(), JOB, "kownip", false, Verify::Header)
            .unwrap();
        let item = settled(&engine, &id).await;
        assert_eq!(item.status, ItemStatus::Failed);
        assert!(!item.retryable);
        let message = item.message.unwrap();
        assert!(message.starts_with("Missing") || message.starts_with("Too many"));
        assert!(message.contains(reason), "{message}");
        assert!(downloaded(folder.path()).is_empty());
        engine.remove(&id, false).await.unwrap();
        assert!(!work_dir(folder.path(), &id).exists());
    }
}

/// A compressed post whose download stopped (the server stops) with articles kept, and
/// the folder it was in. Its articles from the last on were not answered.
async fn stopped(prefix: &str) -> (tempfile::TempDir, Post, Vec<u8>, String) {
    let data = movie(100 * ARTICLE);
    let post = Post::new(prefix, "a.7z", &compressed("Movie.2021.mkv", &data), 0);
    let server = LoopbackServer::start(post.served(&[])).await.unwrap();
    let folder = tempfile::tempdir().unwrap();
    let (runtimes, engine) = engine_on(folder.path(), &server).await;
    // 64 articles are asked for ahead: this one once the 11th is written.
    let (arrived, release) = server.hold_article(&post.files[0].articles[74].message_id);
    let id = engine
        .add(&post.nzb(), JOB, "kownip", false, Verify::Header)
        .unwrap();
    arrived.await.unwrap();
    runtimes.close().await;
    let _ = release.send(());
    assert!(downloaded(folder.path()).is_empty());
    (folder, post, data, id)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_goes_on_with_what_is_kept_of_the_post() {
    let (folder, post, data, id) = stopped("r").await;
    let server = LoopbackServer::start(post.served(&[])).await.unwrap();
    let (_runtimes, engine) = engine_on(folder.path(), &server).await;
    let item = settled(&engine, &id).await;
    assert_eq!(item.status, ItemStatus::Completed, "{:?}", item.message);
    assert!(downloaded(folder.path()) == [("Movie.2021.mkv".to_owned(), data)]);
    let asked = |i: usize| server.body_commands_for(&post.files[0].articles[i].message_id);
    for i in 0..post.files[0].articles.len() {
        // Kept at least to the article that made the server ask for the held one.
        let most = usize::from(i > 10);
        assert!(asked(i) <= most, "article {i} was fetched again");
    }
    assert_eq!(asked(74), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_moves_files_that_were_ready_and_drops_the_work_of_jobs_that_are_over() {
    let (folder, _post, _data, id) = stopped("s").await;
    let ready = work_dir(folder.path(), &id).join("ready");
    std::fs::create_dir_all(&ready).unwrap();
    std::fs::write(ready.join("Movie.2021.mkv"), b"unpacked").unwrap();
    let over = work_dir(folder.path(), "another");
    std::fs::create_dir_all(&over).unwrap();
    // Nothing is fetched any more.
    let server = LoopbackServer::start(Vec::new()).await.unwrap();
    let (runtimes, engine) = engine_on(folder.path(), &server).await;
    let item = settled(&engine, &id).await;
    assert_eq!(item.status, ItemStatus::Completed, "{:?}", item.message);
    let found = downloaded(folder.path());
    assert_eq!(found, [("Movie.2021.mkv".to_owned(), b"unpacked".to_vec())]);
    runtimes.close().await;
    assert!(!work_dir(folder.path(), &id).exists() && !over.exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_removed_job_leaves_no_work() {
    let (folder, post, _data, id) = stopped("d").await;
    let server = LoopbackServer::start(post.served(&[])).await.unwrap();
    let (arrived, release) = server.hold_article(&post.files[0].articles[80].message_id);
    let (_runtimes, engine) = engine_on(folder.path(), &server).await;
    arrived.await.unwrap();
    assert!(work_dir(folder.path(), &id).exists());
    engine.remove(&id, false).await.unwrap();
    let _ = release.send(());
    assert!(!work_dir(folder.path(), &id).exists());
    assert!(downloaded(folder.path()).is_empty());
}
