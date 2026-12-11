//! Segment requests rescale only their window of the frame tables (V-L3):
//! the result equals `serve_tracks` then `slice_frames`, and a request on a
//! 24-hour file copies no table.
use super::*;
use crate::{alloc_count::allocated_by, media};

/// A track of `count` frames: `duration` ticks each, with a deterministic
/// jitter of up to `jitter` ticks, a key frame every `gop`, and B-frame
/// style presentation delays.
fn track(
    codec: media::CodecId,
    timescale: u32,
    count: usize,
    duration: u32,
    jitter: u32,
    gop: usize,
    first: u64,
) -> media::Track {
    let mut t = media::Track::default();
    let video = codec == media::CodecId::AVC;
    t.media_info.codec_id = codec;
    t.media_info.media_type = if video {
        media::MediaType::Video
    } else {
        media::MediaType::Audio
    };
    t.media_info.timescale = timescale;
    if video {
        t.media_info.video = Some(Box::default());
        t.media_info.min_frame_duration = duration;
    }
    let mut seed = 0x9e37_79b9_7f4a_7c15u64 ^ count as u64;
    let mut offset = 4096;
    t.frames = (0..count)
        .map(|i| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let size = 100 + (seed % 900) as u32;
            let frame = media::Frame {
                offset,
                size,
                key_frame: u32::from(i % gop == 0),
                duration: duration
                    + if jitter == 0 {
                        0
                    } else {
                        (seed >> 20) as u32 % jitter
                    },
                pts_delay: if video {
                    [2, 0, 1][i % 3] * duration
                } else {
                    0
                },
            };
            offset += size as u64;
            frame
        })
        .collect();
    t.first_frame_time_offset = first;
    t.total_frames_duration = t.frames.iter().map(|f| f.duration as u64).sum();
    t.frame_count = count as u32;
    t.media_info.duration = t.total_frames_duration;
    t.media_info.full_duration = t.total_frames_duration;
    t
}

fn asset(tracks: Vec<media::Track>) -> Asset {
    Asset {
        id: "long.mp4".into(),
        version: String::new(),
        file_size: 1,
        mod_time: crate::gotime::Time::zero(),
        data: Vec::new(),
        frame_window: Vec::new(),
        has_stss: true,
        format: media::FormatId::MP4,
        doc_type: Vec::new(),
        duration_millis: 0,
        tracks,
        subtitle: None,
        subtitle_docs: Default::default(),
        index_presence: Default::default(),
        mkv_lazy: None,
        frame_marks: Default::default(),
    }
}

#[test]
fn segment_tracks_equal_served_and_sliced_tracks() {
    let mut second = track(media::CodecId::AAC, 44100, 3000, 1024, 3, 1, 512);
    second.index = 1;
    let asset = asset(vec![
        track(media::CodecId::AVC, 24000, 5000, 1001, 7, 48, 2002),
        track(media::CodecId::AAC, 48000, 7000, 1024, 0, 1, 0),
        second,
    ]);
    let offer = asset.subtitle_offer();
    for path in [
        "/hls/long.mp4/seg-3-v1-a1.ts",
        "/hlsfmp4/long.mp4/seg-3-v1-a2.m4s",
        "/dash/long.mp4/fragment-3-a1-x3.m4s",
    ] {
        let route = parse_route(path).unwrap();
        let served = serve_tracks(&route, asset.format, &asset.tracks, &offer)
            .unwrap_or_else(|e| panic!("{path}: {e}"));
        let segment = serve_segment_tracks(&route, &asset).unwrap();
        assert_eq!(served.len(), segment.len(), "{path}");
        assert_eq!(
            timeline_total_millis(4000, &served),
            segment_total_millis(4000, &segment),
            "{path}"
        );
        for (old, new) in served.iter().zip(&segment) {
            let mut meta = old.clone();
            meta.frames.clear();
            assert_eq!(meta, new.track, "{path}");
            let end = old.first_frame_time_offset + old.total_frames_duration;
            let scale = route.desc.timescale as u64;
            let mut windows = vec![(0, u64::MAX), (0, 1), (end, u64::MAX), (end + 9, end + 99)];
            for k in 0..60u64 {
                // Segment-like windows, block edges and odd starts.
                let start = k * scale * 4 / 3 + k * 7;
                windows.push((start, start + 4 * scale));
                windows.push((start, start));
            }
            for (start, stop) in windows {
                assert_eq!(
                    slice_frames(old, start, stop),
                    new.window(start, stop),
                    "{path} [{start}, {stop})"
                );
            }
        }
    }
}

// 24 hours of 60 fps video and 48 kHz AAC (9.2 million frames, 222 MB of
// tables, as V-L1 measured): a segment request copies the frames of its
// window and nothing near a whole table.
#[test]
fn a_24_hour_segment_copies_no_whole_table() {
    let video = track(media::CodecId::AVC, 60000, 5_184_000, 1000, 0, 120, 0);
    let audio = track(media::CodecId::AAC, 48000, 4_050_000, 1024, 0, 1, 0);
    let table = std::mem::size_of_val(&video.frames[..]) + std::mem::size_of_val(&audio.frames[..]);
    let asset = asset(vec![video, audio]);
    let route = parse_route("/hls/long.mp4/seg-10000-v1-a1.ts").unwrap();
    // The first request builds the marks, once per asset.
    let (marks, _) = allocated_by(|| serve_segment_tracks(&route, &asset).unwrap().len());
    assert!(marks < 100_000, "marks of {marks} bytes");
    let start = 9999 * 4 * 90_000;
    let (copied, frames) = allocated_by(|| {
        let segment = serve_segment_tracks(&route, &asset).unwrap();
        assert_eq!(segment_total_millis(4000, &segment), 86_400_000);
        segment
            .iter()
            .map(|t| t.window(start, start + 4 * 90_000).0.len())
            .collect::<Vec<_>>()
    });
    assert_eq!(frames, [240, 187]);
    assert!(table > 200_000_000);
    assert!(
        copied < 64 * 1024,
        "a segment request allocated {copied} bytes (tables: {table})"
    );
}
