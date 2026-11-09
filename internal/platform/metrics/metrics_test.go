package metrics

import (
	"bytes"
	"fmt"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync"
	"testing"
	"time"
)

// newTestRegistry is a registry without the HTTP families, so golden output
// holds only what a test registers.
func newTestRegistry() *Registry {
	return &Registry{collectors: map[string]collector{}}
}

func expose(t *testing.T, r *Registry) string {
	t.Helper()
	rec := httptest.NewRecorder()
	r.Handler().ServeHTTP(rec, httptest.NewRequest("GET", "/metrics", nil))
	if got := rec.Header().Get("Content-Type"); got != "text/plain; version=0.0.4; charset=utf-8" {
		t.Errorf("Content-Type = %q", got)
	}
	return rec.Body.String()
}

func TestExpositionFormat(t *testing.T) {
	r := newTestRegistry()
	events := r.NewCounterVec("app_events_total", "Events.\nSecond \\ line.", "kind")
	queue := r.NewGauge("app_queue_depth", "Queued items.")
	latency := r.NewHistogramVec("app_latency_seconds", "Latency.", []float64{0.1, 1}, "route")

	events.WithLabelValues("b").Add(2)
	events.WithLabelValues(`say "hi"`).Inc()
	events.WithLabelValues("a\\b\nc").Inc()
	events.WithLabelValues("a").Inc()
	queue.Set(3)
	for _, v := range []float64{0.5, 0.25, 4, 1} {
		latency.WithLabelValues("/x").Observe(v)
	}

	want := `# HELP app_events_total Events.\nSecond \\ line.
# TYPE app_events_total counter
app_events_total{kind="a"} 1
app_events_total{kind="a\\b\nc"} 1
app_events_total{kind="b"} 2
app_events_total{kind="say \"hi\""} 1
# HELP app_latency_seconds Latency.
# TYPE app_latency_seconds histogram
app_latency_seconds_bucket{route="/x",le="0.1"} 0
app_latency_seconds_bucket{route="/x",le="1"} 3
app_latency_seconds_bucket{route="/x",le="+Inf"} 4
app_latency_seconds_sum{route="/x"} 5.75
app_latency_seconds_count{route="/x"} 4
# HELP app_queue_depth Queued items.
# TYPE app_queue_depth gauge
app_queue_depth 3
`
	if got := expose(t, r); got != want {
		t.Errorf("exposition =\n%s\nwant\n%s", got, want)
	}
}

func TestEmptyFamilyWritesOnlyHeader(t *testing.T) {
	r := newTestRegistry()
	r.NewCounterVec("app_empty_total", "Nothing yet.", "kind")
	want := "# HELP app_empty_total Nothing yet.\n# TYPE app_empty_total counter\n"
	if got := expose(t, r); got != want {
		t.Errorf("exposition = %q, want %q", got, want)
	}
}

func TestHistogramBoundaryBelongsToItsBucket(t *testing.T) {
	r := newTestRegistry()
	h := r.NewHistogramVec("app_h", "h", []float64{1, 2})
	h.WithLabelValues().Observe(1) // exactly on a bound: le="1" admits it
	h.WithLabelValues().Observe(3) // above every bound: only +Inf
	out := expose(t, r)
	for _, line := range []string{
		`app_h_bucket{le="1"} 1`, `app_h_bucket{le="2"} 1`, `app_h_bucket{le="+Inf"} 2`,
		`app_h_sum 4`, `app_h_count 2`,
	} {
		if !strings.Contains(out, line+"\n") {
			t.Errorf("missing %q in:\n%s", line, out)
		}
	}
}

func TestLabelCountMismatchPanics(t *testing.T) {
	r := newTestRegistry()
	c := r.NewCounterVec("app_total", "t", "a", "b")
	defer func() {
		if recover() == nil {
			t.Error("WithLabelValues with the wrong count did not panic")
		}
	}()
	c.WithLabelValues("only-one")
}

func TestFloatCounterWritesFraction(t *testing.T) {
	r := newTestRegistry()
	cpu := r.NewFloatCounter("app_cpu_seconds_total", "CPU.")
	cpu.Set(12.5)
	cpu.Set(13.25)

	want := "# HELP app_cpu_seconds_total CPU.\n# TYPE app_cpu_seconds_total counter\napp_cpu_seconds_total 13.25\n"
	if got := expose(t, r); got != want {
		t.Errorf("exposition =\n%s\nwant\n%s", got, want)
	}
}

func TestDuplicateNamePanics(t *testing.T) {
	r := newTestRegistry()
	r.NewGauge("app_x", "x")
	defer func() {
		if recover() == nil {
			t.Error("registering a duplicate name did not panic")
		}
	}()
	r.NewCounterVec("app_x", "x")
}

func TestConcurrentUpdatesAndScrapes(t *testing.T) {
	r := newTestRegistry()
	c := r.NewCounterVec("app_total", "t", "k")
	h := r.NewHistogramVec("app_h", "h", []float64{1}, "k")

	const workers, rounds = 16, 1000
	var wg sync.WaitGroup
	for w := range workers {
		wg.Add(1)
		go func() {
			defer wg.Done()
			for range rounds {
				c.WithLabelValues("shared").Inc()
				c.WithLabelValues(fmt.Sprint(w % 4)).Add(1)
				h.WithLabelValues("x").Observe(0.5)
			}
		}()
	}
	// Scrapes run alongside the writers; -race checks the reads.
	wg.Add(1)
	go func() {
		defer wg.Done()
		for range 50 {
			var b bytes.Buffer
			r.write(&b)
		}
	}()
	wg.Wait()

	if got := c.WithLabelValues("shared").value(); got != workers*rounds {
		t.Errorf("shared counter = %d, want %d", got, workers*rounds)
	}
	for k := range 4 {
		if got := c.WithLabelValues(fmt.Sprint(k)).value(); got != 4*rounds {
			t.Errorf("counter %d = %d, want %d", k, got, 4*rounds)
		}
	}
	if out := expose(t, r); !strings.Contains(out, fmt.Sprintf(`app_h_count{k="x"} %d`, workers*rounds)) {
		t.Errorf("histogram count missing or wrong:\n%s", out)
	}
}

func TestMiddlewareRecordsRoutePatternNotPath(t *testing.T) {
	r := New()
	mux := http.NewServeMux()
	mux.HandleFunc("GET /files/{id}", func(w http.ResponseWriter, req *http.Request) {
		_, _ = w.Write([]byte(req.PathValue("id")))
	})
	srv := httptest.NewServer(r.Middleware(mux))
	defer srv.Close()

	for _, path := range []string{"/files/a", "/files/b", "/files/c?token=secret", "/nope"} {
		resp, err := http.Get(srv.URL + path)
		if err != nil {
			t.Fatal(err)
		}
		resp.Body.Close()
	}

	out := expose(t, r)
	for _, line := range []string{
		`moss_http_requests_total{method="GET",route="GET /files/{id}",code="200"} 3`,
		`moss_http_requests_total{method="GET",route="unmatched",code="404"} 1`,
		`moss_http_request_duration_seconds_count{route="GET /files/{id}"} 3`,
		`moss_http_request_duration_seconds_count{route="unmatched"} 1`,
	} {
		if !strings.Contains(out, line+"\n") {
			t.Errorf("missing %q in:\n%s", line, out)
		}
	}
	for _, leak := range []string{"/files/a", "secret", "/nope"} {
		if strings.Contains(out, leak) {
			t.Errorf("exposition leaks %q:\n%s", leak, out)
		}
	}
}

func TestMiddlewareDefaultsTo200AndSurvivesHEAD(t *testing.T) {
	r := New()
	silent := r.Middleware(http.HandlerFunc(func(http.ResponseWriter, *http.Request) {}))

	rec := httptest.NewRecorder()
	silent.ServeHTTP(rec, httptest.NewRequest("HEAD", "/x", nil))
	if rec.Code != http.StatusOK {
		t.Errorf("status = %d, want 200", rec.Code)
	}
	if out := expose(t, r); !strings.Contains(out, `moss_http_requests_total{method="HEAD",route="unmatched",code="200"} 1`) {
		t.Errorf("silent HEAD not recorded as 200:\n%s", out)
	}
}

func TestMiddlewareFoldsUnknownMethods(t *testing.T) {
	r := New()
	h := r.Middleware(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) { w.WriteHeader(http.StatusTeapot) }))
	h.ServeHTTP(httptest.NewRecorder(), httptest.NewRequest("BREW", "/x", nil))
	if out := expose(t, r); !strings.Contains(out, `moss_http_requests_total{method="other",route="unmatched",code="418"} 1`) {
		t.Errorf("unknown method not folded:\n%s", out)
	}
}

// Range responses come from http.ServeContent, which must still see a
// working writer behind the wrapper.
func TestMiddlewareKeepsRangeResponses(t *testing.T) {
	r := New()
	mux := http.NewServeMux()
	mux.HandleFunc("GET /clip", func(w http.ResponseWriter, req *http.Request) {
		http.ServeContent(w, req, "clip.bin", time.Time{}, strings.NewReader("0123456789"))
	})
	srv := httptest.NewServer(r.Middleware(mux))
	defer srv.Close()

	req, _ := http.NewRequest("GET", srv.URL+"/clip", nil)
	req.Header.Set("Range", "bytes=2-4")
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	defer resp.Body.Close()
	var body bytes.Buffer
	body.ReadFrom(resp.Body)
	if resp.StatusCode != http.StatusPartialContent || body.String() != "234" {
		t.Errorf("range = %d %q, want 206 \"234\"", resp.StatusCode, body.String())
	}
	if out := expose(t, r); !strings.Contains(out, `route="GET /clip",code="206"} 1`) {
		t.Errorf("range response not recorded as 206:\n%s", out)
	}
}

// ResponseController finds the flusher through Unwrap.
func TestMiddlewareUnwrapsForResponseController(t *testing.T) {
	r := New()
	var flushErr error
	h := r.Middleware(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
		flushErr = http.NewResponseController(w).Flush()
	}))
	rec := httptest.NewRecorder()
	h.ServeHTTP(rec, httptest.NewRequest("GET", "/stream", nil))
	if flushErr != nil || !rec.Flushed {
		t.Errorf("Flush through the wrapper: err = %v, flushed = %v", flushErr, rec.Flushed)
	}
}

func TestMiddlewareTracksInFlight(t *testing.T) {
	r := New()
	var during string
	h := r.Middleware(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
		during = expose(t, r)
	}))
	h.ServeHTTP(httptest.NewRecorder(), httptest.NewRequest("GET", "/x", nil))
	if !strings.Contains(during, "moss_http_requests_in_flight 1\n") {
		t.Errorf("in flight during the request:\n%s", during)
	}
	if out := expose(t, r); !strings.Contains(out, "moss_http_requests_in_flight 0\n") {
		t.Errorf("in flight after the request:\n%s", out)
	}
}

func TestGaugeFuncReadsAtScrapeTimeSortedByLabel(t *testing.T) {
	r := newTestRegistry()
	used := map[string]float64{"tmdb": 0, "disk": 2.5}
	r.NewGaugeFunc("app_lane_used", "Lane slots in use.", "lane", func() map[string]float64 { return used })

	want := "# HELP app_lane_used Lane slots in use.\n# TYPE app_lane_used gauge\n" +
		"app_lane_used{lane=\"disk\"} 2.5\napp_lane_used{lane=\"tmdb\"} 0\n"
	if got := expose(t, r); got != want {
		t.Errorf("exposition =\n%s\nwant\n%s", got, want)
	}
	used["tmdb"] = 1
	if got := expose(t, r); !strings.Contains(got, "app_lane_used{lane=\"tmdb\"} 1\n") {
		t.Errorf("a later scrape did not read the new value:\n%s", got)
	}
}

func TestGaugeFuncWithNoSamplesWritesOnlyHeader(t *testing.T) {
	r := newTestRegistry()
	r.NewGaugeFunc("app_none", "None.", "x", func() map[string]float64 { return nil })
	want := "# HELP app_none None.\n# TYPE app_none gauge\n"
	if got := expose(t, r); got != want {
		t.Errorf("exposition = %q, want %q", got, want)
	}
}
