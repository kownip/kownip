package spec

import "testing"

func TestTokenRoundTrip(t *testing.T) {
	cases := []struct {
		s    Spec
		want string
	}{
		{Spec{VideoCodec: "h264", MaxHeight: 720, MaxBitrateBPS: 3_000_000}, "qh720r3000"},
		{Spec{VideoCodec: "h264", MaxHeight: 1080, BurnSubtitle: 1}, "qh1080r0b1"},
		{Spec{VideoCodec: "h264"}, "qh0r0"},
		{Spec{VideoCodec: "h264", BurnSubtitle: 12}, "qh0r0b12"},
		{Spec{VideoCodec: "h264", MaxHeight: 480, MaxBitrateBPS: 1_500_000, BurnSubtitle: 2}, "qh480r1500b2"},
		{Spec{VideoCodec: "h264", MaxHeight: 2160, MaxBitrateBPS: 100_000_000}, "qh2160r100000"},
		{Spec{VideoCodec: "h264", MaxHeight: 144, MaxBitrateBPS: 100_000}, "qh144r100"},
	}
	for _, c := range cases {
		if err := c.s.Validate(); err != nil {
			t.Fatalf("Validate(%+v): %v", c.s, err)
		}
		got := c.s.Token()
		if got != c.want {
			t.Errorf("Token(%+v) = %q, want %q", c.s, got, c.want)
		}
		back, err := ParseToken(got)
		if err != nil {
			t.Errorf("ParseToken(%q): %v", got, err)
			continue
		}
		if back != c.s {
			t.Errorf("ParseToken(%q) = %+v, want %+v", got, back, c.s)
		}
	}
}

func TestParseTokenRejects(t *testing.T) {
	bad := []string{
		"qh0720r1",                     // leading zero in height
		"qh720r1b0",                    // b0: burn-in is omitted, not zero
		"qz720r1",                      // unknown codec letter
		"qh720",                        // no r
		"qh-1r1",                       // sign
		"qh720r1b",                     // empty burn-in track
		"qh99999999999999999999r1",     // height overflows int
		"qh720r99999999999999999999",   // bitrate overflows the 32-bit field
		"qh720r2305843009213693952",    // 2^64/8: K*1000 wraps uint64 to 0, a valid spec, if K is parsed as 64-bit
		"qh0720r3000",                  // leading zero, otherwise a valid spec
		"qh720r03000",                  // same, bitrate
		"qh720r3000b01",                // same, burn-in track
		"qh00r0",                       // 00 for height
		"qh720r00",                     // 00 for bitrate
		"qh720r01",                     // leading zero in bitrate
		"qh720r1b01",                   // leading zero in burn-in track
		"qh720r1b99999999999999999999", // burn-in track overflows int
		"qh720r1r2",                    // second r
		"qh720r-1",                     // sign in bitrate
		"qh721r1",                      // odd height fails Validate
		"qh720r99999999",               // above 100 Mbps fails Validate
		"qh720r50",                     // below 100 kbps fails Validate
		"qhr1",                         // empty height
		"qh720rb1",                     // empty bitrate
		"",                             // empty
		"q",                            // too short
		"x720r1",                       // missing q
	}
	for _, tok := range bad {
		if s, err := ParseToken(tok); err == nil {
			t.Errorf("ParseToken(%q) = %+v, want error", tok, s)
		}
	}
}

func TestValidate(t *testing.T) {
	valid := []Spec{
		{VideoCodec: "h264"},
		{VideoCodec: "h264", MaxHeight: 720, MaxBitrateBPS: 4_000_000, BurnSubtitle: 3},
	}
	for _, s := range valid {
		if err := s.Validate(); err != nil {
			t.Errorf("Validate(%+v): %v", s, err)
		}
	}
	invalid := []Spec{
		{},                                               // no codec
		{VideoCodec: "vp9"},                              // not an output codec
		{VideoCodec: "h264", MaxHeight: -2},              // negative
		{VideoCodec: "h264", MaxHeight: 143},             // below 144
		{VideoCodec: "h264", MaxHeight: 721},             // odd
		{VideoCodec: "h264", MaxHeight: 4322},            // above 4320
		{VideoCodec: "h264", MaxBitrateBPS: 1500},        // not whole kbps
		{VideoCodec: "h264", MaxBitrateBPS: 50_000},      // below 100 kbps
		{VideoCodec: "h264", MaxBitrateBPS: 100_001_000}, // above 100 Mbps
		{VideoCodec: "h264", BurnSubtitle: -1},
	}
	for _, s := range invalid {
		if err := s.Validate(); err == nil {
			t.Errorf("Validate(%+v) = nil, want error", s)
		}
	}
}

func TestOutputSize(t *testing.T) {
	cases := []struct {
		name             string
		srcW, srcH, maxH int
		wantW, wantH     int
	}{
		{"1080p to 720", 1920, 1080, 720, 1280, 720},
		{"4:3 1080 to 720", 1440, 1080, 720, 960, 720},
		{"no upscale", 720, 480, 1080, 720, 480},
		{"0 keeps source", 1920, 1080, 0, 1920, 1080},
		{"odd width rounds to even", 1000, 1080, 720, 666, 720},
		{"odd width rounds to even, 480", 1920, 1080, 480, 854, 480},
	}
	for _, c := range cases {
		w, h := OutputSize(c.srcW, c.srcH, c.maxH)
		if w != c.wantW || h != c.wantH {
			t.Errorf("%s: OutputSize(%d, %d, %d) = %dx%d, want %dx%d",
				c.name, c.srcW, c.srcH, c.maxH, w, h, c.wantW, c.wantH)
		}
	}
}

func TestLevelCodecsDefaultBitrate(t *testing.T) {
	levels := []struct {
		h    int
		want string
	}{
		{480, "4.1"}, {720, "4.1"}, {1080, "4.1"}, {1088, "4.1"}, {1090, "5.1"}, {2160, "5.1"},
	}
	for _, c := range levels {
		if got := Level(c.h); got != c.want {
			t.Errorf("Level(%d) = %q, want %q", c.h, got, c.want)
		}
	}
	codecs := []struct {
		h     int
		audio bool
		want  string
	}{
		{480, false, "avc1.640029"},
		{720, true, "avc1.640029,mp4a.40.2"},
		{1080, false, "avc1.640029"},
		{2160, true, "avc1.640033,mp4a.40.2"},
	}
	for _, c := range codecs {
		if got := CodecsAttr("h264", c.h, c.audio); got != c.want {
			t.Errorf("CodecsAttr(%d, %v) = %q, want %q", c.h, c.audio, got, c.want)
		}
	}
	bitrates := []struct {
		h    int
		want uint64
	}{
		{480, 1_500_000}, {481, 4_000_000}, {720, 4_000_000}, {721, 8_000_000},
		{1080, 8_000_000}, {1081, 20_000_000}, {2160, 20_000_000},
	}
	for _, c := range bitrates {
		if got := DefaultBitrate(c.h); got != c.want {
			t.Errorf("DefaultBitrate(%d) = %d, want %d", c.h, got, c.want)
		}
	}
}

func TestCodecTokens(t *testing.T) {
	for _, c := range []struct{ codec, tok string }{
		{"h264", "qh720r3000"}, {"hevc", "qx720r3000"}, {"av1", "qa1080r0b1"},
	} {
		got, err := ParseToken(c.tok)
		if err != nil || got.VideoCodec != c.codec || got.Token() != c.tok {
			t.Errorf("ParseToken(%q) = %+v, %v; token back %q", c.tok, got, err, got.Token())
		}
	}
	if !FMP4Only("hevc") || !FMP4Only("av1") || FMP4Only("h264") {
		t.Error("FMP4Only")
	}
	for _, c := range []struct {
		codec string
		h     int
		want  string
	}{
		{"hevc", 1080, "hvc1.1.6.L123.B0,mp4a.40.2"}, {"hevc", 2160, "hvc1.1.6.L153.B0,mp4a.40.2"},
		{"av1", 1080, "av01.0.08M.08,mp4a.40.2"}, {"av1", 2160, "av01.0.13M.08,mp4a.40.2"},
	} {
		if got := CodecsAttr(c.codec, c.h, true); got != c.want {
			t.Errorf("CodecsAttr(%s, %d) = %q, want %q", c.codec, c.h, got, c.want)
		}
	}
}
