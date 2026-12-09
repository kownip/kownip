use super::*;

// TestLimitPredicates pins every boundary in limits.rs at the exact C
// comparison: the accepted side is the largest value the reference admits,
// the rejected side the smallest it refuses. (media constants: MAX_TRACK_COUNT
// = 64 per vod/media_format.h:32, MAX_FRAME_SIZE = 10MB per :24,
// MAX_DURATION_SEC = 1_000_000 per :35.)
#[test]
fn limit_predicates() {
    // Track count: `nelts > MAX_TRACK_COUNT` pre-push (mp4_parser.c:2949,
    // mkv_format.c:884) — 65 pushed is fine, pushing the 66th is refused.
    assert!(!track_count_exceeded(64), "64 pushed must be accepted");
    assert!(
        track_count_exceeded(65),
        "65 pushed (66th incoming) must be rejected"
    );

    // Frame size: `cur_size > MAX_FRAME_SIZE` (mp4_parser.c:1849).
    assert!(
        !frame_size_exceeded(MAX_FRAME_SIZE),
        "{} (exactly 10MB) must be accepted",
        MAX_FRAME_SIZE
    );
    assert!(
        frame_size_exceeded(MAX_FRAME_SIZE + 1),
        "10MB+1 must be rejected"
    );

    // Duration: `duration > MAX_DURATION_SEC * timescale`, all three sites.
    for ts in [1000u32, 15360, 48000, 90000] {
        let limit = MAX_DURATION_SEC as u64 * ts as u64;
        assert!(
            !duration_exceeded(limit, ts),
            "exactly 1M s at timescale {ts} must be accepted"
        );
        assert!(
            duration_exceeded(limit + 1, ts),
            "1M s + 1 tick at timescale {ts} must be rejected"
        );
    }

    // Frame count: stts/mkv guards compare against max_frame_count.
    assert!(
        !frame_count_exceeded(100, 100),
        "count == max must be accepted"
    );
    assert!(
        frame_count_exceeded(101, 100),
        "count == max+1 must be rejected"
    );

    // A file has at most a frame for each of its bytes, and 22.4 million.
    assert_eq!(max_frame_count(0), DEFAULT_MAX_FRAME_COUNT);
    assert_eq!(max_frame_count(5_000_000), 5_000_000);
    assert_eq!(max_frame_count(u64::MAX), MAX_FRAME_COUNT);
    const DAY: u32 = 24 * 3600;
    const _: () = assert!(MAX_FRAME_COUNT > DAY * 60 + 3 * (DAY * 375 / 8));

    // Read size: `read_size > max_frames_size` (mkv_format.c:2176).
    assert!(
        !read_size_exceeded(DEFAULT_MAX_FRAMES_SIZE, DEFAULT_MAX_FRAMES_SIZE),
        "read size == max must be accepted"
    );
    assert!(
        read_size_exceeded(DEFAULT_MAX_FRAMES_SIZE + 1, DEFAULT_MAX_FRAMES_SIZE),
        "read size == max+1 must be rejected"
    );

    // GOP: `nelts > MAX_GOP_FRAMES` (mkv_format.c:1695).
    assert!(
        !gop_size_exceeded(600),
        "600 pending GOP frames must be accepted"
    );
    assert!(
        gop_size_exceeded(601),
        "601 pending GOP frames must be rejected"
    );

    // Config defaults transcribe ngx_http_vod_conf.c:208-210; the drift guard
    // runs at compile time so it cannot be optimised out of the test.
    const _: () = assert!(
        DEFAULT_MAX_FRAME_COUNT == 1024 * 1024
            && DEFAULT_SEGMENT_MAX_FRAME_COUNT == 64 * 1024
            && DEFAULT_MAX_FRAMES_SIZE == 16 * 1024 * 1024,
        "request-cap defaults drifted"
    );
}
