use std::sync::Mutex;

use super::*;

struct Fixture {
    at: Arc<Mutex<Timestamp>>,
    limiter: SlidingWindow<String>,
}

impl Fixture {
    fn new(max_keys: usize) -> Fixture {
        let at = Arc::new(Mutex::new(Timestamp(1_000_000)));
        let read = Arc::clone(&at);
        let limiter = SlidingWindow::with_clock(
            Duration::from_secs(60),
            max_keys,
            Arc::new(move || *read.lock().unwrap()),
        );
        Fixture { at, limiter }
    }

    fn advance(&self, ms: i64) {
        let mut at = self.at.lock().unwrap();
        *at = Timestamp(at.0 + ms);
    }
}

fn key(text: &str) -> String {
    text.to_string()
}

#[test]
fn take_allows_the_limit_then_names_the_wait() {
    let f = Fixture::new(100);
    for _ in 0..3 {
        f.limiter.take(&key("a"), 3).expect("under the limit");
        f.advance(1_000);
    }
    let wait = f.limiter.take(&key("a"), 3).unwrap_err();
    assert_eq!(wait, Duration::from_secs(57));
    f.limiter
        .take(&key("b"), 3)
        .expect("another key has its own limit");
}

#[test]
fn hits_leave_the_window() {
    let f = Fixture::new(100);
    f.limiter.take(&key("a"), 1).unwrap();
    f.advance(59_999);
    assert!(f.limiter.take(&key("a"), 1).is_err());
    f.advance(1);
    f.limiter
        .take(&key("a"), 1)
        .expect("the first hit left the window");
}

#[test]
fn check_records_nothing_and_record_counts() {
    let f = Fixture::new(100);
    f.limiter.check(&key("a"), 1).unwrap();
    f.limiter.check(&key("a"), 1).unwrap();
    assert_eq!(f.limiter.keys(), 0);
    f.limiter.record(&key("a"));
    assert!(f.limiter.check(&key("a"), 1).is_err());
    assert!(f.limiter.check(&key("a"), 0).is_err());
    assert!(f.limiter.check(&key("z"), 0).is_err());
}

#[test]
fn clear_forgets_a_key() {
    let f = Fixture::new(100);
    f.limiter.take(&key("a"), 1).unwrap();
    f.limiter.clear(&key("a"));
    assert_eq!(f.limiter.keys(), 0);
    f.limiter.take(&key("a"), 1).unwrap();
}

#[test]
fn an_expired_key_is_removed_when_touched() {
    let f = Fixture::new(100);
    f.limiter.take(&key("a"), 5).unwrap();
    f.advance(60_000);
    f.limiter.check(&key("a"), 5).unwrap();
    assert_eq!(f.limiter.keys(), 0);
}

#[test]
fn the_map_keeps_at_most_max_keys() {
    let f = Fixture::new(10);
    for n in 0..5 {
        f.limiter.take(&format!("old{n}"), 5).unwrap();
    }
    f.advance(60_000);
    for n in 0..10 {
        f.limiter.take(&format!("new{n}"), 5).unwrap();
    }
    assert_eq!(f.limiter.keys(), 10, "expired keys go first");
    for n in 0..5 {
        f.advance(1);
        f.limiter.take(&format!("more{n}"), 5).unwrap();
    }
    assert_eq!(f.limiter.keys(), 10, "then the keys hit longest ago");
    assert!(
        f.limiter.check(&key("more4"), 1).is_err(),
        "the newest key stays"
    );
}

#[test]
fn keys_can_be_tuples() {
    let limiter: SlidingWindow<(String, String)> = SlidingWindow::new(Duration::from_secs(60), 10);
    let k = ("user".to_string(), "client".to_string());
    limiter.take(&k, 1).unwrap();
    assert!(limiter.take(&k, 1).is_err());
}

#[test]
fn retry_after_rounds_up_to_whole_seconds() {
    assert_eq!(retry_after_secs(Duration::ZERO), 1);
    assert_eq!(retry_after_secs(Duration::from_millis(1)), 1);
    assert_eq!(retry_after_secs(Duration::from_millis(1_001)), 2);
    assert_eq!(retry_after_secs(Duration::from_secs(60)), 60);
}
