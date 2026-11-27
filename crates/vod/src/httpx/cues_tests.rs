//! Cues-driven Matroska loading (`cues.rs`): what it reads, and that the
//! segments it builds are the whole-file path's, byte for byte.
use super::*;
use crate::{
    context::Context,
    error::{Error, Result},
    gotime::Time,
    source::{File, Id, Source},
};
use std::sync::{Arc, Mutex};

/// Records the byte range of every read through the files it opens.
struct RecordingSource {
    inner: Arc<dyn Source>,
    reads: Arc<Mutex<Vec<(u64, u64)>>>,
}
struct RecordingFile {
    file: Box<dyn File>,
    reads: Arc<Mutex<Vec<(u64, u64)>>>,
}
impl Source for RecordingSource {
    fn open(&self, ctx: &Context, id: &Id) -> Result<Box<dyn File>> {
        Ok(Box::new(RecordingFile {
            file: self.inner.open(ctx, id)?,
            reads: self.reads.clone(),
        }))
    }
}
impl File for RecordingFile {
    fn read_at(&self, p: &mut [u8], off: i64) -> (usize, Option<Error>) {
        let (n, err) = self.file.read_at(p, off);
        self.reads.lock().unwrap().push((off as u64, n as u64));
        (n, err)
    }
    fn close(&self) -> Result<()> {
        self.file.close()
    }
    fn size(&self) -> i64 {
        self.file.size()
    }
    fn mod_time(&self) -> Time {
        self.file.mod_time()
    }
    fn version(&self) -> String {
        self.file.version()
    }
}

fn corpus() -> Option<String> {
    std::env::var_os("VOD_TEST_CORPUS").map(|c| c.to_string_lossy().into_owned())
}

fn engine(root: &str, cues_min_size: u64) -> (Arc<Engine>, Arc<Mutex<Vec<(u64, u64)>>>) {
    let reads = Arc::new(Mutex::new(Vec::new()));
    let source = RecordingSource {
        inner: Arc::new(crate::source::DirSource::new(root.to_string())),
        reads: reads.clone(),
    };
    let mut engine = Engine::new(Arc::new(source), 4000).unwrap();
    engine.set_mkv_cues_min_size(cues_min_size);
    (Arc::new(engine), reads)
}

fn get(engine: &Arc<Engine>, path: &str) -> Response {
    engine.handle_request(&Request {
        method: "GET".into(),
        path: path.into(),
        ..Default::default()
    })
}

fn take(reads: &Mutex<Vec<(u64, u64)>>) -> Vec<(u64, u64)> {
    std::mem::take(&mut *reads.lock().unwrap())
}

fn total(reads: &[(u64, u64)]) -> u64 {
    reads.iter().map(|r| r.1).sum()
}

// avc_aac.mkv (pinned in tests/corpus/files.sha256): Segment payload at 52,
// one cue per second at these cluster positions, Cues at 3201771 (the end).
const SEGMENT_DATA: u64 = 52;
const CUE_CLUSTERS: [u64; 12] = [
    702, 256889, 515178, 785286, 1069237, 1334262, 1597367, 1869114, 2145908, 2405343, 2663085,
    2930496,
];
const CUES_AT: u64 = 3201771;
const HEAD: u64 = 64 << 10;

#[test]
fn cues_load_reads_metadata_and_segment_reads_its_clusters() {
    let Some(root) = corpus() else { return };
    let name = "avc_aac.mkv";
    let size = std::fs::metadata(format!("{root}/{name}")).unwrap().len();
    let seg = format!("/hls/{name}/seg-2-v1-a1.ts");

    // Before: the whole-file scan.
    let (full, full_reads) = engine(&root, u64::MAX);
    full.probe_asset(&Context::background(), name).unwrap();
    let full_probe = take(&full_reads);
    let (full, full_reads) = engine(&root, u64::MAX);
    let full_body = get(&full, &seg);
    assert_eq!(full_body.status, 200);
    let full_seg = take(&full_reads);
    assert!(
        total(&full_probe) >= size - HEAD,
        "the whole-file probe reads the clusters"
    );

    // After: the Cues load.
    let (lazy, lazy_reads) = engine(&root, 0);
    lazy.probe_asset(&Context::background(), name).unwrap();
    let probe = take(&lazy_reads);
    let cluster_start = SEGMENT_DATA + CUE_CLUSTERS[0];
    for &(off, n) in &probe {
        // The identification head is always read; nothing else touches a
        // cluster: only the SeekHead, Info, Tracks and Cues.
        assert!(
            off + n <= HEAD || off + n <= cluster_start || off >= CUES_AT - 4096,
            "probe read [{off},+{n}) touches the clusters"
        );
    }
    assert!(
        total(&probe) < 2 * HEAD,
        "probe read {} bytes",
        total(&probe)
    );

    // Manifests read nothing past the load.
    let (lazy, lazy_reads) = engine(&root, 0);
    assert_eq!(get(&lazy, &format!("/hls/{name}/index.m3u8")).status, 200);
    assert_eq!(
        get(&lazy, &format!("/dash/{name}/manifest.mpd")).status,
        200
    );
    assert!(total(&take(&lazy_reads)) < 2 * HEAD);

    // The first segment request reads the timeline constants once (the
    // first two cue intervals); later segments read only their clusters.
    assert_eq!(
        get(&lazy, &format!("/hls/{name}/seg-1-v1-a1.ts")).status,
        200
    );
    let first = take(&lazy_reads);
    let body = get(&lazy, &seg);
    assert_eq!(body.status, 200);
    let segment = take(&lazy_reads);
    assert_eq!(
        body.body, full_body.body,
        "Cues segment differs from whole-file"
    );
    // seg-2 is [4 s, 8 s): from the 4 s cue to one cue past the first cue at
    // or after 8 s (9 s), plus the planner's extra bytes.
    let lo = SEGMENT_DATA + CUE_CLUSTERS[4];
    let hi = SEGMENT_DATA + CUE_CLUSTERS[10] + 4096;
    for &(off, n) in &segment {
        assert!(
            off >= lo && off + n <= hi,
            "segment read [{off},+{n}) outside [{lo},{hi})"
        );
    }
    eprintln!(
        "{name} ({size} B): probe whole-file {} reads / {} B, cues {} reads / {} B; \
         seg-2 whole-file (cold) {} reads / {} B, cues {} reads / {} B \
         (first segment incl. timeline {} reads / {} B)",
        full_probe.len(),
        total(&full_probe),
        probe.len(),
        total(&probe),
        full_seg.len(),
        total(&full_seg),
        segment.len(),
        total(&segment),
        first.len(),
        total(&first),
    );
}

/// The extras read (moss always asks for them) must not walk the Clusters
/// either: avc_aac.mkv's SeekHead lists no Chapters or Attachments, which
/// once sent the search through every top-level header to the end of the
/// file (one seek each on a remote source). Only the head and the tail from
/// the Cues are read; the same holds for the attachment lookup.
#[test]
fn cues_probe_extras_skip_the_clusters() {
    let Some(root) = corpus() else { return };
    let name = "avc_aac.mkv";
    let size = std::fs::metadata(format!("{root}/{name}")).unwrap().len();
    let cluster_start = SEGMENT_DATA + CUE_CLUSTERS[0];
    let check = |what: &str, reads: &[(u64, u64)]| {
        for &(off, n) in reads {
            assert!(
                off + n <= HEAD || off <= cluster_start || off >= CUES_AT,
                "{what} read [{off},+{n}) lands in the clusters"
            );
        }
        assert!(
            total(reads) <= HEAD + (size - CUES_AT) + 4096,
            "{what} read {} bytes in {} reads",
            total(reads),
            reads.len()
        );
    };

    let (lazy, reads) = engine(&root, 0);
    let (_, _, extra) = lazy
        .probe_asset_extra(&Context::background(), name, true)
        .unwrap();
    let extra = extra.expect("MKV extras");
    assert!(!extra.tags.is_empty(), "the Tags before the Clusters");
    let probe = take(&reads);
    check("probe", &probe);

    assert!(lazy
        .read_attachment(&Context::background(), name, 0)
        .is_err());
    check("read_attachment", &take(&reads));
    eprintln!(
        "{name} ({size} B): probe with extras {} reads / {} B",
        probe.len(),
        total(&probe)
    );
}

fn segment_count(engine: &Arc<Engine>, path: &str) -> usize {
    let body = get(engine, path).body;
    String::from_utf8_lossy(&body)
        .lines()
        .filter(|l| l.starts_with("#EXTINF"))
        .count()
}

#[test]
fn cues_segments_match_whole_file() {
    let Some(root) = corpus() else { return };
    for ignore_edit_list in [false, true] {
        for name in [
            "avc_aac.mkv",
            "avc_aac_meta.mkv",
            "avc_flac.mkv",
            "vp9_opus.mkv",
        ] {
            let make = |min| {
                let (e, _) = engine(&root, min);
                let mut e = Arc::try_unwrap(e).ok().unwrap();
                e.set_ignore_edit_list(ignore_edit_list);
                Arc::new(e)
            };
            let full = make(u64::MAX);
            let lazy = make(0);
            let mut paths = Vec::new();
            // The last segment is the one place the two may differ: a Cues
            // load ends every track at the Info duration, a whole-file load at
            // its last frame (avc_aac.mkv: 12.021 s against 12.031 s).
            let compared = |playlist: &str| {
                let f = segment_count(&full, &format!("/{playlist}/{name}/index-v1-a1.m3u8"));
                let l = segment_count(&lazy, &format!("/{playlist}/{name}/index-v1-a1.m3u8"));
                assert!(
                    f.abs_diff(l) <= 1,
                    "{name} {playlist}: {f} against {l} segments"
                );
                if l > 0 {
                    let ext = if playlist == "hls" { "ts" } else { "m4s" };
                    let last = get(&lazy, &format!("/{playlist}/{name}/seg-{l}-v1-a1.{ext}"));
                    assert_eq!(last.status, 200, "{name} {playlist} last segment");
                }
                f.min(l).saturating_sub(1)
            };
            let ts = compared("hls");
            let fmp4 = compared("hlsfmp4");
            for i in 1..=ts {
                paths.push(format!("/hls/{name}/seg-{i}-v1-a1.ts"));
                paths.push(format!("/hls/{name}/seg-{i}-v1.ts"));
                paths.push(format!("/hls/{name}/seg-{i}-a1.ts"));
                paths.push(format!("/dash/{name}/fragment-{i}-v1-x3.m4s"));
                paths.push(format!("/dash/{name}/fragment-{i}-a1-x3.m4s"));
            }
            for i in 1..=fmp4 {
                paths.push(format!("/hlsfmp4/{name}/seg-{i}-v1-a1.m4s"));
            }
            // Init segments carry the durations (Info against last frame)
            // and the esds bitrates (unknown without frames): same layout,
            // different values.
            for init in [
                format!("/hlsfmp4/{name}/init-v1-a1.mp4"),
                format!("/dash/{name}/init-v1-x3.mp4"),
                format!("/dash/{name}/init-a1-x3.mp4"),
            ] {
                let (a, b) = (get(&full, &init), get(&lazy, &init));
                assert_eq!((a.status, a.body.len()), (b.status, b.body.len()), "{init}");
            }
            let mut diffs = Vec::new();
            for path in &paths {
                let (a, b) = (get(&full, path), get(&lazy, path));
                if a.status != b.status || a.body != b.body {
                    diffs.push(format!(
                        "{path}: whole-file {} {} B, cues {} {} B",
                        a.status,
                        a.body.len(),
                        b.status,
                        b.body.len()
                    ));
                }
            }
            assert!(
                diffs.is_empty(),
                "ignore_edit_list={ignore_edit_list}:\n{}",
                diffs.join("\n")
            );
        }
    }
}

#[test]
fn cues_policy_edges() {
    let Some(root) = corpus() else { return };
    let (lazy, _) = engine(&root, 0);
    // No Cues: always the whole-file scan, so everything is served.
    let nocues = lazy
        .probe_asset(&Context::background(), "avc_aac_nocues.mkv")
        .unwrap()
        .0;
    assert!(nocues.mkv_lazy.is_none());
    assert!(!nocues.tracks[0].frames.is_empty());
    // A Cues load has no I-frames playlist.
    let cued = lazy
        .probe_asset(&Context::background(), "avc_aac.mkv")
        .unwrap()
        .0;
    assert!(cued.mkv_lazy.is_some());
    assert!(cued.tracks.iter().all(|t| t.frames.is_empty()));
    assert!(cued.tracks.iter().all(|t| t.media_info.bitrate > 0));
    assert_eq!(get(&lazy, "/hls/avc_aac.mkv/iframes.m3u8").status, 400);
    // Below the threshold: the whole-file scan.
    let (small, _) = engine(&root, 1 << 30);
    let asset = small
        .probe_asset(&Context::background(), "avc_aac.mkv")
        .unwrap()
        .0;
    assert!(asset.mkv_lazy.is_none());
}

/// avc_flac.mkv's FLAC Audio element: Channels 1, SamplingFrequency 48000.0,
/// BitDepth 16 (STREAMINFO: mono, 48 kHz, 16 bits).
const FLAC_AUDIO: &[u8] = &[
    0xe1, 0x91, 0x9f, 0x81, 0x01, 0xb5, 0x88, 0x40, 0xe7, 0x70, 0x00, 0x00, 0x00, 0x00, 0x00, 0x62,
    0x64, 0x81, 0x10,
];

/// avc_flac.mkv with its FLAC Audio element replaced by `audio` (same size,
/// padded with an EBML Void, so every offset stays put).
fn patched_flac_mkv(root: &str, dir: &std::path::Path, name: &str, audio: &[u8]) {
    let mut data = std::fs::read(format!("{root}/avc_flac.mkv")).unwrap();
    let at = data
        .windows(FLAC_AUDIO.len())
        .position(|w| w == FLAC_AUDIO)
        .expect("avc_flac.mkv Audio element");
    let mut element = audio.to_vec();
    let pad = FLAC_AUDIO.len() - element.len();
    assert!(pad >= 2);
    element.extend_from_slice(&[0xec, 0x80 | (pad - 2) as u8]);
    element.resize(FLAC_AUDIO.len(), 0);
    data[at..at + element.len()].copy_from_slice(&element);
    std::fs::write(dir.join(name), data).unwrap();
}

/// The fLaC sample entry's (channelcount, samplesize, samplerate) and the
/// dfLa STREAMINFO's (channels, bits, rate).
fn flac_entry(init: &[u8]) -> ((u16, u16, u32), (u16, u16, u32)) {
    let be16 = |at: usize| u16::from_be_bytes([init[at], init[at + 1]]);
    let i = init.windows(4).position(|w| w == b"fLaC").expect("fLaC");
    let entry = (be16(i + 20), be16(i + 22), u32::from(be16(i + 28)));
    let d = init.windows(4).position(|w| w == b"dfLa").expect("dfLa");
    // dfLa: version/flags, block header, then STREAMINFO.
    let si = crate::codec::parse_flac_streaminfo(&init[d + 8..]).expect("STREAMINFO");
    (entry, (si.channels, si.bits_per_sample, si.sample_rate))
}

/// A Cues-loaded FLAC track whose Tracks Audio element omits Channels and
/// SamplingFrequency (as the spec allows for the defaults), or disagrees with
/// the STREAMINFO: the fLaC entry follows the STREAMINFO (a 0 channel count
/// made Chrome refuse the init segment). The probed track (which feeds the
/// HLS CHANNELS attribute) too.
#[test]
fn cues_flac_init_follows_streaminfo() {
    let Some(root) = corpus() else { return };
    let dir = tempfile::tempdir().unwrap();
    // Only BitDepth 16: Channels and SamplingFrequency absent.
    patched_flac_mkv(
        &root,
        dir.path(),
        "omitted.mkv",
        &[0xe1, 0x84, 0x62, 0x64, 0x81, 0x10],
    );
    // Channels 6, BitDepth 24, no SamplingFrequency: all wrong or absent.
    patched_flac_mkv(
        &root,
        dir.path(),
        "wrong.mkv",
        &[0xe1, 0x87, 0x9f, 0x81, 0x06, 0x62, 0x64, 0x81, 0x18],
    );
    let (lazy, _) = engine(dir.path().to_str().unwrap(), 0);
    for name in ["omitted.mkv", "wrong.mkv"] {
        let asset = lazy.probe_asset(&Context::background(), name).unwrap().0;
        assert!(asset.mkv_lazy.is_some(), "{name}: a Cues load");
        let init = get(&lazy, &format!("/hlsfmp4/{name}/init-v1-a1.mp4"));
        assert_eq!(init.status, 200, "{name}");
        let (entry, streaminfo) = flac_entry(&init.body);
        assert_eq!(streaminfo, (1, 16, 48000), "{name}");
        assert_eq!(entry, streaminfo, "{name}: fLaC entry against dfLa");
        let audio = asset
            .tracks
            .iter()
            .find_map(|t| t.media_info.audio.as_ref())
            .expect("audio track");
        assert_eq!(
            (audio.channels, audio.bits_per_sample, audio.sample_rate),
            (1, 16, 48000),
            "{name}: probed track"
        );
    }
}

fn find_bin(name: &str) -> Option<String> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|p| p.is_file())
        .map(|p| p.to_string_lossy().into_owned())
}

/// One fMP4 fragment's first run (the video): tfdt and each sample's
/// (duration, composition offset).
fn fragment_run(seg: &[u8]) -> (u64, Vec<(u32, i32)>) {
    let (_, tfdt, samples) = fragment_runs(seg).swap_remove(0);
    (tfdt, samples)
}

/// Every track run of one fMP4 fragment, in traf order: track ID, tfdt and
/// each sample's (duration, composition offset).
fn fragment_runs(seg: &[u8]) -> Vec<(u32, u64, Vec<(u32, i32)>)> {
    fn boxes(buf: &[u8]) -> Vec<(&[u8; 4], &[u8])> {
        let mut out = Vec::new();
        let mut p = 0;
        while p + 8 <= buf.len() {
            let size = u32::from_be_bytes(buf[p..p + 4].try_into().unwrap()) as usize;
            let kind: &[u8; 4] = buf[p + 4..p + 8].try_into().unwrap();
            out.push((kind, &buf[p + 8..p + size]));
            p += size;
        }
        out
    }
    let be32 = |b: &[u8], at: usize| u32::from_be_bytes(b[at..at + 4].try_into().unwrap());
    let mut runs = Vec::new();
    for (kind, moof) in boxes(seg) {
        if kind != b"moof" {
            continue;
        }
        for (kind, traf) in boxes(moof) {
            if kind != b"traf" {
                continue;
            }
            let (mut tfdt, mut samples) = (None, Vec::new());
            let (mut id, mut default_dur) = (0, 0);
            for (kind, b) in boxes(traf) {
                let flags = be32(b, 0) & 0xff_ffff;
                match kind {
                    b"tfhd" => {
                        id = be32(b, 4);
                        if flags & 0x8 == 0 {
                            continue;
                        }
                        let at = 8
                            + if flags & 0x1 != 0 { 8 } else { 0 }
                            + if flags & 0x2 != 0 { 4 } else { 0 };
                        default_dur = be32(b, at);
                    }
                    b"tfdt" if tfdt.is_none() => {
                        tfdt = Some(if b[0] == 1 {
                            u64::from_be_bytes(b[4..12].try_into().unwrap())
                        } else {
                            be32(b, 4) as u64
                        });
                    }
                    b"trun" => {
                        let mut p = 8;
                        p += if flags & 0x1 != 0 { 4 } else { 0 };
                        p += if flags & 0x4 != 0 { 4 } else { 0 };
                        for _ in 0..be32(b, 4) {
                            let mut dur = default_dur;
                            if flags & 0x100 != 0 {
                                dur = be32(b, p);
                                p += 4;
                            }
                            p += if flags & 0x200 != 0 { 4 } else { 0 };
                            p += if flags & 0x400 != 0 { 4 } else { 0 };
                            let mut cto = 0;
                            if flags & 0x800 != 0 {
                                cto = be32(b, p) as i32;
                                p += 4;
                            }
                            samples.push((dur, cto));
                        }
                    }
                    _ => {}
                }
            }
            runs.push((id, tfdt.expect("tfdt"), samples));
        }
    }
    assert!(!runs.is_empty(), "no traf");
    runs
}

/// HEVC open GOP (CRA with RASL leading pictures, as x265 `open-gop=1`
/// writes, and as the Night of the Living Dead 4K remux has). A cue window
/// used to run its last presented frame up to the next key, past the next
/// window's RASL pictures (which reference it), and its decode time passed
/// the boundary by the window's own first-key lead, so `slice_frames`
/// dropped the last two decode-order frames of every segment after the
/// first. Chromium/VideoToolbox failed with -17694 at the boundary. The
/// Cues path must serve every frame with decode time contiguous across
/// segments, and no segment may overlap the next in presentation time.
#[test]
fn cues_open_gop_hevc_keeps_every_frame() {
    let Some(ffmpeg) = find_bin("ffmpeg") else {
        return;
    };
    let encoders = std::process::Command::new(&ffmpeg)
        .args(["-hide_banner", "-encoders"])
        .output()
        .unwrap();
    if !String::from_utf8_lossy(&encoders.stdout).contains(" libx265 ") {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let name = "hevc_open_gop.mkv";
    let out = std::process::Command::new(&ffmpeg)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x180:rate=24:duration=12",
            "-c:v",
            "libx265",
            "-preset",
            "ultrafast",
            "-x265-params",
            "open-gop=1:keyint=48:min-keyint=48:scenecut=0:bframes=2:b-adapt=0:log-level=error",
        ])
        .arg(dir.path().join(name))
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let root = dir.path().to_string_lossy().into_owned();
    let playlist = format!("/hlsfmp4/{name}/index-v1.m3u8");
    // 24 fps in a 90 kHz timescale, from 1 ms Matroska timecodes.
    let frame = 3690..=3780;
    for (label, min) in [("whole-file", u64::MAX), ("cues", 0)] {
        let (e, _) = engine(&root, min);
        let count = segment_count(&e, &playlist);
        assert!(count >= 3, "{label}: {count} segments");
        let (mut frames, mut prev) = (0, None);
        for i in 1..=count {
            let path = format!("/hlsfmp4/{name}/seg-{i}-v1.m4s");
            let resp = get(&e, &path);
            assert_eq!(resp.status, 200, "{label} {path}");
            let (tfdt, samples) = fragment_run(&resp.body);
            // (pts, duration) per sample, in decode order.
            let mut dts = tfdt as i64;
            let mut pts = Vec::new();
            for &(dur, cto) in &samples {
                pts.push((dts + cto as i64, dur as i64));
                dts += dur as i64;
            }
            let first_pts = pts.iter().map(|p| p.0).min().unwrap();
            if let Some((dts_end, last_end)) = prev {
                assert_eq!(tfdt as i64, dts_end, "{label} {path}: decode time");
                // Never an overlap (beyond the 1 ms Matroska timecodes round
                // to): the next segment's RASL pictures reference this one's
                // last presented frame. After the IDR window a Cues load
                // leaves a gap of the next key's lead (2 frames), which
                // Chromium bridges.
                assert!(
                    (-90..=2 * 3780 + 90).contains(&(first_pts - last_end)),
                    "{label} {path}: presentation {last_end} -> {first_pts}"
                );
            }
            let last = pts.iter().max().unwrap();
            assert!(
                frame.contains(&last.1),
                "{label} {path}: last presented {last:?}"
            );
            // Every sample is one frame long but the last in decode order,
            // which may carry the decode time the first window's IDR does not
            // lead by.
            let n = samples.len();
            assert!(
                samples[..n - 1]
                    .iter()
                    .all(|s| frame.contains(&(s.0 as i64))),
                "{label} {path}: durations {:?}",
                samples.iter().map(|s| s.0).collect::<Vec<_>>()
            );
            prev = Some((dts, last.0 + last.1));
            frames += n;
        }
        assert_eq!(frames, 12 * 24, "{label}: frames served");
    }
}

/// The audio of an open-GOP HEVC + FLAC Matroska (the Night of the Living
/// Dead 4K remux's layout). A muxer interleaves by decode time, so the audio
/// up to a key's presentation time is stored after that key, in the next
/// cluster. A Cues window used to stop every track at the first frame after
/// the end key, so the last FLAC frame of the segment went missing, the next
/// segment's audio decode time jumped by just over two frames, and Chromium's
/// MSE treated that as a discontinuity on every track of the SourceBuffer.
/// That reset the video's coded frame group mid-GOP, and the next RASL
/// picture failed in VideoToolbox (-17694). Every track's decode time must run
/// on across segments, in both paths.
#[test]
fn cues_open_gop_hevc_audio_is_contiguous() {
    let Some(ffmpeg) = find_bin("ffmpeg") else {
        return;
    };
    let encoders = std::process::Command::new(&ffmpeg)
        .args(["-hide_banner", "-encoders"])
        .output()
        .unwrap();
    if !String::from_utf8_lossy(&encoders.stdout).contains(" libx265 ") {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let name = "hevc_open_gop_flac.mkv";
    let out = std::process::Command::new(&ffmpeg)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x180:rate=24000/1001:duration=12",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=48000:duration=14",
            "-c:v",
            "libx265",
            "-preset",
            "ultrafast",
            "-x265-params",
            "open-gop=1:keyint=48:min-keyint=48:scenecut=0:bframes=2:b-adapt=0:log-level=error",
            "-c:a",
            "flac",
        ])
        .arg(dir.path().join(name))
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    // mkvmerge laces the audio (eight FLAC frames a block), so a block can
    // start before a window's start cue and still hold frames it needs. The
    // subtitle track's cues (one every 50 ms, as the real file's subtitle
    // cues) put start cues inside such blocks.
    let mut names = vec![name.to_owned()];
    if let Some(mkvmerge) = find_bin("mkvmerge") {
        let laced = "hevc_open_gop_flac_laced.mkv";
        let mut srt = String::new();
        for n in 0..240u32 {
            let at = |ms: u32| format!("00:00:{:02},{:03}", ms / 1000, ms % 1000);
            let start = n * 50;
            srt += &format!("{}\n{} --> {}\nx\n\n", n + 1, at(start), at(start + 40));
        }
        std::fs::write(dir.path().join("subs.srt"), srt).unwrap();
        let out = std::process::Command::new(mkvmerge)
            .args(["-q", "-o"])
            .arg(dir.path().join(laced))
            .arg(dir.path().join(name))
            .arg(dir.path().join("subs.srt"))
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stdout)
        );
        names.push(laced.to_owned());
    }
    let root = dir.path().to_string_lossy().into_owned();
    for name in &names {
        audio_runs_on(&root, name);
    }
}

/// Every track of `name` starts each fragment where the previous one ended,
/// and all fourteen seconds of its audio are served, in both paths.
fn audio_runs_on(root: &str, name: &str) {
    let playlist = format!("/hlsfmp4/{name}/index-v1-a1.m3u8");
    for (label, min) in [("whole-file", u64::MAX), ("cues", 0)] {
        let label = format!("{name} {label}");
        let (e, _) = engine(root, min);
        let count = segment_count(&e, &playlist);
        assert!(count >= 3, "{label}: {count} segments");
        // Per track ID: the decode time the next fragment must start at, and
        // the total served.
        let mut next = std::collections::HashMap::new();
        let mut served = std::collections::HashMap::new();
        for i in 1..=count {
            let path = format!("/hlsfmp4/{name}/seg-{i}-v1-a1.m4s");
            let resp = get(&e, &path);
            assert_eq!(resp.status, 200, "{label} {path}");
            for (id, tfdt, samples) in fragment_runs(&resp.body) {
                let duration: u64 = samples.iter().map(|s| s.0 as u64).sum();
                if let Some(&at) = next.get(&id) {
                    assert_eq!(tfdt, at, "{label} {path}: track {id} decode time");
                }
                next.insert(id, tfdt + duration);
                *served.entry(id).or_insert(0) += duration;
            }
        }
        let audio = served[&2];
        // All fourteen seconds of the audio, within a frame.
        assert!(
            (14 * 90_000 - 8_640..=14 * 90_000 + 8_640).contains(&audio),
            "{label}: audio served {audio}"
        );
    }
}
