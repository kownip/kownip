// Package metrics is a small Prometheus registry: counters, gauges and
// histograms, optionally labelled, and a handler that writes them in the text
// exposition format 0.0.4. It has no process or Go runtime collectors; moss
// reports only what it counts itself.
//
// Registration panics on a duplicate name, since names are fixed in code.
package metrics

import (
	"bytes"
	"fmt"
	"math"
	"net/http"
	"slices"
	"sort"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
)

const contentType = "text/plain; version=0.0.4; charset=utf-8"

// Registry holds the metrics of one process. It is safe for concurrent use.
type Registry struct {
	mu         sync.Mutex
	collectors map[string]collector

	// Request metrics, registered by New so Middleware can record them.
	httpRequests *CounterVec
	httpDuration *HistogramVec
	httpInFlight *Gauge
}

// collector is one metric family: its header and its samples.
type collector interface {
	describe() desc
	write(b *bytes.Buffer)
}

// desc is what a family's HELP and TYPE lines say.
type desc struct {
	name, help, typ string
	labels          []string
}

// New returns a registry with the HTTP request metrics that Middleware records.
func New() *Registry {
	r := &Registry{collectors: map[string]collector{}}
	r.httpRequests = r.NewCounterVec("moss_http_requests_total",
		"HTTP requests served, by method, route pattern and status code.",
		"method", "route", "code")
	r.httpDuration = r.NewHistogramVec("moss_http_request_duration_seconds",
		"HTTP request duration in seconds, by route pattern.", httpBuckets, "route")
	r.httpInFlight = r.NewGauge("moss_http_requests_in_flight", "HTTP requests being served.")
	return r
}

// NewCounterVec registers a counter family with the given label names.
func (r *Registry) NewCounterVec(name, help string, labels ...string) *CounterVec {
	v := &CounterVec{}
	v.init(desc{name, help, "counter", labels}, func() *Counter { return &Counter{} })
	r.register(v)
	return v
}

// NewHistogramVec registers a histogram family. buckets are the upper bounds
// in increasing order; a +Inf bucket is always added.
func (r *Registry) NewHistogramVec(name, help string, buckets []float64, labels ...string) *HistogramVec {
	bounds := slices.Clone(buckets)
	v := &HistogramVec{}
	v.init(desc{name, help, "histogram", labels}, func() *Histogram {
		return &Histogram{bounds: bounds, counts: make([]uint64, len(bounds)+1)}
	})
	r.register(v)
	return v
}

// NewGauge registers an unlabelled gauge.
func (r *Registry) NewGauge(name, help string) *Gauge {
	g := &Gauge{desc: desc{name, help, "gauge", nil}}
	r.register(g)
	return g
}

// NewGaugeFunc registers a gauge family with one label whose samples are read
// from fn at each scrape: a value another component already holds, such as a
// lane's slots in use. Samples are written sorted by label value.
func (r *Registry) NewGaugeFunc(name, help, label string, fn func() map[string]float64) {
	r.register(&gaugeFunc{desc: desc{name, help, "gauge", []string{label}}, fn: fn})
}

// NewFloatCounter registers an unlabelled counter that holds a float, for a
// total kept by another source in fractional units such as CPU seconds.
func (r *Registry) NewFloatCounter(name, help string) *FloatCounter {
	c := &FloatCounter{desc: desc{name, help, "counter", nil}}
	r.register(c)
	return c
}

func (r *Registry) register(c collector) {
	name := c.describe().name
	r.mu.Lock()
	defer r.mu.Unlock()
	if _, dup := r.collectors[name]; dup {
		panic("metrics: duplicate metric " + name)
	}
	r.collectors[name] = c
}

// Handler serves the registry in the text exposition format.
func (r *Registry) Handler() http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
		var b bytes.Buffer
		r.write(&b)
		w.Header().Set("Content-Type", contentType)
		// A failed write means the scraper went away; there is nothing to report to.
		_, _ = w.Write(b.Bytes())
	})
}

// write emits every family sorted by name, each with its HELP and TYPE lines.
func (r *Registry) write(b *bytes.Buffer) {
	r.mu.Lock()
	list := make([]collector, 0, len(r.collectors))
	for _, c := range r.collectors {
		list = append(list, c)
	}
	r.mu.Unlock()
	sort.Slice(list, func(i, j int) bool { return list[i].describe().name < list[j].describe().name })

	for _, c := range list {
		d := c.describe()
		fmt.Fprintf(b, "# HELP %s %s\n# TYPE %s %s\n", d.name, escapeHelp(d.help), d.name, d.typ)
		c.write(b)
	}
}

// vec holds the children of a labelled family, one per distinct label values.
type vec[T any] struct {
	d        desc
	newChild func() *T

	mu       sync.RWMutex
	children map[string]*child[T]
}

type child[T any] struct {
	values []string
	pairs  string // rendered label pairs, `method="GET",route="/x"`
	metric *T
}

func (v *vec[T]) init(d desc, newChild func() *T) {
	v.d, v.newChild, v.children = d, newChild, map[string]*child[T]{}
}

func (v *vec[T]) describe() desc { return v.d }

// with returns the child for the label values, creating it on first use. The
// read lock covers the common case, so a hot path only contends on creation.
func (v *vec[T]) with(values []string) *T {
	if len(values) != len(v.d.labels) {
		panic(fmt.Sprintf("metrics: %s takes %d label values, got %d", v.d.name, len(v.d.labels), len(values)))
	}
	key := labelKey(values)
	v.mu.RLock()
	c, ok := v.children[key]
	v.mu.RUnlock()
	if ok {
		return c.metric
	}

	v.mu.Lock()
	defer v.mu.Unlock()
	if c, ok := v.children[key]; ok {
		return c.metric
	}
	c = &child[T]{values: slices.Clone(values), pairs: renderPairs(v.d.labels, values), metric: v.newChild()}
	v.children[key] = c
	return c.metric
}

// each calls fn for every child, in label-value order so output is stable.
func (v *vec[T]) each(fn func(c *child[T])) {
	v.mu.RLock()
	list := make([]*child[T], 0, len(v.children))
	for _, c := range v.children {
		list = append(list, c)
	}
	v.mu.RUnlock()
	slices.SortFunc(list, func(a, b *child[T]) int { return slices.Compare(a.values, b.values) })
	for _, c := range list {
		fn(c)
	}
}

// labelKey joins values unambiguously: each is prefixed by its length, so no
// two distinct value lists share a key whatever bytes they contain.
func labelKey(values []string) string {
	var b strings.Builder
	for _, v := range values {
		b.WriteString(strconv.Itoa(len(v)))
		b.WriteByte(':')
		b.WriteString(v)
	}
	return b.String()
}

func renderPairs(names, values []string) string {
	var b strings.Builder
	for i, name := range names {
		if i > 0 {
			b.WriteByte(',')
		}
		b.WriteString(name)
		b.WriteString(`="`)
		b.WriteString(escapeLabel(values[i]))
		b.WriteByte('"')
	}
	return b.String()
}

// braces wraps rendered label pairs in {}, or returns "" when there are none.
func braces(pairs string) string {
	if pairs == "" {
		return ""
	}
	return "{" + pairs + "}"
}

var (
	helpEscaper  = strings.NewReplacer(`\`, `\\`, "\n", `\n`)
	labelEscaper = strings.NewReplacer(`\`, `\\`, `"`, `\"`, "\n", `\n`)
)

func escapeHelp(s string) string   { return helpEscaper.Replace(s) }
func escapeLabel(s string) string  { return labelEscaper.Replace(s) }
func formatFloat(f float64) string { return strconv.FormatFloat(f, 'g', -1, 64) }

// Counter is a monotonically increasing count.
type Counter struct{ v atomic.Uint64 }

func (c *Counter) Inc()          { c.v.Add(1) }
func (c *Counter) Add(n uint64)  { c.v.Add(n) }
func (c *Counter) value() uint64 { return c.v.Load() }

// CounterVec is a counter family with labels.
type CounterVec struct{ vec[Counter] }

// WithLabelValues returns the counter for the given label values, in the order
// the labels were registered.
func (v *CounterVec) WithLabelValues(values ...string) *Counter { return v.with(values) }

func (v *CounterVec) write(b *bytes.Buffer) {
	v.each(func(c *child[Counter]) {
		fmt.Fprintf(b, "%s%s %d\n", v.d.name, braces(c.pairs), c.metric.value())
	})
}

// Gauge is a value that can go up and down.
type Gauge struct {
	desc
	v atomic.Int64
}

func (g *Gauge) Inc()           { g.v.Add(1) }
func (g *Gauge) Dec()           { g.v.Add(-1) }
func (g *Gauge) Set(n int64)    { g.v.Store(n) }
func (g *Gauge) describe() desc { return g.desc }

func (g *Gauge) write(b *bytes.Buffer) {
	fmt.Fprintf(b, "%s %d\n", g.name, g.v.Load())
}

// gaugeFunc is a labelled gauge family computed at scrape time.
type gaugeFunc struct {
	desc
	fn func() map[string]float64
}

func (g *gaugeFunc) describe() desc { return g.desc }

func (g *gaugeFunc) write(b *bytes.Buffer) {
	samples := g.fn()
	values := make([]string, 0, len(samples))
	for v := range samples {
		values = append(values, v)
	}
	sort.Strings(values)
	for _, v := range values {
		fmt.Fprintf(b, "%s%s %s\n", g.name, braces(renderPairs(g.labels, []string{v})), formatFloat(samples[v]))
	}
}

// FloatCounter is a counter that holds a float. Set replaces the value and
// must be given a total that never decreases.
type FloatCounter struct {
	desc
	bits atomic.Uint64
}

func (c *FloatCounter) Set(v float64)  { c.bits.Store(math.Float64bits(v)) }
func (c *FloatCounter) describe() desc { return c.desc }

func (c *FloatCounter) write(b *bytes.Buffer) {
	fmt.Fprintf(b, "%s %s\n", c.name, formatFloat(math.Float64frombits(c.bits.Load())))
}

// Histogram counts observations into buckets and keeps their sum. Buckets are
// stored per bucket and made cumulative only when written.
type Histogram struct {
	bounds []float64 // upper bounds, increasing; counts has one more slot for +Inf

	mu     sync.Mutex
	counts []uint64
	sum    float64
	count  uint64
}

// Observe records one value.
func (h *Histogram) Observe(v float64) {
	// SearchFloat64s finds the first bound >= v, the bucket whose le admits v.
	i := sort.SearchFloat64s(h.bounds, v)
	h.mu.Lock()
	h.counts[i]++
	h.sum += v
	h.count++
	h.mu.Unlock()
}

func (h *Histogram) write(b *bytes.Buffer, name, pairs string) {
	h.mu.Lock()
	defer h.mu.Unlock()
	sep := ""
	if pairs != "" {
		sep = ","
	}
	var cum uint64
	for i, bound := range h.bounds {
		cum += h.counts[i]
		fmt.Fprintf(b, "%s_bucket{%s%sle=\"%s\"} %d\n", name, pairs, sep, formatFloat(bound), cum)
	}
	fmt.Fprintf(b, "%s_bucket{%s%sle=\"+Inf\"} %d\n", name, pairs, sep, h.count)
	fmt.Fprintf(b, "%s_sum%s %s\n", name, braces(pairs), formatFloat(h.sum))
	fmt.Fprintf(b, "%s_count%s %d\n", name, braces(pairs), h.count)
}

// HistogramVec is a histogram family with labels.
type HistogramVec struct{ vec[Histogram] }

// WithLabelValues returns the histogram for the given label values.
func (v *HistogramVec) WithLabelValues(values ...string) *Histogram { return v.with(values) }

func (v *HistogramVec) write(b *bytes.Buffer) {
	v.each(func(c *child[Histogram]) {
		c.metric.write(b, v.d.name, c.pairs)
	})
}
