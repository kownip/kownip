package server

// Task B4a, part 2: attachment-<N> serves a Matroska attachment payload under
// all three prefixes. The fixture is muxed by ffmpeg, as the subtitle fixtures
// in internal/mkv are; the test skips when ffmpeg is missing.

import (
	"bytes"
	"context"
	"io"
	"log/slog"
	"net/http"
	"net/http/httptest"
	"os"
	"os/exec"
	"path/filepath"
	"strconv"
	"testing"

	"github.com/kownip/vod/internal/httpx"
	"github.com/kownip/vod/internal/mkv"
	"github.com/kownip/vod/internal/source"
	"github.com/kownip/vod/internal/verr"
)

// attachmentFont is the first attachment's payload: 300 KiB of bytes that are
// not a repeating pattern, so a range read at the wrong offset cannot pass.
func attachmentFont() []byte {
	b := make([]byte, 300<<10)
	for i := range b {
		b[i] = byte(i*31 + i>>8)
	}
	return b
}

// attachmentFixture writes into a fresh directory: att.mkv (a font and a blob
// attached, plus a short H.264 clip), plain.mp4 (the same clip without
// attachments) and junk.mkv (not Matroska at all). It returns the directory and
// the font payload that att.mkv's attachment-0 must reproduce.
func attachmentFixture(t *testing.T) (dir string, font []byte) {
	t.Helper()
	ffmpeg, err := exec.LookPath("ffmpeg")
	if err != nil {
		t.Skip("ffmpeg not on PATH")
	}
	dir = t.TempDir()
	font = attachmentFont()
	write := func(name string, data []byte) string {
		path := filepath.Join(dir, name)
		if err := os.WriteFile(path, data, 0o644); err != nil {
			t.Fatal(err)
		}
		return path
	}
	fontPath := write("font.ttf", font)
	blobPath := write("blob.bin", []byte("not a font"))
	clip := []string{"-v", "error", "-y",
		"-f", "lavfi", "-i", "testsrc=size=160x90:rate=10:duration=1",
		"-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p"}
	mkv := append(append([]string{}, clip...),
		"-attach", fontPath, "-metadata:s:t:0", "mimetype=font/ttf",
		"-attach", blobPath, "-metadata:s:t:1", "mimetype=application/x-blob",
		filepath.Join(dir, "att.mkv"))
	if out, err := exec.Command(ffmpeg, mkv...).CombinedOutput(); err != nil {
		t.Skipf("ffmpeg cannot mux the attachment fixture (%v): %s", err, out)
	}
	mp4 := append(append([]string{}, clip...), filepath.Join(dir, "plain.mp4"))
	if out, err := exec.Command(ffmpeg, mp4...).CombinedOutput(); err != nil {
		t.Skipf("ffmpeg cannot mux the mp4 fixture (%v): %s", err, out)
	}
	write("junk.mkv", []byte("definitely not matroska"))
	return dir, font
}

// attachmentRig serves one directory through the HTTP handler and records
// what the hooks saw: the Authorizer's calls and every RequestEvent.
type attachmentRig struct {
	handler http.Handler
	authErr error // what the Authorizer answers; nil allows
	authIDs []string
	events  []httpx.RequestEvent
}

func newAttachmentRig(t *testing.T, dir string) *attachmentRig {
	t.Helper()
	engine, err := httpx.NewEngine(source.DirSource{Root: dir}, 4000)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = engine.Close() })
	return newRigOver(engine)
}

// newRigOver serves an engine the caller built and owns (and closes).
func newRigOver(engine *httpx.Engine) *attachmentRig {
	rig := &attachmentRig{}
	cfg := Config{
		Authorize: func(r *http.Request, id string) error {
			rig.authIDs = append(rig.authIDs, id)
			return rig.authErr
		},
		OnRequest: func(ev httpx.RequestEvent) { rig.events = append(rig.events, ev) },
	}
	rig.handler = NewWithConfig(engine, slog.New(slog.NewTextHandler(io.Discard, nil)), cfg).Mux()
	return rig
}

func (rig *attachmentRig) serve(method, target, rangeHeader string) *httptest.ResponseRecorder {
	// The lease LoadAsset takes lasts as long as the request context, and
	// Engine.Close waits for every lease: cancel it once the request is served.
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	req := httptest.NewRequestWithContext(ctx, method, target, nil)
	if rangeHeader != "" {
		req.Header.Set("Range", rangeHeader)
	}
	rec := httptest.NewRecorder()
	rig.handler.ServeHTTP(rec, req)
	return rec
}

var attachmentPrefixes = []string{"hls", "hlsfmp4", "dash"}

// TestAttachmentBody pins the 200 response under every prefix: the payload
// byte for byte, its Matroska Content-Type, and one RequestEvent of Kind
// "attachment" per request.
func TestAttachmentBody(t *testing.T) {
	dir, font := attachmentFixture(t)
	rig := newAttachmentRig(t, dir)
	for _, prefix := range attachmentPrefixes {
		rec := rig.serve(http.MethodGet, "/"+prefix+"/att.mkv/attachment-0", "")
		if rec.Code != http.StatusOK {
			t.Fatalf("%s: status %d: %s", prefix, rec.Code, rec.Body.String())
		}
		if got := rec.Header().Get("Content-Type"); got != "font/ttf" {
			t.Errorf("%s: Content-Type = %q, want font/ttf", prefix, got)
		}
		if got := rec.Header().Get("Content-Length"); got != strconv.Itoa(len(font)) {
			t.Errorf("%s: Content-Length = %q, want %d", prefix, got, len(font))
		}
		if !bytes.Equal(rec.Body.Bytes(), font) {
			t.Errorf("%s: body is %d bytes, not the %d-byte payload", prefix, rec.Body.Len(), len(font))
		}
	}

	// The second attachment keeps its own type: the index selects the payload.
	rec := rig.serve(http.MethodGet, "/dash/att.mkv/attachment-1", "")
	if rec.Code != http.StatusOK || rec.Body.String() != "not a font" {
		t.Fatalf("attachment-1: status %d body %q", rec.Code, rec.Body.String())
	}
	if got := rec.Header().Get("Content-Type"); got != "application/x-blob" {
		t.Errorf("attachment-1: Content-Type = %q, want application/x-blob", got)
	}

	if len(rig.events) != len(attachmentPrefixes)+1 {
		t.Fatalf("got %d events, want %d", len(rig.events), len(attachmentPrefixes)+1)
	}
	for _, ev := range rig.events {
		if ev.Kind != "attachment" || ev.ID != "att.mkv" || ev.Segment != 0 || ev.Range {
			t.Errorf("event %+v: want Kind attachment, ID att.mkv, no segment, no range", ev)
		}
	}
	if last := rig.events[len(rig.events)-1]; last.Status != http.StatusOK || last.Bytes != int64(len("not a font")) {
		t.Errorf("last event status %d bytes %d", last.Status, last.Bytes)
	}
}

// TestAttachmentRange serves a byte range as 206 with exactly those bytes. Only
// the bytes asked for are sent; the Content-Range carries the whole size.
func TestAttachmentRange(t *testing.T) {
	dir, font := attachmentFixture(t)
	rig := newAttachmentRig(t, dir)
	n := len(font)
	cases := []struct {
		header     string
		start, end int
	}{
		{"bytes=100-199", 100, 199},
		{"bytes=-16", n - 16, n - 1},
		{"bytes=" + strconv.Itoa(n-10) + "-", n - 10, n - 1},
		{"bytes=0-0", 0, 0},
	}
	for _, c := range cases {
		rec := rig.serve(http.MethodGet, "/hls/att.mkv/attachment-0", c.header)
		if rec.Code != http.StatusPartialContent {
			t.Fatalf("Range %s: status %d", c.header, rec.Code)
		}
		want := font[c.start : c.end+1]
		if !bytes.Equal(rec.Body.Bytes(), want) {
			t.Errorf("Range %s: body is %d bytes, not font[%d:%d]", c.header, rec.Body.Len(), c.start, c.end+1)
		}
		wantRange := "bytes " + strconv.Itoa(c.start) + "-" + strconv.Itoa(c.end) + "/" + strconv.Itoa(n)
		if got := rec.Header().Get("Content-Range"); got != wantRange {
			t.Errorf("Range %s: Content-Range = %q, want %q", c.header, got, wantRange)
		}
		if got := rec.Header().Get("Content-Type"); got != "font/ttf" {
			t.Errorf("Range %s: Content-Type = %q, want font/ttf", c.header, got)
		}
	}
	if last := rig.events[len(rig.events)-1]; last.Status != http.StatusPartialContent || !last.Range {
		t.Errorf("range event = %+v, want status 206 with Range set", last)
	}

	// A range that starts past the payload is the standard 416, not a 404.
	rec := rig.serve(http.MethodGet, "/hls/att.mkv/attachment-0", "bytes="+strconv.Itoa(n)+"-")
	if rec.Code != http.StatusRequestedRangeNotSatisfiable {
		t.Errorf("past-end range: status %d, want 416", rec.Code)
	}
}

// TestAttachmentHead answers HEAD with the GET headers and no body.
func TestAttachmentHead(t *testing.T) {
	dir, font := attachmentFixture(t)
	rig := newAttachmentRig(t, dir)
	rec := rig.serve(http.MethodHead, "/hlsfmp4/att.mkv/attachment-0", "")
	if rec.Code != http.StatusOK || rec.Body.Len() != 0 {
		t.Fatalf("HEAD: status %d, %d body bytes", rec.Code, rec.Body.Len())
	}
	if got := rec.Header().Get("Content-Length"); got != strconv.Itoa(len(font)) {
		t.Errorf("HEAD: Content-Length = %q, want %d", got, len(font))
	}
}

// TestAttachment404s covers the not-found class: an index out of range, a
// non-numeric index, an MP4 asset, and a file that is not Matroska. The last
// two must answer 404, never 500.
func TestAttachment404s(t *testing.T) {
	dir, _ := attachmentFixture(t)
	rig := newAttachmentRig(t, dir)
	for _, target := range []string{
		"/hls/att.mkv/attachment-2",
		"/hls/att.mkv/attachment-99999999999999999999",
		"/hls/att.mkv/attachment-x",
		"/hls/plain.mp4/attachment-0",
		"/dash/plain.mp4/attachment-0",
		"/hls/junk.mkv/attachment-0",
	} {
		if rec := rig.serve(http.MethodGet, target, ""); rec.Code != http.StatusNotFound {
			t.Errorf("%s: status %d, want 404 (%s)", target, rec.Code, rec.Body.String())
		}
	}
}

// TestAttachmentAuthorizer runs the Authorizer on the attachment route and
// honours its refusal: the status follows the error class and the payload is
// never sent.
func TestAttachmentAuthorizer(t *testing.T) {
	dir, font := attachmentFixture(t)
	rig := newAttachmentRig(t, dir)

	rig.authErr = verr.ErrForbidden
	rec := rig.serve(http.MethodGet, "/dash/att.mkv/attachment-0", "")
	if rec.Code != http.StatusForbidden {
		t.Errorf("denied: status %d, want 403", rec.Code)
	}
	if bytes.Contains(rec.Body.Bytes(), font[:64]) {
		t.Error("denied: payload leaked into the response")
	}
	if len(rig.authIDs) != 1 || rig.authIDs[0] != "att.mkv" {
		t.Errorf("Authorizer saw %v, want [att.mkv]", rig.authIDs)
	}
	if last := rig.events[len(rig.events)-1]; last.Status != http.StatusForbidden || last.Kind != "attachment" || last.Err == nil {
		t.Errorf("denied event = %+v, want status 403, Kind attachment, Err set", last)
	}

	rig.authErr = verr.ErrUnauthorized
	if rec := rig.serve(http.MethodGet, "/hls/att.mkv/attachment-0", ""); rec.Code != http.StatusUnauthorized {
		t.Errorf("unauthorized: status %d, want 401", rec.Code)
	}

	rig.authErr = nil
	if rec := rig.serve(http.MethodGet, "/hls/att.mkv/attachment-0", ""); rec.Code != http.StatusOK {
		t.Errorf("allowed: status %d, want 200", rec.Code)
	}
}

// TestAttachmentCorpusFont serves the font of the built corpus file
// avc_aac_meta.mkv (muxed by ffmpeg with -attach) and compares it with the
// tracked source. The index is found by name, not assumed. It skips when the
// corpus is not built (make -C tests corpus).
func TestAttachmentCorpusFont(t *testing.T) {
	corpus, err := filepath.Abs("../../../tests/corpus")
	if err != nil {
		t.Fatal(err)
	}
	meta := filepath.Join(corpus, "files", "avc_aac_meta.mkv")
	f, err := os.Open(meta)
	if err != nil {
		t.Skipf("corpus not built (%v); run: make -C tests corpus", err)
	}
	defer f.Close()
	st, err := f.Stat()
	if err != nil {
		t.Fatal(err)
	}
	index := -1
	for _, a := range mkv.ReadExtra(f, st.Size()).Attachments {
		if a.Name == "tiny.ttf" {
			index = a.Index
		}
	}
	if index < 0 {
		t.Fatal("avc_aac_meta.mkv has no tiny.ttf attachment")
	}
	want, err := os.ReadFile(filepath.Join(corpus, "src", "tiny.ttf"))
	if err != nil {
		t.Fatal(err)
	}
	rig := newAttachmentRig(t, filepath.Join(corpus, "files"))
	rec := rig.serve(http.MethodGet, "/hls/avc_aac_meta.mkv/attachment-"+strconv.Itoa(index), "")
	if rec.Code != http.StatusOK {
		t.Fatalf("status %d: %s", rec.Code, rec.Body.String())
	}
	if !bytes.Equal(rec.Body.Bytes(), want) {
		t.Errorf("corpus font: body is %d bytes, source is %d", rec.Body.Len(), len(want))
	}
	if got := rec.Header().Get("Content-Type"); got != "font/ttf" {
		t.Errorf("corpus font: Content-Type = %q, want font/ttf", got)
	}
}

// TestAttachmentNotInManifests checks that the attachment route is never
// listed: the manifests of the same asset name no attachment-N URL.
func TestAttachmentNotInManifests(t *testing.T) {
	dir, _ := attachmentFixture(t)
	rig := newAttachmentRig(t, dir)
	for _, target := range []string{
		"/hls/att.mkv/master.m3u8",
		"/hls/att.mkv/index-v1-a1.m3u8",
		"/dash/att.mkv/manifest.mpd",
	} {
		rec := rig.serve(http.MethodGet, target, "")
		if rec.Code != http.StatusOK {
			t.Fatalf("%s: status %d", target, rec.Code)
		}
		if bytes.Contains(rec.Body.Bytes(), []byte("attachment-")) {
			t.Errorf("%s lists an attachment URL", target)
		}
	}
}
