//! What the collector, the per-second rate and the throughput of a runtime report.

use std::time::{Duration, Instant, SystemTime};

use moss_usenet::nntp::{Metrics, Outcome, Reason, Workload};

use super::observe::{
    Collector, Level, Seconds, Throughput, FOLD_WITHIN, HISTORY_SECONDS, WARNINGS_KEPT,
};

const SECOND: Duration = Duration::from_secs(1);

fn request(collector: &Collector, server: &str, outcome: Outcome, bytes: u32) {
    collector.request(server, Workload::Queue, outcome, bytes, Duration::ZERO);
}

#[test]
fn articles_and_bytes_are_counted_per_server() {
    let collector = Collector::new();
    request(&collector, "a", Outcome::Retrieved, 700);
    request(&collector, "a", Outcome::Retrieved, 300);
    request(&collector, "a", Outcome::NotFound, 0);
    request(&collector, "a", Outcome::NotRetrieved(Reason::Timeout), 0);
    request(&collector, "a", Outcome::Cancelled, 0);
    request(&collector, "b", Outcome::Retrieved, 5);

    let a = collector.server("a", Instant::now());
    assert_eq!((a.ok, a.missing, a.failed, a.bytes), (2, 1, 1, 1000));
    let b = collector.server("b", Instant::now());
    assert_eq!((b.ok, b.missing, b.failed, b.bytes), (1, 0, 0, 5));
    assert_eq!(collector.server("never seen", Instant::now()).ok, 0);
}

#[test]
fn a_connect_failure_is_remembered_in_plain_words_with_its_time_and_warned_about() {
    let collector = Collector::new();
    let before = SystemTime::now();
    collector.connect_failed("a", Reason::Network, "Could not reach the server: refused");
    let error = collector.server("a", Instant::now()).error.expect("error");
    assert_eq!(error.0, "Could not reach the server: refused");
    assert!(error.1 >= before);

    let warnings = collector.warnings();
    assert_eq!(warnings.len(), 1);
    assert_eq!(warnings[0].level, Level::Warning);
    assert_eq!(warnings[0].server.as_deref(), Some("a"));
    assert_eq!(warnings[0].text, "Could not reach the server: refused");
}

#[test]
fn a_refused_login_is_an_error() {
    let collector = Collector::new();
    collector.connect_failed(
        "a",
        Reason::Auth,
        "The server rejected the username or password: 481 no",
    );
    request(&collector, "b", Outcome::NotRetrieved(Reason::Auth), 0);
    let warnings = collector.warnings();
    assert_eq!(warnings.len(), 2);
    assert!(warnings.iter().all(|w| w.level == Level::Error));
    assert_eq!(
        collector
            .server("b", Instant::now())
            .error
            .map(|e| e.0)
            .as_deref(),
        Some("The server rejected the username or password.")
    );
}

#[test]
fn a_trip_of_the_circuit_breaker_is_a_warning() {
    let collector = Collector::new();
    collector.tripped("a");
    let warnings = collector.warnings();
    assert_eq!(warnings.len(), 1);
    assert_eq!(warnings[0].level, Level::Warning);
    assert_eq!(warnings[0].server.as_deref(), Some("a"));
}

#[test]
fn the_same_warning_within_a_minute_folds_into_one_entry() {
    let collector = Collector::new();
    let start = SystemTime::now();
    let warn = |at: Duration, text: &str| {
        collector.warn_at(Level::Warning, Some("a"), None, text, start + at);
    };
    warn(Duration::ZERO, "down");
    warn(Duration::from_secs(30), "down");
    warn(Duration::from_secs(50), "other");
    // Each fold counts from the newest time, so this one is 59 s after the last.
    warn(Duration::from_secs(89), "down");
    let warnings = collector.warnings();
    assert_eq!(warnings.len(), 2);
    assert_eq!(
        (
            warnings[0].text.as_str(),
            warnings[0].repeats,
            warnings[0].at
        ),
        ("down", 3, start + Duration::from_secs(89))
    );
    assert_eq!(
        (warnings[1].text.as_str(), warnings[1].repeats),
        ("other", 1)
    );

    // After a quiet minute it is a new entry.
    warn(Duration::from_secs(89) + FOLD_WITHIN + SECOND, "down");
    let warnings = collector.warnings();
    assert_eq!(warnings.len(), 3);
    assert_eq!(
        (warnings[0].text.as_str(), warnings[0].repeats),
        ("down", 1)
    );
}

#[test]
fn the_same_text_for_another_server_or_job_is_not_folded() {
    let collector = Collector::new();
    let now = SystemTime::now();
    collector.warn_at(Level::Warning, Some("a"), None, "down", now);
    collector.warn_at(Level::Warning, Some("b"), None, "down", now);
    collector.warn_at(Level::Warning, Some("a"), Some("job"), "down", now);
    assert_eq!(collector.warnings().len(), 3);
}

#[test]
fn only_the_newest_hundred_warnings_are_kept() {
    let collector = Collector::new();
    let start = SystemTime::now();
    for n in 0..WARNINGS_KEPT + 20 {
        collector.warn_at(
            Level::Error,
            None,
            None,
            &format!("failure {n}"),
            start + Duration::from_secs(n as u64),
        );
    }
    let warnings = collector.warnings();
    assert_eq!(warnings.len(), WARNINGS_KEPT);
    assert_eq!(warnings[0].text, format!("failure {}", WARNINGS_KEPT + 19));
    assert_eq!(warnings[WARNINGS_KEPT - 1].text, "failure 20");
}

#[test]
fn a_server_rate_is_the_bytes_of_the_last_whole_seconds() {
    let origin = Instant::now();
    let seconds = Seconds::new(origin, 10);
    // Nothing yet, and the second in progress does not count.
    seconds.add(origin, 1_000);
    assert_eq!(seconds.rate(origin), 0);
    // 5 s later the window is the five whole seconds before the current one.
    for second in 1..=5 {
        seconds.add(origin + SECOND * second, 1_000);
    }
    assert_eq!(seconds.rate(origin + SECOND * 6), 1_000);
    // Two quiet seconds on, only three of the five remain.
    assert_eq!(seconds.rate(origin + SECOND * 8), 600);
    // Long quiet: zero, and old slots reused by a new second do not leak in.
    assert_eq!(seconds.rate(origin + SECOND * 60), 0);
    seconds.add(origin + SECOND * 61, 9);
    assert_eq!(seconds.rate(origin + SECOND * 62), 1);
}

#[test]
fn a_second_that_overflows_a_slot_saturates_instead_of_wrapping() {
    let origin = Instant::now();
    let seconds = Seconds::new(origin, 10);
    seconds.add(origin, u64::MAX);
    seconds.add(origin, 5);
    assert_eq!(seconds.rate(origin + SECOND), u64::from(u32::MAX) / 5);
}

#[test]
fn the_history_has_a_bucket_per_second_and_zeros_where_nothing_was_written() {
    let start = Instant::now();
    let throughput = Throughput::counting_from(start);
    throughput.add(100, start);
    throughput.add(50, start + Duration::from_millis(400));
    throughput.add(7, start + SECOND * 3);

    let history = throughput.history(start + SECOND * 3);
    assert_eq!(history.len(), HISTORY_SECONDS);
    // Oldest first: the newest second is last.
    assert_eq!(history[HISTORY_SECONDS - 1], 7);
    assert_eq!(history[HISTORY_SECONDS - 2], 0);
    assert_eq!(history[HISTORY_SECONDS - 3], 0);
    assert_eq!(history[HISTORY_SECONDS - 4], 150);
    assert_eq!(history.iter().sum::<u64>(), 157);

    // Long after, every second in view is empty, the old ones were not kept over.
    let later = throughput.history(start + SECOND * 1000);
    assert_eq!(later.iter().sum::<u64>(), 0);
    throughput.add(1, start + SECOND * 1000);
    let later = throughput.history(start + SECOND * 1000);
    assert_eq!(later.iter().sum::<u64>(), 1);
    assert_eq!(later[HISTORY_SECONDS - 1], 1);
}

#[test]
fn the_rate_is_the_bytes_over_the_last_few_seconds_and_falls_to_zero_when_idle() {
    let start = Instant::now();
    let throughput = Throughput::counting_from(start);
    assert_eq!(throughput.rate(start), 0);
    for second in 0..=10 {
        throughput.add(1_000, start + SECOND * second);
    }
    let rate = throughput.rate(start + SECOND * 10);
    assert!((900..=1_100).contains(&rate), "{rate}");
    assert_eq!(throughput.rate(start + SECOND * 100), 0);
}
