//! A source that fails is answered by whose fault it is: 404 only when the
//! file is unknown (or its bytes end early), 502 when the file exists but its
//! bytes cannot be fetched now, as when a Usenet provider refuses the
//! connection. A client takes a 404 as "the file is gone".
use super::*;
use crate::{
    context::Context,
    error::{Error, Result, EOF},
    gotime::Time,
    source::{File, Id, Source, ERR_NOT_FOUND},
};
use std::sync::{
    atomic::{AtomicU8, Ordering},
    Arc,
};

const VTT: &[u8] = b"WEBVTT\n\n00:00:01.000 --> 00:00:02.000\nhello\n";

/// What the next open or read does.
const WORKS: u8 = 0;
const OPEN_REFUSED: u8 = 1;
const READ_REFUSED: u8 = 2;
const TRUNCATED: u8 = 3;

struct FlakySource {
    mode: Arc<AtomicU8>,
}

struct FlakyFile {
    mode: Arc<AtomicU8>,
}

impl Source for FlakySource {
    fn open(&self, _: &Context, id: &Id) -> Result<Box<dyn File>> {
        if id.as_bytes() != b"movie.vtt" {
            return Err(Error::wrap(
                format!("{}: {:?}", *ERR_NOT_FOUND, id),
                &ERR_NOT_FOUND,
            ));
        }
        if self.mode.load(Ordering::SeqCst) == OPEN_REFUSED {
            return Err(Error::new("stream: 502 Too many connections"));
        }
        Ok(Box::new(FlakyFile {
            mode: self.mode.clone(),
        }))
    }
}

impl File for FlakyFile {
    fn read_at(&self, buf: &mut [u8], off: i64) -> (usize, Option<Error>) {
        match self.mode.load(Ordering::SeqCst) {
            READ_REFUSED => return (0, Some(Error::new("cannot connect to provider"))),
            TRUNCATED => return (0, Some(EOF.clone())),
            _ => {}
        }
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

fn manifest(engine: &Arc<Engine>, id: &str) -> (u16, String) {
    let response = engine.handle_request(&Request {
        method: "GET".into(),
        path: format!("/dash/{id}/manifest.mpd"),
        ..Default::default()
    });
    (
        response.status,
        String::from_utf8_lossy(&response.body).into_owned(),
    )
}

#[test]
fn source_failures_answer_by_whose_fault() {
    let mode = Arc::new(AtomicU8::new(OPEN_REFUSED));
    let engine = Arc::new(Engine::new(Arc::new(FlakySource { mode: mode.clone() }), 0).unwrap());

    // The upstream refused the open: the file is not gone.
    assert_eq!(
        manifest(&engine, "movie.vtt"),
        (502, "failed to open \"movie.vtt\"\n".into())
    );
    // The open worked but the first bytes could not be fetched.
    mode.store(READ_REFUSED, Ordering::SeqCst);
    assert_eq!(
        manifest(&engine, "movie.vtt"),
        (502, "failed to open \"movie.vtt\"\n".into())
    );
    // A file whose bytes end early is bad data, as the reference answers.
    mode.store(TRUNCATED, Ordering::SeqCst);
    assert_eq!(manifest(&engine, "movie.vtt").0, 404);
    // An unknown file is still 404.
    assert_eq!(
        manifest(&engine, "missing.vtt"),
        (404, "failed to open \"missing.vtt\"\n".into())
    );
    // Nothing of the failures is remembered: the next request serves.
    mode.store(WORKS, Ordering::SeqCst);
    let (status, body) = manifest(&engine, "movie.vtt");
    assert_eq!(status, 200, "{body}");
}
