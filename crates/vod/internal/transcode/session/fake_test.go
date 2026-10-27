package session

import (
	"context"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"net/http"
	"strconv"
	"strings"
	"sync"
	"time"

	"github.com/kownip/vod/internal/transcode/initcache"
	"github.com/kownip/vod/internal/transcode/loopback"
	"github.com/kownip/vod/internal/transcode/proc"
)

// fakeClock is the virtual time the Manager reads through Config.Now.
type fakeClock struct {
	mu  sync.Mutex
	now time.Time
}

func newFakeClock() *fakeClock {
	return &fakeClock{now: time.Date(2026, 10, 23, 12, 0, 0, 0, time.UTC)}
}

func (c *fakeClock) Now() time.Time {
	c.mu.Lock()
	defer c.mu.Unlock()
	return c.now
}

func (c *fakeClock) Add(d time.Duration) {
	c.mu.Lock()
	defer c.mu.Unlock()
	c.now = c.now.Add(d)
}

// memFile is an in-memory loopback.File.
type memFile []byte

func (b memFile) ReadAt(p []byte, off int64) (int, error) {
	if off >= int64(len(b)) {
		return 0, io.EOF
	}
	n := copy(p, b[off:])
	if n < len(p) {
		return n, io.EOF
	}
	return n, nil
}

func (b memFile) Size() int64 { return int64(len(b)) }

// fakeRun is one registration with the loopback. The test calls upload in
// ffmpeg's place, through the same gate the real server uses: an upload runs
// while unregister waits, and an upload after unregister gets 404.
type fakeRun struct {
	id       int
	onUpload loopback.UploadFunc
	run      loopback.Run

	gate        sync.RWMutex
	gone        bool
	unregisters int

	mu   sync.Mutex
	proc *fakeProc
}

func (fr *fakeRun) upload(name string, body io.Reader) int {
	fr.gate.RLock()
	defer fr.gate.RUnlock()
	if fr.gone {
		return http.StatusNotFound
	}
	return fr.onUpload(name, body)
}

// emit uploads segment k with a body that names the run, so a test can tell
// which run's bytes it is reading.
func (fr *fakeRun) emit(k int) int {
	return fr.upload(fmt.Sprintf("seg-%d.ts", k), strings.NewReader(fmt.Sprintf("run%d:%d", fr.id, k)))
}

func (fr *fakeRun) process() *fakeProc {
	fr.mu.Lock()
	defer fr.mu.Unlock()
	return fr.proc
}

// uploadInit posts the init segment that ffmpeg sends before the first segment
// of an fMP4 run.
func (fr *fakeRun) uploadInit(init string) int {
	return fr.upload("init.mp4", strings.NewReader(init))
}

// emitM4S is emit for an fMP4 stream, whose segments are .m4s.
func (fr *fakeRun) emitM4S(k int) int {
	return fr.upload(fmt.Sprintf("seg-%d.m4s", k), strings.NewReader(fmt.Sprintf("run%d:%d", fr.id, k)))
}

// fakeInits is an initcache.Store over a map. Two Managers of one test share it
// the way two vod processes share a database, which the restart test needs.
type fakeInits struct {
	mu     sync.Mutex
	rows   map[string][]byte
	order  []string // row ids in the order they were pinned
	gets   int
	pins   int
	pinErr error // when set, Pin fails like a broken tier
}

func newFakeInits() *fakeInits {
	return &fakeInits{rows: make(map[string][]byte)}
}

func (s *fakeInits) Get(_ context.Context, k initcache.Key) ([]byte, bool, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.gets++
	b, ok := s.rows[k.String()]
	if !ok {
		return nil, false, nil
	}
	return append([]byte(nil), b...), true, nil
}

// Pin keeps the first copy, like the real tiers: a later run's bytes come back
// unchanged for the caller to compare.
func (s *fakeInits) Pin(_ context.Context, k initcache.Key, init []byte) ([]byte, bool, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.pins++
	if s.pinErr != nil {
		return nil, false, s.pinErr
	}
	id := k.String()
	if b, ok := s.rows[id]; ok {
		return append([]byte(nil), b...), false, nil
	}
	s.rows[id] = append([]byte(nil), init...)
	s.order = append(s.order, id)
	return append([]byte(nil), init...), true, nil
}

// all returns the pinned inits in the order they were pinned, so a test can
// check that a later run did not replace the first one.
func (s *fakeInits) all() [][]byte {
	s.mu.Lock()
	defer s.mu.Unlock()
	out := make([][]byte, 0, len(s.order))
	for _, id := range s.order {
		out = append(out, append([]byte(nil), s.rows[id]...))
	}
	return out
}

func (s *fakeInits) failPins(err error) {
	s.mu.Lock()
	s.pinErr = err
	s.mu.Unlock()
}

var _ initcache.Store = (*fakeInits)(nil)

// fakeRegistrar stands in for the loopback server.
type fakeRegistrar struct {
	mu   sync.Mutex
	runs []*fakeRun
}

func (r *fakeRegistrar) Register(_ loopback.File, _ time.Time, onUpload loopback.UploadFunc) (loopback.Run, func()) {
	r.mu.Lock()
	defer r.mu.Unlock()
	id := len(r.runs) + 1
	fr := &fakeRun{
		id:       id,
		onUpload: onUpload,
		run: loopback.Run{
			InputURL:   fmt.Sprintf("http://127.0.0.1:9/in/tok%d", id),
			OutputBase: fmt.Sprintf("http://127.0.0.1:9/out/tok%d", id),
		},
	}
	r.runs = append(r.runs, fr)
	return fr.run, func() {
		fr.gate.Lock()
		fr.gone = true
		fr.unregisters++
		fr.gate.Unlock()
	}
}

func (r *fakeRegistrar) count() int {
	r.mu.Lock()
	defer r.mu.Unlock()
	return len(r.runs)
}

// get returns the i-th registration (0-based) in the order runs were registered.
func (r *fakeRegistrar) get(i int) *fakeRun {
	r.mu.Lock()
	defer r.mu.Unlock()
	return r.runs[i]
}

// byArgv finds the registration whose output URL is the one in argv.
func (r *fakeRegistrar) byArgv(argv []string) *fakeRun {
	r.mu.Lock()
	defer r.mu.Unlock()
	last := argv[len(argv)-1]
	for _, fr := range r.runs {
		if strings.HasPrefix(last, fr.run.OutputBase+"/ffmpeg.m3u8") {
			return fr
		}
	}
	return nil
}

// fakeStarter starts fakeProcs. With autoSegs > 0, each process uploads its
// segments by itself at pace, which is what the storm test needs.
type fakeStarter struct {
	reg              *fakeRegistrar
	pauseUnsupported bool
	autoSegs         int
	pace             time.Duration

	mu     sync.Mutex
	starts int
	err    error // when set, Start fails
}

func (s *fakeStarter) Start(_ context.Context, argv []string, _ string) (proc.Process, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.err != nil {
		return nil, s.err
	}
	fr := s.reg.byArgv(argv)
	if fr == nil {
		return nil, errors.New("fake: argv names no registration")
	}
	p := &fakeProc{done: make(chan struct{}), pauseUnsupported: s.pauseUnsupported}
	fr.mu.Lock()
	fr.proc = p
	fr.mu.Unlock()
	s.starts++
	if s.autoSegs > 0 {
		go s.encode(fr, p, argv)
	}
	return p, nil
}

func (s *fakeStarter) startCount() int {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.starts
}

// encode plays ffmpeg: it uploads segments from its start to the end of the
// stream, skipping its turn while paused, then exits 0.
func (s *fakeStarter) encode(fr *fakeRun, p *fakeProc, argv []string) {
	start := 0
	for i, a := range argv {
		if a == "-start_number" {
			start, _ = strconv.Atoi(argv[i+1])
		}
	}
	for n := start; n < s.autoSegs; n++ {
		for p.isPaused() && !p.exited() {
			time.Sleep(time.Millisecond)
		}
		select {
		case <-p.done:
			return
		case <-time.After(s.pace):
		}
		fr.emit(n)
	}
	p.finish(nil, "")
}

// fakeProc is a process the test controls. Stop ends it at once; the test ends
// it with finish.
type fakeProc struct {
	mu               sync.Mutex
	done             chan struct{}
	err              error
	stderr           string
	pauseUnsupported bool
	paused           bool
	pauses           int
	resumes          int
	stops            int
}

func (p *fakeProc) exited() bool {
	select {
	case <-p.done:
		return true
	default:
		return false
	}
}

func (p *fakeProc) isPaused() bool {
	p.mu.Lock()
	defer p.mu.Unlock()
	return p.paused
}

// finish ends the process as if ffmpeg had exited with err.
func (p *fakeProc) finish(err error, stderr string) {
	p.mu.Lock()
	defer p.mu.Unlock()
	if p.exited() {
		return
	}
	p.err = err
	p.stderr = stderr
	close(p.done)
}

func (p *fakeProc) Wait() error {
	<-p.done
	return p.err
}

func (p *fakeProc) Stop(time.Duration) error {
	p.mu.Lock()
	defer p.mu.Unlock()
	if p.exited() {
		return nil
	}
	p.stops++
	p.paused = false
	p.err = errors.New("signal: terminated")
	close(p.done)
	return nil
}

func (p *fakeProc) Pause() error {
	p.mu.Lock()
	defer p.mu.Unlock()
	if p.pauseUnsupported {
		return proc.ErrPauseUnsupported
	}
	if p.exited() || p.paused {
		return nil
	}
	p.paused = true
	p.pauses++
	return nil
}

func (p *fakeProc) Resume() error {
	p.mu.Lock()
	defer p.mu.Unlock()
	if p.paused {
		p.paused = false
		p.resumes++
	}
	return nil
}

func (p *fakeProc) StderrTail() string {
	p.mu.Lock()
	defer p.mu.Unlock()
	return p.stderr
}

func (p *fakeProc) Pid() int { return 1 }

func (p *fakeProc) stopCount() int {
	p.mu.Lock()
	defer p.mu.Unlock()
	return p.stops
}

func (p *fakeProc) pauseCount() int {
	p.mu.Lock()
	defer p.mu.Unlock()
	return p.pauses
}

func discardLogger() *slog.Logger {
	return slog.New(slog.NewTextHandler(io.Discard, nil))
}
