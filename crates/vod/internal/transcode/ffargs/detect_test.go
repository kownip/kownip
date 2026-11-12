package ffargs

import (
	"context"
	"os/exec"
	"strings"
	"testing"
)

func TestDetectInstalledFFmpeg(t *testing.T) {
	ffmpeg, err := exec.LookPath("ffmpeg")
	if err != nil {
		t.Skip("ffmpeg not installed")
	}
	info, err := Detect(context.Background(), ffmpeg)
	if err != nil {
		t.Fatalf("Detect: %v", err)
	}
	if info.Version == "" {
		t.Error("Version is empty")
	}
	if !info.Encoders["libx264"] {
		t.Error("libx264 encoder not reported")
	}
	if err := info.Require(); err != nil {
		t.Errorf("Require: %v", err)
	}
}

func TestRequireNamesMissing(t *testing.T) {
	info := Info{
		Encoders: map[string]bool{"aac": true},
		Filters:  map[string]bool{"scale": true},
	}
	err := info.Require()
	if err == nil {
		t.Fatal("Require passed without libx264, overlay and format")
	}
	for _, want := range []string{"libx264", "overlay", "format"} {
		if !strings.Contains(err.Error(), want) {
			t.Errorf("Require error %q does not name %s", err, want)
		}
	}
	if strings.Contains(err.Error(), "aac") || strings.Contains(err.Error(), "scale") {
		t.Errorf("Require error %q names a component that is present", err)
	}
}

// Debian's ffmpeg 7.1 prints the filter list with no line of dashes under the
// legend (found on a Proxmox host running the B8 hardware gate).
func TestNamesWithoutSeparator(t *testing.T) {
	listing := "Filters:\n  T.. = Timeline support\n  A = Audio input/output\n  | = Source or sink filter\n" +
		" TSC aap               AA->A      Apply Affine Projection.\n ..C scale             V->V       Scale.\n"
	got := names(listing)
	if !got["scale"] || !got["aap"] || len(got) != 2 {
		t.Errorf("names = %v", got)
	}
	withDashes := "Encoders:\n V..... = Video\n ------\n V....D libx264   H.264\n"
	if g := names(withDashes); !g["libx264"] || len(g) != 1 {
		t.Errorf("names = %v", g)
	}
}
