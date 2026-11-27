//! Test helpers for the Usenet engine: a release with PAR2 files, its NZB,
//! and a proxy that drops one NNTP connection.

use std::fmt::Write as _;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use infinidysk_testkit::{post, Article};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// The article size of the test posts.
pub(crate) const ARTICLE: usize = 16 << 10;

/// Segments of the video in [`release`].
pub(crate) const VIDEO_SEGMENTS: usize = 200;

/// A segment the 5% sample does not probe out of [`VIDEO_SEGMENTS`] (it
/// probes 0-2, 22, 61, 100, 139, 178, 198 and 199).
pub(crate) const UNSAMPLED: usize = 50;

/// `len` bytes behind a Matroska signature, so the planner sees a video.
pub(crate) fn mkv(len: usize) -> Vec<u8> {
    let mut data: Vec<u8> = (0..len as u32).map(|i| (i * 13 % 241) as u8).collect();
    data[..4].copy_from_slice(&[0x1A, 0x45, 0xDF, 0xA3]);
    data
}

/// The NZB article size for a payload: yEnc overhead added.
pub(crate) fn nzb_bytes(payload: usize) -> usize {
    payload + payload / 50 + 1
}

/// One posted file.
pub(crate) struct Posted {
    pub name: String,
    pub len: usize,
    pub date: i64,
    pub articles: Vec<Article>,
}

/// Posts `data` as `name` with message ids `<prefix>-<n>@loopback`.
pub(crate) fn posted(prefix: &str, name: &str, data: &[u8], date: i64) -> Posted {
    Posted {
        name: name.into(),
        len: data.len(),
        date,
        articles: post(prefix, name, data, ARTICLE),
    }
}

/// An NZB of `files`.
pub(crate) fn nzb_of(files: &[Posted]) -> Vec<u8> {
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
pub(crate) struct Release {
    pub nzb: Vec<u8>,
    pub files: Vec<Posted>,
}

impl Release {
    /// Every article, less the video segments at `missing`.
    pub(crate) fn served(&self, missing: &[usize]) -> Vec<Article> {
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
    pub(crate) fn video_id(&self, n: usize) -> String {
        self.files[0].articles[n].message_id.clone()
    }
}

/// [`Release`] with message ids under `prefix`.
pub(crate) fn release(prefix: &str) -> Release {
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
pub(crate) struct DropProxy {
    pub addr: SocketAddr,
    pub drops: Arc<AtomicUsize>,
}

pub(crate) async fn drop_proxy(upstream: SocketAddr, after: usize) -> DropProxy {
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
