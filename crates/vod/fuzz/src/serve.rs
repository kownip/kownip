//! Targets that go through the engine, as a server uses it.
use std::io::Read;
use std::sync::{Arc, OnceLock};
use vod::context::Context;
use vod::error::{Error, Result, EOF};
use vod::gotime::Time;
use vod::httpx::{Engine, Request, Response};
use vod::{File, Id, Source};

/// One file for each id; "a" is the first and every other id the last.
struct Memory(Vec<Arc<[u8]>>);
struct MemoryFile(Arc<[u8]>);

impl Source for Memory {
    fn open(&self, _: &Context, id: &Id) -> Result<Box<dyn File>> {
        let file = if id.as_bytes() == b"a" {
            self.0.first()
        } else {
            self.0.last()
        };
        Ok(Box::new(MemoryFile(file.unwrap().clone())))
    }
}
impl File for MemoryFile {
    fn read_at(&self, p: &mut [u8], off: i64) -> (usize, Option<Error>) {
        let data = self.0.get(off as usize..).unwrap_or_default();
        let n = data.len().min(p.len());
        p[..n].copy_from_slice(&data[..n]);
        (n, (n < p.len()).then(|| EOF.clone()))
    }
    fn close(&self) -> Result<()> {
        Ok(())
    }
    fn size(&self) -> i64 {
        self.0.len() as i64
    }
    fn mod_time(&self) -> Time {
        Time::zero()
    }
    fn version(&self) -> String {
        "1".into()
    }
}

/// The seeds have 1 s.
const SEGMENT_MS: u64 = 500;

fn engine(files: Vec<Arc<[u8]>>, through_cues: bool) -> Engine {
    let mut engine = Engine::new(Arc::new(Memory(files)), SEGMENT_MS).unwrap();
    engine.set_logger(vod::transcode::log::Logger::discard());
    engine.set_mkv_cues_min_size(if through_cues { 0 } else { u64::MAX });
    engine
}

fn get(engine: &Arc<Engine>, path: &str) -> Response {
    engine.handle_request(&Request {
        method: "GET".into(),
        path: path.into(),
        ..Default::default()
    })
}

/// A request of each kind.
const PATHS: [&str; 22] = [
    "hls/a/master.m3u8",
    "hls/a/index-v1-a1.m3u8",
    "hls/a/iframes-v1-a1.m3u8",
    "hls/a/seg-1-v1-a1.ts",
    "hls/a/seg-2-v1-a1.ts",
    "hls/a/seg-2-t1.vtt",
    "hls/a/seg-1-t2.ass",
    "hlsfmp4/a/master.m3u8",
    "hlsfmp4/a/index-v1-a1.m3u8",
    "hlsfmp4/a/init-v1-a1.mp4",
    "hlsfmp4/a/seg-1-v1-a1.m4s",
    "hlsfmp4/a/seg-1-v1.m4s",
    "hlsfmp4/a/seg-2-a1.m4s",
    "dash/a/manifest.mpd",
    "dash/a/init-v1.mp4",
    "dash/a/fragment-1-v1.m4s",
    "dash/a/fragment-2-a1.m4s",
    "dash/a/init-v1.webm",
    "dash/a/fragment-1-v1.webm",
    "dash/a/fragment-2-a1.webm",
    "dash/a/sub-t1.vtt",
    "dash/a/sub-t2.ass",
];

fn serve_all(engine: Engine) {
    let engine = Arc::new(engine);
    for path in PATHS {
        let _ = get(&engine, &format!("/{path}"));
    }
    if let Ok((asset, _, _)) = engine.probe_asset_extra(&Context::background(), "a", true) {
        if asset.format == vod::media::FormatId::MKV && asset.mkv_lazy.is_none() {
            let blob = vod::httpx::encode_index(&asset).expect("an index of a loaded file");
            let again = vod::httpx::decode_index(&blob).expect("a readable index");
            assert_eq!(blob, vod::httpx::encode_index(&again).unwrap());
        }
    }
    engine.close(None);
}

/// Any file, through every kind of request. A Matroska file is loaded whole and
/// through its Cues.
pub fn check_file(data: &[u8]) -> std::result::Result<(), String> {
    let file: Arc<[u8]> = data.into();
    serve_all(engine(vec![file.clone()], false));
    if data.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]) {
        serve_all(engine(vec![file], true));
    }
    Ok(())
}

const MP4: &[u8] = include_bytes!("../seeds/FuzzServe/avc_aac_text.mp4");
const MKV: &[u8] = include_bytes!("../seeds/FuzzServe/avc_aac_srt_ass.mkv");

/// Any path, and a Range header after a newline. Id "a" is an MP4 and every
/// other id a Matroska file.
pub fn check_request(data: &[u8]) -> std::result::Result<(), String> {
    static ENGINE: OnceLock<Arc<Engine>> = OnceLock::new();
    let engine = ENGINE.get_or_init(|| Arc::new(engine(vec![MP4.into(), MKV.into()], false)));
    let text = String::from_utf8_lossy(data);
    let (path, range) = text.split_once('\n').unwrap_or((&text, ""));
    let mut request = Request {
        method: "GET".into(),
        path: path.into(),
        ..Default::default()
    };
    if !range.is_empty() {
        request.headers.insert("range", range.as_bytes());
    }
    let response = engine.handle_request(&request);
    match response.status {
        200 | 206 | 304 | 400 | 404 | 415 | 416 | 501 => Ok(()),
        status => Err(format!("status {status} for {path:?}")),
    }
}

/// Stored blocks: the fuzzer sees the bytes that the parser sees.
fn zlib(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    flate2::read::ZlibEncoder::new(data, flate2::Compression::none())
        .read_to_end(&mut out)
        .unwrap();
    out
}
fn atom(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let size = (8 + payload.len()) as u32;
    [&size.to_be_bytes()[..], kind, payload].concat()
}

/// A movie box that the file stores compressed. After it the file has the
/// samples of the seed.
pub fn check_compressed_moov(data: &[u8]) -> std::result::Result<(), String> {
    let body = [(data.len() as u32).to_be_bytes().to_vec(), zlib(data)].concat();
    let cmov = [atom(b"dcom", b"zlib"), atom(b"cmvd", &body)].concat();
    let file = [
        atom(b"ftyp", b"isom\0\0\0\0"),
        atom(b"moov", &atom(b"cmov", &cmov)),
        atom(b"mdat", MP4),
    ];
    check_file(&file.concat())
}

struct Stored(Vec<u8>);
impl vod::indexstore::IndexStore for Stored {
    fn get(&self, _: &Id, _: &str) -> Result<Option<Vec<u8>>> {
        Ok(Some(self.0.clone()))
    }
    fn put(&self, _: &Id, _: &str, _: &str, _: &[u8]) -> Result<()> {
        Ok(())
    }
}

/// The field stream of a stored index, and requests that use it.
pub fn check_index(data: &[u8]) -> std::result::Result<(), String> {
    let payload = zlib(data);
    let blob = [
        &vod::httpx::INDEX_MAGIC[..],
        &vod::httpx::INDEX_FORMAT_VERSION.to_le_bytes(),
        &vod::httpx::INDEX_PARSER_VERSION.to_le_bytes(),
        &(payload.len() as u32).to_le_bytes(),
        &crc32fast::hash(&payload).to_le_bytes(),
        &payload,
    ]
    .concat();
    let Ok(asset) = vod::httpx::decode_index(&blob) else {
        return Ok(());
    };
    if asset.format == vod::media::FormatId::MKV {
        let again = vod::httpx::encode_index(&asset).map_err(|e| e.to_string())?;
        vod::httpx::decode_index(&again).map_err(|e| format!("its own index: {e}"))?;
    }
    let mut engine = engine(vec![MKV.into()], false);
    engine.set_index_store(Arc::new(Stored(blob)));
    serve_all(engine);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The seeds reach what they are for.
    #[test]
    fn seeds_are_served() {
        let status = |target: &str, name: &str, path: &str, cues| {
            let file = format!("{}/seeds/{target}/{name}", env!("CARGO_MANIFEST_DIR"));
            let data = std::fs::read(file).unwrap();
            get(&Arc::new(engine(vec![data.into()], cues)), path).status
        };
        for (name, video, cues) in [
            ("avc_aac_text.mp4", "/hls/a/seg-2-v1-a1.ts", false),
            ("compressed_moov.mp4", "/hls/a/seg-2-v1-a1.ts", false),
            ("hevc.mp4", "/hls/a/seg-2-v1.ts", false),
            ("avc_aac_srt_ass.mkv", "/hls/a/seg-2-v1-a1.ts", true),
            ("avc_aac_srt_ass.mkv", "/hls/a/seg-1-t2.ass", true),
            ("strip_lace.mkv", "/hls/a/seg-2-v1-a1.ts", true),
            ("zlib.mkv", "/hls/a/seg-2-t1.vtt", true),
            ("zlib.mkv", "/hlsfmp4/a/seg-2-v1-a1.m4s", false),
            ("vp9_opus.webm", "/dash/a/fragment-2-v1.webm", false),
        ] {
            assert_eq!(
                status("FuzzServe", name, video, cues),
                200,
                "{name} {video}"
            );
        }
    }
}
