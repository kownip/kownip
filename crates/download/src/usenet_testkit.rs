//! Test helpers for the Usenet engine: a release with PAR2 files, its NZB,
//! and a proxy that drops one NNTP connection.

use std::fmt::Write as _;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use crate::engine_usenet::{DownloaderConfig, Server};
use moss_usenet::layout::{Layout, Segment};
use moss_usenet::plan::Source;
pub use moss_usenet::testkit::{post, Article, Impairment, LoopbackServer};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// Encodes a plain single-file stream layout for `articles` posting `len` bytes
/// in `article_size`-byte segments, ready for [`crate::engine_usenet::UsenetRuntime`]
/// and `Marker::Usenet.layout`.
pub fn plain_layout(articles: &[Article], len: usize, article_size: usize) -> String {
    let segments = articles
        .iter()
        .enumerate()
        .map(|(i, article)| Segment {
            message_id: article.message_id.clone(),
            size: (len - i * article_size).min(article_size) as u64,
            begin: Some((i * article_size) as u64),
            alternates: Vec::new(),
        })
        .collect();
    let layout = Layout::new(segments).expect("non-empty test articles");
    Source::Plain {
        layout: std::sync::Arc::new(layout),
    }
    .to_json()
    .expect("serialize plain test Source")
}

/// Account `id` of the loopback server at `port`, with no login: `connections`
/// connections, none kept open, asked at `priority`.
pub fn account(id: &str, port: u16, connections: usize, priority: u32) -> Server {
    Server {
        id: id.into(),
        host: "127.0.0.1".into(),
        port,
        tls: false,
        username: String::new(),
        password: String::new(),
        connections,
        idle_connections: 0,
        priority,
    }
}

/// Downloader `id` in download mode over `servers`, not paused and not limited.
pub fn downloader(id: &str, servers: Vec<Server>) -> DownloaderConfig {
    DownloaderConfig {
        id: id.into(),
        servers,
        active_jobs: crate::ActiveJobs::All,
        pause: None,
        speed_limit: None,
    }
}

/// The article size of the test posts.
pub const ARTICLE: usize = 16 << 10;

/// Segments of the video in [`release`].
pub const VIDEO_SEGMENTS: usize = 200;

/// A segment the 5% sample does not probe out of [`VIDEO_SEGMENTS`] (it
/// probes 0-2, 22, 61, 100, 139, 178, 198 and 199).
pub const UNSAMPLED: usize = 50;

/// `len` bytes behind a Matroska signature, so the planner sees a video.
pub fn mkv(len: usize) -> Vec<u8> {
    let mut data: Vec<u8> = (0..len as u32).map(|i| (i * 13 % 241) as u8).collect();
    data[..4].copy_from_slice(&[0x1A, 0x45, 0xDF, 0xA3]);
    data
}

/// The NZB article size for a payload: yEnc overhead added.
pub fn nzb_bytes(payload: usize) -> usize {
    payload + payload / 50 + 1
}

/// One posted file.
pub struct Posted {
    pub name: String,
    pub len: usize,
    pub date: i64,
    pub articles: Vec<Article>,
}

/// Posts `data` as `name` with message ids `<prefix>-<n>@loopback`.
pub fn posted(prefix: &str, name: &str, data: &[u8], date: i64) -> Posted {
    Posted {
        name: name.into(),
        len: data.len(),
        date,
        articles: post(prefix, name, data, ARTICLE),
    }
}

/// An NZB of `files`.
pub fn nzb_of(files: &[Posted]) -> Vec<u8> {
    let mut xml = String::from("<?xml version=\"1.0\"?>\n<nzb>\n");
    for f in files {
        write!(
            xml,
            "<file poster=\"p\" date=\"{}\" subject=\"&quot;{}&quot; yEnc\"><groups><group>a.b</group></groups><segments>",
            f.date, f.name
        )
        .unwrap();
        for (i, a) in f.articles.iter().enumerate() {
            let payload = ARTICLE.min(f.len - i * ARTICLE);
            write!(
                xml,
                "<segment bytes=\"{}\" number=\"{}\">{}</segment>",
                nzb_bytes(payload),
                i + 1,
                a.message_id
            )
            .unwrap();
        }
        xml.push_str("</segments></file>\n");
    }
    xml.push_str("</nzb>\n");
    xml.into_bytes()
}

/// A test release: a video of [`VIDEO_SEGMENTS`] articles, an index PAR2
/// (1 article, 1000 bytes) and a PAR2 volume (3 articles, 40000 bytes).
/// The PAR2 data has no PAR2 header, so the planner does not use it.
/// The earliest date is 1_700_000_000 s (the index).
pub struct Release {
    pub nzb: Vec<u8>,
    pub files: Vec<Posted>,
}

impl Release {
    /// Every article, less the video segments at `missing`.
    pub fn served(&self, missing: &[usize]) -> Vec<Article> {
        let mut out = Vec::new();
        for (fi, f) in self.files.iter().enumerate() {
            for (i, a) in f.articles.iter().enumerate() {
                if fi == 0 && missing.contains(&i) {
                    continue;
                }
                out.push(a.clone());
            }
        }
        out
    }

    /// The message id of video segment `n`.
    pub fn video_id(&self, n: usize) -> String {
        self.files[0].articles[n].message_id.clone()
    }
}

/// [`Release`] with message ids under `prefix`.
pub fn release(prefix: &str) -> Release {
    let name = "The.Movie.2021.1080p.WEB-DL.H.264-GRP";
    let files = vec![
        posted(
            &format!("{prefix}v"),
            &format!("{name}.mkv"),
            &mkv(VIDEO_SEGMENTS * ARTICLE),
            1_700_000_100,
        ),
        posted(
            &format!("{prefix}p"),
            &format!("{name}.par2"),
            &[3u8; 1000],
            1_700_000_000,
        ),
        posted(
            &format!("{prefix}q"),
            &format!("{name}.vol00+02.PAR2"),
            &[5u8; 40_000],
            1_700_000_050,
        ),
    ];
    Release {
        nzb: nzb_of(&files),
        files,
    }
}

/// A TCP proxy in front of an NNTP server. The first connection that
/// forwards `after` STAT commands is cut there (once); the others pass
/// through.
pub struct DropProxy {
    pub addr: SocketAddr,
    pub drops: Arc<AtomicUsize>,
}

pub async fn drop_proxy(upstream: SocketAddr, after: usize) -> DropProxy {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let drops = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&drops);
    tokio::spawn(async move {
        while let Ok((client, _)) = listener.accept().await {
            let Ok(server) = TcpStream::connect(upstream).await else {
                continue;
            };
            tokio::spawn(cut_after(client, server, after, Arc::clone(&counter)));
        }
    });
    DropProxy { addr, drops }
}

async fn cut_after(client: TcpStream, server: TcpStream, after: usize, drops: Arc<AtomicUsize>) {
    let (mut cr, mut cw) = client.into_split();
    let (mut sr, mut sw) = server.into_split();
    let down = tokio::spawn(async move {
        let _ = tokio::io::copy(&mut sr, &mut cw).await;
        cw
    });
    let mut stats = 0;
    let mut cut = false;
    let mut pending = Vec::new();
    let mut buf = [0u8; 4096];
    'read: while let Ok(n) = cr.read(&mut buf).await {
        if n == 0 {
            break;
        }
        pending.extend_from_slice(&buf[..n]);
        while let Some(end) = pending.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = pending.drain(..=end).collect();
            if line.len() >= 5 && line[..5].eq_ignore_ascii_case(b"STAT ") {
                if stats == after
                    && drops
                        .compare_exchange(0, 1, Ordering::SeqCst, Ordering::SeqCst)
                        .is_ok()
                {
                    cut = true;
                    break 'read;
                }
                stats += 1;
            }
            if sw.write_all(&line).await.is_err() {
                break 'read;
            }
        }
    }
    if !cut {
        // The client closed it: let the replies in flight finish.
        let _ = sw.shutdown().await;
        let _ = down.await;
        return;
    }
    down.abort();
    let _ = sw.shutdown().await;
}

/// A TCP proxy in front of an NNTP server that counts STAT and BODY
/// requests in flight (sent, reply not yet complete) and keeps the peak.
/// Each reply waits `delay`, so requests pile up when nothing limits them.
pub struct CountingProxy {
    pub addr: SocketAddr,
    pub peak: Arc<AtomicUsize>,
    /// The message ids of the BODY requests, in the order sent.
    pub bodies: Arc<std::sync::Mutex<Vec<String>>>,
}

pub async fn counting_proxy(upstream: SocketAddr, delay: std::time::Duration) -> CountingProxy {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let peak = Arc::new(AtomicUsize::new(0));
    let open = Arc::new(AtomicUsize::new(0));
    let bodies = Arc::new(std::sync::Mutex::new(Vec::new()));
    let counter = Arc::clone(&peak);
    let log = Arc::clone(&bodies);
    tokio::spawn(async move {
        while let Ok((client, _)) = listener.accept().await {
            let Ok(server) = TcpStream::connect(upstream).await else {
                continue;
            };
            let (peak, open, log) = (Arc::clone(&counter), Arc::clone(&open), Arc::clone(&log));
            tokio::spawn(count_requests(client, server, peak, open, log, delay));
        }
    });
    CountingProxy { addr, peak, bodies }
}

async fn count_requests(
    client: TcpStream,
    server: TcpStream,
    peak: Arc<AtomicUsize>,
    open: Arc<AtomicUsize>,
    bodies: Arc<std::sync::Mutex<Vec<String>>>,
    delay: std::time::Duration,
) {
    use tokio::io::AsyncBufReadExt as _;
    let (mut cr, mut cw) = client.into_split();
    let (sr, mut sw) = server.into_split();
    let replies = Arc::clone(&open);
    let down = tokio::spawn(async move {
        let mut sr = tokio::io::BufReader::new(sr);
        let mut in_body = false;
        let mut line = Vec::new();
        loop {
            line.clear();
            match sr.read_until(b'\n', &mut line).await {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
            let mut done = false;
            if in_body {
                if line == b".\r\n" {
                    in_body = false;
                    done = true;
                }
            } else if line.starts_with(b"222") {
                tokio::time::sleep(delay).await;
                in_body = true;
            } else if line.starts_with(b"223") || line.starts_with(b"430") {
                tokio::time::sleep(delay).await;
                done = true;
            }
            // A finished request leaves the count before its last line goes
            // out: the client may send the next one as soon as it reads it.
            if done {
                replies.fetch_sub(1, Ordering::SeqCst);
            }
            if cw.write_all(&line).await.is_err() {
                break;
            }
        }
    });
    let mut pending = Vec::new();
    let mut buf = [0u8; 4096];
    while let Ok(n) = cr.read(&mut buf).await {
        if n == 0 {
            break;
        }
        pending.extend_from_slice(&buf[..n]);
        while let Some(end) = pending.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = pending.drain(..=end).collect();
            let head = &line[..line.len().min(5)];
            if head.eq_ignore_ascii_case(b"STAT ") || head.eq_ignore_ascii_case(b"BODY ") {
                let now = open.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(now, Ordering::SeqCst);
            }
            if head.eq_ignore_ascii_case(b"BODY ") {
                let id = String::from_utf8_lossy(&line[5..]).trim().to_string();
                bodies.lock().unwrap().push(id);
            }
            if sw.write_all(&line).await.is_err() {
                return;
            }
        }
    }
    let _ = sw.shutdown().await;
    let _ = down.await;
}
