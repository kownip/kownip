//! Requests for files that no muxer writes.
use super::*;
use crate::{
    context::Context,
    error::{Error, Result, EOF},
    gotime::Time,
    media,
    mkv::build::*,
    source::{File, Id, Source},
};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc,
};

/// The same file for every id, with zeros after `data` up to `size`.
#[derive(Clone)]
struct Memory {
    data: Arc<Vec<u8>>,
    size: u64,
    read: Arc<AtomicU64>,
    /// The bytes of the largest read.
    largest: Arc<AtomicU64>,
}
impl Source for Memory {
    fn open(&self, _: &Context, _: &Id) -> Result<Box<dyn File>> {
        Ok(Box::new(self.clone()))
    }
}
impl File for Memory {
    fn read_at(&self, p: &mut [u8], off: i64) -> (usize, Option<Error>) {
        let n = self.size.saturating_sub(off as u64).min(p.len() as u64) as usize;
        self.read.fetch_add(n as u64, Ordering::Relaxed);
        self.largest.fetch_max(n as u64, Ordering::Relaxed);
        p[..n].fill(0);
        let data = self.data.get(off as usize..).unwrap_or_default();
        let kept = data.len().min(n);
        p[..kept].copy_from_slice(&data[..kept]);
        (n, (n < p.len()).then(|| EOF.clone()))
    }
    fn close(&self) -> Result<()> {
        Ok(())
    }
    fn size(&self) -> i64 {
        self.size as i64
    }
    fn mod_time(&self) -> Time {
        Time::zero()
    }
    fn version(&self) -> String {
        "1".into()
    }
}

struct Server {
    engine: Arc<Engine>,
    read: Arc<AtomicU64>,
}
impl Server {
    /// `cues`: load a Matroska file through its Cues.
    fn new(data: Vec<u8>, size: u64, cues: bool) -> Self {
        let memory = Memory {
            data: Arc::new(data),
            size,
            read: Default::default(),
            largest: Default::default(),
        };
        let read = memory.read.clone();
        let mut engine = Engine::new(Arc::new(memory), 4000).unwrap();
        engine.set_mkv_cues_min_size(if cues { 1 } else { u64::MAX });
        Self {
            engine: Arc::new(engine),
            read,
        }
    }
    fn get(&self, path: &str) -> Response {
        self.engine.handle_request(&Request {
            method: "GET".into(),
            path: path.into(),
            ..Default::default()
        })
    }
}

#[test]
fn a_file_of_no_known_format_is_not_read_whole() {
    let size = 1 << 40;
    for data in [vec![], b"WEBVTT".to_vec(), b"\0\0\0\x01mdat".to_vec()] {
        let server = Server::new(data, size, false);
        assert_eq!(server.get("/hls/a/master.m3u8").status, 404);
        let read = server.read.load(Ordering::Relaxed);
        assert!(read < 20 << 20, "{read}");
    }
}

/// Subtitle blocks with a gap after each: one read does not have all of them.
#[test]
fn subtitle_blocks_far_from_each_other() {
    let blocks: Vec<_> = (0..1000)
        .map(|i| media::SubtitleBlock {
            offset: i * 60_000,
            size: 4,
            ..Default::default()
        })
        .collect();
    let file = Memory {
        data: Default::default(),
        size: 60_000_000,
        read: Default::default(),
        largest: Default::default(),
    };
    let got =
        container::read_subtitle_blocks(&Default::default(), &file, &blocks, &media::Packing::None);
    assert_eq!(got.unwrap(), vec![vec![0; 4]; 1000]);
    let largest = file.largest.load(Ordering::Relaxed);
    assert!(largest <= (8 << 20) + 4, "{largest}");
}

/// 10 s of audio with a block and a cue in each second.
fn audio() -> crate::mkv::build::File {
    let mut file = crate::mkv::build::File {
        scale: MS,
        duration: 10_000.0,
        tracks: aac(1),
        ..Default::default()
    };
    let at = file.clusters_at();
    for time in (0..10_000).step_by(1000) {
        let pos = at + file.clusters.len() as u64;
        file.cues.extend(cue(1, time, pos, 0));
        let blocks = [block(1, 0, 0x80, b"data")];
        file.clusters.extend(cluster(time, &blocks));
    }
    file
}

/// Cues with times that do not fit the timeline are no places to start at.
#[test]
fn cue_times_past_the_timeline() {
    let mut file = audio();
    let good = file.bytes();
    for time in [u32::MAX as u64 + 1, i64::MAX as u64, u64::MAX] {
        file.cues.extend(cue(1, time, file.clusters_at(), 0));
    }
    let bad = file.bytes();
    let [good, bad] = [good, bad].map(|data| {
        let size = data.len() as u64;
        Server::new(data, size, true)
    });
    for (name, status) in [
        ("index.m3u8", 200),
        ("seg-1.m4s", 200),
        ("seg-2.m4s", 200),
        ("seg-3.m4s", 200),
        ("seg-4.m4s", 404),
    ] {
        let path = format!("/hlsfmp4/a/{name}");
        let (want, got) = (good.get(&path), bad.get(&path));
        assert_eq!(want.status, status, "{name}");
        assert_eq!(got.status, status, "{name}");
        assert!(got.body == want.body, "{name}");
    }
}

#[test]
fn numbers_over_32_bits_name_no_segment() {
    let data = audio().bytes();
    let size = data.len() as u64;
    let server = Server::new(data, size, false);
    for (name, status) in [
        ("hlsfmp4/a/seg-1-a1.m4s", 200),
        ("hlsfmp4/a/seg-4294967295-a1.m4s", 404),
        ("hlsfmp4/a/seg-4294967297-a1.m4s", 400),
        ("hlsfmp4/a/seg-1-a4294967297.m4s", 400),
        ("dash/a/fragment-4294967297-a1.m4s", 400),
    ] {
        assert_eq!(server.get(&format!("/{name}")).status, status, "{name}");
    }
}

/// The rate of a key-frame playlist is a product of the sizes of all key frames.
#[test]
fn key_frame_bitrates() {
    let frame = |size| media::Frame {
        size,
        key_frame: 1,
        ..Default::default()
    };
    let mut track = media::Track::default();
    track.media_info.media_type = media::MediaType::Video;
    track.media_info.video = Some(Default::default());
    track.media_info.timescale = u32::MAX;
    track.media_info.full_duration = 1;
    let mut asset = index_tests::sample_index_asset();
    asset.format = media::FormatId::MP4;
    asset.has_stss = true;
    for frames in [vec![frame(1 << 20); 2000], vec![frame(1), frame(2)]] {
        track.frames = frames;
        assert_eq!(video_key_frame_bitrate(&asset, &track), u32::MAX);
    }
    track.media_info.timescale = 1000;
    track.media_info.full_duration = 2000;
    assert_eq!(video_key_frame_bitrate(&asset, &track), 12);
}

/// 10 hours of 48 kHz AAC: over the 1,048,576 frames of `vod_max_frame_count`.
const LONG_FRAMES: u32 = 10 * 3600 * 48_000 / 1024;

fn serves_ten_hours(server: &Server) {
    let playlist = server.get("/hls/a/index-a1.m3u8");
    assert_eq!(playlist.status, 200, "{:?}", playlist.status_error);
    let segments = String::from_utf8_lossy(&playlist.body)
        .matches("#EXTINF")
        .count();
    assert!((8990..=9001).contains(&segments), "{segments}");
    for (index, status) in [(1, 200), (segments - 1, 200), (segments + 2, 404)] {
        for path in ["hls/a/seg-N-a1.ts", "dash/a/fragment-N-a1.m4s"] {
            let path = path.replace('N', &index.to_string());
            let response = server.get(&format!("/{path}"));
            assert_eq!(response.status, status, "{path}");
            assert!(status != 200 || response.body.len() > 100, "{path}");
        }
    }
}

#[test]
fn a_ten_hour_mp4() {
    let mut data = include_bytes!("../../fuzz/seeds/FuzzServe/avc_aac_text.mp4").to_vec();
    let soun = data.windows(4).position(|w| w == b"soun").unwrap();
    let audio = data[..soun].windows(4).rposition(|w| w == b"mdhd").unwrap();
    let mut put = |name: &[u8; 4], offset: usize, values: &[u32]| {
        let found = data[audio..].windows(4).position(|w| w == name).unwrap();
        for (i, v) in values.iter().enumerate() {
            let at = audio + found + offset + 4 * i;
            data[at..at + 4].copy_from_slice(&v.to_be_bytes());
        }
    };
    put(b"mdhd", 16, &[48_000, LONG_FRAMES * 1024]);
    // One chunk of frames of one byte.
    put(b"stts", 8, &[1, LONG_FRAMES, 1024]);
    put(b"stsz", 8, &[1, LONG_FRAMES]);
    put(b"stsc", 8, &[1, 1, LONG_FRAMES, 1]);
    serves_ten_hours(&Server::new(data.clone(), 4 << 20, false));
    // A file of that size cannot hold them.
    let size = data.len() as u64;
    let server = Server::new(data, size, false);
    assert_eq!(server.get("/hls/a/master.m3u8").status, 404);
}

#[test]
fn a_ten_hour_mkv() {
    let mut file = crate::mkv::build::File {
        scale: MS,
        duration: 36_000_000.0,
        tracks: aac(1),
        ..Default::default()
    };
    let at = file.clusters_at();
    // Blocks with 256 laces of one byte.
    let mut laces = [1; 257];
    laces[0] = 255;
    for i in 0..LONG_FRAMES as u64 / 256 {
        let time = i * 256 * 1024 / 48;
        let pos = at + file.clusters.len() as u64;
        file.cues.extend(cue(1, time, pos, 0));
        let blocks = [block(1, 0, 0x84, &laces)];
        file.clusters.extend(cluster(time, &blocks));
    }
    let data = file.bytes();
    let size = data.len() as u64;
    for cues in [false, true] {
        serves_ten_hours(&Server::new(data.clone(), size, cues));
    }
}

/// The cache counts the windows and blocks that an asset loaded through its Cues
/// keeps after the load.
#[test]
fn the_cache_counts_what_an_asset_keeps() {
    let data = audio().bytes();
    let size = data.len() as u64;
    let server = Server::new(data, size, true);
    assert_eq!(server.get("/hlsfmp4/a/index.m3u8").status, 200);
    let loaded = server.engine.cache.current_bytes();
    assert!(loaded > 0);
    assert_eq!(server.get("/hlsfmp4/a/seg-2.m4s").status, 200);
    let frames = 4 * std::mem::size_of::<media::Frame>();
    assert!(server.engine.cache.current_bytes() >= loaded + frames);
}
