use super::*;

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
