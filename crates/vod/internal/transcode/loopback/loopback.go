// Package loopback serves the two halves of one transcode run on 127.0.0.1: the
// source file that ffmpeg reads (GET with Range) and the segments that ffmpeg
// uploads (PUT). ffmpeg reaches vod only through this listener, so every byte it
// reads still goes through File.ReadAt under the caller's lease, and every
// segment it writes is handed to vod's own storage.
//
// Why there are no timeouts past the header read: ffmpeg is paused with SIGSTOP
// while its run is ahead of the viewer, and it keeps its input and upload
// connections open for the whole pause. A timer on either side would close them
// under a process that cannot notice, so connections end only when their run is
// unregistered or the server is closed.
package loopback

import (
	"context"
	"crypto/rand"
	"encoding/hex"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"net"
	"net/http"
	"strings"
	"sync"
	"time"
)

// maxUpload bounds one segment. A 4 s 1080p segment at the top bitrate is far
// below it; the bound stops a runaway upload from filling the disk.
const maxUpload = 64 << 20

// File is the source a run reads. source.File satisfies it.
type File interface {
	io.ReaderAt
	Size() int64
}

// UploadFunc receives one finished upload for a run. name is the last path
// element ("seg-12.ts", "ffmpeg.m3u8"). body is the request body; it fails with
// an error if the upload ends early. The returned status is written back.
type UploadFunc func(name string, body io.Reader) (status int)

// Run holds the two URLs ffmpeg is given for one run.
type Run struct {
	InputURL   string // http://127.0.0.1:<port>/in/<token>
	OutputBase string // http://127.0.0.1:<port>/out/<token>
}

type connKey struct{}

// entry is one registered run. inflight and conns are how unregister knows that
// no request for the run is still reading or uploading, and which connections
// to close once it is not.
type entry struct {
	file     File
	modTime  time.Time
	onUpload UploadFunc

	inflight sync.WaitGroup
	conns    map[net.Conn]struct{}
	once     sync.Once
}

// Server is the loopback listener shared by all runs.
type Server struct {
	ln     net.Listener
	srv    *http.Server
	logger *slog.Logger

	mu      sync.Mutex
	closed  bool
	entries map[string]*entry
}

// New starts a listener on 127.0.0.1 with an ephemeral port.
func New(logger *slog.Logger) (*Server, error) {
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		return nil, fmt.Errorf("loopback: listen: %w", err)
	}
	if logger == nil {
		logger = slog.Default()
	}
	s := &Server{ln: ln, logger: logger, entries: make(map[string]*entry)}
	s.srv = &http.Server{
		Handler: http.HandlerFunc(s.serveHTTP),
		// Only the header read is bounded. ReadTimeout, WriteTimeout and
		// IdleTimeout stay zero so that a paused ffmpeg is not timed out.
		ReadHeaderTimeout: 10 * time.Second,
		// The connection is carried in the request context so that a handler
		// can record which run's connection it is.
		ConnContext: func(ctx context.Context, c net.Conn) context.Context {
			return context.WithValue(ctx, connKey{}, c)
		},
	}
	go func() {
		if err := s.srv.Serve(ln); err != nil && !errors.Is(err, http.ErrServerClosed) {
			s.logger.Error("loopback: serve", "err", err)
		}
	}()
	return s, nil
}

// Register makes f readable at a fresh token and sends its uploads to onUpload.
// The caller keeps its File lease until the returned function has run. After
// Close, Register returns a zero Run and a function that does nothing.
func (s *Server) Register(f File, modTime time.Time, onUpload UploadFunc) (Run, func()) {
	var b [16]byte
	// Since Go 1.24, crypto/rand.Read never returns an error.
	_, _ = rand.Read(b[:])
	token := hex.EncodeToString(b[:])
	e := &entry{
		file:     f,
		modTime:  modTime,
		onUpload: onUpload,
		conns:    make(map[net.Conn]struct{}),
	}
	s.mu.Lock()
	if s.closed {
		s.mu.Unlock()
		return Run{}, func() {}
	}
	s.entries[token] = e
	s.mu.Unlock()

	base := "http://" + s.ln.Addr().String()
	run := Run{InputURL: base + "/in/" + token, OutputBase: base + "/out/" + token}
	return run, func() { s.unregister(token, e) }
}

// Close stops the listener, closes every connection and waits for the requests
// that were in flight.
func (s *Server) Close() error {
	s.mu.Lock()
	if s.closed {
		s.mu.Unlock()
		return nil
	}
	s.closed = true
	entries := s.entries
	s.entries = make(map[string]*entry)
	s.mu.Unlock()

	err := s.srv.Close()
	for token, e := range entries {
		s.unregister(token, e)
	}
	if err != nil {
		return fmt.Errorf("loopback: close: %w", err)
	}
	return nil
}

// unregister removes the run so that new requests get 404, waits for the
// requests already in flight, and then closes the run's connections. Concurrent
// callers wait for the first one to finish, so when any call returns no upload
// for the run can arrive later.
func (s *Server) unregister(token string, e *entry) {
	e.once.Do(func() {
		s.mu.Lock()
		if s.entries[token] == e {
			delete(s.entries, token)
		}
		s.mu.Unlock()

		e.inflight.Wait()

		s.mu.Lock()
		conns := e.conns
		e.conns = nil
		s.mu.Unlock()
		for c := range conns {
			_ = c.Close()
		}
	})
}

// acquire looks up the run for token and pins it until the returned release
// function runs. Taking the WaitGroup count under s.mu is what makes unregister's
// Wait safe: no request can join a run after it has been removed from the map.
func (s *Server) acquire(r *http.Request, token string) (*entry, func(), bool) {
	c, _ := r.Context().Value(connKey{}).(net.Conn)
	s.mu.Lock()
	defer s.mu.Unlock()
	e := s.entries[token]
	if e == nil {
		return nil, nil, false
	}
	e.inflight.Add(1)
	if c != nil && e.conns != nil {
		e.conns[c] = struct{}{}
	}
	return e, e.inflight.Done, true
}

func (s *Server) serveHTTP(w http.ResponseWriter, r *http.Request) {
	switch {
	case strings.HasPrefix(r.URL.Path, "/in/"):
		token := strings.TrimPrefix(r.URL.Path, "/in/")
		if token == "" || strings.Contains(token, "/") {
			http.NotFound(w, r)
			return
		}
		s.serveInput(w, r, token)
	case strings.HasPrefix(r.URL.Path, "/out/"):
		token, name, ok := strings.Cut(strings.TrimPrefix(r.URL.Path, "/out/"), "/")
		if !ok || token == "" || name == "" || strings.Contains(name, "/") {
			http.NotFound(w, r)
			return
		}
		s.serveOutput(w, r, token, name)
	default:
		http.NotFound(w, r)
	}
}

func (s *Server) serveInput(w http.ResponseWriter, r *http.Request, token string) {
	if r.Method != http.MethodGet && r.Method != http.MethodHead {
		w.Header().Set("Allow", "GET, HEAD")
		http.Error(w, "method not allowed", http.StatusMethodNotAllowed)
		return
	}
	e, done, ok := s.acquire(r, token)
	if !ok {
		http.NotFound(w, r)
		return
	}
	defer done()
	// ServeContent provides Range, 206 and 416. The section reader keeps the
	// read offset per request, so concurrent requests do not share it.
	http.ServeContent(w, r, "", e.modTime, io.NewSectionReader(e.file, 0, e.file.Size()))
}

func (s *Server) serveOutput(w http.ResponseWriter, r *http.Request, token, name string) {
	switch r.Method {
	case http.MethodPut:
	case http.MethodDelete:
		// ffmpeg does not send DELETE with -hls_list_size 0. The answer is
		// harmless if it ever does.
		_, done, ok := s.acquire(r, token)
		if !ok {
			http.NotFound(w, r)
			return
		}
		done()
		w.WriteHeader(http.StatusNoContent)
		return
	default:
		w.Header().Set("Allow", "PUT, DELETE")
		http.Error(w, "method not allowed", http.StatusMethodNotAllowed)
		return
	}

	e, done, ok := s.acquire(r, token)
	if !ok {
		http.NotFound(w, r)
		return
	}
	defer done()
	body := &trackedBody{r: http.MaxBytesReader(w, r.Body, maxUpload)}
	status := e.onUpload(name, body)
	// The callee only sees a read error. Report the size limit as 413 rather
	// than whatever the callee chose to answer.
	if body.tooBig {
		status = http.StatusRequestEntityTooLarge
	}
	if status < 100 || status > 999 {
		status = http.StatusInternalServerError
	}
	w.WriteHeader(status)
}

// trackedBody remembers whether the size limit was hit, because the error the
// callee receives does not say so in a way it can test for after it returns.
type trackedBody struct {
	r      io.Reader
	tooBig bool
}

func (b *trackedBody) Read(p []byte) (int, error) {
	n, err := b.r.Read(p)
	var mbe *http.MaxBytesError
	if errors.As(err, &mbe) {
		b.tooBig = true
	}
	return n, err
}
