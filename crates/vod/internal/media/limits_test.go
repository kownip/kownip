package media

import "testing"

// TestLimitPredicates pins every boundary in limits.go at the exact C
// comparison: the accepted side is the largest value the reference admits,
// the rejected side the smallest it refuses. (media constants: MaxTrackCount
// = 64 per vod/media_format.h:32, MaxFrameSize = 10MB per :24,
// MaxDurationSec = 1_000_000 per :35.)
func TestLimitPredicates(t *testing.T) {
	// Track count: `nelts > MAX_TRACK_COUNT` pre-push (mp4_parser.c:2949,
	// mkv_format.c:884) — 65 pushed is fine, pushing the 66th is refused.
	if TrackCountExceeded(64) {
		t.Fatal("64 pushed must be accepted")
	}
	if !TrackCountExceeded(65) {
		t.Fatal("65 pushed (66th incoming) must be rejected")
	}

	// Frame size: `cur_size > MAX_FRAME_SIZE` (mp4_parser.c:1849).
	if FrameSizeExceeded(MaxFrameSize) {
		t.Fatalf("%d (exactly 10MB) must be accepted", MaxFrameSize)
	}
	if !FrameSizeExceeded(MaxFrameSize + 1) {
		t.Fatal("10MB+1 must be rejected")
	}

	// Duration: `duration > MAX_DURATION_SEC * timescale`, all three sites.
	for _, ts := range []uint32{1000, 15360, 48000, 90000} {
		limit := uint64(MaxDurationSec) * uint64(ts)
		if DurationExceeded(limit, ts) {
			t.Fatalf("exactly 1M s at timescale %d must be accepted", ts)
		}
		if !DurationExceeded(limit+1, ts) {
			t.Fatalf("1M s + 1 tick at timescale %d must be rejected", ts)
		}
	}

	// Frame count: stts/mkv guards compare against max_frame_count.
	if FrameCountExceeded(100, 100) {
		t.Fatal("count == max must be accepted")
	}
	if !FrameCountExceeded(101, 100) {
		t.Fatal("count == max+1 must be rejected")
	}

	// Read size: `read_size > max_frames_size` (mkv_format.c:2176).
	if ReadSizeExceeded(DefaultMaxFramesSize, DefaultMaxFramesSize) {
		t.Fatal("read size == max must be accepted")
	}
	if !ReadSizeExceeded(DefaultMaxFramesSize+1, DefaultMaxFramesSize) {
		t.Fatal("read size == max+1 must be rejected")
	}

	// GOP: `nelts > MAX_GOP_FRAMES` (mkv_format.c:1695).
	if GOPSizeExceeded(600) {
		t.Fatal("600 pending GOP frames must be accepted")
	}
	if !GOPSizeExceeded(601) {
		t.Fatal("601 pending GOP frames must be rejected")
	}

	// Config defaults transcribe ngx_http_vod_conf.c:208-210.
	if DefaultMaxFrameCount != 1024*1024 || DefaultSegmentMaxFrameCount != 64*1024 ||
		DefaultMaxFramesSize != 16*1024*1024 {
		t.Fatalf("request-cap defaults drifted: %d %d %d",
			DefaultMaxFrameCount, DefaultSegmentMaxFrameCount, DefaultMaxFramesSize)
	}
}
