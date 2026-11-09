package spec

import "testing"

func TestAudioTokenRoundTrip(t *testing.T) {
	cases := []struct {
		s    AudioSpec
		want string
	}{
		{AudioSpec{Codec: "aac", Channels: 6, BitrateBPS: 384_000}, "qaac6r384"},
		{AudioSpec{Codec: "aac", Channels: 2, BitrateBPS: 160_000}, "qaac2r160"},
		{AudioSpec{Codec: "eac3", Channels: 6, BitrateBPS: 640_000}, "qaec6r640"},
		{AudioSpec{Codec: "aac", Channels: 1, BitrateBPS: 32_000}, "qaac1r32"},
		{AudioSpec{Codec: "eac3", Channels: 6, BitrateBPS: 1_024_000}, "qaec6r1024"},
	}
	for _, c := range cases {
		if err := c.s.Validate(); err != nil {
			t.Fatalf("Validate(%+v): %v", c.s, err)
		}
		got := c.s.AudioToken()
		if got != c.want {
			t.Errorf("AudioToken(%+v) = %q, want %q", c.s, got, c.want)
		}
		back, err := ParseAudioToken(got)
		if err != nil {
			t.Errorf("ParseAudioToken(%q): %v", got, err)
			continue
		}
		if back != c.s {
			t.Errorf("ParseAudioToken(%q) = %+v, want %+v", got, back, c.s)
		}
	}
}

func TestParseAudioTokenRejects(t *testing.T) {
	bad := []string{
		"",
		"qa",
		"qh720r3000",        // a video token
		"qaac06r384",        // leading zero in channels
		"qaac6r0384",        // leading zero in bitrate
		"qaac0r384",         // no channels
		"qaac7r384",         // more than 6 channels
		"qaac6r31",          // below 32 kbps
		"qaac6r1025",        // above 1024 kbps
		"qaxc6r384",         // unknown codec letter
		"qaac6384",          // missing r
		"qaa6r384",          // missing c
		"qaac6r384b1",       // trailing text
		"qaac-6r384",        // sign
		"qaac6r3_84",        // separator
		"qaac6r99999999999", // overflows 32 bits
	}
	for _, tok := range bad {
		if s, err := ParseAudioToken(tok); err == nil {
			t.Errorf("ParseAudioToken(%q) = %+v, want an error", tok, s)
		}
	}
}

func TestAudioValidate(t *testing.T) {
	bad := []AudioSpec{
		{},
		{Codec: "mp3", Channels: 2, BitrateBPS: 128_000},
		{Codec: "aac", Channels: 2, BitrateBPS: 128_500}, // not a whole number of kbps
		{Codec: "aac", Channels: 2},                      // no bitrate
	}
	for _, s := range bad {
		if err := s.Validate(); err == nil {
			t.Errorf("Validate(%+v) = nil, want an error", s)
		}
	}
}
