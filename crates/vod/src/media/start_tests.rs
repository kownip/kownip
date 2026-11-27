use super::*;

fn video(offset: u64, delay: u32) -> Track {
    let mut t = Track::default();
    t.media_info.media_type = MediaType::Video;
    t.media_info.timescale = 1000;
    t.media_info.duration = 10_000;
    t.media_info.full_duration = 10_000;
    t.first_frame_time_offset = offset;
    t.frames = (0..10)
        .map(|i| Frame {
            duration: 1000,
            pts_delay: if i == 0 { delay } else { 0 },
            size: 10,
            key_frame: u32::from(i == 0),
            ..Default::default()
        })
        .collect();
    t.total_frames_duration = 10_000;
    t
}

/// 48 kHz audio with 1024-sample frames (about 21.3 ms), `count` frames.
fn audio(offset: u64, count: usize) -> Track {
    let mut t = Track::default();
    t.media_info.media_type = MediaType::Audio;
    t.media_info.timescale = 48_000;
    t.media_info.duration = 1024 * count as u64;
    t.media_info.full_duration = 1024 * count as u64;
    t.first_frame_time_offset = offset;
    t.frames = vec![
        Frame {
            duration: 1024,
            size: 4,
            key_frame: 1,
            ..Default::default()
        };
        count
    ];
    t.total_frames_duration = 1024 * count as u64;
    t.frame_count = count as u32;
    t
}

#[test]
fn drops_audio_that_leads_the_first_video_frame_and_moves_nothing() {
    // Video presents at 0; audio starts 1 frame (21 ms) before it.
    let a = audio(0, 100);
    // Make the video start 10 ms in so one audio frame (0..21 ms) leads it.
    let v = video(10, 0);
    let mut tracks = vec![v, a];
    let dropped = start_at_first_video_frame(&mut tracks);
    assert_eq!(dropped, [0, 1]);
    let a = &tracks[1];
    assert_eq!(a.frames.len(), 99);
    assert_eq!(a.frame_count, 99);
    // Remaining audio keeps its timestamps up to the common shift (10 ms).
    assert_eq!(a.first_frame_time_offset, 1024 - 480);
    // The video moved to 0; audio now starts 11 ms after it (21.3 - 10.0).
    assert_eq!(tracks[0].first_frame_time_offset, 0);
}

#[test]
fn leaves_audio_that_starts_at_or_after_the_video() {
    let mut tracks = vec![video(0, 80), audio(4000, 50)];
    assert_eq!(start_at_first_video_frame(&mut tracks), [0, 0]);
    assert_eq!(tracks[1].first_frame_time_offset, 4000);
    assert_eq!(tracks[1].frames.len(), 50);
}

#[test]
fn counts_the_video_pts_delay_as_the_first_frame_time() {
    // Video dts 0, pts 80 ms: audio frames starting before 80 ms are dropped
    // (0, 21.3, 42.7, 64 ms), and the audio from 85.3 ms stays.
    let mut tracks = vec![video(0, 80), audio(0, 100)];
    assert_eq!(start_at_first_video_frame(&mut tracks), [0, 4]);
    assert_eq!(tracks[1].first_frame_time_offset, 4 * 1024);
    assert_eq!(tracks[0].first_frame_time_offset, 0);
}

#[test]
fn a_late_video_starts_the_timeline_at_the_video() {
    // A 5 s empty edit: the video starts at 5 s, the audio at 0.
    let mut tracks = vec![video(5000, 0), audio(0, 500)];
    let dropped = start_at_first_video_frame(&mut tracks);
    // 5000 ms is 234.375 frames, so 235 frames start before it... frame 234
    // starts at 4992 ms and is dropped; 235 start before 5000 ms.
    assert_eq!(dropped[1], 235);
    assert_eq!(tracks[0].first_frame_time_offset, 0);
    // Audio now starts a fraction of a frame after the video.
    let a = &tracks[1];
    assert_eq!(a.first_frame_time_offset, 235 * 1024 - 5000 * 48);
    assert!(a.first_frame_time_offset < 1024);
}

#[test]
fn leaves_audio_only_sets_and_untouched_timestamps_alone() {
    let mut tracks = vec![audio(48_000, 10)];
    assert_eq!(start_at_first_video_frame(&mut tracks), [0]);
    assert_eq!(tracks[0].first_frame_time_offset, 48_000);
}

#[test]
fn records_how_far_each_track_moved() {
    let mut tracks = vec![video(5000, 80), audio(0, 500)];
    start_at_first_video_frame(&mut tracks);
    assert_eq!(tracks[0].start_shift, 5000);
    assert_eq!(tracks[1].start_shift, 5000 * 48);
}

/// A window from later in the file computes the constant from the file's
/// origin, so it gets the whole-file parse's timeline; without one, the
/// window's own late first frames need no constant and land `shift` early.
#[test]
fn shift_tracks_origin_keeps_window_on_file_timeline() {
    let mut whole = vec![video(0, 0), audio(0, 4)];
    shift_tracks(&mut whole, &[83, 0], None);
    assert_eq!(whole[0].timeline_late, 83);
    assert_eq!(whole[0].first_frame_time_offset, 0);
    assert_eq!(whole[1].first_frame_time_offset, 83 * 48);

    let window = || vec![video(8467, 0), audio(8460 * 48, 4)];
    let mut own = window();
    shift_tracks(&mut own, &[83, 0], None);
    assert_eq!(own[0].timeline_late, 0);
    assert_eq!(own[0].first_frame_time_offset, 8467 - 83);

    let mut fixed = window();
    shift_tracks(&mut fixed, &[83, 0], Some(&[0, 0]));
    assert_eq!(
        fixed.iter().map(|t| t.timeline_late).collect::<Vec<_>>(),
        [83, 83 * 48]
    );
    assert_eq!(fixed[0].first_frame_time_offset, 8467);
    assert_eq!(fixed[1].first_frame_time_offset, (8460 + 83) * 48);
}
