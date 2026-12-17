//! The pause gate and the speed limiter, on tokio's paused clock: no test sleeps.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use futures_util::FutureExt as _;
use tokio::time::Instant;

use super::control::{Gate, Limiter, Pause};

const MINUTE: Duration = Duration::from_secs(60);

fn gate() -> Arc<Gate> {
    Arc::new(Gate::default())
}

#[tokio::test(start_paused = true)]
async fn an_open_gate_lets_a_download_through_at_once() {
    let gate = gate();
    assert!(!gate.is_paused());
    assert!(gate.wait_open().now_or_never().is_some());
}

#[tokio::test(start_paused = true)]
async fn an_indefinite_pause_holds_until_it_is_cleared() {
    let gate = gate();
    gate.set(Some(Pause::Indefinite));
    assert!(gate.is_paused());

    let waiter = tokio::spawn({
        let gate = Arc::clone(&gate);
        async move { gate.wait_open().await }
    });
    gate.wait_parked(1).await;
    // A day goes by on the clock and it is still held.
    tokio::time::advance(24 * 60 * MINUTE).await;
    assert!(!waiter.is_finished());

    gate.set(None);
    waiter.await.unwrap();
    gate.wait_parked(0).await;
}

#[tokio::test(start_paused = true)]
async fn a_timed_pause_ends_by_itself() {
    let gate = gate();
    gate.set(Some(Pause::Until(SystemTime::now() + 5 * MINUTE)));
    assert!(gate.is_paused());

    let started = Instant::now();
    let waiter = tokio::spawn({
        let gate = Arc::clone(&gate);
        async move { gate.wait_open().await }
    });
    gate.wait_parked(1).await;
    tokio::time::advance(4 * MINUTE).await;
    assert!(!waiter.is_finished(), "held with a minute to go");

    waiter.await.unwrap();
    // It went on at the time, with no polling in between.
    assert!(started.elapsed() >= 5 * MINUTE - Duration::from_secs(1));
    assert!(started.elapsed() <= 5 * MINUTE + Duration::from_secs(1));
}

#[tokio::test(start_paused = true)]
async fn a_timed_pause_whose_time_has_come_is_over_without_anyone_clearing_it() {
    let gate = gate();
    let at = SystemTime::now() + MINUTE;
    gate.set(Some(Pause::Until(at)));
    assert_eq!(
        gate.current(at - Duration::from_secs(1)),
        Some(Pause::Until(at))
    );
    assert_eq!(gate.current(at), None);
    assert!(gate.wait_open().now_or_never().is_none());
    gate.set(Some(Pause::Until(SystemTime::now() - MINUTE)));
    assert!(!gate.is_paused());
    assert!(gate.wait_open().now_or_never().is_some());
}

#[tokio::test(start_paused = true)]
async fn changing_the_pause_while_held_takes_effect_at_once() {
    let gate = gate();
    gate.set(Some(Pause::Until(SystemTime::now() + 60 * MINUTE)));
    let started = Instant::now();
    let waiter = tokio::spawn({
        let gate = Arc::clone(&gate);
        async move { gate.wait_open().await }
    });
    gate.wait_parked(1).await;
    tokio::time::advance(MINUTE).await;

    // Shortened to 2 more minutes.
    gate.set(Some(Pause::Until(SystemTime::now() + 2 * MINUTE)));
    tokio::time::advance(MINUTE).await;
    assert!(!waiter.is_finished());
    waiter.await.unwrap();
    assert!(started.elapsed() < 5 * MINUTE, "{:?}", started.elapsed());
}

/// Polls `future` once, on the task that runs the test.
async fn poll_once<F: std::future::Future>(
    future: std::pin::Pin<&mut F>,
) -> std::task::Poll<F::Output> {
    let mut future = future;
    std::future::poll_fn(|cx| std::task::Poll::Ready(future.as_mut().poll(cx))).await
}

/// `wait_open` returns when its timer fires, whatever was set since: the timer and the
/// change are both ready the next time it is polled, and `select!` takes either one.
/// Each round shows it with a chance of one half on the unfixed code, so a pass of the
/// forty rounds on it is one in 2^40. Found by `docs/tla/UsenetDownloadControls.tla`
/// (`UsenetDownloadControlsOld.cfg`, `ReleasedOnlyWhenOpen`).
#[ignore = "open finding: the wait returns when its timer fires, even if a newer pause was set; remove this when `Gate::wait_open` reads the pause again after the timer"]
#[tokio::test(start_paused = true)]
async fn a_pause_set_as_the_timer_of_an_older_one_fires_is_waited_out() {
    for round in 0..40 {
        let gate = gate();
        gate.set(Some(Pause::Until(SystemTime::now() + MINUTE)));
        let mut waiter = std::pin::pin!(gate.wait_open());
        assert!(poll_once(waiter.as_mut()).await.is_pending());

        // The old pause is over on the clock, and before the wait runs again the
        // administrator pauses downloads until further notice.
        tokio::time::advance(MINUTE + Duration::from_secs(1)).await;
        gate.set(Some(Pause::Indefinite));

        assert!(
            poll_once(waiter.as_mut()).await.is_pending(),
            "round {round}: the wait returned with an indefinite pause in force"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn with_no_limit_nothing_waits() {
    let limiter = Limiter::default();
    assert_eq!(limiter.rate(), None);
    assert!(limiter.charge(u64::MAX / 2).now_or_never().is_some());
}

#[tokio::test(start_paused = true)]
async fn a_limit_makes_a_read_wait_until_its_bytes_are_paid_for() {
    let limiter = Limiter::default();
    limiter.set(Some(1_000));
    let started = Instant::now();
    limiter.charge(500).await;
    assert_eq!(started.elapsed(), Duration::from_millis(500));
    // The average over reads is the limit whatever their size: 3000 bytes more take 3 s.
    limiter.charge(3_000).await;
    assert_eq!(started.elapsed(), Duration::from_millis(3_500));
}

#[tokio::test(start_paused = true)]
async fn an_idle_spell_buys_one_second_of_burst_at_most() {
    let limiter = Limiter::default();
    limiter.set(Some(1_000));
    tokio::time::advance(60 * MINUTE).await;
    let started = Instant::now();
    limiter.charge(1_000).await;
    assert_eq!(
        started.elapsed(),
        Duration::ZERO,
        "a second's worth is kept"
    );
    limiter.charge(1_000).await;
    assert_eq!(started.elapsed(), Duration::from_secs(1));
}

#[tokio::test(start_paused = true)]
async fn every_download_shares_the_one_limit_in_the_order_it_asks() {
    let limiter = Arc::new(Limiter::default());
    limiter.set(Some(1_000));
    let started = Instant::now();
    let first = tokio::spawn({
        let limiter = Arc::clone(&limiter);
        async move {
            limiter.charge(1_000).await;
            started.elapsed()
        }
    });
    tokio::task::yield_now().await;
    let second = tokio::spawn({
        let limiter = Arc::clone(&limiter);
        async move {
            limiter.charge(1_000).await;
            started.elapsed()
        }
    });
    assert_eq!(first.await.unwrap(), Duration::from_secs(1));
    assert_eq!(second.await.unwrap(), Duration::from_secs(2));
}

#[tokio::test(start_paused = true)]
async fn removing_the_limit_frees_a_waiting_download_at_once() {
    let limiter = Arc::new(Limiter::default());
    limiter.set(Some(1_000));
    let started = Instant::now();
    let waiter = tokio::spawn({
        let limiter = Arc::clone(&limiter);
        async move {
            limiter.charge(10_000).await;
            started.elapsed()
        }
    });
    tokio::time::sleep(Duration::from_secs(1)).await;
    limiter.set(None);
    assert_eq!(waiter.await.unwrap(), Duration::from_secs(1));
    assert_eq!(limiter.rate(), None);
}

#[tokio::test(start_paused = true)]
async fn a_raised_limit_applies_to_the_debt_of_a_waiting_download() {
    let limiter = Arc::new(Limiter::default());
    limiter.set(Some(1_000));
    let started = Instant::now();
    let waiter = tokio::spawn({
        let limiter = Arc::clone(&limiter);
        async move {
            limiter.charge(10_000).await;
            started.elapsed()
        }
    });
    tokio::time::sleep(Duration::from_secs(1)).await;
    // 9000 bytes of debt left; at 1 MB/s that is 9 ms.
    limiter.set(Some(1_000_000));
    let done = waiter.await.unwrap();
    assert!(
        done >= Duration::from_millis(1_008) && done <= Duration::from_millis(1_010),
        "{done:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn a_zero_limit_means_none() {
    let limiter = Limiter::default();
    limiter.set(Some(0));
    assert_eq!(limiter.rate(), None);
}
