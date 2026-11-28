//! The built-in torrent engine against a second engine on loopback: one
//! seeds a file, the other downloads it whole or reads it on demand. No
//! DHT, no trackers: the leech is told the seed's address.

use std::net::SocketAddr;
use std::time::Duration;

use sha1::{Digest, Sha1};
use tokio::io::{AsyncReadExt, AsyncSeekExt};

use super::engine_torrent::{EngineOptions, TorrentEngine};
use super::{GrabSource, ItemStatus};

const PIECE: usize = 16 * 1024;

/// A single-file `.torrent` for `data` named `name`.
fn torrent(name: &str, data: &[u8]) -> Vec<u8> {
    let mut pieces = Vec::new();
    for chunk in data.chunks(PIECE) {
        pieces.extend_from_slice(&Sha1::digest(chunk));
    }
    let mut info = Vec::new();
    info.extend_from_slice(
        format!("d6:lengthi{}e4:name{}:{name}", data.len(), name.len()).as_bytes(),
    );
    info.extend_from_slice(format!("12:piece lengthi{PIECE}e6:pieces{}:", pieces.len()).as_bytes());
    info.extend_from_slice(&pieces);
    info.push(b'e');
    let mut out = b"d4:info".to_vec();
    out.extend_from_slice(&info);
    out.push(b'e');
    out
}

fn options(folder: &std::path::Path, peers: Vec<SocketAddr>) -> EngineOptions {
    EngineOptions {
        folder: folder.to_path_buf(),
        listen_port: Some(0),
        dht: false,
        trackers: false,
        persistence: false,
        initial_peers: peers,
    }
}

fn loopback(addr: SocketAddr) -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], addr.port()))
}

async fn wait_for(what: &str, mut ok: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    while !ok() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {what}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_second_engine_downloads_and_streams_from_the_first() {
    let data: Vec<u8> = (0..300_000u32).map(|i| (i * 7 % 251) as u8).collect();
    let file = torrent("movie.mkv", &data);
    let source = GrabSource::File {
        file_name: "movie.torrent".into(),
        bytes: file.clone(),
    };

    // The seed has the file in its category folder already.
    let seed_dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(seed_dir.path().join("kownip")).unwrap();
    std::fs::write(seed_dir.path().join("kownip/movie.mkv"), &data).unwrap();
    let seed = TorrentEngine::start(options(seed_dir.path(), vec![]))
        .await
        .unwrap();
    let hash = seed.add(&source, "kownip", false).await.unwrap();
    assert_eq!(hash, super::info_hash_of_file(&file).unwrap());
    wait_for("the seed to check its file", || {
        seed.items("kownip")
            .iter()
            .any(|i| i.status == ItemStatus::Completed)
    })
    .await;
    let seed_addr = loopback(seed.listen_addr().expect("the seed listens"));

    // On demand: nothing is fetched until it is read.
    let stream_dir = tempfile::tempdir().unwrap();
    let streamer = TorrentEngine::start(options(stream_dir.path(), vec![seed_addr]))
        .await
        .unwrap();
    let h = streamer.add(&source, "kownip", true).await.unwrap();
    let files = streamer
        .wait_metadata(&h, Duration::from_secs(30))
        .await
        .unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].path, "movie.mkv");
    assert_eq!(files[0].size, data.len() as u64);
    let item = streamer.items("kownip").pop().unwrap();
    assert_eq!(
        item.status,
        ItemStatus::Completed,
        "ready to import as markers"
    );
    assert_eq!(
        item.output_path.as_deref(),
        Some(format!("{}{h}", super::STREAM_PREFIX).as_str())
    );
    let mut stream = streamer.open_file(&h, 0).await.unwrap();
    let mut buf = vec![0u8; 50_000];
    stream
        .seek(std::io::SeekFrom::Start(200_000))
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(30), stream.read_exact(&mut buf))
        .await
        .expect("the read finishes")
        .unwrap();
    assert_eq!(buf, data[200_000..250_000]);

    // Download mode: the whole file lands in the category folder.
    let leech_dir = tempfile::tempdir().unwrap();
    let leech = TorrentEngine::start(options(leech_dir.path(), vec![seed_addr]))
        .await
        .unwrap();
    let h = leech.add(&source, "kownip", false).await.unwrap();
    wait_for("the download to finish", || {
        leech
            .items("kownip")
            .iter()
            .any(|i| i.id == h && i.status == ItemStatus::Completed)
    })
    .await;
    let item = leech.items("kownip").pop().unwrap();
    let path = item.output_path.unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), data, "{path}");
    assert_eq!(item.remaining_bytes, Some(0));

    leech.remove(&h, true).await.unwrap();
    assert!(leech.items("kownip").is_empty());
    leech.remove(&h, true).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_torrent_pauses_and_resumes() {
    let data: Vec<u8> = (0..100_000u32).map(|i| (i % 13) as u8).collect();
    let file = torrent("show.mkv", &data);
    let source = GrabSource::File {
        file_name: "show.torrent".into(),
        bytes: file,
    };
    // No peers: the torrent stays live with nothing to fetch.
    let dir = tempfile::tempdir().unwrap();
    let engine = TorrentEngine::start(options(dir.path(), vec![]))
        .await
        .unwrap();
    let h = engine.add(&source, "kownip", false).await.unwrap();
    let status = |engine: &TorrentEngine| engine.items("kownip").pop().map(|i| i.status);
    wait_for("the torrent to start", || {
        status(&engine) == Some(ItemStatus::Downloading)
    })
    .await;

    engine.pause(&h).await.unwrap();
    assert_eq!(status(&engine), Some(ItemStatus::Paused));
    engine.pause(&h).await.unwrap();
    assert_eq!(
        status(&engine),
        Some(ItemStatus::Paused),
        "a second pause is no error"
    );

    engine.resume(&h).await.unwrap();
    wait_for("the torrent to run again", || {
        status(&engine) == Some(ItemStatus::Downloading)
    })
    .await;
    engine.resume(&h).await.unwrap();
    assert!(engine.has(&h));
    assert!(!engine.has("0123456789abcdef0123456789abcdef01234567"));
}
