//! Ports the audio-only transcode tests (backlog B7): the master, the media
//! playlist, the init and segment routes of a `-qa` URL, plus the real-ffmpeg
//! checks over source audio codecs, seek restarts and the E-AC-3 output.
//!
//! The Go suite builds a full server over a session Manager with a fake or real
//! loopback; the port drives `httpx::Engine` with the same Manager wiring
//! (`enable_transcode`), so the routes, the hook windows and the real ffmpeg
//! output are exercised end to end.
use super::*;
use crate::source::DirSource;
use std::process::Command;
use std::sync::{Arc, Mutex};

fn find_bin(name: &str) -> Option<String> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|p| p.is_file())
        .map(|p| p.to_string_lossy().into_owned())
}

fn corpus() -> Option<String> {
    Some(
        std::env::var_os("VOD_TEST_CORPUS")?
            .to_string_lossy()
            .into_owned(),
    )
}

/// Rig is an engine with transcoding wired, and closes the session manager (and
/// with it any ffmpeg run) before it is dropped.
struct Rig {
    engine: Arc<Engine>,
}
impl Drop for Rig {
    fn drop(&mut self) {
        self.engine.close(Some(std::time::Duration::from_secs(5)));
        if let Some(rt) = &self.engine.transcode {
            rt.close(&crate::context::Context::background());
        }
    }
}
impl Rig {
    fn build(root: &str, ffmpeg: &str) -> Arc<Engine> {
        Self::build_with(root, ffmpeg, false)
    }
    fn build_with(root: &str, ffmpeg: &str, ignore_edit_list: bool) -> Arc<Engine> {
        let mut engine = Engine::new(Arc::new(DirSource::new(root)), 4000).unwrap();
        engine.set_ignore_edit_list(ignore_edit_list);
        engine
            .enable_transcode(&TranscodeOptions {
                ffmpeg: ffmpeg.into(),
                storage: "memory".into(),
                ..Default::default()
            })
            .unwrap();
        Arc::new(engine)
    }
    fn new(root: &str, ffmpeg: &str) -> Rig {
        Rig {
            engine: Self::build(root, ffmpeg),
        }
    }
    /// An engine that ignores MP4 edit lists, as the Go server and the
    /// reference do, for tests that compare with their bytes.
    fn reference(root: &str, ffmpeg: &str) -> Rig {
        Rig {
            engine: Self::build_with(root, ffmpeg, true),
        }
    }
    fn request(&self, path: &str) -> Response {
        self.engine.handle_request(&Request {
            method: "GET".into(),
            path: path.into(),
            ..Default::default()
        })
    }
    fn get(&self, path: &str) -> (u16, Vec<u8>) {
        let response = self.request(path);
        (response.status, response.body)
    }
    fn get_ok(&self, path: &str) -> Vec<u8> {
        let (status, body) = self.get(path);
        assert_eq!(
            status,
            200,
            "GET {path} = {status}: {}",
            String::from_utf8_lossy(&body)
        );
        body
    }
}

fn text(body: &[u8]) -> String {
    String::from_utf8_lossy(body).into_owned()
}

/// audio_uri returns the URI of the master's AUDIO rendition.
fn audio_uri(master: &str) -> String {
    for line in master.lines() {
        if line.starts_with("#EXT-X-MEDIA:TYPE=AUDIO") {
            let rest = &line[line.find("URI=\"").expect("audio URI") + 5..];
            return rest[..rest.find('"').unwrap()].to_string();
        }
    }
    panic!("master has no audio rendition:\n{master}");
}

/// video_uri returns the URI of the master's one video variant.
fn video_uri(master: &str) -> String {
    let mut lines = master.lines();
    while let Some(line) = lines.next() {
        if line.starts_with("#EXT-X-STREAM-INF:") {
            return lines
                .find(|l| !l.trim().is_empty() && !l.starts_with('#'))
                .expect("variant URI")
                .trim()
                .to_string();
        }
    }
    panic!("master has no video variant:\n{master}");
}

/// playlist_uris returns the init URI and the ordered segment URIs.
fn playlist_uris(playlist: &str) -> (String, Vec<String>) {
    let mut init = String::new();
    let mut segs = Vec::new();
    for line in playlist.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("#EXT-X-MAP:URI=\"") {
            init = rest.trim_end_matches('"').to_string();
        } else if !line.is_empty() && !line.starts_with('#') {
            segs.push(line.to_string());
        }
    }
    assert!(
        !init.is_empty() && !segs.is_empty(),
        "playlist lacks init or segments:\n{playlist}"
    );
    (init, segs)
}

/// fetch_audio_rendition follows a -qa master to its rendition playlist and
/// returns the playlist's init and segment URIs.
fn fetch_audio_rendition(engine: &Arc<Engine>, id: &str, token: &str) -> (String, Vec<String>) {
    let request = |path: &str| -> Vec<u8> {
        let response = engine.handle_request(&Request {
            method: "GET".into(),
            path: path.into(),
            ..Default::default()
        });
        assert_eq!(
            response.status,
            200,
            "GET {path} = {}: {}",
            response.status,
            String::from_utf8_lossy(&response.body)
        );
        response.body
    };
    let master = text(&request(&format!(
        "/hlsfmp4/{id}/master-v1-a1-{token}.m3u8"
    )));
    let audio = audio_uri(&master);
    let playlist = text(&request(&format!("/hlsfmp4/{id}/{audio}")));
    playlist_uris(&playlist)
}

#[derive(Default, Clone)]
struct Packet {
    size: i64,
    pts: f64,
    duration: f64,
}

#[derive(Default, Clone)]
struct StreamInfo {
    codec_type: String,
    codec_name: String,
    width: u32,
    height: u32,
}

fn run(bin: &str, args: &[&str]) -> std::process::Output {
    Command::new(bin).args(args).output().unwrap()
}

fn run_ok(bin: &str, args: &[&str]) -> std::process::Output {
    let out = Command::new(bin).args(args).output().unwrap();
    assert!(
        out.status.success(),
        "{} failed: {}",
        bin,
        String::from_utf8_lossy(&out.stderr)
    );
    out
}

fn probe_audio(ffprobe: &str, path: &std::path::Path) -> (String, u32) {
    let out = run_ok(
        ffprobe,
        &[
            "-v",
            "error",
            "-select_streams",
            "a:0",
            "-show_entries",
            "stream=codec_name,channels",
            "-of",
            "csv=p=0",
            &path.to_string_lossy(),
        ],
    );
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let fields: Vec<&str> = text.split(',').collect();
    assert!(fields.len() >= 2, "ffprobe audio output {text:?}");
    (fields[0].to_string(), fields[1].parse().unwrap_or_default())
}

fn probe_streams(ffprobe: &str, path: &std::path::Path) -> Vec<StreamInfo> {
    let out = run_ok(
        ffprobe,
        &[
            "-v",
            "error",
            "-show_entries",
            "stream=codec_type,codec_name,profile,level,width,height",
            "-of",
            "json",
            &path.to_string_lossy(),
        ],
    );
    let parsed: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    parsed["streams"]
        .as_array()
        .map(|streams| {
            streams
                .iter()
                .map(|s| StreamInfo {
                    codec_type: s["codec_type"].as_str().unwrap_or_default().into(),
                    codec_name: s["codec_name"].as_str().unwrap_or_default().into(),
                    width: s["width"].as_u64().unwrap_or(0) as u32,
                    height: s["height"].as_u64().unwrap_or(0) as u32,
                })
                .collect()
        })
        .unwrap_or_default()
}

fn probe_packets(ffprobe: &str, path: &std::path::Path, selector: &str) -> Vec<Packet> {
    let out = run_ok(
        ffprobe,
        &[
            "-v",
            "error",
            "-select_streams",
            selector,
            "-show_entries",
            "packet=size,pts_time,duration_time",
            "-of",
            "json",
            &path.to_string_lossy(),
        ],
    );
    let parsed: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    parsed["packets"]
        .as_array()
        .map(|packets| {
            packets
                .iter()
                .map(|p| Packet {
                    size: p["size"].as_str().unwrap_or("0").parse().unwrap_or(0),
                    pts: p["pts_time"].as_str().unwrap_or("").parse().unwrap_or(0.0),
                    duration: p["duration_time"]
                        .as_str()
                        .unwrap_or("")
                        .parse()
                        .unwrap_or(0.0),
                })
                .collect()
        })
        .unwrap_or_default()
}

fn write_parts(dir: &std::path::Path, name: &str, parts: &[&[u8]]) -> std::path::PathBuf {
    let path = dir.join(name);
    let mut data = Vec::new();
    for part in parts {
        data.extend_from_slice(part);
    }
    std::fs::write(&path, data).unwrap();
    path
}

/// decode_cleanly requires ffmpeg to decode the whole file without any output.
fn decode_cleanly(ffmpeg: &str, path: &std::path::Path) {
    let out = run(
        ffmpeg,
        &[
            "-v",
            "error",
            "-i",
            &path.to_string_lossy(),
            "-f",
            "null",
            "-",
        ],
    );
    assert!(
        out.status.success() && out.stderr.is_empty(),
        "decoding {}: {}\n{}",
        path.display(),
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
}

/// check_audio_continuity probes init+segment for each segment and requires the
/// boundaries to line up within one audio frame. first_index is the index of
/// segs[0] on the grid, so its expected start is first_index*segment seconds.
fn check_audio_continuity(
    ffprobe: &str,
    dir: &std::path::Path,
    init: &[u8],
    segs: &[Vec<u8>],
    first_index: usize,
    segment_seconds: f64,
    frame_seconds: f64,
) {
    let mut prev_end = f64::NAN;
    for (i, seg) in segs.iter().enumerate() {
        let path = write_parts(dir, &format!("c{}.mp4", first_index + i), &[init, seg]);
        let packets = probe_packets(ffprobe, &path, "a:0");
        assert!(
            !packets.is_empty(),
            "segment {} has no audio packets",
            first_index + i
        );
        let start = packets[0].pts;
        let want = (first_index + i) as f64 * segment_seconds;
        assert!(
            (start - want).abs() <= 2.0 * frame_seconds,
            "segment {} starts at {start:.4} s, want {want:.4} within two frames",
            first_index + i
        );
        if !prev_end.is_nan() {
            let gap = start - prev_end;
            assert!(
                gap.abs() <= frame_seconds + 0.001,
                "gap before segment {}: {gap:+.4} s, want within one frame",
                first_index + i
            );
        }
        let last = packets.last().unwrap();
        prev_end = last.pts + last.duration;
    }
}

const AAC_FRAME_SECONDS: f64 = 1024.0 / 48000.0;
const EAC3_FRAME_SECONDS: f64 = 1536.0 / 48000.0;
const SEGMENT_SECONDS: f64 = 4.0;

#[test]
fn audio_master_and_index_match_go() {
    let _slot = crate::test_support::child_slot();
    // A real encoder: one at a time across the whole suite, so the machine is
    // never running several ffmpeg encodes beside everything else.
    let _encoder = crate::test_support::serial_slot("real-encoder");
    let Some(ffmpeg) = find_bin("ffmpeg") else {
        return;
    };
    let Some(root) = corpus() else {
        return;
    };
    // The Go server ignores edit lists; with them honoured avc_ac3's audio ends
    // 5 ms early (see audio_segments_windows_and_cache).
    let rig = Rig::reference(&root, &ffmpeg);

    // Byte-for-byte what the Go server answers for the corpus audio rendition
    // (avc_ac3.mp4 is H.264 + AC-3 5.1: the source audio must disappear).
    let master = text(&rig.get_ok("/hlsfmp4/avc_ac3.mp4/master-v1-a1-qaac2r128.m3u8"));
    assert_eq!(
        master,
        "#EXTM3U\n\
\n\
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"audio0\",NAME=\"default\",LANGUAGE=\"und\",AUTOSELECT=YES,DEFAULT=YES,CHANNELS=\"2\",URI=\"index-a1-qaac2r128.m3u8\"\n\
\n\
#EXT-X-STREAM-INF:PROGRAM-ID=1,BANDWIDTH=2129238,RESOLUTION=640x360,FRAME-RATE=30.000,CODECS=\"avc1.42c01e,mp4a.40.2\",AUDIO=\"audio0\"\n\
index-v1.m3u8\n\n"
    );
    let playlist = text(&rig.get_ok("/hlsfmp4/avc_ac3.mp4/index-a1-qaac2r128.m3u8"));
    assert_eq!(
        playlist,
        "#EXTM3U\n\
#EXT-X-TARGETDURATION:4\n\
#EXT-X-ALLOW-CACHE:YES\n\
#EXT-X-PLAYLIST-TYPE:VOD\n\
#EXT-X-VERSION:6\n\
#EXT-X-MEDIA-SEQUENCE:1\n\
#EXT-X-MAP:URI=\"init-a1-qaac2r128.mp4\"\n\
#EXTINF:4.000,\n\
seg-1-a1-qaac2r128.m4s\n\
#EXTINF:4.000,\n\
seg-2-a1-qaac2r128.m4s\n\
#EXTINF:4.000,\n\
seg-3-a1-qaac2r128.m4s\n\
#EXT-X-ENDLIST\n"
    );

    // The E-AC-3 output codec advertises ec-3 and its own audio group (audio2:
    // the group id is the codec's offset from AAC).
    let eac3 = text(&rig.get_ok("/hlsfmp4/avc_ac3.mp4/master-v1-a1-qaec6r640.m3u8"));
    assert_eq!(
        eac3,
        "#EXTM3U\n\
\n\
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"audio2\",NAME=\"default\",LANGUAGE=\"und\",AUTOSELECT=YES,DEFAULT=YES,CHANNELS=\"6\",URI=\"index-a1-qaec6r640.m3u8\"\n\
\n\
#EXT-X-STREAM-INF:PROGRAM-ID=1,BANDWIDTH=2641238,RESOLUTION=640x360,FRAME-RATE=30.000,CODECS=\"avc1.42c01e,ec-3\",AUDIO=\"audio2\"\n\
index-v1.m3u8\n\n"
    );

    // The remux tracks of the same request stay: video and the selected text
    // subtitle rendition, both without a token (only the audio is converted).
    let mkv = text(&rig.get_ok("/hlsfmp4/avc_aac_subs.mkv/master-v1-a1-t1-qaac2r128.m3u8"));
    assert_eq!(
        mkv,
        "#EXTM3U\n\
\n\
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"audio0\",NAME=\"und\",LANGUAGE=\"und\",AUTOSELECT=NO,DEFAULT=NO,CHANNELS=\"2\",URI=\"index-a1-qaac2r128.m3u8\"\n\
\n\
\n\
#EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID=\"subs\",NAME=\"English\",LANGUAGE=\"eng\",AUTOSELECT=YES,DEFAULT=YES,URI=\"index-t1.m3u8\"\n\
\n\
#EXT-X-STREAM-INF:PROGRAM-ID=1,BANDWIDTH=2125742,RESOLUTION=640x360,FRAME-RATE=30.303,CODECS=\"avc1.42c01e,mp4a.40.2\",AUDIO=\"audio0\",SUBTITLES=\"subs\"\n\
index-v1.m3u8\n\n"
    );
    assert_eq!(audio_uri(&mkv), "index-a1-qaac2r128.m3u8");
    assert_eq!(video_uri(&mkv), "index-v1.m3u8");

    // The -a token picks which source audio track the rendition converts; the
    // remuxed master still carries no source audio at all.
    let second = text(&rig.get_ok("/hlsfmp4/avc_aac_2audio.mp4/master-v1-a2-qaac2r128.m3u8"));
    assert_eq!(
        second,
        "#EXTM3U\n\
\n\
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"audio0\",NAME=\"default\",LANGUAGE=\"deu\",AUTOSELECT=YES,DEFAULT=YES,CHANNELS=\"2\",URI=\"index-a2-qaac2r128.m3u8\"\n\
\n\
#EXT-X-STREAM-INF:PROGRAM-ID=1,BANDWIDTH=2129238,RESOLUTION=640x360,FRAME-RATE=30.000,CODECS=\"avc1.42c01e,mp4a.40.2\",AUDIO=\"audio0\"\n\
index-v1.m3u8\n\n"
    );
    assert!(
        text(&rig.get_ok("/hlsfmp4/avc_aac_2audio.mp4/index-a2-qaac2r128.m3u8"))
            .contains("seg-1-a2-qaac2r128.m4s\n")
    );

    assert_eq!(
        rig.get("/hlsfmp4/avc_ac3.mp4/master-v1-a2-qaac2r128.m3u8"),
        (404, b"the selected audio stream does not exist\n".to_vec())
    );
    // A -qa URL is fMP4 only; the router refuses the MPEG-TS location first.
    let (status, body) = rig.get("/hls/avc_ac3.mp4/master-v1-a1-qaac2r128.m3u8");
    assert_eq!(status, 404);
    assert!(text(&body).contains("audio transcoding is not supported"));
}

#[test]
fn audio_segments_windows_and_cache() {
    let _slot = crate::test_support::child_slot();
    // A real encoder: one at a time across the whole suite, so the machine is
    // never running several ffmpeg encodes beside everything else.
    let _encoder = crate::test_support::serial_slot("real-encoder");
    let Some(ffmpeg) = find_bin("ffmpeg") else {
        return;
    };
    let Some(ffprobe) = find_bin("ffprobe") else {
        return;
    };
    let Some(root) = corpus() else {
        return;
    };
    let events: Arc<Mutex<Vec<RequestEvent>>> = Arc::default();
    let sink = events.clone();
    let mut engine = Engine::new(Arc::new(DirSource::new(root)), 4000).unwrap();
    engine.set_on_request(Arc::new(move |event: &RequestEvent| {
        sink.lock().unwrap().push(event.clone());
    }));
    engine
        .enable_transcode(&TranscodeOptions {
            ffmpeg: ffmpeg.clone(),
            storage: "memory".into(),
            ..Default::default()
        })
        .unwrap();
    let rig = Rig {
        engine: Arc::new(engine),
    };

    let (init_uri, segs) = fetch_audio_rendition(&rig.engine, "avc_ac3.mp4", "qaac2r128");
    assert_eq!(segs.len(), 3);
    let init = rig.get_ok(&format!("/hlsfmp4/avc_ac3.mp4/{init_uri}"));
    let mut all = Vec::new();
    for seg in &segs {
        all.push(rig.get_ok(&format!("/hlsfmp4/avc_ac3.mp4/{seg}")));
    }

    // The hooks report the encoder grid, segment by segment.
    {
        let events = events.lock().unwrap();
        let segments: Vec<_> = events.iter().filter(|e| e.kind == "segment").collect();
        assert_eq!(segments.len(), 3, "segment events: {segments:?}");
        for (i, event) in segments.iter().enumerate() {
            assert_eq!(event.status, 200);
            assert_eq!(event.segment, i as i64 + 1);
            // Edit lists are honoured: avc_ac3's audio loses its first frame
            // (it presents before the first video frame) and the set moves 5.33 ms
            // earlier, so the track, and the last window, end at 11994.67 ms
            // (the source audio really ends 5 ms before its video). The Go
            // server, which ignores edit lists, said 12000.
            let end = if i == 2 {
                11_995
            } else {
                (i as u64 + 1) * 4000
            };
            assert_eq!(
                (event.start_ms, event.end_ms),
                ((i as u64) * 4000, end),
                "segment {i} window"
            );
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let whole = write_parts(
        dir.path(),
        "audio.mp4",
        &[&init[..]]
            .into_iter()
            .chain(all.iter().map(Vec::as_slice))
            .collect::<Vec<_>>(),
    );
    assert_eq!(probe_audio(&ffprobe, &whole), ("aac".to_string(), 2));
    decode_cleanly(&ffmpeg, &whole);
    check_audio_continuity(
        &ffprobe,
        dir.path(),
        &init,
        &all,
        0,
        SEGMENT_SECONDS,
        AAC_FRAME_SECONDS,
    );

    // A served segment carries CORS, no validator, and the bytes of the same
    // segment are cached: the second read is byte-identical.
    let response = rig.request(&format!("/hlsfmp4/avc_ac3.mp4/{}", segs[0]));
    assert_eq!(response.status, 200);
    assert_eq!(
        response
            .headers
            .get("access-control-allow-origin")
            .map(String::as_str),
        Some("*")
    );
    assert!(!response.headers.contains_key("etag"));
    assert!(!response.headers.contains_key("last-modified"));
    assert_eq!(response.body, all[0]);

    // Range and HEAD are served from the same cached segment.
    let ranged = rig.engine.handle_request(&Request {
        method: "GET".into(),
        path: format!("/hlsfmp4/avc_ac3.mp4/{}", segs[0]),
        headers: [("range".to_string(), "bytes=0-6".to_string())]
            .into_iter()
            .collect(),
        ..Default::default()
    });
    assert_eq!(ranged.status, 206);
    assert_eq!(ranged.body, all[0][..7]);
    let head = rig.engine.handle_request(&Request {
        method: "HEAD".into(),
        path: format!("/hlsfmp4/avc_ac3.mp4/{}", segs[0]),
        ..Default::default()
    });
    assert_eq!(head.status, 200);
    assert!(head.body.is_empty());

    // The init is a playable fMP4 header for the output codec.
    let init_path = write_parts(dir.path(), "init.mp4", &[&init]);
    assert_eq!(probe_audio(&ffprobe, &init_path), ("aac".to_string(), 2));

    // An init request reports no media window (Go has no response window for
    // an init), and a segment past the end is a 404 that reports none either.
    {
        let events = events.lock().unwrap();
        assert!(events
            .iter()
            .filter(|e| e.kind == "init")
            .all(|e| (e.start_ms, e.end_ms) == (0, 0)));
    }
    assert_eq!(
        rig.get("/hlsfmp4/avc_ac3.mp4/seg-9-a1-qaac2r128.m4s"),
        (
            404,
            b"transcode: segment is past the end of the output\n".to_vec()
        )
    );
    {
        let events = events.lock().unwrap();
        let last = events.last().unwrap();
        assert_eq!(last.status, 404);
        assert_eq!((last.start_ms, last.end_ms), (0, 0));
    }
}

#[test]
fn audio_seek_restart_reuses_the_init() {
    let _slot = crate::test_support::child_slot();
    // A real encoder: one at a time across the whole suite, so the machine is
    // never running several ffmpeg encodes beside everything else.
    let _encoder = crate::test_support::serial_slot("real-encoder");
    let Some(ffmpeg) = find_bin("ffmpeg") else {
        return;
    };
    let Some(ffprobe) = find_bin("ffprobe") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let Some(full) = make_eac3_source(&ffmpeg, dir.path(), "full.mp4") else {
        return;
    };
    // A copy is a different stream (the key carries the file id), so asking
    // for segment 3 of it first makes a run that starts at segment 3.
    let data = std::fs::read(&full).unwrap();
    std::fs::write(dir.path().join("seek.mp4"), &data).unwrap();
    let rig = Rig::new(dir.path().to_str().unwrap(), &ffmpeg);
    let work = tempfile::tempdir().unwrap();
    const TOKEN: &str = "qaac6r384";

    let (full_init_uri, full_segs) = fetch_audio_rendition(&rig.engine, "full.mp4", TOKEN);
    let (seek_init_uri, seek_segs) = fetch_audio_rendition(&rig.engine, "seek.mp4", TOKEN);

    // Seek first: segment 3 then 4, with no run from zero.
    let seg3 = rig.get_ok(&format!("/hlsfmp4/seek.mp4/{}", seek_segs[2]));
    let seg4 = rig.get_ok(&format!("/hlsfmp4/seek.mp4/{}", seek_segs[3]));
    let seek_init = rig.get_ok(&format!("/hlsfmp4/seek.mp4/{seek_init_uri}"));
    let full_init = rig.get_ok(&format!("/hlsfmp4/full.mp4/{full_init_uri}"));
    assert_eq!(
        seek_init, full_init,
        "init of the run restarted at segment 3 differs from the run from 0"
    );
    check_audio_continuity(
        &ffprobe,
        work.path(),
        &seek_init,
        &[seg3.clone(), seg4],
        2,
        SEGMENT_SECONDS,
        AAC_FRAME_SECONDS,
    );

    // The seam between the full run's segment 2 and the restart's segment 3.
    let seg2 = rig.get_ok(&format!("/hlsfmp4/full.mp4/{}", full_segs[1]));
    let pk1 = probe_packets(
        &ffprobe,
        &write_parts(work.path(), "s1.mp4", &[&full_init, &seg2]),
        "a:0",
    );
    let pk2 = probe_packets(
        &ffprobe,
        &write_parts(work.path(), "s2.mp4", &[&seek_init, &seg3]),
        "a:0",
    );
    let end1 = pk1.last().unwrap().pts + pk1.last().unwrap().duration;
    let gap = pk2[0].pts - end1;
    assert!(
        gap.abs() <= AAC_FRAME_SECONDS + 0.001,
        "seam between run-from-0 segment 2 and restart segment 3: {gap:+.4} s"
    );
}

#[test]
fn audio_eac3_rendition() {
    let _slot = crate::test_support::child_slot();
    // A real encoder: one at a time across the whole suite, so the machine is
    // never running several ffmpeg encodes beside everything else.
    let _encoder = crate::test_support::serial_slot("real-encoder");
    let Some(ffmpeg) = find_bin("ffmpeg") else {
        return;
    };
    let Some(ffprobe) = find_bin("ffprobe") else {
        return;
    };
    let Some(root) = corpus() else {
        return;
    };
    let rig = Rig::new(&root, &ffmpeg);

    let master = text(&rig.get_ok("/hlsfmp4/avc_ac3.mp4/master-v1-a1-qaec6r640.m3u8"));
    assert!(master.contains("ec-3"));
    assert!(master.contains("avc1"));
    assert!(!master.contains("mp4a.40.2"), "{master}");
    assert!(!master.contains("ac-3"), "{master}");
    let audio = audio_uri(&master);
    let playlist = text(&rig.get_ok(&format!("/hlsfmp4/avc_ac3.mp4/{audio}")));
    let (init_uri, segs) = playlist_uris(&playlist);
    assert_eq!(segs.len(), 3);
    let init = rig.get_ok(&format!("/hlsfmp4/avc_ac3.mp4/{init_uri}"));
    let mut all = Vec::new();
    for seg in &segs {
        all.push(rig.get_ok(&format!("/hlsfmp4/avc_ac3.mp4/{seg}")));
    }
    let dir = tempfile::tempdir().unwrap();
    let whole = write_parts(
        dir.path(),
        "audio.mp4",
        &[&init[..]]
            .into_iter()
            .chain(all.iter().map(Vec::as_slice))
            .collect::<Vec<_>>(),
    );
    assert_eq!(probe_audio(&ffprobe, &whole), ("eac3".to_string(), 6));
    decode_cleanly(&ffmpeg, &whole);
    check_audio_continuity(
        &ffprobe,
        dir.path(),
        &init,
        &all,
        0,
        SEGMENT_SECONDS,
        EAC3_FRAME_SECONDS,
    );
}

#[test]
fn audio_transcode_errors() {
    let _slot = crate::test_support::child_slot();
    // A real encoder: one at a time across the whole suite, so the machine is
    // never running several ffmpeg encodes beside everything else.
    let _encoder = crate::test_support::serial_slot("real-encoder");
    let Some(ffmpeg) = find_bin("ffmpeg") else {
        return;
    };
    let Some(root) = corpus() else {
        return;
    };
    let rig = Rig::new(&root, &ffmpeg);

    // An audio track the request names but the asset does not have.
    assert_eq!(
        rig.get("/hlsfmp4/avc_ac3.mp4/master-v1-a1-qaac2r128.m3u8")
            .0,
        200
    );
    assert_eq!(
        rig.get("/hlsfmp4/avc_ac3.mp4/seg-1-a2-qaac2r128.m4s"),
        (404, b"the selected audio stream does not exist\n".to_vec())
    );

    // Files without the needed side: a video-only source has no audio to
    // convert, and an audio-only one has no remux video for the master.
    let dir = tempfile::tempdir().unwrap();
    run_ok(
        &ffmpeg,
        &[
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=160x120:rate=10",
            "-t",
            "1",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            dir.path().join("video_only.mp4").to_str().unwrap(),
        ],
    );
    run_ok(
        &ffmpeg,
        &[
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=48000",
            "-t",
            "1",
            "-c:a",
            "aac",
            dir.path().join("audio_only.m4a").to_str().unwrap(),
        ],
    );
    let sides = Rig::new(dir.path().to_str().unwrap(), &ffmpeg);
    assert_eq!(
        sides.get("/hlsfmp4/video_only.mp4/master-v1-a1-qaac2r128.m3u8"),
        (404, b"the selected audio stream does not exist\n".to_vec())
    );
    assert_eq!(
        sides.get("/hlsfmp4/audio_only.m4a/master-qaac2r128.m3u8"),
        (400, b"no matching streams were found\n".to_vec())
    );
    // The audio rendition of an audio-only asset is a normal stream: the
    // master cannot be built (no video to put next to it), the playlist can.
    let playlist = text(&sides.get_ok("/hlsfmp4/audio_only.m4a/index-qaac2r128.m3u8"));
    let (_, segs) = playlist_uris(&playlist);
    assert_eq!(segs, ["seg-1-a1-qaac2r128.m4s"]);

    // Without a transcode manager a -qa route answers Go's single gate, the
    // same 404 a -q route gets.
    let plain = Arc::new(Engine::new(Arc::new(DirSource::new(root)), 4000).unwrap());
    let response = plain.handle_request(&Request {
        method: "GET".into(),
        path: "/hlsfmp4/avc_ac3.mp4/master-v1-a1-qaac2r128.m3u8".into(),
        ..Default::default()
    });
    assert_eq!(response.status, 404);
    assert_eq!(
        text(&response.body),
        "transcoding is not enabled\n".to_string()
    );
}

/// audioSource is one source audio codec of the conversion matrix.
struct AudioSource {
    name: &'static str,
    encoder: &'static str,
    args: &'static [&'static str],
    channels: u32,
    want: &'static str,
    ext: &'static str,
}

/// The codec matrix of the Go test: every source audio codec an audio
/// rendition accepts, encoded by ffmpeg into an H.264 MKV (plus one ALAC MP4).
const AUDIO_SOURCES: &[AudioSource] = &[
    AudioSource {
        name: "ac3",
        encoder: "ac3",
        args: &["-b:a", "384k"],
        channels: 6,
        want: "ac3",
        ext: "",
    },
    AudioSource {
        name: "eac3",
        encoder: "eac3",
        args: &["-b:a", "448k"],
        channels: 6,
        want: "eac3",
        ext: "",
    },
    AudioSource {
        name: "dts",
        encoder: "dca",
        args: &["-strict", "-2", "-b:a", "768k"],
        channels: 6,
        want: "dts",
        ext: "",
    },
    AudioSource {
        name: "truehd",
        encoder: "truehd",
        args: &["-strict", "-2"],
        channels: 6,
        want: "truehd",
        ext: "",
    },
    AudioSource {
        name: "flac",
        encoder: "flac",
        args: &[],
        channels: 2,
        want: "flac",
        ext: "",
    },
    AudioSource {
        name: "opus",
        encoder: "libopus",
        args: &["-b:a", "128k"],
        channels: 2,
        want: "opus",
        ext: "",
    },
    AudioSource {
        name: "vorbis",
        encoder: "vorbis",
        args: &["-strict", "-2", "-b:a", "128k"],
        channels: 2,
        want: "vorbis",
        ext: "",
    },
    AudioSource {
        name: "mp3",
        encoder: "libmp3lame",
        args: &["-b:a", "192k"],
        channels: 2,
        want: "mp3",
        ext: "",
    },
    AudioSource {
        name: "pcm_s16le",
        encoder: "pcm_s16le",
        args: &[],
        channels: 2,
        want: "pcm_s16le",
        ext: "",
    },
    AudioSource {
        name: "pcm_s24le",
        encoder: "pcm_s24le",
        args: &[],
        channels: 2,
        want: "pcm_s24le",
        ext: "",
    },
    AudioSource {
        name: "alac",
        encoder: "alac",
        args: &[],
        channels: 2,
        want: "alac",
        ext: "",
    },
    AudioSource {
        name: "mp2",
        encoder: "mp2",
        args: &["-b:a", "192k"],
        channels: 2,
        want: "mp2",
        ext: "",
    },
    AudioSource {
        name: "alac_mp4",
        encoder: "alac",
        args: &[],
        channels: 2,
        want: "alac",
        ext: ".mp4",
    },
];

fn has_encoder(ffmpeg: &str, name: &str) -> bool {
    let out = run(ffmpeg, &["-hide_banner", "-encoders"]);
    String::from_utf8_lossy(&out.stdout).contains(&format!(" {name} "))
}

/// make_audio_source writes an H.264 + audio file and returns its file name.
/// The caller skips the row when this ffmpeg lacks an encoder.
fn make_audio_source(ffmpeg: &str, dir: &std::path::Path, source: &AudioSource) -> Option<String> {
    if !has_encoder(ffmpeg, "libx264") || !has_encoder(ffmpeg, source.encoder) {
        return None;
    }
    let ext = if source.ext.is_empty() {
        ".mkv"
    } else {
        source.ext
    };
    let name = format!("avc_{}{ext}", source.name);
    let channels = source.channels.to_string();
    let mut args = vec![
        "-hide_banner",
        "-loglevel",
        "error",
        "-y",
        "-f",
        "lavfi",
        "-i",
        "testsrc2=size=320x180:rate=25",
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=440:sample_rate=48000",
        "-t",
        "10",
        "-map",
        "0:v",
        "-map",
        "1:a",
        "-c:v",
        "libx264",
        "-preset",
        "ultrafast",
        "-pix_fmt",
        "yuv420p",
        "-g",
        "25",
        "-keyint_min",
        "25",
        "-sc_threshold",
        "0",
        "-c:a",
        source.encoder,
        "-ac",
        &channels,
    ];
    args.extend_from_slice(source.args);
    let path = dir.join(&name);
    let path_string = path.to_string_lossy().into_owned();
    args.push(&path_string);
    let mut out = run(ffmpeg, &args);
    if !out.status.success() {
        // ffmpeg's experimental dts encoder sometimes dies with a bus error;
        // the same command works on a second try.
        out = run(ffmpeg, &args);
    }
    assert!(
        out.status.success(),
        "make {} source: {}\n{}",
        source.name,
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    Some(name)
}

#[test]
fn audio_source_codecs_convert_to_aac() {
    let _slot = crate::test_support::child_slot();
    // A real encoder: one at a time across the whole suite, so the machine is
    // never running several ffmpeg encodes beside everything else.
    let _encoder = crate::test_support::serial_slot("real-encoder");
    let Some(ffmpeg) = find_bin("ffmpeg") else {
        return;
    };
    let Some(ffprobe) = find_bin("ffprobe") else {
        return;
    };
    for source in AUDIO_SOURCES {
        let dir = tempfile::tempdir().unwrap();
        let Some(name) = make_audio_source(&ffmpeg, dir.path(), source) else {
            continue;
        };
        let src_path = dir.path().join(&name);
        assert_eq!(
            probe_audio(&ffprobe, &src_path),
            (source.want.to_string(), source.channels),
            "{} source",
            source.name
        );
        let rig = Rig::new(dir.path().to_str().unwrap(), &ffmpeg);
        let work = tempfile::tempdir().unwrap();
        let kbps = if source.channels == 6 { 384 } else { 128 };
        let token = format!("qaac{}r{}", source.channels, kbps);

        let master = text(&rig.get_ok(&format!("/hlsfmp4/{name}/master-v1-a1-{token}.m3u8")));
        for want in ["#EXT-X-MEDIA:TYPE=AUDIO", "mp4a.40.2", "avc1"] {
            assert!(
                master.contains(want),
                "{} master missing {want}:\n{master}",
                source.name
            );
        }
        for bad in ["ec-3", "ac-3", "dtsc", "mlpa", "fLaC", "opus", "mp4a.6"] {
            assert!(
                !master.contains(bad),
                "{} master still advertises {bad}:\n{master}",
                source.name
            );
        }
        let audio = audio_uri(&master);
        let video = video_uri(&master);
        let playlist = text(&rig.get_ok(&format!("/hlsfmp4/{name}/{audio}")));
        let (init_uri, segs) = playlist_uris(&playlist);
        assert_eq!(
            segs.len(),
            3,
            "{} rendition has {} segments, want 3 (4+4+2 s)",
            source.name,
            segs.len()
        );
        let init = rig.get_ok(&format!("/hlsfmp4/{name}/{init_uri}"));
        let mut all = Vec::new();
        for seg in &segs {
            all.push(rig.get_ok(&format!("/hlsfmp4/{name}/{seg}")));
        }
        let whole = write_parts(
            work.path(),
            "audio.mp4",
            &[&init[..]]
                .into_iter()
                .chain(all.iter().map(Vec::as_slice))
                .collect::<Vec<_>>(),
        );
        assert_eq!(
            probe_audio(&ffprobe, &whole),
            ("aac".to_string(), source.channels),
            "{} served audio",
            source.name
        );
        decode_cleanly(&ffmpeg, &whole);
        check_audio_continuity(
            &ffprobe,
            work.path(),
            &init,
            &all,
            0,
            SEGMENT_SECONDS,
            AAC_FRAME_SECONDS,
        );

        // The video of the variant is the remux: its first segment's packets
        // are the source's own, so it was not re-encoded.
        let vplaylist = text(&rig.get_ok(&format!("/hlsfmp4/{name}/{video}")));
        let (vinit_uri, vsegs) = playlist_uris(&vplaylist);
        let vfile = write_parts(
            work.path(),
            "video.mp4",
            &[
                &rig.get_ok(&format!("/hlsfmp4/{name}/{vinit_uri}"))[..],
                &rig.get_ok(&format!("/hlsfmp4/{name}/{}", vsegs[0]))[..],
            ],
        );
        let streams = probe_streams(&ffprobe, &vfile);
        assert!(
            streams.len() == 1
                && streams[0].codec_type == "video"
                && streams[0].codec_name == "h264",
            "{} video variant streams = {:?}",
            source.name,
            streams
                .iter()
                .map(|s| (&s.codec_type, &s.codec_name))
                .collect::<Vec<_>>()
        );
        let got = probe_packets(&ffprobe, &vfile, "v:0");
        let src_packets = probe_packets(&ffprobe, &src_path, "v:0");
        assert!(
            !got.is_empty() && got.len() <= src_packets.len(),
            "{} video segment has {} packets, source {}",
            source.name,
            got.len(),
            src_packets.len()
        );
        for (i, packet) in got.iter().enumerate() {
            assert_eq!(
                packet.size, src_packets[i].size,
                "{} video packet {i}: {} bytes, source {}: the video was re-encoded",
                source.name, packet.size, src_packets[i].size
            );
        }
    }
}

/// make_eac3_source writes an HEVC + E-AC-3 5.1 MP4 (hvc1) into dir and
/// returns its path, skipping when this ffmpeg lacks an encoder.
fn make_eac3_source(ffmpeg: &str, dir: &std::path::Path, name: &str) -> Option<std::path::PathBuf> {
    if !has_encoder(ffmpeg, "libx265") || !has_encoder(ffmpeg, "eac3") {
        return None;
    }
    let path = dir.join(name);
    run_ok(
        ffmpeg,
        &[
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x180:rate=25",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=48000",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=880:sample_rate=48000",
            "-filter_complex",
            "[1:a][2:a]amerge=inputs=2,pan=5.1|FL=c0|FR=c1|FC=c0|LFE=c1|BL=c0|BR=c1[a]",
            "-t",
            "14",
            "-map",
            "0:v",
            "-map",
            "[a]",
            "-c:v",
            "libx265",
            "-preset",
            "ultrafast",
            "-tag:v",
            "hvc1",
            "-pix_fmt",
            "yuv420p",
            "-x265-params",
            "log-level=none:keyint=25:min-keyint=25:scenecut=0",
            "-c:a",
            "eac3",
            "-b:a",
            "448k",
            "-ac",
            "6",
            path.to_str().unwrap(),
        ],
    );
    Some(path)
}

/// 14 s at a 4 s grid is four audio segments: 4, 4, 4, 2.
#[test]
fn audio_transcode_eac3_source() {
    let _slot = crate::test_support::child_slot();
    // A real encoder: one at a time across the whole suite, so the machine is
    // never running several ffmpeg encodes beside everything else.
    let _encoder = crate::test_support::serial_slot("real-encoder");
    let Some(ffmpeg) = find_bin("ffmpeg") else {
        return;
    };
    let Some(ffprobe) = find_bin("ffprobe") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let Some(src_path) = make_eac3_source(&ffmpeg, dir.path(), "hevc_eac3.mp4") else {
        return;
    };
    assert_eq!(probe_audio(&ffprobe, &src_path), ("eac3".to_string(), 6));
    let rig = Rig::new(dir.path().to_str().unwrap(), &ffmpeg);
    let work = tempfile::tempdir().unwrap();

    for (token, channels) in [("qaac6r384", 6u32), ("qaac2r128", 2u32), ("qaac1r64", 1u32)] {
        let master =
            text(&rig.get_ok(&format!("/hlsfmp4/hevc_eac3.mp4/master-v1-a1-{token}.m3u8")));
        for want in ["#EXT-X-MEDIA:TYPE=AUDIO", "mp4a.40.2", "hvc1"] {
            assert!(
                master.contains(want),
                "{token} master missing {want}:\n{master}"
            );
        }
        for bad in ["ec-3", "eac3", "ac-3"] {
            assert!(
                !master.contains(bad),
                "{token} master still advertises {bad}:\n{master}"
            );
        }
        let audio = audio_uri(&master);
        let video = video_uri(&master);
        let playlist = text(&rig.get_ok(&format!("/hlsfmp4/hevc_eac3.mp4/{audio}")));
        let (init_uri, segs) = playlist_uris(&playlist);
        assert_eq!(segs.len(), 4, "{token} rendition segments");
        let init = rig.get_ok(&format!("/hlsfmp4/hevc_eac3.mp4/{init_uri}"));
        let mut all = Vec::new();
        for seg in &segs {
            all.push(rig.get_ok(&format!("/hlsfmp4/hevc_eac3.mp4/{seg}")));
        }
        let whole = write_parts(
            work.path(),
            &format!("audio-{token}.mp4"),
            &[&init[..]]
                .into_iter()
                .chain(all.iter().map(Vec::as_slice))
                .collect::<Vec<_>>(),
        );
        assert_eq!(
            probe_audio(&ffprobe, &whole),
            ("aac".to_string(), channels),
            "{token} served audio"
        );
        decode_cleanly(&ffmpeg, &whole);
        check_audio_continuity(
            &ffprobe,
            work.path(),
            &init,
            &all,
            0,
            SEGMENT_SECONDS,
            AAC_FRAME_SECONDS,
        );

        // The video is the remux: same packed sizes as the source.
        let vplaylist = text(&rig.get_ok(&format!("/hlsfmp4/hevc_eac3.mp4/{video}")));
        let (vinit_uri, vsegs) = playlist_uris(&vplaylist);
        let vfile = write_parts(
            work.path(),
            &format!("video-{token}.mp4"),
            &[
                &rig.get_ok(&format!("/hlsfmp4/hevc_eac3.mp4/{vinit_uri}"))[..],
                &rig.get_ok(&format!("/hlsfmp4/hevc_eac3.mp4/{}", vsegs[0]))[..],
            ],
        );
        let streams = probe_streams(&ffprobe, &vfile);
        assert!(
            streams.len() == 1
                && streams[0].codec_name == "hevc"
                && streams[0].width == 320
                && streams[0].height == 180,
            "{token} video variant streams = {:?}",
            streams
                .iter()
                .map(|s| (&s.codec_type, &s.codec_name, s.width, s.height))
                .collect::<Vec<_>>()
        );
        let got = probe_packets(&ffprobe, &vfile, "v:0");
        let src_packets = probe_packets(&ffprobe, &src_path, "v:0");
        assert!(!got.is_empty() && got.len() <= src_packets.len());
        for (i, packet) in got.iter().enumerate() {
            assert_eq!(
                packet.size, src_packets[i].size,
                "{token} video packet {i}: the video was re-encoded"
            );
        }
    }
}

#[test]
fn audio_transcode_to_eac3() {
    let _slot = crate::test_support::child_slot();
    // A real encoder: one at a time across the whole suite, so the machine is
    // never running several ffmpeg encodes beside everything else.
    let _encoder = crate::test_support::serial_slot("real-encoder");
    let Some(ffmpeg) = find_bin("ffmpeg") else {
        return;
    };
    let Some(ffprobe) = find_bin("ffprobe") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let source = AudioSource {
        name: "dts",
        encoder: "dca",
        args: &["-strict", "-2", "-b:a", "768k"],
        channels: 6,
        want: "dts",
        ext: "",
    };
    let Some(name) = make_audio_source(&ffmpeg, dir.path(), &source) else {
        return;
    };
    let rig = Rig::new(dir.path().to_str().unwrap(), &ffmpeg);
    let work = tempfile::tempdir().unwrap();

    let master = text(&rig.get_ok(&format!("/hlsfmp4/{name}/master-v1-a1-qaec6r640.m3u8")));
    for want in ["#EXT-X-MEDIA:TYPE=AUDIO", "ec-3", "avc1"] {
        assert!(master.contains(want), "master missing {want}:\n{master}");
    }
    for bad in ["dtsc", "mp4a.40.2"] {
        assert!(!master.contains(bad), "master advertises {bad}:\n{master}");
    }
    let audio = audio_uri(&master);
    let playlist = text(&rig.get_ok(&format!("/hlsfmp4/{name}/{audio}")));
    let (init_uri, segs) = playlist_uris(&playlist);
    assert_eq!(segs.len(), 3);
    let init = rig.get_ok(&format!("/hlsfmp4/{name}/{init_uri}"));
    let mut all = Vec::new();
    for seg in &segs {
        all.push(rig.get_ok(&format!("/hlsfmp4/{name}/{seg}")));
    }
    let whole = write_parts(
        work.path(),
        "audio.mp4",
        &[&init[..]]
            .into_iter()
            .chain(all.iter().map(Vec::as_slice))
            .collect::<Vec<_>>(),
    );
    assert_eq!(probe_audio(&ffprobe, &whole), ("eac3".to_string(), 6));
    decode_cleanly(&ffmpeg, &whole);

    let mut prev_end = f64::NAN;
    for (i, seg) in all.iter().enumerate() {
        let packets = probe_packets(
            &ffprobe,
            &write_parts(work.path(), &format!("e{i}.mp4"), &[&init, seg]),
            "a:0",
        );
        assert!(!packets.is_empty(), "segment {i} has no audio packets");
        let want = i as f64 * SEGMENT_SECONDS;
        assert!(
            (packets[0].pts - want).abs() <= 2.0 * EAC3_FRAME_SECONDS,
            "segment {i} starts at {:.4} s, want {want:.4} within two E-AC-3 frames",
            packets[0].pts
        );
        if !prev_end.is_nan() {
            let gap = packets[0].pts - prev_end;
            assert!(
                gap.abs() <= EAC3_FRAME_SECONDS + 0.001,
                "gap before segment {i}: {gap:+.4} s, want within one E-AC-3 frame"
            );
        }
        let last = packets.last().unwrap();
        prev_end = last.pts + last.duration;
    }
}
