//! Compressed Matroska tracks: what is served equals what the same file
//! without compression gives.
use super::*;
use crate::{
    media::{self, Packing},
    mkv::repack::{zlib, PackedTrack, Repack},
};
use std::sync::Arc;

type Served = (u16, Vec<u8>);

/// A folder with rewritten corpus files. `None` without the corpus.
struct Files {
    corpus: String,
    dir: tempfile::TempDir,
}
impl Files {
    fn new() -> Option<Self> {
        Some(Self {
            corpus: std::env::var_os("VOD_TEST_CORPUS")?
                .to_string_lossy()
                .into_owned(),
            dir: tempfile::tempdir().unwrap(),
        })
    }
    /// Writes the corpus file `from`, rewritten by `repack`, as `name`.
    fn add(&self, name: &str, from: &str, repack: &Repack) {
        let data = std::fs::read(format!("{}/{from}", self.corpus)).unwrap();
        std::fs::write(self.dir.path().join(name), repack.run(&data)).unwrap();
    }
    /// The `paths` of `name`, loaded whole or through its Cues.
    fn serve(&self, name: &str, through_cues: bool, paths: &[String]) -> Vec<Served> {
        let engine = self.engine(through_cues);
        let get = |path: &String| get(&engine, &path.replace("{}", name));
        paths.iter().map(get).collect()
    }
    fn engine(&self, through_cues: bool) -> Arc<Engine> {
        let root = self.dir.path().to_string_lossy().into_owned();
        let source = Arc::new(crate::source::DirSource::new(root));
        let mut engine = Engine::new(source, 4000).unwrap();
        engine.set_mkv_cues_min_size(if through_cues { 0 } else { u64::MAX });
        Arc::new(engine)
    }
}
fn get(engine: &Arc<Engine>, path: &str) -> Served {
    let response = engine.handle_request(&Request {
        method: "GET".into(),
        path: path.into(),
        ..Default::default()
    });
    (response.status, response.body)
}

const PLAIN: Repack = Repack {
    tracks: &[],
    cues: true,
    lace: None,
    edit: &|_, _, stored| stored,
};

/// The segments 1 to 3 (12 s files, 4 s segments) of each path.
fn segments(paths: &[&str]) -> Vec<String> {
    let of = |path: &&str| (1..=3).map(|n| path.replace('#', &n.to_string())).collect();
    paths.iter().flat_map::<Vec<_>, _>(of).collect()
}

/// `from` packed as `tracks` serves the bytes it serves when it is not packed,
/// with Cues (read whole and through them) and without.
fn assert_serves_the_same(
    files: &Files,
    from: &str,
    tracks: &[PackedTrack],
    lace: Option<u64>,
    paths: &[String],
) {
    for (cues, through_cues) in [(true, true), (true, false), (false, false)] {
        let plain = Repack {
            cues,
            lace,
            ..PLAIN
        };
        files.add("plain.mkv", from, &plain);
        files.add("packed.mkv", from, &Repack { tracks, ..plain });
        let want = files.serve("plain.mkv", through_cues, paths);
        let got = files.serve("packed.mkv", through_cues, paths);
        for ((path, want), got) in paths.iter().zip(want).zip(got) {
            let what = format!("{from} {path} cues={cues} through_cues={through_cues}");
            assert_eq!(want.0, 200, "{what}");
            assert_eq!(got.0, 200, "{what}: {}", String::from_utf8_lossy(&got.1));
            assert!(want.1 == got.1, "{what}: the bytes differ");
        }
    }
}

#[test]
fn packed_video_and_audio_serve_the_unpacked_frames() {
    let Some(files) = Files::new() else { return };
    let avc_aac = segments(&[
        "/hls/{}/seg-#-v1-a1.ts",
        "/hlsfmp4/{}/seg-#-v1-a1.m4s",
        "/dash/{}/fragment-#-v1-x3.m4s",
        "/dash/{}/fragment-#-a1-x3.m4s",
    ]);
    // The length field of every H.264 NAL unit here starts with a 0.
    for tracks in [
        vec![PackedTrack::zlib(1)],
        vec![PackedTrack::zlib(2)],
        vec![PackedTrack::strip(1, &[0])],
        vec![PackedTrack::strip(1, &[0]), PackedTrack::zlib(2)],
    ] {
        assert_serves_the_same(&files, "avc_aac.mkv", &tracks, None, &avc_aac);
    }
    let flac = segments(&["/hls/{}/seg-#-v1-a1.m4s", "/hls/{}/seg-#-a1.m4s"]);
    let tracks = [PackedTrack::zlib(1), PackedTrack::strip(2, &[0xff, 0xf8])];
    assert_serves_the_same(&files, "avc_flac.mkv", &tracks, None, &flac);
    let webm = segments(&["/dash/{}/fragment-#-v1.webm", "/dash/{}/fragment-#-a1.webm"]);
    let tracks = [PackedTrack::zlib(1), PackedTrack::zlib(2)];
    assert_serves_the_same(&files, "vp9_opus.mkv", &tracks, None, &webm);
}

#[test]
fn each_lace_is_unpacked_on_its_own() {
    let Some(files) = Files::new() else { return };
    let aac = segments(&["/hls/{}/seg-#-v1-a1.ts", "/hlsfmp4/{}/seg-#-v1-a1.m4s"]);
    let zlib = [PackedTrack::zlib(2)];
    assert_serves_the_same(&files, "avc_aac.mkv", &zlib, Some(2), &aac);
    let flac = segments(&["/hls/{}/seg-#-v1-a1.m4s"]);
    let strip = [PackedTrack::strip(2, &[0xff, 0xf8])];
    assert_serves_the_same(&files, "avc_flac.mkv", &strip, Some(2), &flac);
}

#[test]
fn packed_codec_private_gives_the_same_init() {
    let Some(files) = Files::new() else { return };
    for scope in [2, 3] {
        let pack = |number| PackedTrack {
            scope,
            ..PackedTrack::zlib(number)
        };
        let mut paths = segments(&["/hls/{}/seg-#-v1-a1.ts"]);
        paths.push("/dash/{}/init-v1-x3.mp4".into());
        let tracks = [pack(1), pack(2)];
        assert_serves_the_same_whole(&files, "avc_aac.mkv", &tracks, &paths);
        let paths = ["/hls/{}/sub-t3-head.ass", "/hls/{}/sub-t3.ass"].map(String::from);
        assert_serves_the_same(&files, "avc_aac_subs.mkv", &[pack(5)], None, &paths);
    }
}

/// [`assert_serves_the_same`] for a whole-file load only: the init segments of
/// a Cues load hold a bitrate estimate from the file size.
fn assert_serves_the_same_whole(
    files: &Files,
    from: &str,
    tracks: &[PackedTrack],
    paths: &[String],
) {
    files.add("plain.mkv", from, &PLAIN);
    files.add("packed.mkv", from, &Repack { tracks, ..PLAIN });
    let want = files.serve("plain.mkv", false, paths);
    assert!(want.iter().all(|r| r.0 == 200));
    assert!(want == files.serve("packed.mkv", false, paths));
}

#[test]
fn packed_subtitles_serve_the_unpacked_text() {
    let Some(files) = Files::new() else { return };
    let mut paths = segments(&[
        "/hls/{}/seg-#-t1.vtt",
        "/hls/{}/seg-#-t2.vtt",
        "/hls/{}/seg-#-t3.vtt",
        "/hls/{}/seg-#-t3.ass",
    ]);
    paths.extend(
        [
            "/dash/{}/sub-t1.vtt",
            "/dash/{}/sub-t3.vtt",
            "/hls/{}/sub-t3.ass",
        ]
        .map(Into::into),
    );
    let tracks = [3, 4, 5].map(PackedTrack::zlib);
    assert_serves_the_same(&files, "avc_aac_subs.mkv", &tracks, None, &paths);
    let sup = ["/hls/{}/sub-t1.sup".to_string()];
    // Every PGS block here starts with a presentation segment (0x16).
    for track in [PackedTrack::zlib(3), PackedTrack::strip(3, &[0x16])] {
        assert_serves_the_same(&files, "avc_aac_pgs.mkv", &[track], None, &sup);
    }
}

#[test]
fn a_frame_that_does_not_unpack_fails_its_segment() {
    let Some(files) = Files::new() else { return };
    let bomb = zlib(&vec![0; media::MAX_UNPACKED_FRAME + 1]);
    // The last frames of the first segment (30 frames a second).
    let break_frame = |track, n, mut stored: Vec<u8>| match (track, n) {
        (1, 100) => {
            stored.truncate(stored.len() / 2);
            stored
        }
        (2, 100) => bomb.clone(),
        _ => stored,
    };
    let tracks = [PackedTrack::zlib(1), PackedTrack::zlib(2)];
    let repack = Repack {
        tracks: &tracks,
        edit: &break_frame,
        ..PLAIN
    };
    files.add("broken.mkv", "avc_aac.mkv", &repack);
    for through_cues in [false, true] {
        let paths = segments(&["/hls/{}/seg-#-v1.ts", "/hls/{}/seg-#-a1.ts"]);
        let got = files.serve("broken.mkv", through_cues, &paths);
        let status: Vec<_> = got.iter().map(|r| r.0).collect();
        assert_eq!(status, [404, 200, 200, 404, 200, 200]);
    }
}

#[test]
fn a_damaged_subtitle_block_costs_one_cue() {
    let Some(files) = Files::new() else { return };
    let damage = |track, n, stored: Vec<u8>| match (track, n) {
        (3 | 5, 1) => b"damaged".to_vec(),
        _ => stored,
    };
    let tracks = [PackedTrack::zlib(3), PackedTrack::zlib(5)];
    let repack = Repack {
        tracks: &tracks,
        edit: &damage,
        ..PLAIN
    };
    files.add("plain.mkv", "avc_aac_subs.mkv", &PLAIN);
    files.add("damaged.mkv", "avc_aac_subs.mkv", &repack);
    let paths = ["/dash/{}/sub-t1.vtt", "/hls/{}/sub-t3.ass"].map(String::from);
    for through_cues in [false, true] {
        let rows = |name| {
            files
                .serve(name, through_cues, &paths)
                .into_iter()
                .map(|r| {
                    assert_eq!(r.0, 200);
                    let text = String::from_utf8(r.1).unwrap();
                    let row = |l: &&str| l.contains(" --> ") || l.starts_with("Dialogue:");
                    text.lines().filter(row).count()
                })
        };
        for (plain, damaged) in rows("plain.mkv").zip(rows("damaged.mkv")) {
            assert!(plain > 1);
            assert_eq!(damaged, plain - 1);
        }
    }
}

/// A track over the cap once unpacked answers what one stored clear does.
#[test]
fn subtitle_caps_count_unpacked_bytes() {
    let Some(files) = Files::new() else { return };
    let long = vec![b' '; crate::subtitles::MAX_CUE_BYTES + 1];
    let bomb = zlib(&long);
    let grow = |long: &Vec<u8>, track, n, stored| match (track, n) {
        (3, 1) => long.clone(),
        _ => stored,
    };
    let tracks = [3, 4, 5].map(PackedTrack::zlib);
    for from in ["avc_aac_subs.mkv", "avc_aac_pgs.mkv"] {
        let plain = Repack {
            edit: &|track, n, stored| grow(&long, track, n, stored),
            ..PLAIN
        };
        let packed = Repack {
            tracks: &tracks,
            edit: &|track, n, stored| grow(&bomb, track, n, stored),
            ..PLAIN
        };
        files.add(&format!("plain_{from}"), from, &plain);
        files.add(&format!("packed_{from}"), from, &packed);
    }
    for through_cues in [false, true] {
        let text = ["/dash/{}/sub-t1.vtt", "/dash/{}/sub-t2.vtt"].map(String::from);
        let serve = |name| files.serve(name, through_cues, &text);
        let want = serve("plain_avc_aac_subs.mkv");
        assert_ne!(want[0].0, 200);
        assert_eq!(want[1].0, 200);
        assert_eq!(serve("packed_avc_aac_subs.mkv"), want);

        let sup = ["/hls/{}/sub-t1.sup".to_string()];
        let serve = |name| files.serve(name, through_cues, &sup);
        let want = serve("plain_avc_aac_pgs.mkv");
        assert_eq!(want[0].0, 404);
        let got = serve("packed_avc_aac_pgs.mkv");
        assert_eq!(got, want, "{}", String::from_utf8_lossy(&got[0].1));
    }
}

#[test]
fn iframe_playlist_counts_the_stripped_bytes() {
    let Some(files) = Files::new() else { return };
    files.add("plain.mkv", "avc_aac.mkv", &PLAIN);
    for (name, tracks) in [
        ("strip.mkv", [PackedTrack::strip(1, &[0])]),
        ("zlib_audio.mkv", [PackedTrack::zlib(2)]),
        ("zlib_video.mkv", [PackedTrack::zlib(1)]),
    ] {
        let tracks = &tracks;
        files.add(name, "avc_aac.mkv", &Repack { tracks, ..PLAIN });
    }
    let paths = ["/hls/{}/iframes-v1-a1.m3u8", "/hls/{}/iframes-v1.m3u8"].map(String::from);
    let serve = |name| files.serve(name, false, &paths);
    let plain = serve("plain.mkv");
    assert!(plain.iter().all(|r| r.0 == 200));
    assert_eq!(serve("strip.mkv"), plain);
    let zlib_audio = serve("zlib_audio.mkv");
    assert_eq!(zlib_audio[0].0, 400);
    assert_eq!(zlib_audio[1], plain[1]);
    assert!(serve("zlib_video.mkv").iter().all(|r| r.0 == 400));
}

#[test]
fn an_index_keeps_the_packing() {
    let Some(files) = Files::new() else { return };
    let tracks = [
        PackedTrack::strip(1, &[0]),
        PackedTrack::zlib(2),
        PackedTrack::zlib(5),
    ];
    let tracks = &tracks;
    files.add(
        "packed.mkv",
        "avc_aac_subs.mkv",
        &Repack { tracks, ..PLAIN },
    );
    let engine = files.engine(false);
    let context = crate::context::Context::background();
    let lease = engine.load_asset(&context, "packed.mkv").unwrap();
    let decoded = decode_index(&encode_index(lease.asset()).unwrap()).unwrap();
    assert_eq!(decoded.tracks, lease.asset().tracks);
    let packing: Vec<_> = decoded
        .tracks
        .iter()
        .map(|t| t.media_info.packing.clone())
        .collect();
    let (none, zlib) = (Packing::None, Packing::Zlib);
    let strip = Packing::Strip(vec![0]);
    assert_eq!(packing, [strip, zlib.clone(), none.clone(), none, zlib]);
}

struct MemoryFile(Vec<u8>);
impl crate::source::File for MemoryFile {
    fn read_at(&self, dst: &mut [u8], off: i64) -> (usize, Option<crate::error::Error>) {
        let rest = &self.0[(off as usize).min(self.0.len())..];
        let n = rest.len().min(dst.len());
        dst[..n].copy_from_slice(&rest[..n]);
        (n, (n < dst.len()).then(|| crate::error::EOF.clone()))
    }
    fn close(&self) -> crate::error::Result<()> {
        Ok(())
    }
    fn size(&self) -> i64 {
        self.0.len() as i64
    }
    fn mod_time(&self) -> crate::gotime::Time {
        crate::gotime::Time::zero()
    }
    fn version(&self) -> String {
        "memory".into()
    }
}

#[test]
fn first_frame_repairs_use_the_unpacked_frame() {
    let logger = crate::transcode::log::Logger::default();
    let repaired = |codec_id, extra_data: &[u8], frame: &[u8], packing: Packing| {
        let stored = match &packing {
            Packing::None => frame.to_vec(),
            Packing::Strip(prefix) => frame.strip_prefix(&prefix[..]).unwrap().to_vec(),
            Packing::Zlib => zlib(frame),
        };
        let mut track = media::Track {
            frames: vec![media::Frame {
                size: stored.len() as u32,
                ..Default::default()
            }],
            ..Default::default()
        };
        track.media_info.codec_id = codec_id;
        track.media_info.extra_data = extra_data.to_vec();
        track.media_info.audio = Some(Default::default());
        track.media_info.packing = packing;
        let mut tracks = [track];
        enrich_mkv_tracks(
            &Default::default(),
            &logger,
            &MemoryFile(stored),
            &mut tracks,
        );
        let [track] = tracks;
        (track.media_info.extra_data, track.media_info.audio)
    };
    let dts = crate::mkv::dts_test_frame();
    let mut hvcc = vec![0; 23];
    (hvcc[0], hvcc[21]) = (1, 3);
    let units: [&[u8]; 4] = [&[64, 1, 11], &[66, 1, 22], &[68, 1, 33], &[38, 1, 44]];
    let hevc: Vec<u8> = units
        .iter()
        .flat_map(|u| [&(u.len() as u32).to_be_bytes()[..], u].concat())
        .collect();
    for (codec_id, extra, frame) in [
        (media::CodecId::DTS, &[][..], &dts),
        (media::CodecId::HEVC, &hvcc, &hevc),
    ] {
        let clear = repaired(codec_id, extra, frame, Packing::None);
        let fresh = (extra.to_vec(), Some(Default::default()));
        assert_ne!(clear, fresh, "the frame repairs the track");
        for packing in [Packing::Zlib, Packing::Strip(frame[..2].to_vec())] {
            assert_eq!(repaired(codec_id, extra, frame, packing), clear);
        }
    }
}
