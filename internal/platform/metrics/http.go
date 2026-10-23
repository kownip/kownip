package metrics

import (
	"net/http"
	"strconv"
	"time"
)

// httpBuckets are the request duration bounds in seconds. The slowest moss
// requests are API calls and media segments, so the top bucket stays short.
var httpBuckets = []float64{.005, .01, .025, .05, .1, .25, .5, 1, 2.5, 5, 10}

// unmatchedRoute labels requests that no route pattern matched.
const unmatchedRoute = "unmatched"

// Middleware records every request that next serves: its method, the route
// pattern it matched, its status and its duration. Wrap the whole handler
// chain, outside any recoverer, so a panic that becomes a 500 is counted as one.
//
// The route label is the ServeMux pattern, never the URL path. Paths carry file
// ids and tokens, and one series per path would grow without bound.
func (r *Registry) Middleware(next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, req *http.Request) {
		start := time.Now()
		r.httpInFlight.Inc()
		sw := &statusWriter{ResponseWriter: w}
		// Deferred so that a request aborted by a panic still leaves a record.
		// The mux sets req.Pattern on this same request pointer while routing,
		// so it is readable here once next returns.
		defer func() {
			r.httpInFlight.Dec()
			route := req.Pattern
			if route == "" {
				route = unmatchedRoute
			}
			r.httpRequests.WithLabelValues(methodLabel(req.Method), route, strconv.Itoa(sw.code())).Inc()
			r.httpDuration.WithLabelValues(route).Observe(time.Since(start).Seconds())
		}()
		next.ServeHTTP(sw, req)
	})
}

// methodLabel keeps the standard methods and folds anything else into "other",
// since clients may send any token as a method.
func methodLabel(m string) string {
	switch m {
	case http.MethodGet, http.MethodHead, http.MethodPost, http.MethodPut,
		http.MethodPatch, http.MethodDelete, http.MethodOptions:
		return m
	}
	return "other"
}

// statusWriter records the status code. Unwrap keeps http.ResponseController
// features (flush, deadlines, full duplex) working through the wrapper.
type statusWriter struct {
	http.ResponseWriter
	status int
}

func (w *statusWriter) WriteHeader(code int) {
	if w.status == 0 {
		w.status = code
	}
	w.ResponseWriter.WriteHeader(code)
}

func (w *statusWriter) Write(b []byte) (int, error) {
	if w.status == 0 {
		w.status = http.StatusOK
	}
	return w.ResponseWriter.Write(b)
}

func (w *statusWriter) Unwrap() http.ResponseWriter { return w.ResponseWriter }

// code is the status sent. A handler that never wrote one got net/http's 200.
func (w *statusWriter) code() int {
	if w.status == 0 {
		return http.StatusOK
	}
	return w.status
}
