use crate::{media, mp4};
/// Earliest presentation time for a single-clip DASH fragment, in 90 kHz units.
pub fn earliest_presentation_time(
    clip_start_ms: u64,
    segment_base_ms: u64,
    track: &media::Track,
    version: u32,
) -> u64 {
    let mut result = clip_start_ms
        .wrapping_sub(segment_base_ms)
        .wrapping_mul((media::DASH_TIMESCALE / 1000) as u64)
        .wrapping_add(track.first_frame_time_offset);
    if let Some(first) = track.frames.first() {
        result = result.wrapping_add(first.pts_delay as u64);
        if track.media_info.media_type == media::MediaType::Video && version >= 1 {
            if let Some(v) = &track.media_info.video {
                result = result.wrapping_sub(v.initial_pts_delay as u64);
            }
        }
    }
    result
}
pub fn sidx_duration(tracks: &[media::Track]) -> u64 {
    tracks
        .iter()
        .fold(0u64, |sum, t| sum.wrapping_add(t.total_frames_duration))
}
pub fn single_track_params(
    segment_index: u32,
    version: u32,
    clip_start_ms: u64,
    segment_base_ms: u64,
    track: media::Track,
) -> mp4::FragmentParams {
    let initial = if track.media_info.media_type == media::MediaType::Video {
        track
            .media_info
            .video
            .as_ref()
            .map_or(0, |v| v.initial_pts_delay)
    } else {
        0
    };
    let tfdt = if track.frames.is_empty() {
        0
    } else {
        track.first_frame_time_offset
    };
    let earliest = earliest_presentation_time(clip_start_ms, segment_base_ms, &track, version);
    mp4::FragmentParams {
        segment_index,
        version,
        tracks: vec![mp4::FragmentTrack {
            info: track.media_info,
            frames: track.frames,
            first_frame_index: track.first_frame_index,
            total_frame_count: track.frame_count,
            total_frame_size: track.total_frames_size,
            total_frames_duration: track.total_frames_duration,
            earliest_presentation_time: tfdt,
        }],
        sample_description_index: 0,
        earliest_presentation_time: earliest,
        initial_pts_delay: initial,
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn track(offset: u64, pts: u32, initial: u32, n: usize) -> media::Track {
        let mut frames = vec![media::Frame::default(); n];
        frames[0].pts_delay = pts;
        media::Track {
            media_info: media::MediaInfo {
                media_type: media::MediaType::Video,
                timescale: media::DASH_TIMESCALE,
                video: Some(Box::new(media::VideoInfo {
                    initial_pts_delay: initial,
                    ..Default::default()
                })),
                ..Default::default()
            },
            frames,
            first_frame_time_offset: offset,
            ..Default::default()
        }
    }
    #[test]
    fn earliest_presentation_cases() {
        let mut audio = track(360960, 0, 0, 187);
        audio.media_info.media_type = media::MediaType::Audio;
        audio.media_info.video = None;
        audio.media_info.audio = Some(Default::default());
        for (t, v, want) in [
            (track(0, 0, 0, 120), 2, 0),
            (track(360000, 0, 0, 120), 2, 360000),
            (track(0, 6000, 6000, 120), 2, 0),
            (track(360000, 3000, 6000, 120), 2, 357000),
            (audio, 2, 360960),
        ] {
            assert_eq!(earliest_presentation_time(0, 0, &t, v), want);
        }
    }
    #[test]
    fn single_track_mapping() {
        let mut t = track(360000, 3000, 6000, 120);
        t.first_frame_index = 120;
        t.frame_count = 120;
        t.total_frames_size = 100000;
        t.total_frames_duration = 360000;
        assert_eq!(sidx_duration(&[t.clone()]), 360000);
        let p = single_track_params(1, 2, 0, 0, t);
        assert_eq!((p.segment_index, p.version), (1, 2));
        assert_eq!(p.tracks.len(), 1);
        assert_eq!(p.tracks[0].frames.len(), 120);
        assert_eq!(p.earliest_presentation_time, 357000);
        assert_eq!(p.tracks[0].earliest_presentation_time, 360000);
        assert_eq!(p.initial_pts_delay, 6000);
        assert_eq!(p.sample_description_index, 0);
    }
}
