// Transcode HTTP behaviour (B6, plan §7.7 and §8). The Manager runs with a
// fake starter and a fake loopback registration: the test plays ffmpeg, so the
// status mapping, the wait, the headers and the request events are exercised
// without a process. The real-ffmpeg check lives in transcode_ffmpeg_test.go.
package server

import (
	"context"
	"errors"
	"io"
	"log"
	"log/slog"
	"net/http"
	"net/http/httptest"
	"os"
	"os/exec"
	"path/filepath"
	"strconv"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/kownip/vod/internal/httpx"
	"github.com/kownip/vod/internal/source"
	"github.com/kownip/vod/internal/transcode/loopback"
	"github.com/kownip/vod/internal/transcode/proc"
	"github.com/kownip/vod/internal/transcode/session"
	"github.com/kownip/vod/internal/transcode/store"
	"github.com/kownip/vod/internal/verr"
)

// transcodeCorpus is the repository corpus directory. Tests fail when it is
// absent: only a missing ffmpeg may skip.
func transcodeCorpus(t *testing.T) string {
	t.Helper()
	dir, err := filepath.Abs(filepath.Join("..", "..", "..", "tests", "corpus", "files"))
	if err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(filepath.Join(dir, "avc_aac.mp4")); err != nil {
		t.Fatalf("corpus missing: %v", err)
	}
	return dir
}

// fakeRun is one registration with the fake loopback. The test calls upload in
// ffmpeg's place; an upload after unregister answers 404 like the real server.
type fakeRun struct {
	onUpload loopback.UploadFunc
	run      loopback.Run
	mu       sync.Mutex
	gone     bool
}

func (f *fakeRun) upload(name string, body io.Reader) int {
	f.mu.Lock()
	gone := f.gone
	f.mu.Unlock()
	if gone {
		return http.StatusNotFound
	}
	return f.onUpload(name, body)
}

type fakeRegistrar struct {
	mu   sync.Mutex
	runs []*fakeRun
}

func (r *fakeRegistrar) Register(_ loopback.File, _ time.Time, onUpload loopback.UploadFunc) (loopback.Run, func()) {
	r.mu.Lock()
	defer r.mu.Unlock()
	n := len(r.runs) + 1
	run := loopback.Run{
		InputURL:   "http://127.0.0.1:9/in/tok" + strconv.Itoa(n),
		OutputBase: "http://127.0.0.1:9/out/tok" + strconv.Itoa(n),
	}
	fr := &fakeRun{onUpload: onUpload, run: run}
	r.runs = append(r.runs, fr)
	return run, func() {
		fr.mu.Lock()
		fr.gone = true
		fr.mu.Unlock()
	}
}

func (r *fakeRegistrar) count() int {
	r.mu.Lock()
	defer r.mu.Unlock()
	return len(r.runs)
}

func (r *fakeRegistrar) get(i int) *fakeRun {
	r.mu.Lock()
	defer r.mu.Unlock()
	return r.runs[i]
}

// fakeProc is a process the test controls through finish.
type fakeProc struct {
	done    chan struct{}
	mu      sync.Mutex
	err     error
	stderr  string
	stopped int
}

func (p *fakeProc) finish(err error, stderr string) {
	p.mu.Lock()
	defer p.mu.Unlock()
	select {
	case <-p.done:
		return
	default:
	}
	p.err = err
	p.stderr = stderr
	close(p.done)
}

func (p *fakeProc) Wait() error {
	<-p.done
	p.mu.Lock()
	defer p.mu.Unlock()
	return p.err
}

func (p *fakeProc) Stop(time.Duration) error {
	p.mu.Lock()
	p.stopped++
	p.mu.Unlock()
	p.finish(errors.New("signal: terminated"), "")
	return nil
}

func (p *fakeProc) Pause() error  { return nil }
func (p *fakeProc) Resume() error { return nil }
func (p *fakeProc) Pid() int      { return 1 }
func (p *fakeProc) StderrTail() string {
	p.mu.Lock()
	defer p.mu.Unlock()
	return p.stderr
}

type fakeStarter struct {
	mu       sync.Mutex
	starts   int
	startErr error
	procs    []*fakeProc
}

func (s *fakeStarter) Start(context.Context, []string, string) (proc.Process, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.startErr != nil {
		return nil, s.startErr
	}
	p := &fakeProc{done: make(chan struct{})}
	s.starts++
	s.procs = append(s.procs, p)
	return p, nil
}

func (s *fakeStarter) startCount() int {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.starts
}

func (s *fakeStarter) proc(i int) *fakeProc {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.procs[i]
}

func testLogger() *slog.Logger {
	return slog.New(slog.NewTextHandler(io.Discard, nil))
}

// transcodeRig serves one directory with a real session Manager over fakes.
type transcodeRig struct {
	t       *testing.T
	engine  *httpx.Engine
	handler http.Handler
	mgr     *session.Manager
	reg     *fakeRegistrar
	starter *fakeStarter
	authErr error

	mu     sync.Mutex
	events []httpx.RequestEvent
}

func newTranscodeRig(t *testing.T, dir string, cfg session.Config) *transcodeRig {
	t.Helper()
	engine, err := httpx.NewEngine(source.DirSource{Root: dir}, 4000)
	if err != nil {
		t.Fatal(err)
	}
	reg := &fakeRegistrar{}
	starter := &fakeStarter{}
	cache, err := store.New(store.Config{Storage: "memory", Logger: testLogger()})
	if err != nil {
		t.Fatal(err)
	}
	cfg.FFmpeg = "ffmpeg"
	cfg.Cache = cache
	cfg.Loopback = reg
	cfg.Starter = starter
	if cfg.Logger == nil {
		cfg.Logger = testLogger()
	}
	mgr, err := session.New(cfg)
	if err != nil {
		t.Fatal(err)
	}
	rig := &transcodeRig{t: t, engine: engine, mgr: mgr, reg: reg, starter: starter}
	rig.handler = NewWithConfig(engine, log.New(io.Discard, "", 0), Config{
		Authorize: func(*http.Request, string) error { return rig.authErr },
		OnRequest: func(ev httpx.RequestEvent) {
			rig.mu.Lock()
			rig.events = append(rig.events, ev)
			rig.mu.Unlock()
		},
		Transcode: mgr,
	}).Mux()
	t.Cleanup(func() {
		ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
		defer cancel()
		_ = mgr.Close(ctx)
		_ = engine.Close()
		_ = cache.Close()
	})
	return rig
}

func (r *transcodeRig) serve(method, target, rangeHeader string) *httptest.ResponseRecorder {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	req := httptest.NewRequestWithContext(ctx, method, target, nil)
	if rangeHeader != "" {
		req.Header.Set("Range", rangeHeader)
	}
	rec := httptest.NewRecorder()
	r.handler.ServeHTTP(rec, req)
	return rec
}

func (r *transcodeRig) waitStarts(n int) {
	r.t.Helper()
	deadline := time.Now().Add(5 * time.Second)
	for r.starter.startCount() < n {
		if time.Now().After(deadline) {
			r.t.Fatalf("waited for %d starts, have %d (%d registrations)", n, r.starter.startCount(), r.reg.count())
		}
		time.Sleep(time.Millisecond)
	}
}

func (r *transcodeRig) lastEvent() httpx.RequestEvent {
	r.mu.Lock()
	defer r.mu.Unlock()
	return r.events[len(r.events)-1]
}

// TestTranscodeSegmentServes plays ffmpeg through the fake loopback: the
// handler waits for the upload, then streams the segment from the cache with
// no validator headers.
func TestTranscodeSegmentServes(t *testing.T) {
	rig := newTranscodeRig(t, transcodeCorpus(t), session.Config{SegmentTimeout: 5 * time.Second})
	done := make(chan *httptest.ResponseRecorder, 1)
	go func() { done <- rig.serve(http.MethodGet, "/hls/avc_aac.mp4/seg-1-v1-a1-qh0r0.ts", "") }()
	rig.waitStarts(1)
	if code := rig.reg.get(0).upload("seg-0.ts", strings.NewReader("segment-bytes")); code != http.StatusCreated {
		t.Fatalf("upload answered %d, want 201", code)
	}
	rec := <-done
	if rec.Code != http.StatusOK {
		t.Fatalf("status %d: %s", rec.Code, rec.Body.String())
	}
	if got := rec.Header().Get("Content-Type"); got != "video/mp2t" {
		t.Errorf("Content-Type = %q, want video/mp2t", got)
	}
	if got := rec.Header().Get("ETag"); got != "" {
		t.Errorf("ETag = %q; x264 output must not be validated by one", got)
	}
	if got := rec.Header().Get("Last-Modified"); got != "" {
		t.Errorf("Last-Modified = %q, want none", got)
	}
	if got := rec.Body.String(); got != "segment-bytes" {
		t.Errorf("body = %q, want %q", got, "segment-bytes")
	}
	ev := rig.lastEvent()
	if ev.Kind != "segment" || ev.Segment != 1 || ev.Status != http.StatusOK {
		t.Errorf("event = %+v, want kind segment, segment 1, status 200", ev)
	}
	if ev.StartMS != 0 || ev.EndMS != 4000 {
		t.Errorf("event window = [%d,%d), want [0,4000)", ev.StartMS, ev.EndMS)
	}
}

func TestTranscodeSegmentRangeAndHead(t *testing.T) {
	for _, tc := range []struct {
		name   string
		method string
		rng    string
		status int
		body   string
	}{
		{"range", http.MethodGet, "bytes=0-6", http.StatusPartialContent, "segment"},
		{"head", http.MethodHead, "", http.StatusOK, ""},
	} {
		t.Run(tc.name, func(t *testing.T) {
			rig := newTranscodeRig(t, transcodeCorpus(t), session.Config{SegmentTimeout: 5 * time.Second})
			done := make(chan *httptest.ResponseRecorder, 1)
			go func() { done <- rig.serve(tc.method, "/hls/avc_aac.mp4/seg-1-v1-a1-qh0r0.ts", tc.rng) }()
			rig.waitStarts(1)
			if code := rig.reg.get(0).upload("seg-0.ts", strings.NewReader("segment-bytes")); code != http.StatusCreated {
				t.Fatalf("upload answered %d", code)
			}
			rec := <-done
			if rec.Code != tc.status {
				t.Fatalf("status %d, want %d: %s", rec.Code, tc.status, rec.Body.String())
			}
			if got := rec.Body.String(); got != tc.body {
				t.Errorf("body = %q, want %q", got, tc.body)
			}
			if tc.status == http.StatusOK {
				if got := rec.Header().Get("Content-Length"); got != "13" {
					t.Errorf("Content-Length = %q, want 13", got)
				}
			}
		})
	}
}

// TestTranscodeSegmentCORS: a served segment carries the same CORS header as
// the remux path on 200, 206 and HEAD, so a cross-origin player can fetch it.
func TestTranscodeSegmentCORS(t *testing.T) {
	for _, tc := range []struct {
		name   string
		method string
		rng    string
		status int
	}{
		{"get", http.MethodGet, "", http.StatusOK},
		{"range", http.MethodGet, "bytes=0-99", http.StatusPartialContent},
		{"head", http.MethodHead, "", http.StatusOK},
	} {
		t.Run(tc.name, func(t *testing.T) {
			rig := newTranscodeRig(t, transcodeCorpus(t), session.Config{SegmentTimeout: 5 * time.Second})
			done := make(chan *httptest.ResponseRecorder, 1)
			go func() { done <- rig.serve(tc.method, "/hls/avc_aac.mp4/seg-1-v1-a1-qh0r0.ts", tc.rng) }()
			rig.waitStarts(1)
			if code := rig.reg.get(0).upload("seg-0.ts", strings.NewReader("segment-bytes")); code != http.StatusCreated {
				t.Fatalf("upload answered %d", code)
			}
			rec := <-done
			if rec.Code != tc.status {
				t.Fatalf("status %d, want %d: %s", rec.Code, tc.status, rec.Body.String())
			}
			if got := rec.Header().Get("Access-Control-Allow-Origin"); got != "*" {
				t.Errorf("Access-Control-Allow-Origin = %q, want *", got)
			}
		})
	}
}

// TestTranscodePastEnd: the Manager refuses the index before any run starts.
func TestTranscodePastEnd(t *testing.T) {
	rig := newTranscodeRig(t, transcodeCorpus(t), session.Config{SegmentTimeout: time.Second})
	rec := rig.serve(http.MethodGet, "/hls/avc_aac.mp4/seg-99-v1-a1-qh0r0.ts", "")
	if rec.Code != http.StatusNotFound {
		t.Fatalf("status %d, want 404: %s", rec.Code, rec.Body.String())
	}
	if n := rig.starter.startCount(); n != 0 {
		t.Errorf("past-end request started %d runs", n)
	}
}

// TestTranscodeBusy: at MaxConcurrent the new stream is refused while a used
// run is alive, with the Retry-After from plan §8.
func TestTranscodeBusy(t *testing.T) {
	rig := newTranscodeRig(t, transcodeCorpus(t), session.Config{
		MaxConcurrent: 1, SegmentTimeout: 5 * time.Second,
	})
	done := make(chan *httptest.ResponseRecorder, 1)
	go func() { done <- rig.serve(http.MethodGet, "/hls/avc_aac.mp4/seg-1-v1-a1-qh720r3000.ts", "") }()
	rig.waitStarts(1)

	rec := rig.serve(http.MethodGet, "/hls/avc_aac.mp4/seg-1-v1-a1-qh480r1000.ts", "")
	if rec.Code != http.StatusServiceUnavailable {
		t.Fatalf("status %d, want 503: %s", rec.Code, rec.Body.String())
	}
	if got := rec.Header().Get("Retry-After"); got != "5" {
		t.Errorf("Retry-After = %q, want 5", got)
	}
	// Let the first request finish so cleanup is tidy.
	_ = rig.reg.get(0).upload("seg-0.ts", strings.NewReader("x"))
	<-done
}

func TestTranscodeTimeout(t *testing.T) {
	rig := newTranscodeRig(t, transcodeCorpus(t), session.Config{SegmentTimeout: 50 * time.Millisecond})
	done := make(chan *httptest.ResponseRecorder, 1)
	go func() { done <- rig.serve(http.MethodGet, "/hls/avc_aac.mp4/seg-1-v1-a1-qh0r0.ts", "") }()
	rig.waitStarts(1)
	rec := <-done
	if rec.Code != http.StatusServiceUnavailable {
		t.Fatalf("status %d, want 503: %s", rec.Code, rec.Body.String())
	}
	if got := rec.Header().Get("Retry-After"); got != "2" {
		t.Errorf("Retry-After = %q, want 2", got)
	}
}

func TestTranscodeEncoderFailure(t *testing.T) {
	rig := newTranscodeRig(t, transcodeCorpus(t), session.Config{SegmentTimeout: 5 * time.Second})
	done := make(chan *httptest.ResponseRecorder, 1)
	go func() { done <- rig.serve(http.MethodGet, "/hls/avc_aac.mp4/seg-1-v1-a1-qh0r0.ts", "") }()
	rig.waitStarts(1)
	rig.starter.proc(0).finish(errors.New("exit status 1"), "boom")
	rec := <-done
	if rec.Code != http.StatusBadGateway {
		t.Fatalf("status %d, want 502: %s", rec.Code, rec.Body.String())
	}
}

func TestTranscodeManagerClosed(t *testing.T) {
	rig := newTranscodeRig(t, transcodeCorpus(t), session.Config{SegmentTimeout: time.Second})
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	if err := rig.mgr.Close(ctx); err != nil {
		t.Fatal(err)
	}
	rec := rig.serve(http.MethodGet, "/hls/avc_aac.mp4/seg-1-v1-a1-qh0r0.ts", "")
	if rec.Code != http.StatusServiceUnavailable {
		t.Fatalf("status %d, want 503: %s", rec.Code, rec.Body.String())
	}
}

// TestTranscodeDisabled: without a Manager a -q route is a 404 wrapping
// ErrUnsupportedFormat, and the route still parses (so the check is the
// handler's, not the router's).
func TestTranscodeDisabled(t *testing.T) {
	engine, err := httpx.NewEngine(source.DirSource{Root: transcodeCorpus(t)}, 4000)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = engine.Close() })
	var event httpx.RequestEvent
	h := NewWithConfig(engine, log.New(io.Discard, "", 0), Config{
		OnRequest: func(ev httpx.RequestEvent) { event = ev },
	}).Mux()
	req := httptest.NewRequest(http.MethodGet, "/hls/avc_aac.mp4/seg-1-v1-a1-qh0r0.ts", nil)
	rec := httptest.NewRecorder()
	h.ServeHTTP(rec, req)
	if rec.Code != http.StatusNotFound {
		t.Fatalf("status %d, want 404", rec.Code)
	}
	if !strings.Contains(rec.Body.String(), "transcoding is not enabled") {
		t.Errorf("body = %q", rec.Body.String())
	}
	if !errors.Is(event.Err, verr.ErrUnsupportedFormat) {
		t.Errorf("event error = %v, want ErrUnsupportedFormat", event.Err)
	}

	// The authorizer runs first even with transcoding disabled: its denial is
	// a 403, not the 404 the missing manager would answer.
	denied := NewWithConfig(engine, log.New(io.Discard, "", 0), Config{
		Authorize: func(*http.Request, string) error { return verr.ErrForbidden },
	}).Mux()
	rec = httptest.NewRecorder()
	denied.ServeHTTP(rec, httptest.NewRequest(http.MethodGet, "/hls/avc_aac.mp4/seg-1-v1-a1-qh0r0.ts", nil))
	if rec.Code != http.StatusForbidden {
		t.Errorf("denied -q route with transcoding disabled = %d, want 403", rec.Code)
	}
}

// TestTranscodeMissingTracks pins the §8 "missing track" rows: a video, audio,
// burn or subtitle token that names no track is a 404 before any run starts.
func TestTranscodeMissingTracks(t *testing.T) {
	rig := newTranscodeRig(t, transcodeCorpus(t), session.Config{SegmentTimeout: time.Second})
	for _, target := range []string{
		"/hls/avc_aac.mp4/master-qh0r0.m3u8",          // no video token
		"/hls/avc_aac.mp4/master-v1-a4-qh0r0.m3u8",    // audio 4 does not exist
		"/hls/avc_aac.mp4/master-v1-a1-t9-qh0r0.m3u8", // subtitle 9 does not exist
		"/hls/avc_aac.mp4/master-v1-a1-qh0r0b9.m3u8",  // burn subtitle 9 does not exist
		"/hls/avc_aac.mp4/seg-1-v1-a4-qh0r0.ts",       // same on a segment
	} {
		t.Run(target, func(t *testing.T) {
			rec := rig.serve(http.MethodGet, target, "")
			if rec.Code != http.StatusNotFound {
				t.Fatalf("status %d, want 404: %s", rec.Code, rec.Body.String())
			}
		})
	}
	if n := rig.starter.startCount(); n != 0 {
		t.Errorf("missing-track requests started %d runs", n)
	}
}

// TestTranscodeBurnAndHDRRefused checks the typed cause behind the 404: the
// selected video is HDR, or the burn subtitle is text, and both wrap
// ErrUnsupportedCodec.
func TestTranscodeBurnAndHDRRefused(t *testing.T) {
	dir := transcodeCorpus(t)
	rig := newTranscodeRig(t, dir, session.Config{SegmentTimeout: time.Second})
	if rec := rig.serve(http.MethodGet, "/hls/avc_aac_subs.mkv/master-v1-a1-qh720r3000b1.m3u8", ""); rec.Code != http.StatusNotFound {
		t.Fatalf("text burn-in status %d, want 404: %s", rec.Code, rec.Body.String())
	}
	rig.checkPlanError(t, "/hls/avc_aac_subs.mkv/master-v1-a1-qh720r3000b1.m3u8", verr.ErrUnsupportedCodec)

	// A real muxer writes the Matroska Colour transfer characteristics; the
	// handler must refuse the file before any run starts.
	ffmpeg, err := exec.LookPath("ffmpeg")
	if err != nil {
		t.Skip("ffmpeg not on PATH")
	}
	hdrDir := t.TempDir()
	out, err := exec.Command(ffmpeg, "-v", "error", "-y",
		"-f", "lavfi", "-i", "testsrc2=size=160x120:rate=10:duration=1",
		"-vf", "setparams=color_primaries=bt2020:color_trc=smpte2084:colorspace=bt2020nc",
		"-c:v", "libx264", "-pix_fmt", "yuv420p10le", "-profile:v", "high10",
		"-color_primaries", "bt2020", "-colorspace", "bt2020nc", "-color_trc", "smpte2084",
		filepath.Join(hdrDir, "hdr10.mkv")).CombinedOutput()
	if err != nil {
		t.Skipf("ffmpeg could not build the HDR fixture: %v: %s", err, out)
	}
	hdrRig := newTranscodeRig(t, hdrDir, session.Config{SegmentTimeout: time.Second})
	rec := hdrRig.serve(http.MethodGet, "/hls/hdr10.mkv/master-v1-qh720r3000.m3u8", "")
	if rec.Code != http.StatusNotFound {
		t.Fatalf("HDR status %d, want 404: %s", rec.Code, rec.Body.String())
	}
	hdrRig.checkPlanError(t, "/hls/hdr10.mkv/master-v1-qh720r3000.m3u8", verr.ErrUnsupportedCodec)
}

// checkPlanError resolves the request's plan directly and asserts the typed
// cause, which the HTTP response cannot expose.
func (r *transcodeRig) checkPlanError(t *testing.T, target string, want error) {
	t.Helper()
	route, err := httpx.ParseRoute(target)
	if err != nil {
		t.Fatalf("ParseRoute(%q): %v", target, err)
	}
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	asset, err := r.engine.LoadAsset(ctx, route.ID)
	if err != nil {
		t.Fatalf("load %q: %v", route.ID, err)
	}
	srv := &Server{engine: r.engine}
	if _, err := srv.transcodePlan(route, asset); !errors.Is(err, want) {
		t.Errorf("transcodePlan(%q) = %v, want %v", target, err, want)
	}
}

// TestTranscodeClientDisconnect: a client that goes away while its segment is
// encoding gets no response at all, and the event carries its context error
// (plan §8). The run keeps going; the reaper owns it from here.
func TestTranscodeClientDisconnect(t *testing.T) {
	rig := newTranscodeRig(t, transcodeCorpus(t), session.Config{SegmentTimeout: 5 * time.Second})
	ctx, cancel := context.WithCancel(context.Background())
	req := httptest.NewRequestWithContext(ctx, http.MethodGet, "/hls/avc_aac.mp4/seg-1-v1-a1-qh0r0.ts", nil)
	rec := httptest.NewRecorder()
	done := make(chan struct{})
	go func() {
		rig.handler.ServeHTTP(rec, req)
		close(done)
	}()
	rig.waitStarts(1)
	cancel()
	<-done

	if rec.Body.Len() != 0 {
		t.Errorf("a cancelled request wrote %d bytes: %s", rec.Body.Len(), rec.Body.String())
	}
	if got := rec.Header().Get("Content-Type"); got != "" {
		t.Errorf("a cancelled request wrote Content-Type %q", got)
	}
	ev := rig.lastEvent()
	if ev.Status != 0 {
		t.Errorf("event status = %d, want 0 (nothing written)", ev.Status)
	}
	if !errors.Is(ev.Err, context.Canceled) {
		t.Errorf("event error = %v, want context.Canceled", ev.Err)
	}
}

func TestTranscodeAuthorizer(t *testing.T) {
	rig := newTranscodeRig(t, transcodeCorpus(t), session.Config{SegmentTimeout: time.Second})
	rig.authErr = verr.ErrForbidden
	rec := rig.serve(http.MethodGet, "/hls/avc_aac.mp4/seg-1-v1-a1-qh0r0.ts", "")
	if rec.Code != http.StatusForbidden {
		t.Fatalf("status %d, want 403", rec.Code)
	}
	if n := rig.starter.startCount(); n != 0 {
		t.Errorf("a denied request started %d runs", n)
	}
	if n := rig.mgr.Running(); n != 0 {
		t.Errorf("a denied request left %d runs", n)
	}
}

func TestTranscodeMasterAndIndex(t *testing.T) {
	rig := newTranscodeRig(t, transcodeCorpus(t), session.Config{SegmentTimeout: time.Second})

	rec := rig.serve(http.MethodGet, "/hls/avc_aac.mp4/master-v1-a1-qh0r0.m3u8", "")
	if rec.Code != http.StatusOK {
		t.Fatalf("master status %d: %s", rec.Code, rec.Body.String())
	}
	master := rec.Body.String()
	for _, want := range []string{
		// (1.5 Mbps + 160 kbps) * 1.1 = 1,826,000.
		"BANDWIDTH=1826000,RESOLUTION=640x360,",
		`CODECS="avc1.640029,mp4a.40.2"`,
		"VIDEO-RANGE=SDR",
		"index-v1-a1-qh0r0.m3u8",
	} {
		if !strings.Contains(master, want) {
			t.Errorf("master missing %q:\n%s", want, master)
		}
	}
	if n := strings.Count(master, "#EXT-X-STREAM-INF"); n != 1 {
		t.Errorf("master has %d variants, want 1:\n%s", n, master)
	}
	if strings.Contains(master, "I-FRAME-STREAM-INF") {
		t.Errorf("master advertises iframe variants:\n%s", master)
	}

	rec = rig.serve(http.MethodGet, "/hls/avc_aac.mp4/index-v1-a1-qh0r0.m3u8", "")
	if rec.Code != http.StatusOK {
		t.Fatalf("index status %d: %s", rec.Code, rec.Body.String())
	}
	playlist := rec.Body.String()
	for _, want := range []string{
		"#EXTINF:4.000,\nseg-1-v1-a1-qh0r0.ts\n",
		"seg-3-v1-a1-qh0r0.ts\n",
		"#EXT-X-ENDLIST\n",
	} {
		if !strings.Contains(playlist, want) {
			t.Errorf("playlist missing %q:\n%s", want, playlist)
		}
	}
	if strings.Contains(playlist, "seg-4") {
		t.Errorf("12 s of video must be exactly 3 segments:\n%s", playlist)
	}
	if n := rig.starter.startCount(); n != 0 {
		t.Errorf("manifest requests started %d runs", n)
	}
}

// TestTranscodeSubtitleRendition: the master lists the text subtitle
// rendition with the -q token, the rendition playlist lists .vtt segments
// carrying it, and the .vtt route still parses and serves.
func TestTranscodeSubtitleRendition(t *testing.T) {
	rig := newTranscodeRig(t, transcodeCorpus(t), session.Config{SegmentTimeout: time.Second})
	rec := rig.serve(http.MethodGet, "/hls/avc_aac_subs.mkv/master-v1-a1-t1-qh720r3000.m3u8", "")
	if rec.Code != http.StatusOK {
		t.Fatalf("master status %d: %s", rec.Code, rec.Body.String())
	}
	if !strings.Contains(rec.Body.String(), `URI="index-t1-qh720r3000.m3u8"`) {
		t.Errorf("master does not advertise the transcoded rendition:\n%s", rec.Body.String())
	}

	rec = rig.serve(http.MethodGet, "/hls/avc_aac_subs.mkv/index-t1-qh720r3000.m3u8", "")
	if rec.Code != http.StatusOK {
		t.Fatalf("rendition playlist status %d: %s", rec.Code, rec.Body.String())
	}
	if !strings.Contains(rec.Body.String(), "seg-1-t1-qh720r3000.vtt\n") {
		t.Errorf("rendition playlist lacks the tokened segment name:\n%s", rec.Body.String())
	}

	rec = rig.serve(http.MethodGet, "/hls/avc_aac_subs.mkv/seg-1-v1-a1-t1-qh720r3000.vtt", "")
	if rec.Code != http.StatusOK {
		t.Fatalf(".vtt segment status %d: %s", rec.Code, rec.Body.String())
	}
	if got := rec.Header().Get("Content-Type"); got != "text/vtt" {
		t.Errorf("Content-Type = %q, want text/vtt", got)
	}
}
