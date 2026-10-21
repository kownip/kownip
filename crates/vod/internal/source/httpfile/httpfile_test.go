package httpfile_test

import (
	"bytes"
	"context"
	"errors"
	"fmt"
	"io"
	"math/rand"
	"net"
	"net/http"
	"net/http/httptest"
	"os"
	"strconv"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/kownip/vod/internal/source"
	"github.com/kownip/vod/internal/source/httpfile"
	"github.com/kownip/vod/internal/source/sourcetest"
)

// fake is a configurable HTTP server: it can honour or ignore Range, set or
// omit ETag/Last-Modified, truncate or corrupt Content-Range, change the
// reported total, delay, and block until the client cancels. It records what
// the client asked for.
type fake struct {
	mu sync.Mutex

	data         []byte
	ignoreRange  bool
	status       int
	etag         string
	lastModified string
	truncate     int
	badStart     bool
	shortRange   bool
	shiftBack    bool // Content-Range and body both start one byte early
	shortBody    int  // body shorter by n bytes, Content-Length consistent with it
	changeTotal  int64
	delay        time.Duration
	block        bool

	started chan struct{}
	done    chan struct{}

	requests  int
	ranges    []string
	ifMatches []string
	written   int64
}

func (s *fake) serve(w http.ResponseWriter, r *http.Request) {
	s.mu.Lock()
	s.requests++
	s.ranges = append(s.ranges, r.Header.Get("Range"))
	s.ifMatches = append(s.ifMatches, r.Header.Get("If-Match"))
	data := s.data
	ignoreRange := s.ignoreRange
	status := s.status
	etag := s.etag
	lastModified := s.lastModified
	truncate := s.truncate
	badStart := s.badStart
	shortRange := s.shortRange
	shiftBack := s.shiftBack
	shortBody := s.shortBody
	changeTotal := s.changeTotal
	delay := s.delay
	block := s.block
	started, done := s.started, s.done
	s.mu.Unlock()

	if started != nil {
		select {
		case started <- struct{}{}:
		default:
		}
	}
	if done != nil {
		defer func() {
			select {
			case done <- struct{}{}:
			default:
			}
		}()
	}
	if block {
		<-r.Context().Done()
		return
	}
	if delay > 0 {
		select {
		case <-time.After(delay):
		case <-r.Context().Done():
			return
		}
	}
	if status != 0 {
		w.WriteHeader(status)
		return
	}
	if etag != "" {
		w.Header().Set("ETag", etag)
		// RFC 7232 s3.1: If-Match uses strong comparison, so a weak ETag never matches.
		if im := r.Header.Get("If-Match"); im != "" && (im != etag || strings.HasPrefix(etag, "W/")) {
			w.WriteHeader(http.StatusPreconditionFailed)
			return
		}
	}
	if lastModified != "" {
		w.Header().Set("Last-Modified", lastModified)
	}
	if ignoreRange {
		s.writeWhole(w, data)
		return
	}

	start, end, ok := parseTestRange(r.Header.Get("Range"))
	if !ok {
		http.Error(w, "bad range", http.StatusBadRequest)
		return
	}
	size := int64(len(data))
	total := size
	if changeTotal != 0 {
		total = changeTotal
	}
	if start >= size {
		w.Header().Set("Content-Range", fmt.Sprintf("bytes */%d", size))
		w.WriteHeader(http.StatusRequestedRangeNotSatisfiable)
		return
	}
	if end >= size {
		end = size - 1
	}
	if shiftBack && start > 0 {
		start--
	}
	crStart, crEnd := start, end
	if badStart {
		crStart++
	}
	if shortRange && crEnd > crStart {
		crEnd = crStart
	}
	w.Header().Set("Content-Range", fmt.Sprintf("bytes %d-%d/%d", crStart, crEnd, total))
	body := data[start : end+1]
	if shortBody > 0 && len(body) > shortBody {
		body = body[:len(body)-shortBody]
	}
	w.Header().Set("Content-Length", strconv.Itoa(len(body)))
	w.WriteHeader(http.StatusPartialContent)
	if truncate > 0 {
		if truncate >= len(body) {
			body = body[:0]
		} else {
			body = body[:len(body)-truncate]
		}
	}
	n, _ := w.Write(body)
	s.addWritten(int64(n))
}

// writeWhole writes a 200 response in flushed chunks so a client that closes
// the body early makes the write fail; written then stays below len(data).
func (s *fake) writeWhole(w http.ResponseWriter, data []byte) {
	w.Header().Set("Content-Length", strconv.Itoa(len(data)))
	w.WriteHeader(http.StatusOK)
	rc := http.NewResponseController(w)
	for off := 0; off < len(data); {
		end := off + 32<<10
		if end > len(data) {
			end = len(data)
		}
		n, err := w.Write(data[off:end])
		s.addWritten(int64(n))
		if err != nil {
			return
		}
		if err := rc.Flush(); err != nil {
			return
		}
		off = end
	}
}

type fakeServer struct {
	*httptest.Server
	*fake
}

func (s *fake) server(t *testing.T) *fakeServer {
	t.Helper()
	srv := httptest.NewServer(http.HandlerFunc(s.serve))
	t.Cleanup(srv.Close)
	return &fakeServer{Server: srv, fake: s}
}

func (s *fake) addWritten(n int64) {
	s.mu.Lock()
	s.written += n
	s.mu.Unlock()
}

func (s *fake) count() int {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.requests
}

func (s *fake) rangesSeen() []string {
	s.mu.Lock()
	defer s.mu.Unlock()
	return append([]string(nil), s.ranges...)
}

func (s *fake) ifMatchSeen() []string {
	s.mu.Lock()
	defer s.mu.Unlock()
	return append([]string(nil), s.ifMatches...)
}

func (s *fake) writtenBytes() int64 {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.written
}

func (s *fake) setETag(v string)           { s.mu.Lock(); s.etag = v; s.mu.Unlock() }
func (s *fake) setIgnoreRange(v bool)      { s.mu.Lock(); s.ignoreRange = v; s.mu.Unlock() }
func (s *fake) setTruncate(n int)          { s.mu.Lock(); s.truncate = n; s.mu.Unlock() }
func (s *fake) setBadStart(v bool)         { s.mu.Lock(); s.badStart = v; s.mu.Unlock() }
func (s *fake) setShiftBack(v bool)        { s.mu.Lock(); s.shiftBack = v; s.mu.Unlock() }
func (s *fake) setShortBody(n int)         { s.mu.Lock(); s.shortBody = n; s.mu.Unlock() }
func (s *fake) setShortRange(v bool)       { s.mu.Lock(); s.shortRange = v; s.mu.Unlock() }
func (s *fake) setChangeTotal(n int64)     { s.mu.Lock(); s.changeTotal = n; s.mu.Unlock() }
func (s *fake) setBlockUntilCancel(v bool) { s.mu.Lock(); s.block = v; s.mu.Unlock() }
func (s *fake) setNotify(started, done chan struct{}) {
	s.mu.Lock()
	s.started, s.done = started, done
	s.mu.Unlock()
}

func parseTestRange(s string) (start, end int64, ok bool) {
	const prefix = "bytes="
	if !strings.HasPrefix(s, prefix) {
		return 0, 0, false
	}
	a, b, found := strings.Cut(strings.TrimPrefix(s, prefix), "-")
	if !found {
		return 0, 0, false
	}
	start, err := strconv.ParseInt(a, 10, 64)
	if err != nil {
		return 0, 0, false
	}
	end, err = strconv.ParseInt(b, 10, 64)
	if err != nil || end < start {
		return 0, 0, false
	}
	return start, end, true
}

func testData(n int) []byte {
	b := make([]byte, n)
	for i := range b {
		b[i] = byte((i*131 + 17) % 251)
	}
	return b
}

func secretURL(base string) string {
	return base + "/movie.mp4?token=SECRET"
}

func mustOpen(t *testing.T, rawURL string, client *http.Client, opts ...httpfile.Option) source.File {
	t.Helper()
	f, err := httpfile.Open(context.Background(), rawURL, client, opts...)
	if err != nil {
		t.Fatalf("Open: %v", err)
	}
	t.Cleanup(func() { _ = f.Close() })
	return f
}

func TestOpenFirstRequest(t *testing.T) {
	data := testData(1000)
	lm := "Wed, 21 Oct 2015 07:28:00 GMT"
	srv := (&fake{data: data, etag: `"abc"`, lastModified: lm}).server(t)

	f := mustOpen(t, secretURL(srv.URL), nil, httpfile.WithWindow(64))

	if got, want := srv.count(), 1; got != want {
		t.Fatalf("server requests = %d, want %d", got, want)
	}
	if got, want := srv.rangesSeen(), []string{"bytes=0-63"}; len(got) != 1 || got[0] != want[0] {
		t.Fatalf("range headers = %q, want %q", got, want)
	}
	if f.Size() != int64(len(data)) {
		t.Errorf("Size = %d, want %d", f.Size(), len(data))
	}
	wantTime, err := http.ParseTime(lm)
	if err != nil {
		t.Fatal(err)
	}
	if !f.ModTime().Equal(wantTime) {
		t.Errorf("ModTime = %v, want %v", f.ModTime(), wantTime)
	}
	if got, want := f.Version(), `etag:"abc"`; got != want {
		t.Errorf("Version = %q, want %q", got, want)
	}
	stats, ok := httpfile.StatsOf(f)
	if !ok {
		t.Fatal("StatsOf returned ok=false for a file from this package")
	}
	if stats.Requests != 1 || stats.Bytes != 64 {
		t.Errorf("Stats = %+v, want Requests=1 Bytes=64", stats)
	}

	buf := make([]byte, 64)
	n, err := f.ReadAt(buf, 0)
	if err != nil || n != 64 {
		t.Fatalf("ReadAt inside first window = %d, %v; want 64, nil", n, err)
	}
	if !bytes.Equal(buf, data[:64]) {
		t.Error("ReadAt returned wrong bytes")
	}
	if srv.count() != 1 {
		t.Errorf("read inside the first window made a request: %d total", srv.count())
	}
}

func TestOpenDefaultWindow(t *testing.T) {
	data := testData(300000)
	srv := (&fake{data: data}).server(t)
	f := mustOpen(t, secretURL(srv.URL), nil)
	if got := srv.rangesSeen(); len(got) != 1 || got[0] != "bytes=0-262143" {
		t.Fatalf("range headers = %q, want one request for bytes=0-262143", got)
	}
	stats, ok := httpfile.StatsOf(f)
	if !ok || stats.Bytes != 262144 {
		t.Fatalf("Stats = %+v, ok=%v; want 262144 bytes", stats, ok)
	}
}

func TestOpenStatusMapping(t *testing.T) {
	cases := []struct {
		name         string
		status       int
		wantCode     string
		wantNotFound bool
	}{
		{"not found", http.StatusNotFound, "404", true},
		{"forbidden", http.StatusForbidden, "403", false},
		{"unauthorized", http.StatusUnauthorized, "401", false},
		{"server error", http.StatusInternalServerError, "500", false},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			srv := (&fake{data: testData(100), status: tc.status}).server(t)
			f, err := httpfile.Open(context.Background(), secretURL(srv.URL), nil)
			if err == nil {
				_ = f.Close()
				t.Fatalf("Open succeeded, want error with status %s", tc.wantCode)
			}
			if !strings.Contains(err.Error(), tc.wantCode) {
				t.Errorf("error %q does not contain status %s", err, tc.wantCode)
			}
			if got := errors.Is(err, source.ErrNotFound); got != tc.wantNotFound {
				t.Errorf("errors.Is(err, ErrNotFound) = %v, want %v", got, tc.wantNotFound)
			}
			if strings.Contains(err.Error(), "SECRET") {
				t.Errorf("error leaks the token: %q", err)
			}
		})
	}
}

func TestOpenRangeUnsupportedDoesNotDrain(t *testing.T) {
	data := testData(16 << 20)
	done := make(chan struct{}, 1)
	srv := (&fake{data: data, ignoreRange: true, done: done}).server(t)

	_, err := httpfile.Open(context.Background(), secretURL(srv.URL), nil, httpfile.WithWindow(1024))
	if !errors.Is(err, httpfile.ErrRangeUnsupported) {
		t.Fatalf("Open error = %v, want ErrRangeUnsupported", err)
	}
	if strings.Contains(err.Error(), "SECRET") {
		t.Errorf("error leaks the token: %q", err)
	}
	select {
	case <-done:
	case <-time.After(10 * time.Second):
		t.Fatal("handler did not stop after the body was closed")
	}
	if written := srv.writtenBytes(); written >= int64(len(data)) {
		t.Errorf("server wrote %d of %d bytes: the body was fully consumed", written, len(data))
	} else {
		t.Logf("server wrote %d of %d bytes before the body was closed", written, len(data))
	}
	if got := srv.rangesSeen(); len(got) == 0 || got[0] != "bytes=0-1023" {
		t.Errorf("range headers = %q, want the first one to be bytes=0-1023", got)
	}
}

func TestEmptyObject(t *testing.T) {
	srv := (&fake{data: nil}).server(t)
	f := mustOpen(t, secretURL(srv.URL), nil, httpfile.WithWindow(64))
	if f.Size() != 0 {
		t.Errorf("Size = %d, want 0", f.Size())
	}
	if got, want := f.Version(), "size:0"; got != want {
		t.Errorf("Version = %q, want %q", got, want)
	}
	if !f.ModTime().IsZero() {
		t.Errorf("ModTime = %v, want zero", f.ModTime())
	}
	n, err := f.ReadAt(make([]byte, 1), 0)
	if n != 0 || !errors.Is(err, io.EOF) {
		t.Errorf("ReadAt(1, 0) = %d, %v; want 0, io.EOF", n, err)
	}
	n, err = f.ReadAt(nil, 0)
	if n != 0 || !errors.Is(err, io.EOF) {
		t.Errorf("ReadAt(0, 0) = %d, %v; want 0, io.EOF", n, err)
	}
	if srv.count() != 1 {
		t.Errorf("server requests = %d, want 1", srv.count())
	}
}

func TestVersionForms(t *testing.T) {
	data := testData(1234)
	cases := []struct {
		name         string
		etag         string
		lastModified string
		want         string
	}{
		{"etag", `"v1"`, "", `etag:"v1"`},
		{"weak etag", `W/"weak"`, "", `etag:W/"weak"`},
		{"last modified", "", "Wed, 21 Oct 2015 07:28:00 GMT", "lm:1234-Wed, 21 Oct 2015 07:28:00 GMT"},
		{"size only", "", "", "size:1234"},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			srv := (&fake{data: data, etag: tc.etag, lastModified: tc.lastModified}).server(t)
			f := mustOpen(t, secretURL(srv.URL), nil, httpfile.WithWindow(64))
			if got := f.Version(); got != tc.want {
				t.Errorf("Version = %q, want %q", got, tc.want)
			}
			if strings.Contains(f.Version(), "SECRET") {
				t.Errorf("Version leaks the token: %q", f.Version())
			}
			if tc.lastModified == "" && !f.ModTime().IsZero() {
				t.Errorf("ModTime = %v, want zero without Last-Modified", f.ModTime())
			}
		})
	}
}

func TestReadAtPropertyLoop(t *testing.T) {
	data := testData(5000)
	for _, window := range []int{64, 256, 1024} {
		t.Run(fmt.Sprintf("window_%d", window), func(t *testing.T) {
			srv := (&fake{data: data, etag: `"p"`}).server(t)
			f := mustOpen(t, secretURL(srv.URL), nil, httpfile.WithWindow(window))

			rng := rand.New(rand.NewSource(int64(window)))
			for i := 0; i < 500; i++ {
				off := int64(rng.Intn(len(data)+100)) - 50
				length := rng.Intn(2*window + 10)
				p := make([]byte, length)
				n, err := f.ReadAt(p, off)

				if off < 0 {
					if err == nil {
						t.Fatalf("ReadAt(len=%d, off=%d) = %d, nil; want an error", length, off, n)
					}
					if n != 0 {
						t.Fatalf("ReadAt(len=%d, off=%d) = %d; want 0", length, off, n)
					}
					continue
				}
				if off >= int64(len(data)) {
					if n != 0 || !errors.Is(err, io.EOF) {
						t.Fatalf("ReadAt(len=%d, off=%d) = %d, %v; want 0, io.EOF", length, off, n, err)
					}
					continue
				}

				wantN := length
				if int64(wantN) > int64(len(data))-off {
					wantN = int(int64(len(data)) - off)
				}
				atEnd := off+int64(wantN) == int64(len(data))
				if n != wantN {
					t.Fatalf("ReadAt(len=%d, off=%d) n = %d, want %d", length, off, n, wantN)
				}
				if atEnd {
					if !errors.Is(err, io.EOF) {
						t.Fatalf("ReadAt(len=%d, off=%d) err = %v, want io.EOF at end", length, off, err)
					}
				} else if err != nil {
					t.Fatalf("ReadAt(len=%d, off=%d) err = %v, want nil", length, off, err)
				}
				if wantN > 0 && !bytes.Equal(p[:wantN], data[off:off+int64(wantN)]) {
					t.Fatalf("ReadAt(len=%d, off=%d) returned wrong bytes", length, off)
				}
			}
		})
	}
}

func TestSequentialReadBudget(t *testing.T) {
	data := testData(100000)
	const window = 4096
	srv := (&fake{data: data, etag: `"budget"`}).server(t)
	f := mustOpen(t, secretURL(srv.URL), nil, httpfile.WithWindow(window))

	for i := 0; i < 1000; i++ {
		off := int64(i * 100)
		buf := make([]byte, 100)
		n, err := f.ReadAt(buf, off)
		if n != 100 {
			t.Fatalf("read %d at %d: n = %d, want 100", i, off, n)
		}
		atEnd := off+100 == int64(len(data))
		if atEnd {
			if !errors.Is(err, io.EOF) {
				t.Fatalf("last read err = %v, want io.EOF", err)
			}
		} else if err != nil {
			t.Fatalf("read %d at %d: %v", i, off, err)
		}
		if !bytes.Equal(buf, data[off:off+100]) {
			t.Fatalf("read %d at %d: wrong bytes", i, off)
		}
	}

	stats, ok := httpfile.StatsOf(f)
	if !ok {
		t.Fatal("StatsOf returned ok=false")
	}
	limit := int64((len(data)+window-1)/window) + 2
	if stats.Requests < 2 {
		t.Errorf("requests = %d, want more than the Open request", stats.Requests)
	}
	if stats.Requests > limit {
		t.Errorf("requests = %d, want at most %d (ceil(%d/%d)+2)", stats.Requests, limit, len(data), window)
	}
	t.Logf("1000 sequential 100-byte reads: %d requests, %d body bytes", stats.Requests, stats.Bytes)
}

func TestLargeReadBypassesWindow(t *testing.T) {
	data := testData(1 << 20)
	srv := (&fake{data: data, etag: `"big"`}).server(t)
	f := mustOpen(t, secretURL(srv.URL), nil, httpfile.WithWindow(1024))

	before := srv.count()
	off := int64(5000)
	buf := make([]byte, 4096)
	n, err := f.ReadAt(buf, off)
	if err != nil || n != len(buf) {
		t.Fatalf("ReadAt = %d, %v; want %d, nil", n, err, len(buf))
	}
	if !bytes.Equal(buf, data[off:off+int64(len(buf))]) {
		t.Fatal("large read returned wrong bytes")
	}
	if got := srv.count() - before; got != 1 {
		t.Errorf("large read made %d requests, want exactly 1", got)
	}
	ranges := srv.rangesSeen()
	if got, want := ranges[len(ranges)-1], "bytes=5000-9095"; got != want {
		t.Errorf("large read range = %q, want %q", got, want)
	}
}

func TestReadAtBadContentRange(t *testing.T) {
	cases := []struct {
		name  string
		setup func(*fake)
	}{
		{"start mismatch", func(f *fake) { f.setBadStart(true) }},
		{"end does not cover", func(f *fake) { f.setShortRange(true) }},
		{"start shifted back, length consistent", func(f *fake) { f.setShiftBack(true) }},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			fk := &fake{data: testData(10000), etag: `"r"`}
			srv := fk.server(t)
			f := mustOpen(t, secretURL(srv.URL), nil, httpfile.WithWindow(64))
			tc.setup(fk)
			n, err := f.ReadAt(make([]byte, 100), 5000)
			if err == nil {
				t.Fatalf("ReadAt = %d, nil; want an error", n)
			}
			if strings.Contains(err.Error(), "SECRET") {
				t.Errorf("error leaks the token: %q", err)
			}
		})
	}
}

func TestReadAtTruncatedBody(t *testing.T) {
	srv := (&fake{data: testData(10000), etag: `"t"`}).server(t)
	f := mustOpen(t, secretURL(srv.URL), nil, httpfile.WithWindow(64))
	srv.setTruncate(10)
	n, err := f.ReadAt(make([]byte, 100), 5000)
	if !errors.Is(err, io.ErrUnexpectedEOF) {
		t.Fatalf("ReadAt = %d, %v; want io.ErrUnexpectedEOF", n, err)
	}
	if strings.Contains(err.Error(), "SECRET") {
		t.Errorf("error leaks the token: %q", err)
	}
}

// A body that is shorter than its Content-Range but agrees with its own
// Content-Length is a clean end of stream, not a transport error: only the
// explicit length check can see it.
func TestReadAtShortBodyConsistentLength(t *testing.T) {
	srv := (&fake{data: testData(10000), etag: `"s"`}).server(t)
	f := mustOpen(t, secretURL(srv.URL), nil, httpfile.WithWindow(64))
	srv.setShortBody(10)
	n, err := f.ReadAt(make([]byte, 100), 5000)
	if !errors.Is(err, io.ErrUnexpectedEOF) {
		t.Fatalf("ReadAt = %d, %v; want io.ErrUnexpectedEOF", n, err)
	}
}

func TestReadAtRangeUnsupported(t *testing.T) {
	srv := (&fake{data: testData(8192), etag: `"u"`}).server(t)
	f := mustOpen(t, secretURL(srv.URL), nil, httpfile.WithWindow(64))
	srv.setIgnoreRange(true)
	_, err := f.ReadAt(make([]byte, 100), 5000)
	if !errors.Is(err, httpfile.ErrRangeUnsupported) {
		t.Fatalf("ReadAt error = %v, want ErrRangeUnsupported", err)
	}
	if strings.Contains(err.Error(), "SECRET") {
		t.Errorf("error leaks the token: %q", err)
	}
}

func TestIfMatchAndChanged(t *testing.T) {
	srv := (&fake{data: testData(10000), etag: `"v1"`}).server(t)
	f := mustOpen(t, secretURL(srv.URL), nil, httpfile.WithWindow(64))

	// A fetch after Open must carry the ETag from the first response.
	if _, err := f.ReadAt(make([]byte, 10), 5000); err != nil {
		t.Fatalf("first uncached read: %v", err)
	}
	seen := srv.ifMatchSeen()
	if len(seen) < 2 || seen[len(seen)-1] != `"v1"` {
		t.Fatalf("If-Match headers = %q, want the last one to be %q", seen, `"v1"`)
	}

	// Replace the object: the server answers 412 to If-Match.
	srv.setETag(`"v2"`)
	n, err := f.ReadAt(make([]byte, 100), 8000)
	if !errors.Is(err, httpfile.ErrChanged) {
		t.Fatalf("ReadAt = %d, %v; want ErrChanged", n, err)
	}
	if strings.Contains(err.Error(), "SECRET") {
		t.Errorf("error leaks the token: %q", err)
	}
}

// A weak ETag cannot be used with If-Match (strong comparison), so Open must not
// send it: doing so would fail every later read with a false ErrChanged.
func TestWeakETagIsNotSentAsIfMatch(t *testing.T) {
	srv := (&fake{data: testData(10000), etag: `W/"weak"`}).server(t)
	f := mustOpen(t, secretURL(srv.URL), nil, httpfile.WithWindow(64))
	if _, err := f.ReadAt(make([]byte, 10), 5000); err != nil {
		t.Fatalf("uncached read with a weak ETag: %v", err)
	}
	for _, v := range srv.ifMatchSeen() {
		if v != "" {
			t.Errorf("If-Match %q sent for a weak ETag", v)
		}
	}
}

func TestTotalChangeWithoutETag(t *testing.T) {
	srv := (&fake{data: testData(10000)}).server(t)
	f := mustOpen(t, secretURL(srv.URL), nil, httpfile.WithWindow(64))
	if f.Version() != "size:10000" {
		t.Fatalf("Version = %q, want size:10000", f.Version())
	}
	srv.setChangeTotal(20000)
	n, err := f.ReadAt(make([]byte, 100), 5000)
	if !errors.Is(err, httpfile.ErrChanged) {
		t.Fatalf("ReadAt = %d, %v; want ErrChanged", n, err)
	}
	if strings.Contains(err.Error(), "SECRET") {
		t.Errorf("error leaks the token: %q", err)
	}
}

func TestConcurrentReadAt(t *testing.T) {
	data := testData(128 * 1024)
	srv := (&fake{data: data, etag: `"c"`}).server(t)
	f := mustOpen(t, secretURL(srv.URL), nil, httpfile.WithWindow(4096))

	const (
		goroutines = 16
		readsEach  = 100
		readSize   = 256
	)
	var wg sync.WaitGroup
	errs := make(chan error, goroutines)
	for g := 0; g < goroutines; g++ {
		wg.Add(1)
		go func(g int) {
			defer wg.Done()
			buf := make([]byte, readSize)
			for i := 0; i < readsEach; i++ {
				off := int64((g*101 + i*7919) % (len(data) - readSize))
				n, err := f.ReadAt(buf, off)
				if err != nil {
					errs <- fmt.Errorf("ReadAt(%d): %w", off, err)
					return
				}
				if n != readSize || !bytes.Equal(buf, data[off:off+readSize]) {
					errs <- fmt.Errorf("ReadAt(%d) returned wrong bytes", off)
					return
				}
			}
		}(g)
	}
	wg.Wait()
	close(errs)
	for err := range errs {
		t.Fatal(err)
	}
}

func TestContextCancel(t *testing.T) {
	t.Run("after cancel", func(t *testing.T) {
		srv := (&fake{data: testData(10000)}).server(t)
		ctx, cancel := context.WithCancel(context.Background())
		f, err := httpfile.Open(ctx, secretURL(srv.URL), nil, httpfile.WithWindow(64))
		if err != nil {
			t.Fatalf("Open: %v", err)
		}
		defer f.Close()
		cancel()
		n, err := f.ReadAt(make([]byte, 100), 5000)
		if !errors.Is(err, context.Canceled) {
			t.Fatalf("ReadAt = %d, %v; want an error wrapping context.Canceled", n, err)
		}
		if strings.Contains(err.Error(), "SECRET") {
			t.Errorf("error leaks the token: %q", err)
		}
	})

	t.Run("in flight", func(t *testing.T) {
		srv := (&fake{data: testData(10000)}).server(t)
		ctx, cancel := context.WithCancel(context.Background())
		f, err := httpfile.Open(ctx, secretURL(srv.URL), nil, httpfile.WithWindow(64))
		if err != nil {
			t.Fatalf("Open: %v", err)
		}
		defer f.Close()

		started := make(chan struct{}, 1)
		done := make(chan struct{}, 1)
		srv.setNotify(started, done)
		srv.setBlockUntilCancel(true)

		errc := make(chan error, 1)
		go func() {
			_, err := f.ReadAt(make([]byte, 100), 5000)
			errc <- err
		}()
		select {
		case <-started:
		case <-time.After(5 * time.Second):
			t.Fatal("read request never reached the server")
		}
		cancel()
		select {
		case err := <-errc:
			if !errors.Is(err, context.Canceled) {
				t.Fatalf("ReadAt error = %v, want context.Canceled", err)
			}
			if strings.Contains(err.Error(), "SECRET") {
				t.Errorf("error leaks the token: %q", err)
			}
		case <-time.After(5 * time.Second):
			t.Fatal("ReadAt did not return after context cancellation")
		}
		select {
		case <-done:
		case <-time.After(5 * time.Second):
			t.Fatal("handler did not stop after cancellation")
		}
	})
}

func TestCloseSemantics(t *testing.T) {
	srv := (&fake{data: testData(1000), etag: `"x"`}).server(t)
	f, err := httpfile.Open(context.Background(), secretURL(srv.URL), nil, httpfile.WithWindow(64))
	if err != nil {
		t.Fatalf("Open: %v", err)
	}
	if err := f.Close(); err != nil {
		t.Fatalf("first Close: %v", err)
	}
	if err := f.Close(); err != nil {
		t.Fatalf("second Close: %v", err)
	}
	n, err := f.ReadAt(make([]byte, 1), 0)
	if n != 0 || !errors.Is(err, os.ErrClosed) {
		t.Fatalf("ReadAt after Close = %d, %v; want 0, os.ErrClosed", n, err)
	}
	if f.Size() != 1000 {
		t.Errorf("Size after Close = %d, want 1000", f.Size())
	}
	if f.Version() == "" {
		t.Error("Version after Close is empty")
	}
}

func TestRedirectFollowed(t *testing.T) {
	data := testData(1000)
	fakeSrv := &fake{data: data, etag: `"rd"`}
	mux := http.NewServeMux()
	mux.HandleFunc("/movie.mp4", func(w http.ResponseWriter, r *http.Request) {
		http.Redirect(w, r, "/final?token=SECRET", http.StatusFound)
	})
	mux.HandleFunc("/final", fakeSrv.serve)
	srv := httptest.NewServer(mux)
	t.Cleanup(srv.Close)

	f := mustOpen(t, secretURL(srv.URL), nil, httpfile.WithWindow(64))
	buf := make([]byte, 64)
	n, err := f.ReadAt(buf, 0)
	if err != nil || n != 64 || !bytes.Equal(buf, data[:64]) {
		t.Fatalf("ReadAt after redirect = %d, %v", n, err)
	}
	if strings.Contains(f.Version(), "SECRET") {
		t.Errorf("Version leaks the token: %q", f.Version())
	}
}

func TestRedaction(t *testing.T) {
	data := testData(4096)

	t.Run("404", func(t *testing.T) {
		srv := (&fake{data: data, status: http.StatusNotFound}).server(t)
		assertErrorRedacted(t, func() error {
			_, err := httpfile.Open(context.Background(), secretURL(srv.URL), nil)
			return err
		}, srv.URL)
	})

	t.Run("500", func(t *testing.T) {
		srv := (&fake{data: data, status: http.StatusInternalServerError}).server(t)
		assertErrorRedacted(t, func() error {
			_, err := httpfile.Open(context.Background(), secretURL(srv.URL), nil)
			return err
		}, srv.URL)
	})

	t.Run("range unsupported", func(t *testing.T) {
		srv := (&fake{data: data, ignoreRange: true}).server(t)
		assertErrorRedacted(t, func() error {
			_, err := httpfile.Open(context.Background(), secretURL(srv.URL), nil)
			return err
		}, srv.URL)
	})

	t.Run("connection refused", func(t *testing.T) {
		ln, err := net.Listen("tcp", "127.0.0.1:0")
		if err != nil {
			t.Fatal(err)
		}
		addr := ln.Addr().String()
		if err := ln.Close(); err != nil {
			t.Fatal(err)
		}
		assertErrorRedacted(t, func() error {
			_, err := httpfile.Open(context.Background(), "http://"+addr+"/movie.mp4?token=SECRET", &http.Client{Timeout: time.Second})
			return err
		}, addr)
	})

	t.Run("timeout", func(t *testing.T) {
		done := make(chan struct{}, 1)
		srv := (&fake{data: data, block: true, done: done}).server(t)
		assertErrorRedacted(t, func() error {
			_, err := httpfile.Open(context.Background(), secretURL(srv.URL), &http.Client{Timeout: 50 * time.Millisecond})
			return err
		}, srv.URL)
		select {
		case <-done:
		case <-time.After(5 * time.Second):
			t.Fatal("handler did not stop after the client timed out")
		}
	})

	t.Run("cancel", func(t *testing.T) {
		srv := (&fake{data: data}).server(t)
		ctx, cancel := context.WithCancel(context.Background())
		cancel()
		assertErrorRedacted(t, func() error {
			_, err := httpfile.Open(ctx, secretURL(srv.URL), nil)
			return err
		}, srv.URL)
	})

	t.Run("412", func(t *testing.T) {
		srv := (&fake{data: data, etag: `"r1"`}).server(t)
		f := mustOpen(t, secretURL(srv.URL), nil, httpfile.WithWindow(64))
		srv.setETag(`"r2"`)
		assertErrorRedacted(t, func() error {
			_, err := f.ReadAt(make([]byte, 100), 3000)
			return err
		}, srv.URL)
	})

	t.Run("redirect to 404", func(t *testing.T) {
		mux := http.NewServeMux()
		mux.HandleFunc("/movie.mp4", func(w http.ResponseWriter, r *http.Request) {
			http.Redirect(w, r, "/missing?token=SECRET", http.StatusFound)
		})
		mux.HandleFunc("/missing", func(w http.ResponseWriter, r *http.Request) {
			http.NotFound(w, r)
		})
		srv := httptest.NewServer(mux)
		t.Cleanup(srv.Close)
		assertErrorRedacted(t, func() error {
			_, err := httpfile.Open(context.Background(), secretURL(srv.URL), nil)
			return err
		}, srv.URL)
	})

	t.Run("userinfo", func(t *testing.T) {
		srv := (&fake{data: data, status: http.StatusNotFound}).server(t)
		raw := strings.Replace(srv.URL, "http://", "http://user-u7:pass-p9@", 1) + "/movie.mp4?token=SECRET"
		err := func() error {
			_, err := httpfile.Open(context.Background(), raw, nil)
			return err
		}()
		if err == nil {
			t.Fatal("Open succeeded, want an error")
		}
		for _, secret := range []string{"SECRET", "token=", "user-u7", "pass-p9"} {
			if strings.Contains(err.Error(), secret) {
				t.Errorf("error %q leaks %q", err, secret)
			}
		}
	})
}

func assertErrorRedacted(t *testing.T, fn func() error, serverURL string) {
	t.Helper()
	err := fn()
	if err == nil {
		t.Fatal("operation succeeded, want an error")
	}
	for _, secret := range []string{"SECRET", "token=", serverURL} {
		if strings.Contains(err.Error(), secret) {
			t.Errorf("error %q leaks %q", err, secret)
		}
	}
}

type urlSource struct {
	rawURL string
	client *http.Client
}

func (s urlSource) Open(ctx context.Context, _ string) (source.File, error) {
	return httpfile.Open(ctx, s.rawURL, s.client)
}

func TestWorksWithSourceAndCountingSource(t *testing.T) {
	data := testData(2000)
	srv := (&fake{data: data, etag: `"cs"`}).server(t)

	cs := sourcetest.NewCountingSource(urlSource{rawURL: secretURL(srv.URL)})
	f, err := cs.Open(context.Background(), "any-id")
	if err != nil {
		t.Fatalf("Open through CountingSource: %v", err)
	}
	defer f.Close()

	if _, ok := httpfile.StatsOf(f); ok {
		t.Error("StatsOf succeeded on a wrapped file, want ok=false")
	}

	buf := make([]byte, 100)
	n, err := f.ReadAt(buf, 700)
	if err != nil || n != 100 || !bytes.Equal(buf, data[700:800]) {
		t.Fatalf("ReadAt = %d, %v", n, err)
	}
	if got := cs.OpenCalls(); got != 1 {
		t.Errorf("OpenCalls = %d, want 1", got)
	}
	if got := cs.ReadAtCalls(); got != 1 {
		t.Errorf("ReadAtCalls = %d, want 1", got)
	}
	if got := cs.BytesRead(); got != 100 {
		t.Errorf("BytesRead = %d, want 100", got)
	}

	var _ source.File = f
}

func TestStatsOfNonPackageFile(t *testing.T) {
	if _, ok := httpfile.StatsOf(nil); ok {
		t.Error("StatsOf(nil) ok = true, want false")
	}
	if _, ok := httpfile.StatsOf(notOurFile{}); ok {
		t.Error("StatsOf(foreign file) ok = true, want false")
	}
}

type notOurFile struct {
	source.File
}

func TestOpenNilClientUsesDefault(t *testing.T) {
	data := testData(1000)
	srv := (&fake{data: data}).server(t)
	f := mustOpen(t, secretURL(srv.URL), nil, httpfile.WithWindow(64))
	buf := make([]byte, 10)
	if _, err := f.ReadAt(buf, 0); err != nil {
		t.Fatalf("ReadAt: %v", err)
	}
	if !bytes.Equal(buf, data[:10]) {
		t.Fatal("wrong bytes")
	}
}
