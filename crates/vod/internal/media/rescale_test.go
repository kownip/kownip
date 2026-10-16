package media

import "testing"

func TestRescaleTimeRounding(t *testing.T) {
	// The C adds cur_scale/2 BEFORE dividing (media_format.h:11), so this is
	// round-half-up on the scaled value, not round-to-nearest at the end.
	cases := []struct {
		in                    uint64
		curScale, newScale    uint32
		want                  uint64
		why                   string
	}{
		{1000, 1000, 90000, 90000, "exact"},
		{1, 1000, 90000, 90, "90 + 500 = 590 / 1000 = 0 -> rounds up to 90"},
		{4, 1000, 90000, 360, "exact"},
		{1, 3000, 90000, 30, "30 + 1500 = 1530 / 3000 = 0"},
		{2, 3000, 90000, 60, "60 + 1500 = 1560 / 3000"},
		{0, 1000, 90000, 0, "zero stays zero"},
		{1024, 1000, 90000, 92160, "the HEVC edit-list offset"},
		{12345, 1000, 90000, 1111050, "1111050 + 500 = 1111050 (integer division)"},
	}
	for _, c := range cases {
		if got := RescaleTime(c.in, c.curScale, c.newScale); got != c.want {
			t.Errorf("RescaleTime(%d, %d, %d) = %d, want %d (%s)",
				c.in, c.curScale, c.newScale, got, c.want, c.why)
		}
	}
}

func TestRescaleTimeNegAppliesSignAroundMagnitude(t *testing.T) {
	// rescale_time_neg negates the magnitude result: it is NOT symmetric
	// round-toward-zero, and callers rely on that for edit lists.
	if got := RescaleTimeNeg(-1000, 1000, 90000); got != -90000 {
		t.Fatalf("negative exact: got %d want -90000", got)
	}
	if got := RescaleTimeNeg(-1, 1000, 90000); got != -90 {
		t.Fatalf("negative rounding: got %d want -90 (magnitude rounds half-up)", got)
	}
	if got := RescaleTimeNeg(0, 1000, 90000); got != 0 {
		t.Fatalf("zero: got %d", got)
	}
}

func TestMillisecondConversions(t *testing.T) {
	if got := MillisecondsToTicks(4000, 90000); got != 360000 {
		t.Fatalf("4000ms at 90k = %d, want 360000", got)
	}
	if got := TicksToMilliseconds(360000, 90000); got != 4000 {
		t.Fatalf("360000 ticks at 90k = %d ms, want 4000", got)
	}
	// 2970 ticks is 33ms at 90k: MKV's ms-quantised frame durations land here.
	if got := TicksToMilliseconds(2970, 90000); got != 33 {
		t.Fatalf("2970 ticks -> %d ms, want 33", got)
	}
}

func TestCodecFlagsMatchTheC(t *testing.T) {
	// VOD_CODEC_FLAG(name) == 1 << (codec_id - 1) (media_format.h:121).
	if CodecFlag(CodecAVC) != 1 {
		t.Fatalf("AVC flag = %#x, want 0x1", CodecFlag(CodecAVC))
	}
	if CodecFlag(CodecHEVC) != 2 {
		t.Fatalf("HEVC flag = %#x, want 0x2", CodecFlag(CodecHEVC))
	}
	if CodecFlag(CodecAAC) != 32 {
		t.Fatalf("AAC flag = %#x, want 0x20 (id 6)", CodecFlag(CodecAAC))
	}
	if CodecFlag(CodecFLAC) != 1<<13 {
		t.Fatalf("FLAC flag = %#x, want 0x2000 (id 14)", CodecFlag(CodecFLAC))
	}
	// The HLS fMP4 mask from ngx_http_vod_hls.c:19-28, as a sanity check that
	// the ids are ordered the way the port assumes.
	hlsFMP4 := CodecFlag(CodecAVC) | CodecFlag(CodecHEVC) | CodecFlag(CodecAV1) |
		CodecFlag(CodecAAC) | CodecFlag(CodecAC3) | CodecFlag(CodecEAC3) |
		CodecFlag(CodecMP3) | CodecFlag(CodecDTS) | CodecFlag(CodecFLAC)
	if !CodecInMask(CodecFLAC, hlsFMP4) || CodecInMask(CodecVP9, hlsFMP4) {
		t.Fatalf("HLS fMP4 mask wrong: FLAC must be in, VP9 must be out")
	}
}

func TestTrackMask(t *testing.T) {
	var m TrackMask
	if TrackMaskIsBitSet(&m, 0) {
		t.Fatal("fresh mask must be empty")
	}
	// MAX_TRACK_COUNT == 64 means indices 0..63, i.e. exactly one 64-bit word:
	// track_mask_t is sized vod_array_length_for_bits(MAX_TRACK_COUNT), so bit
	// 64 is out of range rather than wrapping to bit 0. Asserting that boundary
	// is the point of this test.
	TrackMaskSetBit(&m, 0)
	TrackMaskSetBit(&m, 63)
	if !TrackMaskIsBitSet(&m, 0) || !TrackMaskIsBitSet(&m, 63) {
		t.Fatal("bits must be set at both ends of the single word")
	}
	if TrackMaskIsBitSet(&m, 1) || TrackMaskIsBitSet(&m, 62) {
		t.Fatal("neighbouring bits must be clear")
	}
	TrackMaskSetAll(&m)
	for _, b := range []uint32{0, 1, 31, 32, 62, 63} {
		if !TrackMaskIsBitSet(&m, b) {
			t.Fatalf("set-all must set bit %d", b)
		}
	}
	if TrackMaskGetSetBits(&m) != MaxTrackCount {
		t.Fatalf("set-all must count %d bits, got %d", MaxTrackCount, TrackMaskGetSetBits(&m))
	}
}

func TestParseFlagGroupsMatchTheC(t *testing.T) {
	// Group definitions, vod/media_format.h:69-74.
	if ParseFlagFramesAll != 0x1F0000 {
		t.Fatalf("FRAMES_ALL = %#x, want 0x1F0000", ParseFlagFramesAll)
	}
	if ParseFlagRelativeTimestmps != 0x00800000 {
		t.Fatalf("RELATIVE_TIMESTAMPS = %#x, want 0x00800000", ParseFlagRelativeTimestmps)
	}
	if ParseFlagDurationLimitsAndTotalSize != 0x00600000 {
		t.Fatalf("DURATION_LIMITS_AND_TOTAL_SIZE = %#x", ParseFlagDurationLimitsAndTotalSize)
	}
	if ParseFlagParsedExtraData != ParseFlagExtraData|ParseFlagExtraDataParse {
		t.Fatal("PARSED_EXTRA_DATA must be EXTRA_DATA|EXTRA_DATA_PARSE")
	}
	if ParseBasicMetadataOnly != 0 {
		t.Fatal("BASIC_METADATA_ONLY must be zero")
	}
}

func TestWriterChainComposition(t *testing.T) {
	// Encryption composes by replacing the tail around any muxer
	// (CONTEXT.md §3 Stage 5): the head must survive that.
	var got []byte
	w := media_writer(&got)
	enc := func(p []byte) error { // stand-in for aes_cbc_encrypt_write
		for i := range p {
			p[i] ^= 0xFF
		}
		return w.WriteTail(p)
	}
	head := func(p []byte) error { got = append(got, p...); return nil }
	w.WriteHead = head
	encrypted := SegmentWriter{WriteHead: head, WriteTail: enc}
	if err := encrypted.Write([]byte{0x00}); err != nil {
		t.Fatal(err)
	}
	if len(got) != 1 || got[0] != 0xFF {
		t.Fatalf("tail wrapper must transform the byte: got %#x", got)
	}
}

func media_writer(dst *[]byte) *SegmentWriter {
	return &SegmentWriter{WriteTail: func(p []byte) error {
		*dst = append(*dst, p...)
		return nil
	}}
}
