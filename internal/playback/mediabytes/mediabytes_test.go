package mediabytes

import (
	"bytes"
	"io"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"
)

func serve(t *testing.T, c *Counter, h http.HandlerFunc, r *http.Request) *httptest.ResponseRecorder {
	t.Helper()
	rec := httptest.NewRecorder()
	c.Wrap(h).ServeHTTP(rec, r)
	return rec
}

func TestWrapCountsBytesWritten(t *testing.T) {
	tests := []struct {
		name string
		body string
		want uint64
	}{
		{"body", "0123456789", 10},
		{"zero length", "", 0},
	}
	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			c := New(nil)
			rec := serve(t, c, func(w http.ResponseWriter, _ *http.Request) {
				_, _ = w.Write([]byte(tt.body))
			}, httptest.NewRequest(http.MethodGet, "/", nil))
			if got := c.Total(); got != tt.want {
				t.Errorf("Total() = %d, want %d", got, tt.want)
			}
			if rec.Body.String() != tt.body {
				t.Errorf("body = %q, want %q", rec.Body.String(), tt.body)
			}
		})
	}
}

func TestWrapCountsPartialWrites(t *testing.T) {
	c := New(nil)
	serve(t, c, func(w http.ResponseWriter, _ *http.Request) {
		_, _ = w.Write([]byte("abc"))
		_, _ = w.Write(nil)
		_, _ = w.Write([]byte("defgh"))
	}, httptest.NewRequest(http.MethodGet, "/", nil))
	if got := c.Total(); got != 8 {
		t.Errorf("Total() = %d, want 8", got)
	}
}

func TestWrapCountsRangeResponse(t *testing.T) {
	const content = "0123456789"
	c := New(nil)
	r := httptest.NewRequest(http.MethodGet, "/", nil)
	r.Header.Set("Range", "bytes=2-5")
	rec := serve(t, c, func(w http.ResponseWriter, r *http.Request) {
		http.ServeContent(w, r, "clip.bin", time.Time{}, strings.NewReader(content))
	}, r)
	if rec.Code != http.StatusPartialContent {
		t.Fatalf("status = %d, want 206", rec.Code)
	}
	if got := c.Total(); got != 4 {
		t.Errorf("Total() = %d, want 4 (the ranged bytes only)", got)
	}
}

func TestWrapReadFromCountsAndDelegates(t *testing.T) {
	payload := strings.Repeat("x", 1000)
	var delegated bool
	c := New(nil)
	w := &readFromRecorder{ResponseRecorder: httptest.NewRecorder(), onReadFrom: func() { delegated = true }}
	c.Wrap(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
		n, err := io.Copy(w, struct{ io.Reader }{strings.NewReader(payload)})
		if err != nil || n != 1000 {
			t.Errorf("io.Copy = %d, %v", n, err)
		}
	})).ServeHTTP(w, httptest.NewRequest(http.MethodGet, "/", nil))
	if !delegated {
		t.Error("ReadFrom was not delegated to the underlying writer")
	}
	if got := c.Total(); got != 1000 {
		t.Errorf("Total() = %d, want 1000", got)
	}
}

func TestWrapReadFromWithoutUnderlyingReaderFrom(t *testing.T) {
	c := New(nil)
	rec := httptest.NewRecorder()
	type plainWriter struct {
		http.ResponseWriter
	}
	c.Wrap(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
		rf, ok := w.(io.ReaderFrom)
		if !ok {
			t.Fatal("wrapper does not implement io.ReaderFrom")
		}
		n, err := rf.ReadFrom(strings.NewReader("hello"))
		if err != nil || n != 5 {
			t.Errorf("ReadFrom = %d, %v", n, err)
		}
	})).ServeHTTP(plainWriter{rec}, httptest.NewRequest(http.MethodGet, "/", nil))
	if got := c.Total(); got != 5 {
		t.Errorf("Total() = %d, want 5", got)
	}
	if rec.Body.String() != "hello" {
		t.Errorf("body = %q, want hello", rec.Body.String())
	}
}

func TestWrapFlushReachesFlusher(t *testing.T) {
	c := New(nil)
	rec := serve(t, c, func(w http.ResponseWriter, _ *http.Request) {
		_, _ = w.Write([]byte("chunk"))
		http.NewResponseController(w).Flush()
	}, httptest.NewRequest(http.MethodGet, "/", nil))
	if !rec.Flushed {
		t.Error("Flush did not reach the underlying writer")
	}
	if got := c.Total(); got != 5 {
		t.Errorf("Total() = %d, want 5", got)
	}
}

func TestWrapUnwrapsForResponseController(t *testing.T) {
	c := New(nil)
	serve(t, c, func(w http.ResponseWriter, _ *http.Request) {
		if _, ok := w.(interface{ Unwrap() http.ResponseWriter }); !ok {
			t.Error("wrapper has no Unwrap method")
		}
		if err := http.NewResponseController(w).Flush(); err != nil {
			t.Errorf("ResponseController.Flush = %v", err)
		}
	}, httptest.NewRequest(http.MethodGet, "/", nil))
}

func TestAddAndTotal(t *testing.T) {
	var mirrored uint64
	c := New(func(n uint64) { mirrored += n })
	c.Add(7)
	c.Add(0)
	c.Add(3)
	if got := c.Total(); got != 10 {
		t.Errorf("Total() = %d, want 10", got)
	}
	if mirrored != 10 {
		t.Errorf("mirror saw %d, want 10", mirrored)
	}
}

func TestWrapBodyIsByteExact(t *testing.T) {
	c := New(nil)
	data := bytes.Repeat([]byte{1, 2, 3}, 100)
	rec := serve(t, c, func(w http.ResponseWriter, _ *http.Request) {
		_, _ = w.Write(data)
	}, httptest.NewRequest(http.MethodGet, "/", nil))
	if !bytes.Equal(rec.Body.Bytes(), data) {
		t.Error("body changed through the wrapper")
	}
}

// readFromRecorder is a recorder that also implements io.ReaderFrom, so the
// test can see whether the wrapper delegates to it.
type readFromRecorder struct {
	*httptest.ResponseRecorder
	onReadFrom func()
}

func (r *readFromRecorder) ReadFrom(src io.Reader) (int64, error) {
	r.onReadFrom()
	return io.Copy(r.ResponseRecorder, src)
}

func TestWrapReportsBytesToRequestSink(t *testing.T) {
	c := New(nil)
	var sunk uint64
	r := httptest.NewRequest(http.MethodGet, "/", nil)
	r = r.WithContext(WithSink(r.Context(), func(n uint64) { sunk += n }))

	rec := serve(t, c, func(w http.ResponseWriter, _ *http.Request) {
		io.WriteString(w, "hello")
		io.WriteString(w, "")
		io.WriteString(w, " world")
	}, r)

	if got := rec.Body.String(); got != "hello world" {
		t.Fatalf("body = %q", got)
	}
	if sunk != 11 || c.Total() != 11 {
		t.Errorf("sink = %d, total = %d; want 11 and 11", sunk, c.Total())
	}
}

func TestWrapWithoutSinkStillCounts(t *testing.T) {
	c := New(nil)
	rec := serve(t, c, func(w http.ResponseWriter, _ *http.Request) {
		io.WriteString(w, "abc")
	}, httptest.NewRequest(http.MethodGet, "/", nil))

	if rec.Body.String() != "abc" || c.Total() != 3 {
		t.Errorf("body = %q, total = %d; want abc and 3", rec.Body.String(), c.Total())
	}
}
