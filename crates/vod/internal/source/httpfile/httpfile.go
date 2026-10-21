// Package httpfile implements source.File over an http(s) URL with ranged
// GETs, for WebDAV and presigned object-store links.
//
// The URL is a bearer credential: it never appears in a returned error, a log
// line or a Version value.
package httpfile

import (
	"context"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"os"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"time"

	"github.com/kownip/vod/internal/source"
)

// defaultWindow is the read-ahead size used when no WithWindow option is given.
const defaultWindow = 256 << 10

var (
	// ErrRangeUnsupported is returned when the server answers a ranged GET
	// with 200 instead of a partial response.
	ErrRangeUnsupported = errors.New("vod: server does not support range requests")

	// ErrChanged is returned when the remote object was replaced while it was
	// being read: an ETag no longer matches, or the size changed. It is the
	// same value as source.ErrChanged so the engine can classify it without
	// importing this package.
	ErrChanged = source.ErrChanged

	errBadResponse = errors.New("vod: invalid remote response")
	errBadRange    = errors.New("vod: invalid content range")
)

// Option configures Open.
type Option func(*config)

type config struct {
	window int
}

// WithWindow sets the read-ahead window in bytes. The default is 256 KiB;
// non-positive values leave the default unchanged.
func WithWindow(n int) Option {
	return func(c *config) {
		if n > 0 {
			c.window = n
		}
	}
}

// Stats counts the HTTP requests and response-body bytes used by a File.
type Stats struct {
	Requests int64
	Bytes    int64
}

// StatsOf returns the counters of a File returned by Open. ok is false for a
// File from another implementation.
func StatsOf(f source.File) (Stats, bool) {
	hf, ok := f.(*file)
	if !ok || hf == nil {
		return Stats{}, false
	}
	return Stats{Requests: hf.requests.Load(), Bytes: hf.bytes.Load()}, true
}

// Open returns a File for rawURL. It issues one ranged GET for the first
// window; the response headers supply Size, ModTime and Version.
func Open(ctx context.Context, rawURL string, c *http.Client, opts ...Option) (source.File, error) {
	cfg := config{window: defaultWindow}
	for _, opt := range opts {
		if opt != nil {
			opt(&cfg)
		}
	}
	if c == nil {
		c = http.DefaultClient
	}
	f := &file{ctx: ctx, client: c, rawURL: rawURL, window: cfg.window}

	resp, err := f.request(0, int64(cfg.window))
	if err != nil {
		return nil, err
	}
	defer resp.Body.Close()

	switch resp.StatusCode {
	case http.StatusPartialContent:
		start, end, total, ok := parseContentRange(resp.Header.Get("Content-Range"))
		if !ok || start != 0 || total <= 0 || end < start || end >= total {
			return nil, errBadRange
		}
		body, err := f.readExact(resp.Body, end-start+1)
		if err != nil {
			return nil, err
		}
		f.size = total
		f.etag = resp.Header.Get("ETag")
		lm := resp.Header.Get("Last-Modified")
		f.modTime = parseModTime(lm)
		f.version = versionFor(f.etag, total, lm)
		f.buf = body
		f.bufOff = 0
		return f, nil

	case http.StatusOK:
		// The server ignored Range. Do not drain the body: close it now.
		return nil, ErrRangeUnsupported

	case http.StatusRequestedRangeNotSatisfiable:
		// A 416 for bytes=0-... with a zero total is an empty object.
		total, ok := parseUnsatisfiedRange(resp.Header.Get("Content-Range"))
		if !ok || total != 0 {
			return nil, statusError(resp.StatusCode)
		}
		f.etag = resp.Header.Get("ETag")
		lm := resp.Header.Get("Last-Modified")
		f.modTime = parseModTime(lm)
		f.version = versionFor(f.etag, 0, lm)
		return f, nil

	default:
		return nil, statusError(resp.StatusCode)
	}
}

// file is one opened remote object. size, modTime, etag and version are set
// once by Open; the read-ahead window is guarded by mu.
type file struct {
	ctx    context.Context
	client *http.Client
	rawURL string
	window int

	requests atomic.Int64
	bytes    atomic.Int64

	mu      sync.Mutex
	size    int64
	modTime time.Time
	etag    string
	version string
	buf     []byte
	bufOff  int64
	closed  bool
}

var _ source.File = (*file)(nil)

func (f *file) Size() int64        { return f.size }
func (f *file) ModTime() time.Time { return f.modTime }
func (f *file) Version() string    { return f.version }

func (f *file) Close() error {
	f.mu.Lock()
	defer f.mu.Unlock()
	if f.closed {
		return nil
	}
	f.closed = true
	f.buf = nil
	return nil
}

func (f *file) ReadAt(p []byte, off int64) (int, error) {
	if off < 0 {
		return 0, errors.New("vod: negative read offset")
	}

	f.mu.Lock()
	closed := f.closed
	size := f.size
	f.mu.Unlock()
	if closed {
		return 0, errClosed()
	}
	if off >= size {
		return 0, io.EOF
	}

	n := len(p)
	if int64(n) > size-off {
		n = int(size - off)
	}
	if n == 0 {
		return 0, nil
	}
	atEOF := off+int64(n) == size

	// Serve from the cached window when it contains the whole read.
	f.mu.Lock()
	if f.closed {
		f.mu.Unlock()
		return 0, errClosed()
	}
	if len(f.buf) > 0 && off >= f.bufOff && off+int64(n) <= f.bufOff+int64(len(f.buf)) {
		copy(p[:n], f.buf[off-f.bufOff:])
		f.mu.Unlock()
		return readResult(n, atEOF)
	}
	f.mu.Unlock()

	if err := f.ctx.Err(); err != nil {
		return 0, ctxError(f.ctx)
	}

	if n > f.window {
		// A read larger than the window is fetched exactly and does not
		// replace the read-ahead buffer.
		data, err := f.fetch(off, int64(n))
		if err != nil {
			return 0, err
		}
		if len(data) < n {
			return 0, io.ErrUnexpectedEOF
		}
		copy(p[:n], data[:n])
		return readResult(n, atEOF)
	}

	length := int64(f.window)
	if length > size-off {
		length = size - off
	}
	data, err := f.fetch(off, length)
	if err != nil {
		return 0, err
	}
	if len(data) < n {
		return 0, io.ErrUnexpectedEOF
	}
	f.mu.Lock()
	if f.closed {
		f.mu.Unlock()
		return 0, errClosed()
	}
	f.buf = data
	f.bufOff = off
	f.mu.Unlock()

	copy(p[:n], data[:n])
	return readResult(n, atEOF)
}

func readResult(n int, atEOF bool) (int, error) {
	if atEOF {
		return n, io.EOF
	}
	return n, nil
}

func (f *file) fetch(start, length int64) ([]byte, error) {
	resp, err := f.request(start, length)
	if err != nil {
		return nil, err
	}
	defer resp.Body.Close()

	switch resp.StatusCode {
	case http.StatusPartialContent:
		rstart, rend, total, ok := parseContentRange(resp.Header.Get("Content-Range"))
		if !ok {
			return nil, errBadRange
		}
		wantEnd := start + length - 1
		if wantEnd >= f.size {
			wantEnd = f.size - 1
		}
		if rstart != start || rend < wantEnd {
			return nil, errBadRange
		}
		if total != f.size {
			return nil, fmt.Errorf("%w: remote size is now %d", ErrChanged, total)
		}
		if rend >= total {
			return nil, errBadRange
		}
		return f.readExact(resp.Body, rend-rstart+1)

	case http.StatusOK:
		return nil, ErrRangeUnsupported

	case http.StatusPreconditionFailed:
		return nil, fmt.Errorf("%w: remote status %d", ErrChanged, resp.StatusCode)

	default:
		return nil, statusError(resp.StatusCode)
	}
}

// request issues one ranged GET. The optional ETag from Open is sent as
// If-Match so a replaced object fails instead of producing mixed bytes.
func (f *file) request(start, length int64) (*http.Response, error) {
	req, err := http.NewRequestWithContext(f.ctx, http.MethodGet, f.rawURL, nil)
	if err != nil {
		// The *url.Error from a malformed URL contains the URL: drop it.
		return nil, errors.New("vod: invalid remote URL")
	}
	req.Header.Set("Range", "bytes="+strconv.FormatInt(start, 10)+"-"+strconv.FormatInt(start+length-1, 10))
	// If-Match needs a strong validator (RFC 7232 s3.1); a weak ETag would 412
	// every read, so for those the Content-Range total check is the guard.
	if f.etag != "" && !strings.HasPrefix(f.etag, "W/") {
		req.Header.Set("If-Match", f.etag)
	}
	f.requests.Add(1)
	resp, err := f.client.Do(req)
	if err != nil {
		return nil, transportError(err)
	}
	return resp, nil
}

// readExact reads want bytes and never reports a silent short read.
func (f *file) readExact(r io.Reader, want int64) ([]byte, error) {
	body, err := io.ReadAll(io.LimitReader(r, want+1))
	f.bytes.Add(int64(len(body)))
	if err != nil {
		if f.ctx.Err() != nil {
			return nil, ctxError(f.ctx)
		}
		return nil, io.ErrUnexpectedEOF
	}
	if int64(len(body)) < want {
		return nil, io.ErrUnexpectedEOF
	}
	if int64(len(body)) > want {
		return nil, fmt.Errorf("%w: body longer than its Content-Range", errBadResponse)
	}
	return body, nil
}

func errClosed() error {
	return fmt.Errorf("vod: file is closed: %w", os.ErrClosed)
}

func ctxError(ctx context.Context) error {
	return fmt.Errorf("vod: http request: %w", ctx.Err())
}

// transportError deliberately drops the text of *url.Error (and of the cause)
// because it can contain the URL, including its query string and userinfo.
func transportError(err error) error {
	switch {
	case errors.Is(err, context.Canceled):
		return fmt.Errorf("vod: http request canceled: %w", context.Canceled)
	case errors.Is(err, context.DeadlineExceeded):
		return fmt.Errorf("vod: http request timed out: %w", context.DeadlineExceeded)
	}
	var netErr net.Error
	if errors.As(err, &netErr) && netErr.Timeout() {
		return fmt.Errorf("vod: http request timed out: %w", context.DeadlineExceeded)
	}
	var opErr *net.OpError
	if errors.As(err, &opErr) {
		return errors.New("vod: http request failed: connection error")
	}
	return errors.New("vod: http request failed")
}

// statusError describes a non-206 response without exposing the request URL.
func statusError(code int) error {
	switch code {
	case http.StatusNotFound:
		return fmt.Errorf("%w: remote status %d", source.ErrNotFound, code)
	case http.StatusPreconditionFailed:
		return fmt.Errorf("%w: remote status %d", ErrChanged, code)
	default:
		return fmt.Errorf("vod: remote returned status %d", code)
	}
}

func parseModTime(lastModified string) time.Time {
	if lastModified == "" {
		return time.Time{}
	}
	t, err := http.ParseTime(lastModified)
	if err != nil {
		return time.Time{}
	}
	return t
}

// versionFor builds the weak content identity. Without an ETag it is only as
// strong as the size and Last-Modified pair.
func versionFor(etag string, size int64, lastModified string) string {
	if etag != "" {
		return "etag:" + etag
	}
	if lastModified != "" {
		return "lm:" + strconv.FormatInt(size, 10) + "-" + lastModified
	}
	return "size:" + strconv.FormatInt(size, 10)
}

// parseContentRange parses "bytes START-END/TOTAL".
func parseContentRange(s string) (start, end, total int64, ok bool) {
	const prefix = "bytes "
	if !strings.HasPrefix(s, prefix) {
		return 0, 0, 0, false
	}
	rangePart, totalPart, found := strings.Cut(strings.TrimPrefix(s, prefix), "/")
	if !found || totalPart == "*" {
		return 0, 0, 0, false
	}
	startPart, endPart, found := strings.Cut(rangePart, "-")
	if !found {
		return 0, 0, 0, false
	}
	var err error
	if start, err = strconv.ParseInt(startPart, 10, 64); err != nil {
		return 0, 0, 0, false
	}
	if end, err = strconv.ParseInt(endPart, 10, 64); err != nil {
		return 0, 0, 0, false
	}
	if total, err = strconv.ParseInt(totalPart, 10, 64); err != nil {
		return 0, 0, 0, false
	}
	if start < 0 || end < start || total < 0 {
		return 0, 0, 0, false
	}
	return start, end, total, true
}

// parseUnsatisfiedRange parses the Content-Range of a 416: "bytes */TOTAL".
func parseUnsatisfiedRange(s string) (int64, bool) {
	const prefix = "bytes "
	if !strings.HasPrefix(s, prefix) {
		return 0, false
	}
	rest := strings.TrimPrefix(s, prefix)
	if !strings.HasPrefix(rest, "*/") {
		return 0, false
	}
	total, err := strconv.ParseInt(strings.TrimPrefix(rest, "*/"), 10, 64)
	if err != nil || total < 0 {
		return 0, false
	}
	return total, true
}
