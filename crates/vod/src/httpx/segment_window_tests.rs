//! Segment requests rescale only their window of the frame tables (V-L3):
//! the result equals `serve_tracks` then `slice_frames`, and a request on a
//! 24-hour file copies no table.
use super::*;
use crate::media;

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
