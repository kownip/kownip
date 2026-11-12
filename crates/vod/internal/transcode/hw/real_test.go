package hw

import (
	"context"
	"os"
	"os/exec"
	"testing"

	"github.com/kownip/vod/internal/transcode/ffargs"
)

// HG3 (probe form), real hardware: VOD_HW names the backend to run for real. In
// `ci` it is unset and the test skips; `make check-transcode-hw HW=<b>` sets it
// and a missing backend fails (plan §12).
func TestRealBackend(t *testing.T) {
	b := os.Getenv("VOD_HW")
	if b == "" {
		t.Skip("VOD_HW not set")
	}
	ff, err := exec.LookPath(envOr("VOD_FFMPEG", "ffmpeg"))
	if err != nil {
		t.Fatal(err)
	}
	st := Probe(context.Background(), Config{FFmpeg: ff}, ffargs.Profile{Backend: ffargs.Backend(b), Device: os.Getenv("VOD_HW_DEVICE")})
	t.Logf("%+v", st)
	if !st.Usable {
		t.Fatalf("backend %s not usable: %s: %s", b, st.Reason, st.Detail)
	}
	if st.Detail != "" {
		t.Fatalf("grid not checked: %s", st.Detail)
	}
}

func envOr(k, d string) string {
	if v := os.Getenv(k); v != "" {
		return v
	}
	return d
}
