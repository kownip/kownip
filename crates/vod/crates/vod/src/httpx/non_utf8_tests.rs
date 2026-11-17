//! Non-UTF-8 source IDs through the byte-oriented engine boundary.
//!
//! Go's `Source.Open(ctx, id string)` receives a byte string, so a URL such as
//! `/dash/movie-%FF.vtt/manifest.mpd` reaches a Unix file named
//! `movie-\xFF.vtt`. Rust's `String` cannot carry those bytes; [`Id`] can. This
//! module pins that the router, engine cache, Source, Authorizer and hooks all
//! pass the exact bytes, and that a missing non-UTF-8 file is reported the way
//! Go reports it (`failed to open "\xff"`), not as an "invalid source id".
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
                format!("{}: {}", *ERR_NOT_FOUND, gofmt_quote(id.as_bytes())),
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

fn gofmt_quote(bytes: &[u8]) -> String {
    crate::gofmt::quote_bytes(bytes)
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
fn media_info_json_id_has_go_bytes() {
    let info = crate::api::MediaInfo {
        id: Id::from(&b"a\xffb"[..]),
        ..Default::default()
    };
    let json = serde_json::to_string(&info).unwrap();
    // Go's json.Marshal writes each invalid byte as the ESCAPE \ufffd; the
    // port's Id serializes the same bytes (see gofmt::json_string).
    assert!(json.starts_with("{\"id\":\"a\\ufffdb\""), "{json}");
    let decoded: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(decoded["id"], "a\u{fffd}b");
}

#[test]
fn missing_non_utf8_id_is_not_found_with_go_quoting() {
    let (engine, _) = engine();
    let response = engine.handle_request(&Request {
        method: "GET".into(),
        path: "/dash/missing-%FE.vtt/manifest.mpd".into(),
        ..Default::default()
    });
    assert_eq!(response.status, 404);
    let body = String::from_utf8_lossy(&response.body);
    assert_eq!(body, "failed to open \"missing-\\xfe.vtt\"\n");
    assert!(!body.contains("invalid source id"));
}
