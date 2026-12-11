//! Non-UTF-8 source IDs through the byte-oriented engine boundary.
//!
//! `/dash/movie-%FF.vtt/manifest.mpd` reaches a file named `movie-\xFF.vtt`: the
//! router, the engine cache, the Source, the Authorizer and the hooks all pass
//! the exact bytes. A message shows them escaped.
use super::*;
use crate::{
    context::Context,
    error::{Error, Result, EOF},
    gotime::Time,
    source::{File, Id, Source, ERR_NOT_FOUND},
};
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc, Mutex,
};

const VTT: &[u8] = b"WEBVTT\n\n00:00:01.000 --> 00:00:02.000\nhello\n";
const ID: &[u8] = b"movie-\xff.vtt";

struct ByteSource {
    opens: AtomicUsize,
    seen: Mutex<Vec<Id>>,
}

struct VttFile;

impl Source for ByteSource {
    fn open(&self, _: &Context, id: &Id) -> Result<Box<dyn File>> {
        self.opens.fetch_add(1, Ordering::SeqCst);
        self.seen.lock().unwrap().push(id.clone());
        if id.as_bytes() != ID {
            return Err(Error::wrap(
                format!("{}: {id:?}", *ERR_NOT_FOUND),
                &ERR_NOT_FOUND,
            ));
        }
        Ok(Box::new(VttFile))
    }
}

impl File for VttFile {
    fn read_at(&self, buf: &mut [u8], off: i64) -> (usize, Option<Error>) {
        let off = off as usize;
        let n = VTT.len().saturating_sub(off).min(buf.len());
        if n > 0 {
            buf[..n].copy_from_slice(&VTT[off..off + n]);
        }
        (n, (n < buf.len()).then(|| EOF.clone()))
    }
    fn close(&self) -> Result<()> {
        Ok(())
    }
    fn size(&self) -> i64 {
        VTT.len() as i64
    }
    fn mod_time(&self) -> Time {
        Time::default()
    }
    fn version(&self) -> String {
        "1".into()
    }
}

fn engine() -> (Arc<Engine>, Arc<ByteSource>) {
    let source = Arc::new(ByteSource {
        opens: AtomicUsize::new(0),
        seen: Mutex::new(Vec::new()),
    });
    (Arc::new(Engine::new(source.clone(), 0).unwrap()), source)
}
