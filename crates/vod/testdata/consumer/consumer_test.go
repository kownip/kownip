// Package consumer is an out-of-module integration test for the public
// github.com/kownip/vod API (stage 8 item 7). It imports ONLY the public
// package and the standard library, so anything that needs internal/ to
// compile is a broken public API.
package consumer

import (
	"bytes"
	"context"
	"crypto/hmac"
	"crypto/sha256"
	"database/sql"
	"encoding/hex"
	"errors"
	"fmt"
	"io"
	"io/fs"
	"net/http"
	"net/http/httptest"
	"net/url"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/kownip/vod"

	_ "modernc.org/sqlite"
)

// corpusDir resolves the repository corpus, two levels above this module.
func corpusDir(t *testing.T) string {
	t.Helper()
	dir, err := filepath.Abs(filepath.Join("..", "..", "tests", "corpus", "files"))
	if err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(filepath.Join(dir, "avc_aac.mp4")); err != nil {
		t.Skipf("corpus not built: %v", err)
	}
	return dir
}

// corpusSource is a media server's own Source: the test implements the public
// interface rather than using vod.DirSource.
type corpusSource struct{ root string }

func (s corpusSource) Open(_ context.Context, id string) (vod.File, error) {
	if id == "" || id != filepath.Base(id) || id == "." || id == ".." {
		return nil, vod.ErrNotFound
	}
	f, err := os.Open(filepath.Join(s.root, id))
	if err != nil {
		if errors.Is(err, fs.ErrNotExist) {
			return nil, vod.ErrNotFound
		}
		return nil, err
	}
	st, err := f.Stat()
	if err != nil {
		_ = f.Close()
		return nil, err
	}
	return &osFile{File: f, size: st.Size(), modTime: st.ModTime()}, nil
}

type osFile struct {
	*os.File
	size    int64
	modTime time.Time
}

func (f *osFile) Size() int64        { return f.size }
func (f *osFile) ModTime() time.Time { return f.modTime }
func (f *osFile) Version() string {
	return fmt.Sprintf("%d-%d", f.size, f.modTime.UnixNano())
}

func newEngine(t *testing.T, opts vod.Options) *vod.Engine {
	t.Helper()
	e, err := vod.New(opts)
	if err != nil {
		t.Fatalf("vod.New: %v", err)
	}
	t.Cleanup(func() {
		if err := e.Close(); err != nil && !errors.Is(err, vod.ErrCloseTimeout) {
			t.Errorf("Close: %v", err)
		}
	})
	return e
}

func TestProbePublicAPI(t *testing.T) {
	e := newEngine(t, vod.Options{Source: corpusSource{root: corpusDir(t)}})

	info, err := e.Probe(context.Background(), "avc_aac_2audio.mp4")
	if err != nil {
		t.Fatalf("Probe MP4: %v", err)
	}
	if info.Container != "mp4" {
		t.Errorf("MP4 container = %q", info.Container)
	}
	var audio int
	for _, tr := range info.Tracks {
		if tr.Type == vod.TrackAudio {
			audio++
		}
	}
	if audio != 2 {
		t.Errorf("MP4 audio tracks = %d, want 2", audio)
	}

	mkv, err := e.Probe(context.Background(), "avc_aac.mkv")
	if err != nil {
		t.Fatalf("Probe MKV: %v", err)
	}
	if mkv.Container != "matroska" || len(mkv.Tracks) != 2 {
		t.Errorf("MKV info = %+v", mkv)
	}

	if _, err := e.Probe(context.Background(), "nope.mp4"); !errors.Is(err, vod.ErrNotFound) {
		t.Errorf("missing Probe error = %v, want ErrNotFound", err)
	}
}

// TestTargetsAndLocations walks every supported (protocol, packager) pair on a
// file each one can serve, asking CanServe and building the manifest path with
// Location.
func TestTargetsAndLocations(t *testing.T) {
	e := newEngine(t, vod.Options{Source: corpusSource{root: corpusDir(t)}})

	probe := func(id string) *vod.MediaInfo {
		t.Helper()
		info, err := e.Probe(context.Background(), id)
		if err != nil {
			t.Fatalf("Probe %s: %v", id, err)
		}
		return info
	}
	avc := probe("avc_aac_2audio.mp4")
	vp9 := probe("vp9_opus.mkv")

	targets := []struct {
		info *vod.MediaInfo
		tgt  vod.Target
	}{
		{avc, vod.Target{Protocol: vod.ProtocolHLS, Packager: vod.PackagerMPEGTS, Video: 1, Audio: 1, OnlySelected: true}},
		{avc, vod.Target{Protocol: vod.ProtocolHLS, Packager: vod.PackagerFMP4, Video: 1, Audio: 1, OnlySelected: true}},
		{avc, vod.Target{Protocol: vod.ProtocolDASH, Packager: vod.PackagerFMP4, Audio: 2}},
		{vp9, vod.Target{Protocol: vod.ProtocolDASH, Packager: vod.PackagerWebM}},
	}
	for _, tc := range targets {
		t.Run(string(tc.tgt.Protocol)+"+"+string(tc.tgt.Packager), func(t *testing.T) {
			verdict, err := e.CanServe(tc.info, tc.tgt)
			if err != nil {
				t.Fatalf("CanServe: %v", err)
			}
			if !verdict.OK || verdict.Mode != vod.ModeRemux {
				t.Errorf("verdict = %+v, want OK remux", verdict)
			}
			loc, err := e.Location(tc.info.ID, tc.tgt)
			if err != nil {
				t.Fatalf("Location: %v", err)
			}
			if loc == "" || strings.HasPrefix(loc, "/") {
				t.Errorf("Location = %q, want a relative path", loc)
			}
			if rec := serveLocal(t, e, "/"+loc); rec.Code != http.StatusOK {
				t.Errorf("GET /%s: status = %d", loc, rec.Code)
			}
		})
	}
}

// sign is the media server's HMAC over the item ID; the token travels in the
// query string, which vod passes through untouched.
func sign(key []byte, id string) string {
	m := hmac.New(sha256.New, key)
	_, _ = io.WriteString(m, id)
	return hex.EncodeToString(m.Sum(nil))
}

func TestAuthorizerAndMountedHandler(t *testing.T) {
	root := corpusDir(t)
	key := []byte("consumer-test-key")

	var mu sync.Mutex
	var requests []vod.RequestEvent
	var loads []vod.LoadEvent

	e := newEngine(t, vod.Options{
		Source: corpusSource{root: root},
		Authorizer: func(r *http.Request, id string) error {
			tok := r.URL.Query().Get("token")
			if tok == "" {
				return vod.ErrUnauthorized
			}
			if !hmac.Equal([]byte(tok), []byte(sign(key, id))) {
				return vod.ErrForbidden
			}
			return nil
		},
		Hooks: vod.Hooks{
			OnRequest: func(ev vod.RequestEvent) { mu.Lock(); requests = append(requests, ev); mu.Unlock() },
			OnLoad:    func(ev vod.LoadEvent) { mu.Lock(); loads = append(loads, ev); mu.Unlock() },
		},
		CloseTimeout: time.Second,
	})

	mux := http.NewServeMux()
	mux.Handle("/video/", http.StripPrefix("/video", e.Handler()))
	srv := httptest.NewServer(mux)
	defer srv.Close()

	client := srv.Client()
	token := sign(key, "avc_aac_2audio.mp4")
	masterPath := "/video/hls/avc_aac_2audio.mp4/master.m3u8"

	// No token: 401. Wrong token: 403.
	if got := doGet(t, client, srv.URL+masterPath); got.status != http.StatusUnauthorized {
		t.Errorf("no token: status = %d, want 401", got.status)
	}
	if got := doGet(t, client, srv.URL+masterPath+"?token=deadbeef"); got.status != http.StatusForbidden {
		t.Errorf("wrong token: status = %d, want 403", got.status)
	}

	// Signed master, then follow every relative URL it lists (and the media
	// playlists' own relative URLs: init and segment artifacts).
	masterURL, err := url.Parse(srv.URL + masterPath + "?token=" + token)
	if err != nil {
		t.Fatal(err)
	}
	master := doGet(t, client, masterURL.String())
	if master.status != http.StatusOK {
		t.Fatalf("master: status = %d: %s", master.status, master.body)
	}
	refs := relativeRefs(master.body)
	if len(refs) == 0 {
		t.Fatalf("master lists no relative URLs:\n%s", master.body)
	}
	fetched := 0
	for _, ref := range followRefs(t, client, masterURL, refs) {
		if ref.status != http.StatusOK {
			t.Errorf("relative URL %s: status = %d", ref.url, ref.status)
		}
		fetched++
	}
	if fetched == 0 {
		t.Fatal("no relative URL was fetched")
	}

	// A Range request on a segment also passes the Authorizer.
	segURL := srv.URL + "/video/hls/avc_aac_2audio.mp4/seg-1-v1-a1.ts?token=" + token
	req, _ := http.NewRequest(http.MethodGet, segURL, nil)
	req.Header.Set("Range", "bytes=0-99")
	resp, err := client.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	_, _ = io.Copy(io.Discard, resp.Body)
	resp.Body.Close()
	if resp.StatusCode != http.StatusPartialContent {
		t.Errorf("range segment: status = %d, want 206", resp.StatusCode)
	}

	mu.Lock()
	defer mu.Unlock()
	if len(loads) == 0 {
		t.Error("no LoadEvent collected")
	}
	var sawMaster, sawSegment bool
	for _, ev := range requests {
		if ev.Kind == "master" && ev.Status == http.StatusOK {
			sawMaster = true
		}
		if ev.Kind == "segment" && ev.Range {
			sawSegment = true
		}
	}
	if !sawMaster || !sawSegment {
		t.Errorf("hook events missing: master=%v range-segment=%v (%d events)", sawMaster, sawSegment, len(requests))
	}
}

type getResult struct {
	url    string
	status int
	body   string
}

func doGet(t *testing.T, client *http.Client, target string) getResult {
	t.Helper()
	resp, err := client.Get(target)
	if err != nil {
		t.Fatalf("GET %s: %v", target, err)
	}
	defer resp.Body.Close()
	body, err := io.ReadAll(resp.Body)
	if err != nil {
		t.Fatalf("read %s: %v", target, err)
	}
	return getResult{url: target, status: resp.StatusCode, body: string(body)}
}

// relativeRefs returns the non-comment lines of a manifest.
func relativeRefs(body string) []string {
	var out []string
	for _, line := range strings.Split(body, "\n") {
		line = strings.TrimSpace(line)
		if line == "" || strings.HasPrefix(line, "#") {
			continue
		}
		out = append(out, line)
	}
	return out
}

// followRefs fetches refs resolved against base (adding base's query token),
// and recursively fetches the URLs of any manifest they return. Depth is
// bounded so a cycle cannot hang the test.
func followRefs(t *testing.T, client *http.Client, base *url.URL, refs []string) []getResult {
	t.Helper()
	var out []getResult
	var walk func(base *url.URL, refs []string, depth int)
	walk = func(base *url.URL, refs []string, depth int) {
		for _, ref := range refs {
			u, err := url.Parse(ref)
			if err != nil {
				t.Errorf("manifest URL %q: %v", ref, err)
				continue
			}
			abs := base.ResolveReference(u)
			abs.RawQuery = base.RawQuery
			got := doGet(t, client, abs.String())
			out = append(out, got)
			if depth > 0 && strings.Contains(got.body, "#EXTM3U") {
				walk(abs, relativeRefs(got.body), depth-1)
			}
		}
	}
	walk(base, refs, 1)
	return out
}

// TestOpenURLSource proves OpenURL from outside the module, both as a File and
// behind a custom Source.
func TestOpenURLSource(t *testing.T) {
	dir := corpusDir(t)
	data, err := os.ReadFile(filepath.Join(dir, "avc_aac.mp4"))
	if err != nil {
		t.Fatal(err)
	}
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		http.ServeContent(w, r, "media.mp4", time.Unix(0, 0), bytes.NewReader(data))
	}))
	defer srv.Close()

	mediaURL := srv.URL + "/media.mp4?X-Amz-Signature=SECRET"
	f, err := vod.OpenURL(context.Background(), mediaURL, srv.Client())
	if err != nil {
		t.Fatalf("OpenURL: %v", err)
	}
	if f.Size() != int64(len(data)) {
		t.Errorf("Size = %d, want %d", f.Size(), len(data))
	}
	if f.Version() == "" {
		t.Error("Version is empty")
	}
	if err := f.Close(); err != nil {
		t.Errorf("Close: %v", err)
	}

	src := urlSource{url: mediaURL, client: srv.Client()}
	e := newEngine(t, vod.Options{Source: src, CloseTimeout: time.Second})
	if rec := serveLocal(t, e, "/hls/media.mp4/master.m3u8"); rec.Code != http.StatusOK {
		t.Fatalf("OpenURL-backed Source: status = %d", rec.Code)
	}
	if _, err := vod.OpenURL(context.Background(), "http://127.0.0.1:1/x?token=SECRET", nil); err == nil {
		t.Fatal("OpenURL to a dead server succeeded")
	} else if strings.Contains(err.Error(), "SECRET") {
		t.Errorf("OpenURL error leaked the URL: %v", err)
	}
}

type urlSource struct {
	url    string
	client *http.Client
}

func (s urlSource) Open(ctx context.Context, _ string) (vod.File, error) {
	return vod.OpenURL(ctx, s.url, s.client)
}

func serveLocal(t *testing.T, e *vod.Engine, target string) *httptest.ResponseRecorder {
	t.Helper()
	// Cancel the context as the real server would when the handler returns, so
	// the cache lease is released promptly.
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rec := httptest.NewRecorder()
	e.Handler().ServeHTTP(rec, httptest.NewRequest(http.MethodGet, target, nil).WithContext(ctx))
	return rec
}

// TestInvalidateAfterReplace proves the public invalidate path observes a
// replaced file without restarting the engine.
func TestInvalidateAfterReplace(t *testing.T) {
	dir := corpusDir(t)
	root := t.TempDir()
	if err := copyFile(filepath.Join(dir, "avc_aac.mp4"), filepath.Join(root, "item.mp4")); err != nil {
		t.Fatal(err)
	}

	var mu sync.Mutex
	loads := 0
	e := newEngine(t, vod.Options{
		Source:       corpusSource{root: root},
		CloseTimeout: time.Second,
		Hooks: vod.Hooks{OnLoad: func(vod.LoadEvent) {
			mu.Lock()
			loads++
			mu.Unlock()
		}},
	})

	before := serveLocal(t, e, "/hls/item.mp4/master.m3u8")
	if before.Code != http.StatusOK {
		t.Fatalf("before: status = %d", before.Code)
	}

	if err := copyFile(filepath.Join(dir, "hevc_aac.mp4"), filepath.Join(root, "item.mp4")); err != nil {
		t.Fatal(err)
	}
	e.Invalidate("item.mp4")

	after := serveLocal(t, e, "/hls/item.mp4/master.m3u8")
	if after.Code != http.StatusOK {
		t.Fatalf("after: status = %d", after.Code)
	}
	if before.Body.String() == after.Body.String() {
		t.Error("master body did not change after replacing the file and Invalidate")
	}
	mu.Lock()
	defer mu.Unlock()
	if loads < 2 {
		t.Errorf("load events = %d, want at least 2 (before and after Invalidate)", loads)
	}
}

func copyFile(from, to string) error {
	data, err := os.ReadFile(from)
	if err != nil {
		return err
	}
	return os.WriteFile(to, data, 0o600)
}

// TestIndexDBFromConsumer proves Options.IndexDB works from another module:
// the caller opens the database with its own driver, vod owns only the table.
func TestIndexDBFromConsumer(t *testing.T) {
	root := corpusDir(t)
	db, err := sql.Open("sqlite", filepath.Join(t.TempDir(), "index.db"))
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()

	newIndexed := func() (*vod.Engine, <-chan vod.LoadEvent) {
		loads := make(chan vod.LoadEvent, 4)
		e := newEngine(t, vod.Options{
			Source:       corpusSource{root: root},
			IndexDB:      db,
			IndexDialect: vod.IndexSQLite,
			Hooks:        vod.Hooks{OnLoad: func(ev vod.LoadEvent) { loads <- ev }},
			CloseTimeout: time.Second,
		})
		return e, loads
	}
	waitLoad := func(ch <-chan vod.LoadEvent) vod.LoadEvent {
		t.Helper()
		select {
		case ev := <-ch:
			return ev
		case <-time.After(15 * time.Second):
			t.Fatal("no load event")
			return vod.LoadEvent{}
		}
	}

	cold, coldLoads := newIndexed()
	if rec := serveLocal(t, cold, "/hls/avc_aac.mkv/master.m3u8"); rec.Code != http.StatusOK {
		t.Fatalf("cold: status = %d", rec.Code)
	}
	if ev := waitLoad(coldLoads); ev.Source != "parse" || !ev.IndexSaved {
		t.Errorf("cold load = %+v, want parse with IndexSaved", ev)
	}

	warm, warmLoads := newIndexed()
	if rec := serveLocal(t, warm, "/hls/avc_aac.mkv/master.m3u8"); rec.Code != http.StatusOK {
		t.Fatalf("warm: status = %d", rec.Code)
	}
	if ev := waitLoad(warmLoads); ev.Source != "index" {
		t.Errorf("warm load = %+v, want Source index", ev)
	}
}
