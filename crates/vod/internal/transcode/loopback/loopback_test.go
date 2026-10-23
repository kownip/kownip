package loopback

import (
	"bufio"
	"bytes"
	"fmt"
	"io"
	"net"
	"net/http"
	"os"
	"os/exec"
	"path/filepath"
	"strconv"
	"strings"
	"sync"
	"testing"
	"time"
)

// bytesFile is an in-memory File.
type bytesFile []byte

func (b bytesFile) ReadAt(p []byte, off int64) (int, error) {
	if off >= int64(len(b)) {
		return 0, io.EOF
	}
	n := copy(p, b[off:])
	if n < len(p) {
		return n, io.EOF
	}
	return n, nil
}

func (b bytesFile) Size() int64 { return int64(len(b)) }

// osFile adapts an *os.File to File.
type osFile struct {
	*os.File
	size int64
}

func (f osFile) Size() int64 { return f.size }

func newServer(t *testing.T) *Server {
	t.Helper()
	s, err := New(nil)
	if err != nil {
		t.Fatalf("New: %v", err)
	}
	t.Cleanup(func() { _ = s.Close() })
	return s
}

// collector records uploads by name and returns 200 for each.
type collector struct {
	mu   sync.Mutex
	data map[string][]byte
	errs map[string]error
}

func newCollector() *collector {
	return &collector{data: map[string][]byte{}, errs: map[string]error{}}
}

// get returns what was uploaded under name and the error the callback saw.
func (c *collector) get(name string) ([]byte, bool, error) {
	c.mu.Lock()
	defer c.mu.Unlock()
	b, ok := c.data[name]
	return b, ok, c.errs[name]
}

func (c *collector) upload(name string, body io.Reader) int {
	b, err := io.ReadAll(body)
	c.mu.Lock()
	defer c.mu.Unlock()
	c.data[name] = b
	if err != nil {
		c.errs[name] = err
		return http.StatusInternalServerError
	}
	return http.StatusOK
}

func get(t *testing.T, url string, hdr map[string]string) *http.Response {
	t.Helper()
	req, err := http.NewRequest(http.MethodGet, url, nil)
	if err != nil {
		t.Fatal(err)
	}
	for k, v := range hdr {
		req.Header.Set(k, v)
	}
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatalf("GET %s: %v", url, err)
	}
	t.Cleanup(func() { _ = resp.Body.Close() })
	return resp
}

func TestInputRange(t *testing.T) {
	s := newServer(t)
	data := make([]byte, 1000)
	for i := range data {
		data[i] = byte(i)
	}
	run, unregister := s.Register(bytesFile(data), time.Time{}, nil)
	defer unregister()

	cases := []struct {
		name   string
		rng    string
		status int
		want   []byte
	}{
		{"first ten", "bytes=0-9", http.StatusPartialContent, data[0:10]},
		{"open ended", "bytes=100-", http.StatusPartialContent, data[100:]},
		{"suffix", "bytes=-10", http.StatusPartialContent, data[990:]},
		{"past end", "bytes=5000-", http.StatusRequestedRangeNotSatisfiable, nil},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			resp := get(t, run.InputURL, map[string]string{"Range": c.rng})
			if resp.StatusCode != c.status {
				t.Fatalf("status %d, want %d", resp.StatusCode, c.status)
			}
			if c.want == nil {
				return
			}
			got, err := io.ReadAll(resp.Body)
			if err != nil {
				t.Fatal(err)
			}
			if !bytes.Equal(got, c.want) {
				t.Fatalf("body %d bytes, want %d bytes", len(got), len(c.want))
			}
		})
	}

	t.Run("full body and HEAD", func(t *testing.T) {
		resp := get(t, run.InputURL, nil)
		got, _ := io.ReadAll(resp.Body)
		if resp.StatusCode != http.StatusOK || !bytes.Equal(got, data) {
			t.Fatalf("status %d, %d bytes", resp.StatusCode, len(got))
		}
		req, _ := http.NewRequest(http.MethodHead, run.InputURL, nil)
		hr, err := http.DefaultClient.Do(req)
		if err != nil {
			t.Fatal(err)
		}
		_ = hr.Body.Close()
		if hr.StatusCode != http.StatusOK || hr.ContentLength != int64(len(data)) {
			t.Fatalf("HEAD status %d length %d", hr.StatusCode, hr.ContentLength)
		}
	})
}

func TestUnknownTokenInput(t *testing.T) {
	s := newServer(t)
	resp := get(t, s.addrURL()+"/in/nosuchtoken", nil)
	if resp.StatusCode != http.StatusNotFound {
		t.Fatalf("status %d, want 404", resp.StatusCode)
	}
}

func (s *Server) addrURL() string { return "http://" + s.ln.Addr().String() }

func TestListenerIsLoopback(t *testing.T) {
	s := newServer(t)
	host, _, err := net.SplitHostPort(s.ln.Addr().String())
	if err != nil {
		t.Fatal(err)
	}
	if host != "127.0.0.1" {
		t.Fatalf("listener host %q, want 127.0.0.1", host)
	}
}

func TestNoTimeoutsExceptHeader(t *testing.T) {
	s := newServer(t)
	if s.srv.ReadTimeout != 0 || s.srv.WriteTimeout != 0 || s.srv.IdleTimeout != 0 {
		t.Fatalf("timeouts read=%v write=%v idle=%v, want all 0",
			s.srv.ReadTimeout, s.srv.WriteTimeout, s.srv.IdleTimeout)
	}
	if s.srv.ReadHeaderTimeout != 10*time.Second {
		t.Fatalf("ReadHeaderTimeout %v, want 10s", s.srv.ReadHeaderTimeout)
	}
}

// A slow reader stalls for 3 s in the middle of a range. The server must wait
// for it, not time it out.
func TestSlowReaderSurvivesStall(t *testing.T) {
	s := newServer(t)
	data := bytes.Repeat([]byte("v"), 1<<20)
	run, unregister := s.Register(bytesFile(data), time.Time{}, nil)
	defer unregister()

	req, _ := http.NewRequest(http.MethodGet, run.InputURL, nil)
	req.Header.Set("Range", "bytes=0-")
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	defer resp.Body.Close()
	one := make([]byte, 1)
	if _, err := io.ReadFull(resp.Body, one); err != nil {
		t.Fatal(err)
	}
	time.Sleep(3 * time.Second)
	rest, err := io.ReadAll(resp.Body)
	if err != nil {
		t.Fatalf("read after stall: %v", err)
	}
	if len(rest)+1 != len(data) {
		t.Fatalf("got %d bytes after stall, want %d", len(rest)+1, len(data))
	}
}

// unregister must not return while a read is in flight, and a request that
// arrives afterwards must get 404.
func TestUnregisterWaitsForRead(t *testing.T) {
	s := newServer(t)
	// The body must be far larger than the kernel send and receive socket
	// buffers, so the server is still writing when unregister is called. A
	// small body is fully buffered, the request completes server-side and
	// unregister rightly returns at once.
	data := bytes.Repeat([]byte("r"), 64<<20)
	run, unregister := s.Register(bytesFile(data), time.Time{}, nil)

	resp, err := http.Get(run.InputURL)
	if err != nil {
		t.Fatal(err)
	}
	defer resp.Body.Close()
	if _, err := io.ReadFull(resp.Body, make([]byte, 1)); err != nil {
		t.Fatal(err)
	}

	done := make(chan struct{})
	go func() {
		unregister()
		close(done)
	}()
	select {
	case <-done:
		t.Fatal("unregister returned while a read was in flight")
	case <-time.After(300 * time.Millisecond):
	}
	if _, err := io.Copy(io.Discard, resp.Body); err != nil {
		t.Fatalf("in-flight read failed: %v", err)
	}
	select {
	case <-done:
	case <-time.After(5 * time.Second):
		t.Fatal("unregister did not return after the read finished")
	}

	after, err := http.Get(run.InputURL)
	if err != nil {
		t.Fatal(err)
	}
	_ = after.Body.Close()
	if after.StatusCode != http.StatusNotFound {
		t.Fatalf("after unregister status %d, want 404", after.StatusCode)
	}
	unregister() // idempotent
}

func TestUploadChunkedReachesCallback(t *testing.T) {
	s := newServer(t)
	c := newCollector()
	run, unregister := s.Register(bytesFile(nil), time.Time{}, c.upload)
	defer unregister()

	want := bytes.Repeat([]byte("segment-bytes-"), 50000)
	pr, pw := io.Pipe()
	go func() {
		// Writes through a pipe have no length, so the request is chunked.
		for i := 0; i < len(want); i += 4096 {
			end := min(i+4096, len(want))
			if _, err := pw.Write(want[i:end]); err != nil {
				return
			}
		}
		_ = pw.Close()
	}()
	req, _ := http.NewRequest(http.MethodPut, run.OutputBase+"/seg-0.ts", pr)
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	_ = resp.Body.Close()
	if resp.StatusCode != http.StatusOK {
		t.Fatalf("status %d, want 200", resp.StatusCode)
	}
	c.mu.Lock()
	defer c.mu.Unlock()
	if !bytes.Equal(c.data["seg-0.ts"], want) {
		t.Fatalf("callback got %d bytes, want %d", len(c.data["seg-0.ts"]), len(want))
	}
}

func TestUploadTooLargeIs413(t *testing.T) {
	s := newServer(t)
	var (
		mu      sync.Mutex
		readErr error
	)
	run, unregister := s.Register(bytesFile(nil), time.Time{}, func(name string, body io.Reader) int {
		_, err := io.Copy(io.Discard, body)
		mu.Lock()
		readErr = err
		mu.Unlock()
		return http.StatusOK // must be overridden
	})
	defer unregister()

	size := int64(maxUpload + 1)
	req, _ := http.NewRequest(http.MethodPut, run.OutputBase+"/seg-0.ts", io.LimitReader(zeros{}, size))
	req.ContentLength = size
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	_ = resp.Body.Close()
	if resp.StatusCode != http.StatusRequestEntityTooLarge {
		t.Fatalf("status %d, want 413", resp.StatusCode)
	}
	mu.Lock()
	defer mu.Unlock()
	if readErr == nil {
		t.Fatal("callback saw no read error for an oversized body")
	}
}

type zeros struct{}

func (zeros) Read(p []byte) (int, error) {
	clear(p)
	return len(p), nil
}

// A chunked body cut off before its terminating chunk must reach the callback as
// a read error, so the callee can discard the partial segment.
func TestUploadTruncatedChunkedIsReadError(t *testing.T) {
	s := newServer(t)
	errCh := make(chan error, 1)
	run, unregister := s.Register(bytesFile(nil), time.Time{}, func(name string, body io.Reader) int {
		_, err := io.ReadAll(body)
		errCh <- err
		if err != nil {
			return http.StatusBadRequest
		}
		return http.StatusOK
	})
	defer unregister()

	addr := strings.TrimPrefix(s.addrURL(), "http://")
	conn, err := net.Dial("tcp", addr)
	if err != nil {
		t.Fatal(err)
	}
	path := strings.TrimPrefix(run.OutputBase, s.addrURL()) + "/seg-0.ts"
	_, err = fmt.Fprintf(conn, "PUT %s HTTP/1.1\r\nHost: %s\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n", path, addr)
	if err != nil {
		t.Fatal(err)
	}
	// Close without the final "0\r\n\r\n" chunk.
	_ = conn.Close()

	select {
	case err := <-errCh:
		if err == nil {
			t.Fatal("callback got no error for a truncated body")
		}
	case <-time.After(5 * time.Second):
		t.Fatal("callback was not called")
	}
}

func TestUploadUnknownTokenIs404(t *testing.T) {
	s := newServer(t)
	req, _ := http.NewRequest(http.MethodPut, s.addrURL()+"/out/nosuchtoken/seg-0.ts", strings.NewReader("x"))
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	_ = resp.Body.Close()
	if resp.StatusCode != http.StatusNotFound {
		t.Fatalf("status %d, want 404", resp.StatusCode)
	}
}

func TestDeleteAnswers204AndWrongMethodIs405(t *testing.T) {
	s := newServer(t)
	run, unregister := s.Register(bytesFile(nil), time.Time{}, func(string, io.Reader) int { return 200 })
	defer unregister()

	req, _ := http.NewRequest(http.MethodDelete, run.OutputBase+"/ffmpeg.m3u8", nil)
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	_ = resp.Body.Close()
	if resp.StatusCode != http.StatusNoContent {
		t.Fatalf("DELETE status %d, want 204", resp.StatusCode)
	}

	req, _ = http.NewRequest(http.MethodPost, run.OutputBase+"/seg-0.ts", strings.NewReader("x"))
	resp, err = http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	_ = resp.Body.Close()
	if resp.StatusCode != http.StatusMethodNotAllowed {
		t.Fatalf("POST status %d, want 405", resp.StatusCode)
	}
}

// unregister must wait for an upload that is still being read, so that when it
// returns the callback has finished and no upload can arrive later.
func TestUnregisterWaitsForUpload(t *testing.T) {
	s := newServer(t)
	started := make(chan struct{})
	finished := make(chan struct{})
	release := make(chan struct{})
	run, unregister := s.Register(bytesFile(nil), time.Time{}, func(name string, body io.Reader) int {
		close(started)
		<-release
		_, _ = io.Copy(io.Discard, body)
		close(finished)
		return http.StatusOK
	})

	pr, pw := io.Pipe()
	go func() {
		req, _ := http.NewRequest(http.MethodPut, run.OutputBase+"/seg-0.ts", pr)
		if resp, err := http.DefaultClient.Do(req); err == nil {
			_ = resp.Body.Close()
		}
	}()
	_, _ = pw.Write([]byte("part"))
	<-started

	done := make(chan struct{})
	go func() {
		unregister()
		close(done)
	}()
	select {
	case <-done:
		t.Fatal("unregister returned while an upload was in flight")
	case <-time.After(300 * time.Millisecond):
	}
	close(release)
	_ = pw.Close()
	select {
	case <-done:
	case <-time.After(5 * time.Second):
		t.Fatal("unregister did not return after the upload finished")
	}
	select {
	case <-finished:
	default:
		t.Fatal("unregister returned before the callback finished")
	}
}

func TestCloseClosesIdleConnections(t *testing.T) {
	s, err := New(nil)
	if err != nil {
		t.Fatal(err)
	}
	run, unregister := s.Register(bytesFile([]byte("abc")), time.Time{}, nil)
	defer unregister()
	resp, err := http.Get(run.InputURL)
	if err != nil {
		t.Fatal(err)
	}
	_ = resp.Body.Close()
	if err := s.Close(); err != nil {
		t.Fatal(err)
	}
	if _, err := net.DialTimeout("tcp", s.ln.Addr().String(), time.Second); err == nil {
		t.Fatal("listener still accepts after Close")
	}
}

// ffmpeg reads one fixture through /in/ and uploads its HLS segments through
// /out/, using the §6 output arguments. Both directions go through this server
// in one ffmpeg process.
func TestRealFFmpegBothDirections(t *testing.T) {
	ffmpeg, err := exec.LookPath("ffmpeg")
	if err != nil {
		t.Skip("ffmpeg not installed")
	}
	ffprobe, err := exec.LookPath("ffprobe")
	if err != nil {
		t.Fatalf("ffprobe is needed to check keyframes: %v", err)
	}
	corpus := filepath.Join("..", "..", "..", "tests", "corpus", "files")

	for _, fixture := range []string{"avc_aac.mp4", "avc_aac.mkv"} {
		t.Run(fixture, func(t *testing.T) {
			path := filepath.Join(corpus, fixture)
			f, err := os.Open(path)
			if err != nil {
				t.Fatalf("corpus fixture %s: %v", path, err)
			}
			defer f.Close()
			st, err := f.Stat()
			if err != nil {
				t.Fatal(err)
			}

			s := newServer(t)
			c := newCollector()
			run, unregister := s.Register(osFile{File: f, size: st.Size()}, st.ModTime(), c.upload)
			defer unregister()

			const segDur = 4
			args := []string{
				"-hide_banner", "-nostdin", "-loglevel", "error", "-y",
				"-reconnect", "1", "-reconnect_on_network_error", "1", "-reconnect_delay_max", "5",
				"-i", run.InputURL,
				"-map", "0:v:0", "-map", "0:a:0",
				"-vf", "format=yuv420p",
				"-c:v", "libx264", "-preset", "ultrafast", "-profile:v", "high", "-level:v", "4.1",
				"-crf", "21", "-maxrate", "2M", "-bufsize", "4M", "-sc_threshold", "0",
				"-force_key_frames", fmt.Sprintf("expr:gte(t,n_forced*%d)", segDur),
				"-c:a", "aac", "-ac", "2", "-b:a", "160k",
				"-output_ts_offset", "10.000", "-muxdelay", "0", "-muxpreload", "0",
				"-f", "hls", "-hls_time", strconv.Itoa(segDur), "-hls_list_size", "0",
				"-hls_playlist_type", "event", "-hls_segment_type", "mpegts",
				"-method", "PUT", "-http_persistent", "1", "-start_number", "0",
				"-hls_segment_filename", run.OutputBase + "/seg-%d.ts",
				run.OutputBase + "/ffmpeg.m3u8",
			}
			out, err := exec.Command(ffmpeg, args...).CombinedOutput()
			if err != nil {
				t.Fatalf("ffmpeg: %v\n%s", err, out)
			}

			// The fixtures are 12 s long, so 4 s segments give seg-0 to seg-2.
			for k := 0; k < 3; k++ {
				name := fmt.Sprintf("seg-%d.ts", k)
				seg, ok, uerr := c.get(name)
				if !ok {
					t.Fatalf("%s was not uploaded", name)
				}
				if uerr != nil {
					t.Fatalf("%s upload error: %v", name, uerr)
				}
				first, flags := firstVideoPacket(t, ffprobe, seg)
				want := 10.0 + float64(segDur*k)
				if d := first - want; d > 0.001 || d < -0.001 {
					t.Errorf("%s first video pts %.6f, want %.3f", name, first, want)
				}
				if !strings.HasPrefix(flags, "K") {
					t.Errorf("%s first video packet flags %q, want a keyframe", name, flags)
				}
			}
			if _, ok, _ := c.get("ffmpeg.m3u8"); !ok {
				t.Error("playlist was not uploaded")
			}
		})
	}
}

// firstVideoPacket returns the pts (s) and flags of the first video packet in
// an MPEG-TS segment.
func firstVideoPacket(t *testing.T, ffprobe string, seg []byte) (float64, string) {
	t.Helper()
	tmp := filepath.Join(t.TempDir(), "seg.ts")
	if err := os.WriteFile(tmp, seg, 0o600); err != nil {
		t.Fatal(err)
	}
	out, err := exec.Command(ffprobe, "-v", "error", "-select_streams", "v:0",
		"-show_entries", "packet=pts_time,flags", "-of", "csv=p=0", tmp).Output()
	if err != nil {
		t.Fatalf("ffprobe: %v", err)
	}
	sc := bufio.NewScanner(bytes.NewReader(out))
	if !sc.Scan() {
		t.Fatal("ffprobe reported no video packets")
	}
	// csv=p=0 leaves a trailing comma when a packet has no flags field.
	parts := strings.Split(strings.TrimSuffix(sc.Text(), ","), ",")
	if len(parts) != 2 {
		t.Fatalf("unexpected ffprobe line %q", sc.Text())
	}
	pts, err := strconv.ParseFloat(parts[0], 64)
	if err != nil {
		t.Fatalf("pts %q: %v", parts[0], err)
	}
	return pts, parts[1]
}
