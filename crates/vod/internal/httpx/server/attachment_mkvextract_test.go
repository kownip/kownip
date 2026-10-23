package server

// Task B4a, part 1 (external oracle): attachment-<N> serves the same bytes that
// MKVToolNix's mkvextract writes for the same attachment. The fixture is the
// att.mkv of attachmentFixture (a font attached with ffmpeg -attach). The test
// skips when mkvextract is not on PATH, and when ffmpeg is missing.

import (
	"bytes"
	"errors"
	"net/http"
	"os"
	"os/exec"
	"path/filepath"
	"testing"
)

func TestAttachmentMatchesMkvextract(t *testing.T) {
	mkvextract, err := exec.LookPath("mkvextract")
	if err != nil {
		t.Skip("mkvextract not on PATH (install MKVToolNix to run this check)")
	}
	dir, font := attachmentFixture(t)
	out := filepath.Join(t.TempDir(), "extracted.ttf")

	// mkvextract numbers attachments from 1, so attachment-0 is ID 1. Exit 1 is
	// a warning, which still writes the file; anything else is a failure.
	cmd := exec.Command(mkvextract, "attachments", filepath.Join(dir, "att.mkv"), "1:"+out)
	msg, err := cmd.CombinedOutput()
	var exit *exec.ExitError
	if err != nil && !(errors.As(err, &exit) && exit.ExitCode() == 1) {
		t.Fatalf("mkvextract: %v: %s", err, msg)
	}
	if len(msg) > 0 {
		t.Logf("mkvextract output: %s", msg)
	}
	want, err := os.ReadFile(out)
	if err != nil {
		t.Fatal(err)
	}
	if !bytes.Equal(want, font) {
		t.Fatalf("mkvextract wrote %d bytes, not the %d-byte font attached by ffmpeg", len(want), len(font))
	}

	rig := newAttachmentRig(t, dir)
	for _, prefix := range attachmentPrefixes {
		rec := rig.serve(http.MethodGet, "/"+prefix+"/att.mkv/attachment-0", "")
		if rec.Code != http.StatusOK {
			t.Fatalf("%s: status %d: %s", prefix, rec.Code, rec.Body.String())
		}
		if !bytes.Equal(rec.Body.Bytes(), want) {
			t.Errorf("%s: served %d bytes, mkvextract wrote %d; they differ", prefix, rec.Body.Len(), len(want))
		}
	}
}
