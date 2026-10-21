package segment

import (
	"testing"

	"github.com/kownip/vod/internal/media"
)

func mustConf(t *testing.T, c *Conf) *Conf {
	t.Helper()
	if err := InitConfig(c); err != nil {
		t.Fatalf("InitConfig failed: %v", err)
	}
	return c
}

func TestInitConfigValidation(t *testing.T) {
	for _, dur := range []uint64{499, 600001, 0} {
		c := &Conf{SegmentDuration: dur}
		if err := InitConfig(c); err == nil {
			t.Errorf("InitConfig(%d) = nil, want ErrBadData", dur)
		}
	}
	for _, dur := range []uint64{500, 9000, 600000} {
		c := &Conf{SegmentDuration: dur}
		if err := InitConfig(c); err != nil {
			t.Errorf("InitConfig(%d) = %v, want nil", dur, err)
		} else if c.MaxSegmentDuration != uint32(dur) || c.BootstrapCount != 0 {
			t.Errorf("InitConfig(%d): max=%d count=%d", dur, c.MaxSegmentDuration, c.BootstrapCount)
		}
	}
}

func TestInitConfigBootstrap(t *testing.T) {
	c := mustConf(t, &Conf{SegmentDuration: 10000, BootstrapDurations: []uint32{1000, 3000, 5000}})
	if c.BootstrapTotal != 9000 {
		t.Errorf("BootstrapTotal = %d, want 9000", c.BootstrapTotal)
	}
	for i, want := range []uint32{0, 1000, 4000} {
		if c.BootstrapStart[i] != want {
			t.Errorf("BootstrapStart[%d] = %d, want %d", i, c.BootstrapStart[i], want)
		}
	}
	for i, want := range []uint32{500, 2500, 6500} {
		if c.BootstrapMid[i] != want {
			t.Errorf("BootstrapMid[%d] = %d, want %d", i, c.BootstrapMid[i], want)
		}
	}
	for i, want := range []uint32{1000, 4000, 9000} {
		if c.BootstrapEnd[i] != want {
			t.Errorf("BootstrapEnd[%d] = %d, want %d", i, c.BootstrapEnd[i], want)
		}
	}
	if c.MaxBootstrapSegmentDuration != 5000 || c.MaxSegmentDuration != 10000 {
		t.Errorf("max boot=%d max seg=%d, want 5000/10000",
			c.MaxBootstrapSegmentDuration, c.MaxSegmentDuration)
	}

	// The C checks only the lower bound for bootstrap durations
	// (vod/segmenter.c:93-97): an oversized bootstrap is accepted and raises
	// max_segment_duration.
	c2 := mustConf(t, &Conf{SegmentDuration: 10000, BootstrapDurations: []uint32{700000}})
	if c2.MaxSegmentDuration != 700000 {
		t.Errorf("MaxSegmentDuration = %d, want 700000", c2.MaxSegmentDuration)
	}

	if err := InitConfig(&Conf{SegmentDuration: 10000, BootstrapDurations: []uint32{400}}); err == nil {
		t.Error("bootstrap 400ms accepted, want ErrBadData")
	}
}

func TestInitConfigParseType(t *testing.T) {
	c := mustConf(t, &Conf{SegmentDuration: 9000, DurationsMode: DurationsEstimate})
	if c.ParseFlags != 0 {
		t.Errorf("estimate ParseFlags = %#x, want 0", c.ParseFlags)
	}
	c = mustConf(t, &Conf{SegmentDuration: 9000, DurationsMode: DurationsAccurate})
	if c.ParseFlags != media.ParseFlagFramesDuration {
		t.Errorf("accurate ParseFlags = %#x, want FRAMES_DURATION", c.ParseFlags)
	}
	c = mustConf(t, &Conf{SegmentDuration: 9000, DurationsMode: DurationsAccurate, Align: true})
	if c.ParseFlags != media.ParseFlagFramesDuration|media.ParseFlagFramesIsKey {
		t.Errorf("accurate+align ParseFlags = %#x", c.ParseFlags)
	}
	var _ media.SegmenterConf = c // Conf satisfies the demuxer-facing interface
}

// TestCountPoliciesREADME pins the README's own examples
// (README.md:950-953, segment_duration = 10 s).
func TestCountPoliciesREADME(t *testing.T) {
	c := mustConf(t, &Conf{SegmentDuration: 10000})
	cases := []struct {
		duration uint64
		short    uint32
		long     uint32
		rounded  uint32
	}{
		{33000, 4, 3, 3}, // 10,10,10,3 vs 10,10,13 vs 10,10,13
		{38000, 4, 3, 4}, // last_rounded: 10,10,10,8
		{0, 0, 0, 0},
		{10000, 1, 1, 1},
		{10001, 2, 1, 1}, // rounded: (10001+5000)/10000 = 1
		{15000, 2, 1, 2}, // rounded: (15000+5000)/10000 = 2
	}
	for _, tc := range cases {
		c.CountPolicy = CountLastShort
		if got := c.SegmentCount(tc.duration); got != tc.short {
			t.Errorf("short(%d) = %d, want %d", tc.duration, got, tc.short)
		}
		c.CountPolicy = CountLastLong
		if got := c.SegmentCount(tc.duration); got != tc.long {
			t.Errorf("long(%d) = %d, want %d", tc.duration, got, tc.long)
		}
		c.CountPolicy = CountLastRounded
		if got := c.SegmentCount(tc.duration); got != tc.rounded {
			t.Errorf("rounded(%d) = %d, want %d", tc.duration, got, tc.rounded)
		}
	}
}

func TestCountBootstrapBoundaries(t *testing.T) {
	c := mustConf(t, &Conf{SegmentDuration: 10000, BootstrapDurations: []uint32{1000, 3000, 5000}})
	cases := []struct {
		duration uint64
		short    uint32
		long     uint32
		rounded  uint32
	}{
		{1000, 1, 1, 1},
		{1001, 2, 1, 1}, // short: 1001 > start[1]=1000
		{4000, 2, 2, 2}, // long: 4000 >= end[1]=4000; rounded: 4000>=mid[1]=2500, <6500
		{8999, 3, 2, 3},
		{9000, 3, 3, 3},
		{9001, 4, 3, 3}, // short: 3+ceil(1/10000); rounded: 3+(1+5000)/10000=3
		{34469, 6, 5, 6},
	}
	for _, tc := range cases {
		if got := SegmentCountLastShort(c, tc.duration); got != tc.short {
			t.Errorf("short(%d) = %d, want %d", tc.duration, got, tc.short)
		}
		if got := SegmentCountLastLong(c, tc.duration); got != tc.long {
			t.Errorf("long(%d) = %d, want %d", tc.duration, got, tc.long)
		}
		if got := SegmentCountLastRounded(c, tc.duration); got != tc.rounded {
			t.Errorf("rounded(%d) = %d, want %d", tc.duration, got, tc.rounded)
		}
	}
}

func TestOffsets(t *testing.T) {
	c := mustConf(t, &Conf{SegmentDuration: 10000, BootstrapDurations: []uint32{1000, 3000, 5000}})
	for i, wantStart := range []uint64{0, 1000, 4000, 9000, 19000} {
		if got := c.StartOffset(uint32(i)); got != wantStart {
			t.Errorf("StartOffset(%d) = %d, want %d", i, got, wantStart)
		}
	}
	for i, wantEnd := range []uint64{1000, 4000, 9000, 19000, 29000} {
		if got := c.EndOffset(uint32(i)); got != wantEnd {
			t.Errorf("EndOffset(%d) = %d, want %d", i, got, wantEnd)
		}
	}

	plain := mustConf(t, &Conf{SegmentDuration: 9000})
	if s, e := plain.StartEndOffsets(2); s != 18000 || e != 27000 {
		t.Errorf("StartEndOffsets(2) = %d,%d, want 18000,27000", s, e)
	}
}

func TestAlignToKeyFrames(t *testing.T) {
	// Key-frame boundary times: 500, 1500(500+1000), 4500(+3000), 9500(+5000).
	durs := []uint32{500, 1000, 3000, 5000}

	// Offset already reached: returns the accumulator unchanged.
	ctx := &AlignContext{Offset: 9500, Durations: durs, Pos: 4}
	if got := AlignToKeyFrames(ctx, 9000, 1<<62); got != 9500 {
		t.Errorf("align past offset = %d, want 9500", got)
	}

	// Snap forward to the first boundary at or past 9000.
	ctx = &AlignContext{Durations: durs}
	if got := AlignToKeyFrames(ctx, 9000, 1<<62); got != 9500 {
		t.Errorf("align(9000) = %d, want 9500", got)
	}
	// Exact boundary stays.
	ctx = &AlignContext{Durations: durs}
	if got := AlignToKeyFrames(ctx, 4500, 1<<62); got != 4500 {
		t.Errorf("align(4500) = %d, want 4500", got)
	}
	// Clamp to the limit.
	ctx = &AlignContext{Durations: durs}
	if got := AlignToKeyFrames(ctx, 9000, 6000); got != 6000 {
		t.Errorf("align(9000, limit 6000) = %d, want 6000", got)
	}
	// Exhausted durations: returns the limit (vod/segmenter.c:270).
	ctx = &AlignContext{Durations: durs}
	if got := AlignToKeyFrames(ctx, 1<<40, 34469); got != 34469 {
		t.Errorf("align past end = %d, want limit 34469", got)
	}
	// The context carries position across calls, as the C's part/cur_pos do.
	ctx = &AlignContext{Durations: durs}
	AlignToKeyFrames(ctx, 1000, 1<<62) // consumes 500, 1000 -> offset 1500
	if got := AlignToKeyFrames(ctx, 4000, 1<<62); got != 4500 {
		t.Errorf("continued align = %d, want 4500", got)
	}
}

func TestSegmentIndexNoDiscontinuity(t *testing.T) {
	c := mustConf(t, &Conf{SegmentDuration: 9000})
	for tm, want := range map[uint64]uint32{0: 0, 8999: 0, 9000: 1, 27000: 3} {
		if got := c.SegmentIndexNoDiscontinuity(tm); got != want {
			t.Errorf("index(%d) = %d, want %d", tm, got, want)
		}
	}
	b := mustConf(t, &Conf{SegmentDuration: 10000, BootstrapDurations: []uint32{1000, 3000, 5000}})
	for tm, want := range map[uint64]uint32{0: 0, 999: 0, 1000: 1, 3999: 1, 4000: 2, 8999: 2, 9000: 3, 19000: 4} {
		if got := b.SegmentIndexNoDiscontinuity(tm); got != want {
			t.Errorf("boot index(%d) = %d, want %d", tm, got, want)
		}
	}
}

func singleClipTiming(durations []uint32, times []uint64) media.ClipTiming {
	total := uint64(0)
	for _, d := range durations {
		total += uint64(d)
	}
	orig := append([]uint64(nil), times...)
	return media.ClipTiming{
		Durations:       durations,
		Times:           times,
		OriginalTimes:   orig,
		SegmentBaseTime: media.SegmentBaseTimeRelative,
		TotalDuration:   total,
		FirstTime:       times[0],
	}
}

func TestRangesNoDiscontinuityPastEnd(t *testing.T) {
	c := mustConf(t, &Conf{SegmentDuration: 9000})
	timing := singleClipTiming([]uint32{34469}, []uint64{0})
	p := &ClipRangesParams{Conf: c, Timing: timing, SegmentIndex: 4, AllowLastSegment: true}
	r, err := StartEndRangesNoDiscontinuity(p)
	if err != nil {
		t.Fatalf("err = %v", err)
	}
	// Port of the early return with clip_count == 0 (vod/segmenter.c:541).
	if r.ClipCount != 0 || r.MinClipIndex != 1 || r.MaxClipIndex != 0 {
		t.Errorf("past-end = %+v, want empty", r)
	}
}

func TestRangesNoDiscontinuitySingleClip(t *testing.T) {
	c := mustConf(t, &Conf{SegmentDuration: 9000})
	timing := singleClipTiming([]uint32{34469}, []uint64{0})
	p := &ClipRangesParams{Conf: c, Timing: timing, SegmentIndex: 3, AllowLastSegment: true}
	r, err := StartEndRangesNoDiscontinuity(p)
	if err != nil {
		t.Fatalf("err = %v", err)
	}
	if r.ClipCount != 1 || len(r.Ranges) != 1 {
		t.Fatalf("ranges = %+v", r)
	}
	// Last segment: end snaps to the timeline end (vod/segmenter.c:597).
	if r.Ranges[0].Start != 27000 || r.Ranges[0].End != 34469 {
		t.Errorf("range = %+v, want {27000,34469}", r.Ranges[0])
	}
	if r.Ranges[0].Timescale != 1000 {
		t.Errorf("timescale = %d, want 1000", r.Ranges[0].Timescale)
	}

	p.SegmentIndex = 0
	r, err = StartEndRangesNoDiscontinuity(p)
	if err != nil {
		t.Fatalf("err = %v", err)
	}
	if r.Ranges[0].Start != 0 || r.Ranges[0].End != 9000 {
		t.Errorf("range = %+v, want {0,9000}", r.Ranges[0])
	}
}

func TestRangesNoDiscontinuityMultiClip(t *testing.T) {
	c := mustConf(t, &Conf{SegmentDuration: 9000})
	timing := singleClipTiming(
		[]uint32{34469, 46738, 24936},
		[]uint64{0, 34469, 81207})
	// Segment 3 spans [27000,36000): tail of clip 0 + head of clip 1.
	p := &ClipRangesParams{Conf: c, Timing: timing, SegmentIndex: 3, AllowLastSegment: true}
	r, err := StartEndRangesNoDiscontinuity(p)
	if err != nil {
		t.Fatalf("err = %v", err)
	}
	if r.ClipCount != 2 || r.MinClipIndex != 0 || r.MaxClipIndex != 1 {
		t.Fatalf("ranges = %+v", r)
	}
	if r.Ranges[0].Start != 27000 || r.Ranges[0].End != 34469 {
		t.Errorf("clip0 range = %+v, want {27000,34469}", r.Ranges[0])
	}
	if r.Ranges[1].Start != 0 || r.Ranges[1].End != 1531 {
		t.Errorf("clip1 range = %+v, want {0,1531}", r.Ranges[1])
	}
}

func TestRangesDiscontinuityRestartsPerClip(t *testing.T) {
	c := mustConf(t, &Conf{SegmentDuration: 9000})
	timing := singleClipTiming(
		[]uint32{34469, 46738, 24936},
		[]uint64{0, 34469, 81207})
	// Clip 0 holds segments 0..3 (last_short counts: 4, 6, 3).
	for seg, wantRel := range map[uint32]uint32{0: 0, 3: 3, 4: 0, 9: 5, 10: 0, 12: 2} {
		p := &ClipRangesParams{Conf: c, Timing: timing, SegmentIndex: seg, AllowLastSegment: true}
		r, err := StartEndRangesDiscontinuity(p)
		if err != nil {
			t.Fatalf("seg %d: err = %v", seg, err)
		}
		if r.ClipCount != 1 {
			t.Fatalf("seg %d: clip count = %d", seg, r.ClipCount)
		}
		if r.ClipRelativeSegmentIndex != wantRel {
			t.Errorf("seg %d: relative index = %d, want %d", seg, r.ClipRelativeSegmentIndex, wantRel)
		}
	}
	// Segment 12 is the last of clip 2: end snaps to the clip duration.
	p := &ClipRangesParams{Conf: c, Timing: timing, SegmentIndex: 12, AllowLastSegment: true}
	r, err := StartEndRangesDiscontinuity(p)
	if err != nil {
		t.Fatalf("err = %v", err)
	}
	if r.MinClipIndex != 2 || r.Ranges[0].End != 24936 {
		t.Errorf("seg 12 = %+v", r)
	}
	// Segment 3 is interior to clip 0: full nominal window.
	p.SegmentIndex = 3
	r, err = StartEndRangesDiscontinuity(p)
	if err != nil {
		t.Fatalf("err = %v", err)
	}
	if r.Ranges[0].Start != 27000 || r.Ranges[0].End != 34469 {
		t.Errorf("seg 3 = %+v, want {27000,34469}", r.Ranges[0])
	}
}

func TestRangesDiscontinuityAbsoluteBase(t *testing.T) {
	c := mustConf(t, &Conf{SegmentDuration: 9000})
	timing := singleClipTiming(
		[]uint32{34469, 46738, 24936},
		[]uint64{733038085, 733072554, 733119292})
	timing.SegmentBaseTime = 733038085
	for i := range timing.OriginalTimes {
		timing.OriginalTimes[i] = timing.Times[i]
	}
	// With an absolute base the window is placed on the absolute timeline
	// and the intersecting clip is selected by overlap
	// (vod/segmenter.c:774-791).
	p := &ClipRangesParams{Conf: c, Timing: timing, SegmentIndex: 4, AllowLastSegment: true}
	r, err := StartEndRangesDiscontinuity(p)
	if err != nil {
		t.Fatalf("err = %v", err)
	}
	if r.MinClipIndex != 1 || r.ClipCount != 1 {
		t.Fatalf("ranges = %+v", r)
	}
	// Absolute window [36000,45000) + base, relative to clip 1 start 34469.
	if r.Ranges[0].Start != 1531 || r.Ranges[0].End != 10531 {
		t.Errorf("range = %+v, want {1531,10531}", r.Ranges[0])
	}
}

func TestRangesGOP(t *testing.T) {
	c := mustConf(t, &Conf{SegmentDuration: 9000, GopLookBehind: 10000, GopLookAhead: 1000})
	timing := singleClipTiming(
		[]uint32{34469, 46738},
		[]uint64{0, 34469})
	// Detached from any boundary: [20000-10000, 20000+1000].
	p := &ClipRangesParams{Conf: c, Timing: timing, Time: 20000}
	r, err := StartEndRangesGOP(p)
	if err != nil {
		t.Fatalf("err = %v", err)
	}
	if r.Ranges[0].Start != 10000 || r.Ranges[0].End != 21000 {
		t.Errorf("gop = %+v, want {10000,21000}", r.Ranges[0])
	}
	// Near the clip start the window floors at 0.
	p.Time = 5000
	r, err = StartEndRangesGOP(p)
	if err != nil {
		t.Fatalf("err = %v", err)
	}
	if r.Ranges[0].Start != 0 || r.Ranges[0].End != 6000 {
		t.Errorf("gop = %+v, want {0,6000}", r.Ranges[0])
	}
	// Past the clip end the window clips, and past the last clip it errors.
	p.Time = 34400
	r, err = StartEndRangesGOP(p)
	if err != nil {
		t.Fatalf("err = %v", err)
	}
	if r.Ranges[0].End != 34469 {
		t.Errorf("gop end = %+v, want end 34469", r.Ranges[0])
	}
	p.Time = 200000
	if _, err = StartEndRangesGOP(p); err == nil {
		t.Error("gop past end accepted, want ErrBadRequest")
	}
}

func TestTotalDuration(t *testing.T) {
	video := AccurateTrack{MediaType: media.MediaTypeVideo, DurationMillis: 34469}
	audio := AccurateTrack{MediaType: media.MediaTypeAudio, DurationMillis: 34000}
	sub := AccurateTrack{MediaType: media.MediaTypeSubtitle, DurationMillis: 99999}
	seqs := [][]AccurateTrack{{video, audio, sub}}
	if got := TotalDuration(seqs, DurationMax, media.MediaTypeNone); got != 34469 {
		t.Errorf("max all = %d, want 34469 (subtitles ignored)", got)
	}
	if got := TotalDuration(seqs, DurationMin, media.MediaTypeNone); got != 34000 {
		t.Errorf("min all = %d, want 34000", got)
	}
	if got := TotalDuration(seqs, DurationMax, media.MediaTypeSubtitle); got != 99999 {
		t.Errorf("max sub = %d, want 99999", got)
	}
	// Subtitles-only set: subtitles count.
	if got := TotalDuration([][]AccurateTrack{{sub}}, DurationMax, media.MediaTypeNone); got != 99999 {
		t.Errorf("max sub-only = %d, want 99999", got)
	}
}
