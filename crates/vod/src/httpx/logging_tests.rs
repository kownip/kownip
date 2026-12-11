//! Ports of the Go logging contracts: one request line per request at the
//! level of its status, the engine's index and subtitle warnings, and the
//! status-to-level mapping (backlog C7).
use super::{Engine, Request};
use crate::source::Id;
use crate::transcode::log::Logger;
use std::sync::{Arc, Mutex};

/// A capture sink with Go's handler contract: it keeps every level a test
/// cares about, as `(level, message-and-attrs)`.
#[derive(Clone, Default)]
struct Capture {
    lines: Arc<Mutex<Vec<(String, String)>>>,
}

impl Capture {
    fn logger(&self) -> Logger {
        let sink = self.lines.clone();
        Logger::new(Arc::new(move |level: &str, message: &str| {
            sink.lock()
                .unwrap()
                .push((level.to_string(), message.to_string()));
        }))
    }
    fn all(&self) -> Vec<(String, String)> {
        self.lines.lock().unwrap().clone()
    }
    /// Records whose message is exactly `message` (the attributes follow it
    /// after one space, so a prefix match would also match another line).
    fn matching(&self, message: &str) -> Vec<(String, String)> {
        self.all()
            .into_iter()
            .filter(|(_, text)| text == message || text.starts_with(&format!("{message} ")))
            .collect()
    }
}

fn corpus_engine(capture: &Capture) -> Option<Arc<Engine>> {
    let corpus = std::env::var_os("VOD_TEST_CORPUS")?;
    let mut engine = Engine::new(
        Arc::new(crate::source::DirSource::new(
            corpus.to_string_lossy().into_owned(),
        )),
        4000,
    )
    .unwrap();
    engine.set_logger(capture.logger());
    Some(Arc::new(engine))
}

fn get(engine: &Arc<Engine>, path: &str, headers: &[(&str, &str)]) -> super::Response {
    engine.handle_request(&Request {
        method: "GET".into(),
        path: path.into(),
        headers: headers
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect(),
        ..Default::default()
    })
}

/// A File that answers every read with an I/O error, so a cue payload cannot
/// be read.
struct BrokenFile;
impl crate::source::File for BrokenFile {
    fn read_at(&self, _buf: &mut [u8], _off: i64) -> (usize, Option<crate::error::Error>) {
        (
            0,
            Some(crate::error::Error::new("read: input/output error")),
        )
    }
    fn close(&self) -> crate::error::Result<()> {
        Ok(())
    }
    fn size(&self) -> i64 {
        1 << 20
    }
    fn mod_time(&self) -> crate::gotime::Time {
        crate::gotime::Time::zero()
    }
    fn version(&self) -> String {
        "broken".into()
    }
}

/// A File whose reads succeed with zeros, so the read path reaches a parser.
struct ZeroFile(i64);
impl crate::source::File for ZeroFile {
    fn read_at(&self, buf: &mut [u8], off: i64) -> (usize, Option<crate::error::Error>) {
        let room = (self.0 - off).max(0) as usize;
        let n = buf.len().min(room);
        buf[..n].fill(0);
        (n, None)
    }
    fn close(&self) -> crate::error::Result<()> {
        Ok(())
    }
    fn size(&self) -> i64 {
        self.0
    }
    fn mod_time(&self) -> crate::gotime::Time {
        crate::gotime::Time::zero()
    }
    fn version(&self) -> String {
        "zeros".into()
    }
}

fn subtitle_track(blocks: Vec<crate::media::SubtitleBlock>) -> crate::media::Track {
    let mut track = crate::media::Track::default();
    track.media_info.media_type = crate::media::MediaType::Subtitle;
    track.media_info.codec_id = crate::media::CodecId::WebVTT;
    track.media_info.track_id = 7;
    track.subtitle_blocks = blocks;
    track
}

fn block(offset: u64, size: u32) -> crate::media::SubtitleBlock {
    crate::media::SubtitleBlock {
        offset,
        size,
        start_ms: 0,
        duration_ms: 1000,
    }
}

/// An index store that fails every call, for Go's index read/write warnings.
struct BrokenStore;
impl crate::indexstore::IndexStore for BrokenStore {
    fn get(&self, _id: &Id, _version: &str) -> crate::error::Result<Option<Vec<u8>>> {
        Err(crate::error::Error::new("index read: disk I/O error"))
    }
    fn put(
        &self,
        _id: &Id,
        _version: &str,
        _format: &str,
        _blob: &[u8],
    ) -> crate::error::Result<()> {
        Err(crate::error::Error::new("index write: disk full"))
    }
}
