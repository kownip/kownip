use super::*;

fn ms(rfc: &str) -> Timestamp {
    Timestamp(
        DateTime::parse_from_rfc3339(rfc)
            .expect("time")
            .timestamp_millis(),
    )
}

#[test]
fn reads_intervals_cron_and_shortcuts() {
    assert_eq!(Schedule::parse("6h", false).unwrap().text(), "6h0m0s");
    assert_eq!(
        Schedule::parse("0  3 * * *", false).unwrap().text(),
        "0 3 * * *"
    );
    assert_eq!(Schedule::parse("@Daily", false).unwrap().text(), "@daily");
    assert_eq!(
        Schedule::parse("@midnight", false).unwrap().text(),
        "@daily"
    );
    assert_eq!(
        Schedule::parse("*/15 * * * mon-fri", false).unwrap().text(),
        "*/15 * * * mon-fri"
    );
    assert!(matches!(
        Schedule::parse("manual", true),
        Ok(Schedule::Manual)
    ));
    assert!(matches!(Schedule::parse("", true), Ok(Schedule::Manual)));
}

#[test]
fn refuses_what_is_not_a_schedule() {
    for (text, part) in [
        ("", "Enter how often"),
        ("soon", "not a time"),
        ("30s", "shortest"),
        ("9000h", "longest"),
        ("0 3 * *", "5 fields"),
        ("0 0 3 * * *", "5 fields"),
        ("61 * * * *", "Not a valid cron"),
        ("* * * * foo", "Not a valid cron"),
        ("0 0 31 2 *", "never runs"),
        ("@reboot", "@reboot"),
        ("@sometimes", "known shortcut"),
        ("manual", "Enter how often"),
    ] {
        let err = Schedule::parse(text, false).expect_err(text);
        assert!(err.contains(part), "{text:?}: {err}");
    }
}

#[test]
fn cron_runs_in_the_zone() {
    let s = Schedule::parse("0 3 * * *", false).unwrap();
    let after = ms("2026-06-01T00:00:00Z");
    // 03:00 in New York in June is 07:00 UTC.
    let ny = s
        .next_after(after, "America/New_York".parse().unwrap())
        .unwrap();
    assert_eq!(ny, ms("2026-06-01T07:00:00Z"));
    assert_eq!(
        s.next_after(after, Tz::UTC).unwrap(),
        ms("2026-06-01T03:00:00Z")
    );
    let runs = s.next_runs(after, Tz::UTC, 3);
    assert_eq!(runs.len(), 3);
    assert_eq!(runs[2], ms("2026-06-03T03:00:00Z"));
}

#[test]
fn stagger_is_stable_and_bounded() {
    let window = Duration(10 * MINUTE.0);
    assert_eq!(stagger("lib-1", window), stagger("lib-1", window));
    assert_ne!(stagger("lib-1", window), stagger("lib-2", window));
    for id in ["a", "b", "c", "d"] {
        assert!(stagger(id, window).0 < window.0);
    }
    assert_eq!(stagger("x", Duration(0)).0, 0);
}

#[test]
fn an_interval_library_is_due_after_its_interval() {
    let s = Schedule::parse("1h", false).unwrap();
    let last = ms("2026-06-01T00:00:00Z");
    assert!(
        library_due(&s, "a", Timestamp::ZERO, last, Tz::UTC),
        "never scanned"
    );
    assert!(!library_due(
        &s,
        "a",
        last,
        last.add(Duration(30 * MINUTE.0)),
        Tz::UTC
    ));
    // One interval plus the stagger window has passed.
    assert!(library_due(
        &s,
        "a",
        last,
        last.add(Duration(80 * MINUTE.0)),
        Tz::UTC
    ));
}

#[test]
fn a_cron_library_skips_a_missed_slot() {
    let s = Schedule::parse("0 3 * * *", false).unwrap();
    let last = ms("2026-06-01T03:05:00Z");
    let off = stagger("a", STAGGER_MAX);
    let slot = ms("2026-06-02T03:00:00Z").add(off);
    assert!(
        !library_due(&s, "a", last, slot.sub(Duration(SECOND.0)), Tz::UTC),
        "before the slot"
    );
    assert!(
        library_due(&s, "a", last, slot.add(Duration(30 * SECOND.0)), Tz::UTC),
        "in the slot"
    );
    assert!(
        !library_due(&s, "a", last, slot.add(Duration(10 * MINUTE.0)), Tz::UTC),
        "missed, so skipped"
    );
    assert!(
        !library_due(&s, "a", slot, slot.add(Duration(30 * SECOND.0)), Tz::UTC),
        "already scanned"
    );
    assert!(!library_due(
        &Schedule::Manual,
        "a",
        Timestamp::ZERO,
        slot,
        Tz::UTC
    ));
}

#[test]
fn zone_names_are_checked() {
    assert_eq!(parse_zone("Europe/London").unwrap().name(), "Europe/London");
    assert!(parse_zone("Mars/Base").unwrap_err().contains("time zone"));
    assert_eq!(zone_or_host("Mars/Base"), host_zone());
}

#[tokio::test]
async fn a_live_schedule_wakes_its_timer_when_it_changes() {
    let live = Live::new(
        Schedule::Every(Duration(crate::timestamp::HOUR.0)),
        std::sync::Arc::new(ServerZone::default()),
    );
    assert!(live.is_interval());
    let now = Timestamp(1_000_000);
    assert_eq!(
        live.next(now),
        Some(now.add(Duration(crate::timestamp::HOUR.0)))
    );
    let waiter = {
        let live = std::sync::Arc::clone(&live);
        tokio::spawn(async move { live.changed().await })
    };
    live.set(Schedule::parse("0 3 * * *", false).expect("cron"));
    tokio::time::timeout(std::time::Duration::from_secs(2), waiter)
        .await
        .expect("woken")
        .expect("joined");
    assert!(!live.is_interval());
    assert!(live.next(now).expect("next").0 > now.0);
    // A manual schedule has no next run.
    live.set(Schedule::Manual);
    assert_eq!(live.next(now), None);
}

#[test]
fn quiet_hours_parse_and_wrap_past_midnight() {
    assert_eq!(QuietHours::parse(""), Ok(None));
    let night = QuietHours::parse("22:30-06:00").unwrap().unwrap();
    assert_eq!((night.start_min, night.end_min), (22 * 60 + 30, 6 * 60));
    assert_eq!(night.text(), "22:30-06:00");
    assert!(night.contains(23 * 60));
    assert!(night.contains(5 * 60 + 59));
    assert!(!night.contains(6 * 60));
    assert!(!night.contains(12 * 60));
    let day = QuietHours::parse("01:00-05:00").unwrap().unwrap();
    assert!(day.contains(60) && !day.contains(5 * 60) && !day.contains(0));
    assert!(QuietHours::parse("00:00-00:00")
        .unwrap()
        .unwrap()
        .contains(777));
    for bad in ["22-06", "25:00-01:00", "01:60-02:00", "nope"] {
        assert!(QuietHours::parse(bad).is_err(), "{bad}");
    }
}
