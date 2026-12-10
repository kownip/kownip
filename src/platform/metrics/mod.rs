//! A small Prometheus registry: counters, gauges and histograms, optionally
//! labelled, and a renderer for the text exposition format 0.0.4. Port of
//! `internal/platform/metrics`.
//!
//! moss reports only what it counts itself: there are no process or runtime
//! collectors. Registering a duplicate name panics, since names are fixed in
//! code.

pub mod http;
pub mod scrape;

pub use http::RoutePattern;

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};

/// The Content-Type of the exposition endpoint.
pub const CONTENT_TYPE: &str = "text/plain; version=0.0.4; charset=utf-8";

/// Reports the media bytes moss has sent.
pub trait ByteCounter: Send + Sync {
    /// The total so far.
    fn total(&self) -> u64;
}

/// Request duration bounds in seconds. The slowest moss requests are API calls
/// and media segments, so the top bucket stays short.
pub const HTTP_BUCKETS: &[f64] = &[
    0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0,
];

/// What a family's HELP and TYPE lines say.
#[derive(Debug, Clone)]
struct Desc {
    name: String,
    help: String,
    typ: &'static str,
    labels: Vec<String>,
}

impl Desc {
    fn new(name: &str, help: &str, typ: &'static str, labels: &[&str]) -> Desc {
        Desc {
            name: name.to_string(),
            help: help.to_string(),
            typ,
            labels: labels.iter().map(|l| (*l).to_string()).collect(),
        }
    }
}

/// A metric that a family writes: the children of a [`FamilyVec`].
pub trait Family: Send + Sync {
    fn write(&self, out: &mut String, name: &str, pairs: &str);
}

/// A metric family with labels, one child per distinct label values.
pub struct FamilyVec<T> {
    desc: Desc,
    children: RwLock<HashMap<String, Child<T>>>,
    make: Arc<dyn Fn() -> T + Send + Sync>,
}

struct Child<T> {
    values: Vec<String>,
    /// Rendered label pairs, `method="GET",route="/x"`.
    pairs: String,
    metric: Arc<T>,
}

impl<T: Family + 'static> FamilyVec<T> {
    fn new(desc: Desc, make: impl Fn() -> T + Send + Sync + 'static) -> FamilyVec<T> {
        FamilyVec {
            desc,
            children: RwLock::new(HashMap::new()),
            make: Arc::new(make),
        }
    }

    /// Returns the child for the label values, creating it on first use.
    fn with(&self, values: &[&str]) -> Arc<T> {
        assert_eq!(
            values.len(),
            self.desc.labels.len(),
            "metrics: {} takes {} label values, got {}",
            self.desc.name,
            self.desc.labels.len(),
            values.len()
        );
        let key = label_key(values);
        if let Some(child) = read(&self.children).get(&key) {
            return child.metric.clone();
        }
        let mut children = write(&self.children);
        if let Some(child) = children.get(&key) {
            return child.metric.clone();
        }
        let metric = Arc::new((self.make)());
        children.insert(
            key,
            Child {
                values: values.iter().map(|v| (*v).to_string()).collect(),
                pairs: render_pairs(&self.desc.labels, values),
                metric: metric.clone(),
            },
        );
        metric
    }

    /// Calls `f` for every child in label-value order, so output is stable.
    fn each(&self, mut f: impl FnMut(&[String], &str, &T)) {
        let mut children: Vec<(Vec<String>, String, Arc<T>)> = read(&self.children)
            .values()
            .map(|c| (c.values.clone(), c.pairs.clone(), c.metric.clone()))
            .collect();
        children.sort_by(|a, b| a.0.cmp(&b.0));
        for (values, pairs, metric) in children {
            f(&values, &pairs, &metric);
        }
    }
}

/// Reads through a lock, ignoring poisoning: a panic that poisoned a counter
/// must not make every later scrape fail.
fn read<T>(lock: &RwLock<T>) -> std::sync::RwLockReadGuard<'_, T> {
    lock.read().unwrap_or_else(|e| e.into_inner())
}

fn write<T>(lock: &RwLock<T>) -> std::sync::RwLockWriteGuard<'_, T> {
    lock.write().unwrap_or_else(|e| e.into_inner())
}

fn mutex_lock<T>(lock: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    lock.lock().unwrap_or_else(|e| e.into_inner())
}

/// Joins values unambiguously: each is prefixed by its length, so no two
/// distinct value lists share a key whatever bytes they contain.
fn label_key(values: &[&str]) -> String {
    let mut out = String::new();
    for v in values {
        let _ = write!(out, "{}:{}", v.len(), v);
    }
    out
}

fn render_pairs(names: &[String], values: &[&str]) -> String {
    let mut out = String::new();
    for (i, name) in names.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        let _ = write!(out, "{}=\"{}\"", name, escape_label(values[i]));
    }
    out
}

fn braces(pairs: &str) -> String {
    if pairs.is_empty() {
        String::new()
    } else {
        format!("{{{pairs}}}")
    }
}

fn escape_help(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            _ => out.push(c),
        }
    }
    out
}

fn escape_label(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            _ => out.push(c),
        }
    }
    out
}

/// `strconv.FormatFloat(f, 'g', -1, 64)`: Go's shortest general format.
pub fn format_float(value: f64) -> String {
    if value.is_nan() {
        return "NaN".to_string();
    }
    if value.is_infinite() {
        return if value > 0.0 { "+Inf" } else { "-Inf" }.to_string();
    }
    if value == 0.0 {
        return "0".to_string();
    }
    let rust = format!("{value:e}");
    let (mantissa, exponent) = match rust.split_once('e') {
        Some((m, e)) => (m, e.parse::<i32>().unwrap_or(0)),
        None => (rust.as_str(), 0),
    };
    // Go's 'g' with the shortest representation uses %e when the decimal
    // exponent is below -4 or at or above the (shortest) precision, 6.
    if !(-4..6).contains(&exponent) {
        let sign = if exponent < 0 { '-' } else { '+' };
        format!("{mantissa}e{sign}{:02}", exponent.unsigned_abs())
    } else {
        format!("{value}")
    }
}

/// A monotonically increasing count.
#[derive(Debug, Default)]
pub struct Counter {
    v: AtomicU64,
}

impl Counter {
    /// Adds one.
    pub fn inc(&self) {
        self.v.fetch_add(1, Ordering::Relaxed);
    }

    /// Adds `n`.
    pub fn add(&self, n: u64) {
        self.v.fetch_add(n, Ordering::Relaxed);
    }

    /// The current value.
    pub fn value(&self) -> u64 {
        self.v.load(Ordering::Relaxed)
    }
}

impl Family for Counter {
    fn write(&self, out: &mut String, name: &str, pairs: &str) {
        let _ = writeln!(out, "{}{} {}", name, braces(pairs), self.value());
    }
}

/// A counter family with labels.
pub type CounterVec = FamilyVec<Counter>;

impl CounterVec {
    /// Returns the counter for the given label values, in registration order.
    pub fn with_label_values(&self, values: &[&str]) -> Arc<Counter> {
        self.with(values)
    }
}

/// A value that can go up and down.
#[derive(Debug)]
pub struct Gauge {
    desc: Desc,
    v: AtomicI64,
}

impl Gauge {
    fn new(desc: Desc) -> Gauge {
        Gauge {
            desc,
            v: AtomicI64::new(0),
        }
    }

    /// Adds one.
    pub fn inc(&self) {
        self.v.fetch_add(1, Ordering::Relaxed);
    }

    /// Subtracts one.
    pub fn dec(&self) {
        self.v.fetch_add(-1, Ordering::Relaxed);
    }

    /// Sets the value.
    pub fn set(&self, n: i64) {
        self.v.store(n, Ordering::Relaxed);
    }
}

impl Family for Gauge {
    fn write(&self, out: &mut String, name: &str, _pairs: &str) {
        let _ = writeln!(out, "{} {}", name, self.v.load(Ordering::Relaxed));
    }
}

/// A labelled gauge family computed at scrape time.
pub struct GaugeFunc {
    desc: Desc,
    f: Box<dyn Fn() -> HashMap<String, f64> + Send + Sync>,
}

impl Family for GaugeFunc {
    fn write(&self, out: &mut String, name: &str, _pairs: &str) {
        let samples = (self.f)();
        let mut values: Vec<&String> = samples.keys().collect();
        values.sort();
        for v in values {
            let pairs = render_pairs(&self.desc.labels, &[v.as_str()]);
            let _ = writeln!(
                out,
                "{}{} {}",
                name,
                braces(&pairs),
                format_float(samples[v])
            );
        }
    }
}

/// A counter that holds a float, for a total kept by another source in
/// fractional units such as CPU seconds.
#[derive(Debug)]
pub struct FloatCounter {
    desc: Desc,
    bits: AtomicU64,
}

impl FloatCounter {
    fn new(desc: Desc) -> FloatCounter {
        FloatCounter {
            desc,
            bits: AtomicU64::new(0),
        }
    }

    /// Replaces the value; it must never decrease.
    pub fn set(&self, v: f64) {
        self.bits.store(v.to_bits(), Ordering::Relaxed);
    }
}

impl Family for FloatCounter {
    fn write(&self, out: &mut String, name: &str, _pairs: &str) {
        let _ = writeln!(
            out,
            "{} {}",
            name,
            format_float(f64::from_bits(self.bits.load(Ordering::Relaxed)))
        );
    }
}

/// Counts observations into buckets and keeps their sum.
#[derive(Debug)]
pub struct Histogram {
    bounds: Vec<f64>,
    state: Mutex<HistState>,
}

#[derive(Debug)]
struct HistState {
    counts: Vec<u64>,
    sum: f64,
    count: u64,
}

impl Histogram {
    fn new(bounds: &[f64]) -> Histogram {
        Histogram {
            bounds: bounds.to_vec(),
            state: Mutex::new(HistState {
                counts: vec![0; bounds.len() + 1],
                sum: 0.0,
                count: 0,
            }),
        }
    }

    /// Records one value.
    pub fn observe(&self, v: f64) {
        // The first bound >= v is the bucket whose le admits v.
        let i = self.bounds.partition_point(|b| *b < v);
        let mut state = mutex_lock(&self.state);
        state.counts[i] += 1;
        state.sum += v;
        state.count += 1;
    }
}

impl Family for Histogram {
    fn write(&self, out: &mut String, name: &str, pairs: &str) {
        let state = mutex_lock(&self.state);
        let sep = if pairs.is_empty() { "" } else { "," };
        let mut cumulative = 0u64;
        for (i, bound) in self.bounds.iter().enumerate() {
            cumulative += state.counts[i];
            let _ = writeln!(
                out,
                "{name}_bucket{{{pairs}{sep}le=\"{}\"}} {cumulative}",
                format_float(*bound)
            );
        }
        let _ = writeln!(
            out,
            "{name}_bucket{{{pairs}{sep}le=\"+Inf\"}} {}",
            state.count
        );
        let _ = writeln!(
            out,
            "{name}_sum{} {}",
            braces(pairs),
            format_float(state.sum)
        );
        let _ = writeln!(out, "{name}_count{} {}", braces(pairs), state.count);
    }
}

/// A histogram family with labels.
pub type HistogramVec = FamilyVec<Histogram>;

impl HistogramVec {
    /// Returns the histogram for the given label values.
    pub fn with_label_values(&self, values: &[&str]) -> Arc<Histogram> {
        self.with(values)
    }
}

enum Collector {
    Counter(Arc<CounterVec>),
    Histogram(Arc<HistogramVec>),
    Gauge(Arc<Gauge>),
    GaugeFunc(Arc<GaugeFunc>),
    FloatCounter(Arc<FloatCounter>),
}

impl Collector {
    fn desc(&self) -> &Desc {
        match self {
            Collector::Counter(v) => &v.desc,
            Collector::Histogram(v) => &v.desc,
            Collector::Gauge(g) => &g.desc,
            Collector::GaugeFunc(g) => &g.desc,
            Collector::FloatCounter(c) => &c.desc,
        }
    }

    fn write(&self, out: &mut String) {
        let name = &self.desc().name;
        match self {
            Collector::Counter(v) => v.each(|_, pairs, metric| metric.write(out, name, pairs)),
            Collector::Histogram(v) => v.each(|_, pairs, metric| metric.write(out, name, pairs)),
            Collector::Gauge(g) => g.write(out, name, ""),
            Collector::GaugeFunc(g) => g.write(out, name, ""),
            Collector::FloatCounter(c) => c.write(out, name, ""),
        }
    }
}

/// Holds the metrics of one process. It is safe for concurrent use.
pub struct Registry {
    collectors: Mutex<HashMap<String, Arc<Collector>>>,

    // Request metrics, registered by new() so the middleware can record them.
    http_requests: Arc<CounterVec>,
    http_duration: Arc<HistogramVec>,
    http_in_flight: Arc<Gauge>,
}

impl Registry {
    /// A registry with the HTTP request metrics the middleware records.
    pub fn new() -> Registry {
        let requests = Arc::new(FamilyVec::new(
            Desc::new(
                "kownip_http_requests_total",
                "HTTP requests served, by method, route pattern and status code.",
                "counter",
                &["method", "route", "code"],
            ),
            Counter::default,
        ));
        let duration = Arc::new(FamilyVec::new(
            Desc::new(
                "kownip_http_request_duration_seconds",
                "HTTP request duration in seconds, by route pattern.",
                "histogram",
                &["route"],
            ),
            || Histogram::new(HTTP_BUCKETS),
        ));
        let in_flight = Arc::new(Gauge::new(Desc::new(
            "kownip_http_requests_in_flight",
            "HTTP requests being served.",
            "gauge",
            &[],
        )));
        let registry = Registry {
            collectors: Mutex::new(HashMap::new()),
            http_requests: requests.clone(),
            http_duration: duration.clone(),
            http_in_flight: in_flight.clone(),
        };
        registry.register(Collector::Counter(requests));
        registry.register(Collector::Histogram(duration));
        registry.register(Collector::Gauge(in_flight));
        registry
    }

    /// A registry without the HTTP families, so a golden exposition holds only
    /// what a test registers.
    #[cfg(test)]
    pub(crate) fn empty() -> Registry {
        let placeholder =
            |name: &str| FamilyVec::new(Desc::new(name, "", "counter", &[]), Counter::default);
        Registry {
            collectors: Mutex::new(HashMap::new()),
            http_requests: Arc::new(placeholder("kownip_http_requests_total")),
            http_duration: Arc::new(FamilyVec::new(
                Desc::new("kownip_http_request_duration_seconds", "", "histogram", &[]),
                || Histogram::new(&[]),
            )),
            http_in_flight: Arc::new(Gauge::new(Desc::new(
                "kownip_http_requests_in_flight",
                "",
                "gauge",
                &[],
            ))),
        }
    }

    /// Registers a counter family with the given label names.
    pub fn new_counter_vec(&self, name: &str, help: &str, labels: &[&str]) -> Arc<CounterVec> {
        let family = Arc::new(FamilyVec::new(
            Desc::new(name, help, "counter", labels),
            Counter::default,
        ));
        self.register(Collector::Counter(family.clone()));
        family
    }

    /// Registers a histogram family. `buckets` are the upper bounds in
    /// increasing order; a +Inf bucket is always added.
    pub fn new_histogram_vec(
        &self,
        name: &str,
        help: &str,
        buckets: &[f64],
        labels: &[&str],
    ) -> Arc<HistogramVec> {
        let bounds = buckets.to_vec();
        let family = Arc::new(FamilyVec::new(
            Desc::new(name, help, "histogram", labels),
            move || Histogram::new(&bounds),
        ));
        self.register(Collector::Histogram(family.clone()));
        family
    }

    /// Registers an unlabelled gauge.
    pub fn new_gauge(&self, name: &str, help: &str) -> Arc<Gauge> {
        let gauge = Arc::new(Gauge::new(Desc::new(name, help, "gauge", &[])));
        self.register(Collector::Gauge(gauge.clone()));
        gauge
    }

    /// Registers a gauge family with one label whose samples are read from `f`
    /// at each scrape.
    pub fn new_gauge_func(
        &self,
        name: &str,
        help: &str,
        label: &str,
        f: impl Fn() -> HashMap<String, f64> + Send + Sync + 'static,
    ) {
        let gauge = Arc::new(GaugeFunc {
            desc: Desc::new(name, help, "gauge", &[label]),
            f: Box::new(f),
        });
        self.register(Collector::GaugeFunc(gauge));
    }

    /// Registers an unlabelled counter that holds a float.
    pub fn new_float_counter(&self, name: &str, help: &str) -> Arc<FloatCounter> {
        let counter = Arc::new(FloatCounter::new(Desc::new(name, help, "counter", &[])));
        self.register(Collector::FloatCounter(counter.clone()));
        counter
    }

    fn register(&self, collector: Collector) {
        let name = collector.desc().name.clone();
        let mut collectors = mutex_lock(&self.collectors);
        assert!(
            !collectors.contains_key(&name),
            "metrics: duplicate metric {name}"
        );
        collectors.insert(name, Arc::new(collector));
    }

    /// The HTTP request counter family.
    pub fn http_requests(&self) -> &Arc<CounterVec> {
        &self.http_requests
    }

    /// The HTTP request duration family.
    pub fn http_duration(&self) -> &Arc<HistogramVec> {
        &self.http_duration
    }

    /// The in-flight request gauge.
    pub fn http_in_flight(&self) -> &Arc<Gauge> {
        &self.http_in_flight
    }

    /// Renders every family sorted by name, each with its HELP and TYPE lines.
    pub fn render(&self) -> String {
        let mut list: Vec<Arc<Collector>> =
            mutex_lock(&self.collectors).values().cloned().collect();
        list.sort_by(|a, b| a.desc().name.cmp(&b.desc().name));
        let mut out = String::new();
        for collector in list {
            let d = collector.desc();
            let _ = write!(
                out,
                "# HELP {} {}\n# TYPE {} {}\n",
                d.name,
                escape_help(&d.help),
                d.name,
                d.typ
            );
            collector.write(&mut out);
        }
        out
    }
}

impl Default for Registry {
    fn default() -> Self {
        Registry::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn expose(r: &Registry) -> String {
        r.render()
    }

    #[test]
    fn exposition_format() {
        let r = Registry::empty();
        let events = r.new_counter_vec("app_events_total", "Events.\nSecond \\ line.", &["kind"]);
        let queue = r.new_gauge("app_queue_depth", "Queued items.");
        let latency =
            r.new_histogram_vec("app_latency_seconds", "Latency.", &[0.1, 1.0], &["route"]);

        events.with_label_values(&["b"]).add(2);
        events.with_label_values(&[r#"say "hi""#]).inc();
        events.with_label_values(&["a\\b\nc"]).inc();
        events.with_label_values(&["a"]).inc();
        queue.set(3);
        for v in [0.5, 0.25, 4.0, 1.0] {
            latency.with_label_values(&["/x"]).observe(v);
        }

        let want = concat!(
            "# HELP app_events_total Events.\\nSecond \\\\ line.\n",
            "# TYPE app_events_total counter\n",
            "app_events_total{kind=\"a\"} 1\n",
            "app_events_total{kind=\"a\\\\b\\nc\"} 1\n",
            "app_events_total{kind=\"b\"} 2\n",
            "app_events_total{kind=\"say \\\"hi\\\"\"} 1\n",
            "# HELP app_latency_seconds Latency.\n",
            "# TYPE app_latency_seconds histogram\n",
            "app_latency_seconds_bucket{route=\"/x\",le=\"0.1\"} 0\n",
            "app_latency_seconds_bucket{route=\"/x\",le=\"1\"} 3\n",
            "app_latency_seconds_bucket{route=\"/x\",le=\"+Inf\"} 4\n",
            "app_latency_seconds_sum{route=\"/x\"} 5.75\n",
            "app_latency_seconds_count{route=\"/x\"} 4\n",
            "# HELP app_queue_depth Queued items.\n",
            "# TYPE app_queue_depth gauge\n",
            "app_queue_depth 3\n",
        );
        assert_eq!(expose(&r), want);
    }

    #[test]
    fn empty_family_writes_only_header() {
        let r = Registry::empty();
        r.new_counter_vec("app_empty_total", "Nothing yet.", &["kind"]);
        let want = "# HELP app_empty_total Nothing yet.\n# TYPE app_empty_total counter\n";
        assert_eq!(expose(&r), want);
    }

    #[test]
    fn histogram_boundary_belongs_to_its_bucket() {
        let r = Registry::empty();
        let h = r.new_histogram_vec("app_h", "h", &[1.0, 2.0], &[]);
        h.with_label_values(&[]).observe(1.0);
        h.with_label_values(&[]).observe(3.0);
        let out = expose(&r);
        for line in [
            r#"app_h_bucket{le="1"} 1"#,
            r#"app_h_bucket{le="2"} 1"#,
            r#"app_h_bucket{le="+Inf"} 2"#,
            "app_h_sum 4",
            "app_h_count 2",
        ] {
            assert!(
                out.contains(&format!("{line}\n")),
                "missing {line:?} in:\n{out}"
            );
        }
    }

    #[test]
    #[should_panic(expected = "takes 2 label values")]
    fn label_count_mismatch_panics() {
        let r = Registry::empty();
        let c = r.new_counter_vec("app_total", "t", &["a", "b"]);
        c.with_label_values(&["only-one"]);
    }

    #[test]
    fn float_counter_writes_fraction() {
        let r = Registry::empty();
        let cpu = r.new_float_counter("app_cpu_seconds_total", "CPU.");
        cpu.set(12.5);
        cpu.set(13.25);
        let want = "# HELP app_cpu_seconds_total CPU.\n# TYPE app_cpu_seconds_total counter\napp_cpu_seconds_total 13.25\n";
        assert_eq!(expose(&r), want);
    }

    #[test]
    #[should_panic(expected = "duplicate metric app_x")]
    fn duplicate_name_panics() {
        let r = Registry::empty();
        r.new_gauge("app_x", "x");
        r.new_counter_vec("app_x", "x", &[]);
    }

    #[test]
    fn concurrent_updates_and_scrapes() {
        let r = Arc::new(Registry::empty());
        let c = r.new_counter_vec("app_total", "t", &["k"]);
        let h = r.new_histogram_vec("app_h", "h", &[1.0], &["k"]);

        const WORKERS: usize = 16;
        const ROUNDS: usize = 1000;
        let mut handles = Vec::new();
        for w in 0..WORKERS {
            let c = c.clone();
            let h = h.clone();
            handles.push(std::thread::spawn(move || {
                for _ in 0..ROUNDS {
                    c.with_label_values(&["shared"]).inc();
                    c.with_label_values(&[&(w % 4).to_string()]).add(1);
                    h.with_label_values(&["x"]).observe(0.5);
                }
            }));
        }
        let scraper = {
            let r = r.clone();
            std::thread::spawn(move || {
                for _ in 0..50 {
                    let _ = r.render();
                }
            })
        };
        for handle in handles {
            handle.join().unwrap();
        }
        scraper.join().unwrap();

        assert_eq!(
            c.with_label_values(&["shared"]).value(),
            (WORKERS * ROUNDS) as u64
        );
        for k in 0..4 {
            assert_eq!(
                c.with_label_values(&[&k.to_string()]).value(),
                (4 * ROUNDS) as u64
            );
        }
        let out = expose(&r);
        assert!(
            out.contains(&format!("app_h_count{{k=\"x\"}} {}", WORKERS * ROUNDS)),
            "histogram count missing or wrong:\n{out}"
        );
    }

    #[test]
    fn gauge_func_reads_at_scrape_time_sorted_by_label() {
        let r = Registry::empty();
        let used = Arc::new(Mutex::new(HashMap::from([
            ("tmdb".to_string(), 0.0),
            ("disk".to_string(), 2.5),
        ])));
        let used2 = used.clone();
        r.new_gauge_func("app_lane_used", "Lane slots in use.", "lane", move || {
            mutex_lock(&used2).clone()
        });

        let want = concat!(
            "# HELP app_lane_used Lane slots in use.\n",
            "# TYPE app_lane_used gauge\n",
            "app_lane_used{lane=\"disk\"} 2.5\n",
            "app_lane_used{lane=\"tmdb\"} 0\n",
        );
        assert_eq!(expose(&r), want);
        mutex_lock(&used).insert("tmdb".to_string(), 1.0);
        assert!(expose(&r).contains("app_lane_used{lane=\"tmdb\"} 1\n"));
    }

    #[test]
    fn gauge_func_with_no_samples_writes_only_header() {
        let r = Registry::empty();
        r.new_gauge_func("app_none", "None.", "x", HashMap::new);
        let want = "# HELP app_none None.\n# TYPE app_none gauge\n";
        assert_eq!(expose(&r), want);
    }

    #[test]
    fn float_format_matches_go() {
        // Captured from Go: strconv.FormatFloat(v, 'g', -1, 64).
        for (value, want) in [
            (0.0, "0"),
            (0.005, "0.005"),
            (0.01, "0.01"),
            (0.1, "0.1"),
            (1.0, "1"),
            (2.5, "2.5"),
            (5.75, "5.75"),
            (13.25, "13.25"),
            (0.0001, "0.0001"),
            (0.00001, "1e-05"),
            (100000.0, "100000"),
            (1000000.0, "1e+06"),
            (-1000000.0, "-1e+06"),
            (1e21, "1e+21"),
        ] {
            assert_eq!(format_float(value), want, "{value}");
        }
    }
}
