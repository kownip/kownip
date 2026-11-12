package main

import (
	"bytes"
	"strings"
	"testing"

	"github.com/kownip/vod"
)

func TestFormatHWReport(t *testing.T) {
	got := formatHWReport(vod.HWTestReport{OS: "linux", Arch: "amd64", FFmpeg: "ffmpeg version 8",
		Backends: []vod.HWBackendStatus{
			{Name: "qsv", Usable: true, Speed: 6.5, FirstSegment: 1.2},
			{Name: "nvenc", Experimental: true, Reason: "device_missing", Detail: "No such file"},
			{Name: "software", Usable: true, Speed: 13},
		}})
	for _, w := range []string{"linux/amd64", "ffmpeg version 8", "qsv", "6.5x", "experimental", "device_missing", "No such file"} {
		if !strings.Contains(got, w) {
			t.Errorf("report lacks %q:\n%s", w, got)
		}
	}
}

func TestHWTestUsage(t *testing.T) {
	var out, errOut bytes.Buffer
	if code := hwtestMain([]string{"-ffmpeg", "/nonexistent/ffmpeg"}, &out, &errOut); code != 2 {
		t.Errorf("missing ffmpeg: exit %d, want 2", code)
	}
	if code := hwtestMain([]string{"-bogus"}, &out, &errOut); code != 2 {
		t.Errorf("bad flag: exit %d, want 2", code)
	}
}
