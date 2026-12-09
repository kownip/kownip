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

#[test]
fn route_and_asset_keep_non_utf8_id_bytes() {
    let route = parse_route("/dash/movie-%FF.vtt/manifest.mpd").unwrap();
    assert_eq!(route.id, ID);
    let (engine, source) = engine();
    let lease = engine
        .load_asset(&Context::background(), Id::from(ID))
        .unwrap();
    assert_eq!(lease.asset().id.as_bytes(), ID);
    assert_eq!(source.seen.lock().unwrap().as_slice(), &[Id::from(ID)]);
}

#[test]
fn server_serves_non_utf8_source_ids() {
    let (engine, source) = engine();
    let response = engine.handle_request(&Request {
        method: "GET".into(),
        path: "/dash/movie-%FF.vtt/manifest.mpd".into(),
        ..Default::default()
    });
    assert_eq!(
        response.status,
        200,
        "{}",
        String::from_utf8_lossy(&response.body)
    );
    assert_eq!(source.opens.load(Ordering::SeqCst), 1);
    assert_eq!(source.seen.lock().unwrap().as_slice(), &[Id::from(ID)]);
    // The cache key is the bytes too: a second request is a metadata-cache
    // hit rather than a second open.
    assert_eq!(
        engine
            .handle_request(&Request {
                method: "GET".into(),
                path: "/dash/movie-%FF.vtt/manifest.mpd".into(),
                ..Default::default()
            })
            .status,
        200
    );
    assert_eq!(source.opens.load(Ordering::SeqCst), 1);
}

#[test]
fn authorizer_and_hooks_see_non_utf8_id_bytes() {
    let source = Arc::new(ByteSource {
        opens: AtomicUsize::new(0),
        seen: Mutex::new(Vec::new()),
    });
    let mut engine = Engine::new(source, 0).unwrap();
    let auth_ids = Arc::new(Mutex::new(Vec::new()));
    let auth_seen = auth_ids.clone();
    engine.set_authorizer(Arc::new(move |_, id: &Id| {
        auth_seen.lock().unwrap().push(id.clone());
        Ok(())
    }));
    let request_ids = Arc::new(Mutex::new(Vec::new()));
    let request_seen = request_ids.clone();
    engine.set_on_request(Arc::new(move |event| {
        request_seen.lock().unwrap().push(event.id.clone());
    }));
    let load_ids = Arc::new(Mutex::new(Vec::new()));
    let load_seen = load_ids.clone();
    engine.set_load_hook(Arc::new(move |event| {
        load_seen.lock().unwrap().push(event.id.clone());
    }));
    let engine = Arc::new(engine);
    let response = engine.handle_request(&Request {
        method: "GET".into(),
        path: "/dash/movie-%FF.vtt/manifest.mpd".into(),
        ..Default::default()
    });
    assert_eq!(response.status, 200);
    assert_eq!(auth_ids.lock().unwrap().as_slice(), &[Id::from(ID)]);
    assert_eq!(request_ids.lock().unwrap().as_slice(), &[Id::from(ID)]);
    assert_eq!(load_ids.lock().unwrap().as_slice(), &[Id::from(ID)]);
}

#[test]
fn media_info_json_replaces_invalid_bytes_of_the_id() {
    let info = crate::api::MediaInfo {
        id: Id::from(&b"a\xffb"[..]),
        ..Default::default()
    };
    let json = serde_json::to_string(&info).unwrap();
    let decoded: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(decoded["id"], "a\u{fffd}b");
}

#[test]
fn missing_non_utf8_id_is_not_found_and_escaped() {
    let (engine, _) = engine();
    let response = engine.handle_request(&Request {
        method: "GET".into(),
        path: "/dash/missing-%FE.vtt/manifest.mpd".into(),
        ..Default::default()
    });
    assert_eq!(response.status, 404);
    let body = String::from_utf8_lossy(&response.body);
    assert_eq!(body, "failed to open \"missing-\\xFE.vtt\"\n");
    assert!(!body.contains("invalid source id"));
}
