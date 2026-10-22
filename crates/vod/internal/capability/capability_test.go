package capability

import "testing"

func TestCheck(t *testing.T) {
	cases := []struct {
		protocol, packager string
		codecs             []string
		supported          bool
		served             bool
	}{
		{"hls", "fmp4", []string{"h264", "aac", "flac", "webvtt"}, true, true},
		{"hls", "fmp4", []string{"vp9"}, true, false},
		{"hls", "mpegts", []string{"h264", "aac"}, true, true},
		{"hls", "mpegts", []string{"hevc"}, true, false},
		{"hls", "mpegts", []string{"h264", "flac"}, true, false},
		{"dash", "fmp4", []string{"hevc", "eac3"}, true, true},
		// Task A1: the DASH MP4 mask now matches codecInfoFor (G2/G3).
		{"dash", "fmp4", []string{"mp3"}, true, true},
		{"dash", "fmp4", []string{"dts"}, true, true},
		{"dash", "fmp4", []string{"flac"}, true, true},
		{"dash", "fmp4", []string{"vp9"}, true, false},
		{"dash", "webm", []string{"vp9", "opus", "av1"}, true, true},
		{"dash", "webm", []string{"h264"}, true, false},
		{"hls", "webm", []string{"vp9"}, false, false},
		{"dash", "mpegts", []string{"h264"}, false, false},
		{"", "", []string{"h264"}, false, false},
	}
	for _, tc := range cases {
		supported, served := Check(tc.protocol, tc.packager, tc.codecs...)
		if supported != tc.supported || served != tc.served {
			t.Errorf("Check(%q,%q,%v) = (%v,%v), want (%v,%v)",
				tc.protocol, tc.packager, tc.codecs, supported, served, tc.supported, tc.served)
		}
	}
}

func TestValid(t *testing.T) {
	for _, target := range Targets() {
		if !Valid(string(target.Protocol), string(target.Packager)) {
			t.Errorf("Valid(%+v) = false", target)
		}
	}
	for _, pair := range [][2]string{{"hls", "webm"}, {"dash", "mpegts"}, {"auto", "fmp4"}} {
		if Valid(pair[0], pair[1]) {
			t.Errorf("Valid(%q,%q) = true, want false", pair[0], pair[1])
		}
	}
}

func TestServes(t *testing.T) {
	if !Serves("hls", "fmp4", "h264") {
		t.Error("hls+fmp4 should serve h264")
	}
	if Serves("hls", "mpegts", "hevc") {
		t.Error("hls+mpegts must not promise HEVC")
	}
	if Serves("dash", "webm", "flac") {
		t.Error("dash+webm must not promise FLAC")
	}
}

func TestEntriesSortedAndComplete(t *testing.T) {
	entries := Entries()
	if len(entries) == 0 {
		t.Fatal("no entries")
	}
	seen := map[Target][]string{}
	for i, e := range entries {
		seen[e.Target] = append(seen[e.Target], e.Codec)
		if i > 0 {
			p := entries[i-1]
			if p.Target.Protocol > e.Target.Protocol ||
				(p.Target.Protocol == e.Target.Protocol && p.Target.Packager > e.Target.Packager) ||
				(p.Target == e.Target && p.Codec >= e.Codec) {
				t.Fatalf("entries not sorted at %d: %+v then %+v", i, p, e)
			}
		}
	}
	for _, target := range Targets() {
		if len(seen[target]) == 0 {
			t.Errorf("target %+v has no entries", target)
		}
		for _, codec := range seen[target] {
			if !Serves(string(target.Protocol), string(target.Packager), codec) {
				t.Errorf("entry %+v/%s not served by the table", target, codec)
			}
		}
	}
}

func TestImageBasedSubtitle(t *testing.T) {
	for _, name := range []string{"pgs", "hdmv_pgs_subtitle", "dvdsub", "vobsub", "dvb_subtitle"} {
		if !ImageBasedSubtitle(name) {
			t.Errorf("ImageBasedSubtitle(%q) = false", name)
		}
	}
	for _, name := range []string{"webvtt", "srt", "subrip", "ass", "mov_text", ""} {
		if ImageBasedSubtitle(name) {
			t.Errorf("ImageBasedSubtitle(%q) = true", name)
		}
	}
}
