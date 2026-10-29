package metricshistory

import (
	"log/slog"
	"net/http"
	"net/url"
	"slices"
	"time"

	"github.com/kownip/moss/internal/platform/api"
)

const (
	defaultWindow = time.Hour
	defaultStep   = Interval
)

// steps are the bucket sizes a request may ask for. Each is a multiple of
// Interval, so every bucket holds whole samples.
var steps = []time.Duration{10 * time.Second, 30 * time.Second, time.Minute, 5 * time.Minute}

// Query is a request's window and step after clamping. Window is a multiple
// of Step, so the response covers exactly the buckets it reports.
type Query struct {
	Window time.Duration
	Step   time.Duration
}

// ParseQuery reads the window and step parameters. An absent parameter takes
// its default. A window above Retention is cut to Retention, one below the
// step is raised to the step, and the rest is rounded down to whole buckets.
func ParseQuery(values url.Values) (Query, error) {
	step := defaultStep
	if raw := values.Get("step"); raw != "" {
		d, err := time.ParseDuration(raw)
		if err != nil || !slices.Contains(steps, d) {
			return Query{}, api.BadRequest("invalid_step", "step must be one of 10s, 30s, 1m, 5m")
		}
		step = d
	}

	window := defaultWindow
	if raw := values.Get("window"); raw != "" {
		d, err := time.ParseDuration(raw)
		if err != nil || d <= 0 {
			return Query{}, api.BadRequest("invalid_window", "window must be a positive duration such as 1h")
		}
		window = d
	}
	window = min(window, Retention)
	window = max(window, step)
	window -= window % step
	return Query{Window: window, Step: step}, nil
}

// Handler serves GET /api/v1/admin/metrics.
type Handler struct {
	ring *Ring
	log  *slog.Logger
	now  func() time.Time
}

// New builds the handler over ring. log may be nil.
func New(ring *Ring, log *slog.Logger) *Handler {
	return &Handler{ring: ring, log: log, now: time.Now}
}

func (h *Handler) Routes(r api.Router) {
	r.Handle("GET /api/v1/admin/metrics", api.Handle(h.get, h.log))
}

type cpuJSON struct {
	ProcessPct float64  `json:"process_pct"`
	HostPct    *float64 `json:"host_pct,omitempty"`
}

type netJSON struct {
	OutBytesPerS float64 `json:"out_bytes_per_s"`
}

// sampleJSON is one bucket. A nil element in samples is a bucket with no
// sample, so it is never written as an object.
type sampleJSON struct {
	Time       time.Time `json:"time"`
	CPU        cpuJSON   `json:"cpu"`
	Net        netJSON   `json:"net"`
	Streams    *int      `json:"streams,omitempty"`
	Transcodes *int      `json:"transcodes,omitempty"`
}

type response struct {
	WindowS int64         `json:"window_s"`
	StepS   int64         `json:"step_s"`
	Samples []*sampleJSON `json:"samples"`
}

func (h *Handler) get(w http.ResponseWriter, r *http.Request) error {
	values, err := url.ParseQuery(r.URL.RawQuery)
	if err != nil {
		return api.BadRequest("invalid_query_string", "the query string is malformed")
	}
	q, err := ParseQuery(values)
	if err != nil {
		return err
	}

	series := h.ring.Series(h.now(), q.Window, q.Step)
	samples := make([]*sampleJSON, 0, len(series))
	for _, s := range series {
		samples = append(samples, toJSON(s))
	}
	api.WriteJSON(w, http.StatusOK, response{
		WindowS: int64(q.Window / time.Second),
		StepS:   int64(q.Step / time.Second),
		Samples: samples,
	})
	return nil
}

func toJSON(s *Sample) *sampleJSON {
	if s == nil {
		return nil
	}
	return &sampleJSON{
		Time:       s.Time,
		CPU:        cpuJSON{ProcessPct: s.ProcessPct, HostPct: s.HostPct},
		Net:        netJSON{OutBytesPerS: s.OutBytesPerS},
		Streams:    s.Streams,
		Transcodes: s.Transcodes,
	}
}
