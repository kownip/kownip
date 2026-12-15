//! The daily fold and its stored rows.

use super::*;
use moss_platform::db::dbtest;

// 2026-10-29T23:59:50Z.
const LATE: i64 = 1_793_318_390_000;

fn sample(at: i64, streams: i64, transcodes: i64, rate: f64, bytes: Option<u64>) -> Sample {
    Sample {
        time: Timestamp(at),
        out_bytes_per_s: rate,
        bytes,
        streams: Some(streams),
        transcodes: Some(transcodes),
        ..Sample::default()
    }
}

#[test]
fn samples_fold_into_their_utc_day() {
    let mut days = BTreeMap::new();
    fold(&mut days, &sample(LATE - 20_000, 1, 0, 100.0, Some(1_000)));
    fold(&mut days, &sample(LATE - 10_000, 3, 1, 50.0, Some(500)));
    fold(&mut days, &sample(LATE, 3, 2, 400.0, Some(4_000)));
    // The next sample is the next UTC day.
    fold(&mut days, &sample(LATE + 10_000, 1, 0, 10.0, Some(100)));
    let day = &days["2026-10-29"];
    assert_eq!(day.peak_streams, 3);
    assert_eq!(day.peak_transcodes, 2);
    assert_eq!(day.peak_bytes_per_s, 400);
    assert_eq!(day.bytes, 5_500);
    // The first sample that saw three streams.
    assert_eq!(day.peak_at, Timestamp(LATE - 10_000));
    assert_eq!(days["2026-10-30"].bytes, 100);
}

#[test]
fn without_the_counter_the_rate_stands_in() {
    assert_eq!(sample_bytes(&sample(0, 0, 0, 12.5, None)), 125);
    assert_eq!(sample_bytes(&sample(0, 0, 0, 12.5, Some(7))), 7);
    assert_eq!(sample_bytes(&sample(0, 0, 0, -3.0, None)), 0);
}

#[test]
fn merge_is_commutative_and_associative() {
    let records: Vec<DayRecord> = [
        sample(LATE - 30_000, 2, 0, 10.0, Some(1)),
        sample(LATE - 20_000, 4, 1, 5.0, Some(2)),
        sample(LATE - 10_000, 4, 3, 50.0, Some(3)),
        sample(LATE, 1, 0, 1.0, Some(4)),
    ]
    .iter()
    .map(from_sample)
    .collect();
    for a in &records {
        for b in &records {
            assert_eq!(merge(a, b), merge(b, a));
            for c in &records {
                assert_eq!(merge(&merge(a, b), c), merge(a, &merge(b, c)));
            }
        }
    }
    // Ties keep the earliest time of the peak.
    assert_eq!(
        merge(&records[2], &records[1]).peak_at,
        Timestamp(LATE - 20_000)
    );
}

#[tokio::test]
async fn flushes_add_to_the_stored_day() {
    let db = dbtest::open_test_db().await;
    let daily = Daily::new(db.db().clone());
    let samples = [
        sample(LATE - 30_000, 2, 1, 300.0, Some(3_000)),
        sample(LATE - 20_000, 5, 0, 100.0, Some(1_000)),
        sample(LATE - 10_000, 5, 2, 900.0, Some(9_000)),
        sample(LATE, 1, 0, 50.0, Some(500)),
    ];
    // Two flushes, as across a restart: the stored row is the fold of all.
    daily.record(&samples[2]);
    daily.record(&samples[3]);
    daily.flush().await.expect("first flush");
    let restarted = Daily::new(db.db().clone());
    restarted.record(&samples[0]);
    restarted.record(&samples[1]);
    restarted.flush().await.expect("second flush");

    let mut expected = BTreeMap::new();
    for s in &samples {
        fold(&mut expected, s);
    }
    let stored = read_days(db.db(), "2026-10-01", "2026-10-31")
        .await
        .expect("read");
    assert_eq!(stored, expected.into_values().collect::<Vec<_>>());
    assert_eq!(stored[0].peak_at, Timestamp(LATE - 20_000));
    // Nothing pending: a flush writes nothing.
    restarted.flush().await.expect("empty flush");
    let again = read_days(db.db(), "2026-10-29", "2026-10-29")
        .await
        .expect("read");
    assert_eq!(again, stored);
}

/// The same rules on generated samples.
mod props;
