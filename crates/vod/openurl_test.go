package vod_test

// Stage 8 item 4: OpenURL wraps the ranged-HTTP File, exports
// ErrRangeUnsupported, and never leaks the URL (a bearer credential) into an
// error string or a log line.

import (
	"bytes"
	"context"
	"errors"
	"log/slog"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/kownip/vod"
)

// fileServer serves one corpus file with Go's Range support.
func fileServer(t *testing.T, name string) *httptest.Server {
	t.Helper()
	path := filepath.Join(snapshotCorpusDir(t), name)
	data, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		http.ServeContent(w, r, name, testModTime, bytes.NewReader(data))
	}))
	t.Cleanup(srv.Close)
	return srv
}

var testModTime = mustParseTime()

func mustParseTime() (t time.Time) {
	// A fixed Last-Modified makes Version deterministic across runs.
	return time.Date(2026, 10, 21, 12, 0, 0, 0, time.UTC)
}

// urlSource is the media-server pattern docs/api.md §1 describes: map an ID to
// a URL and return OpenURL.
type urlSource struct {
	url    string
	client *http.Client
}

func (s urlSource) Open(ctx context.Context, _ string) (vod.File, error) {
	return vod.OpenURL(ctx, s.url, s.client)
}

func TestOpenURLServes(t *testing.T) {
	srv := fileServer(t, "avc_aac.mp4")
	const secret = "token=SECRET-TOKEN-123"
	f, err := vod.OpenURL(context.Background(), srv.URL+"/media.mp4?"+secret, srv.Client())
	if err != nil {
		t.Fatalf("OpenURL: %v", err)
	}
	defer f.Close()

	want, err := os.ReadFile(filepath.Join("tests", "corpus", "files", "avc_aac.mp4"))
	if err != nil {
		t.Fatal(err)
	}
	if f.Size() != int64(len(want)) {
		t.Errorf("Size = %d, want %d", f.Size(), len(want))
	}
	if f.Version() == "" {
		t.Error("Version is empty")
	}
	buf := make([]byte, 32)
	if _, err := f.ReadAt(buf, 0); err != nil {
		t.Fatalf("ReadAt: %v", err)
	}
	if !bytes.Equal(buf, want[:32]) {
		t.Error("ReadAt bytes differ from the source")
	}

	// The File really works as a Source for the engine.
	var logs bytes.Buffer
	e := newEngine(t, vod.Options{
		Source: urlSource{url: srv.URL + "/media.mp4?" + secret, client: srv.Client()},
		Logger: slog.New(slog.NewTextHandler(&logs, nil)),
	})
	rec := get(t, e.Handler(), "/hls/media.mp4/master.m3u8")
	if rec.Code != http.StatusOK {
		t.Fatalf("served status = %d, want 200", rec.Code)
	}
	if strings.Contains(logs.String(), "SECRET-TOKEN-123") || strings.Contains(logs.String(), "token=") {
		t.Errorf("log line leaked the URL credential:\n%s", logs.String())
	}
}

func TestOpenURLRangeUnsupported(t *testing.T) {
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		// Ignore Range: always a full 200, which OpenURL must refuse.
		w.WriteHeader(http.StatusOK)
		_, _ = w.Write(make([]byte, 128))
	}))
	defer srv.Close()

	_, err := vod.OpenURL(context.Background(), srv.URL+"/media.mp4?token=SECRET-TOKEN-123", srv.Client())
	if !errors.Is(err, vod.ErrRangeUnsupported) {
		t.Fatalf("error = %v, want ErrRangeUnsupported", err)
	}
	if strings.Contains(err.Error(), "SECRET-TOKEN-123") || strings.Contains(err.Error(), "token=") {
		t.Errorf("error leaked the URL credential: %v", err)
	}
}

// TestOpenURLErrorsHideTheURL covers every failure path that once formatted the
// *url.Error or the query string.
func TestOpenURLErrorsHideTheURL(t *testing.T) {
	const secret = "SECRET-TOKEN-123"
	notFound := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		http.Error(w, "no", http.StatusNotFound)
	}))
	defer notFound.Close()

	cases := []struct {
		name string
		url  string
	}{
		{"404", notFound.URL + "/missing.mp4?token=" + secret},
		{"malformed", "://bad url?token=" + secret},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			_, err := vod.OpenURL(context.Background(), tc.url, notFound.Client())
			if err == nil {
				t.Fatal("OpenURL succeeded")
			}
			msg := err.Error()
			if strings.Contains(msg, secret) || strings.Contains(msg, "token=") || strings.Contains(msg, notFound.URL) {
				t.Errorf("error leaked the URL or its token: %v", err)
			}
		})
	}
}

func TestErrRangeUnsupportedIsExported(t *testing.T) {
	if vod.ErrRangeUnsupported == nil || vod.ErrRangeUnsupported.Error() == "" {
		t.Error("ErrRangeUnsupported is not a usable sentinel")
	}
}
