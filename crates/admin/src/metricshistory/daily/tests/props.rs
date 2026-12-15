//! The daily record on generated samples (verify-playback-history): the
//! merge rule in memory and in the SQL upsert.

use std::collections::BTreeMap;

use proptest::prelude::*;

use super::*;

/// 2026-10-29T00:00:00Z.
const DAY0: i64 = 1_793_232_000_000;
const DAY_MS: i64 = 24 * 60 * 60 * 1000;

fn config(cases: u32) -> ProptestConfig {
    ProptestConfig {
        cases,
        // Findings are kept as tests in the source, not in files beside it.
        failure_persistence: None,
        ..ProptestConfig::default()
    }
}

/// A sample in one of `days` UTC days; few distinct values so peaks tie.
fn sample(days: i64) -> impl Strategy<Value = Sample> {
    (
        0..days * 24 * 6,
        proptest::option::of(-1..4i64),
        proptest::option::of(-1..3i64),
        prop_oneof![Just(-5.0), Just(0.0), Just(12.5), Just(400.0), 0.0..1e6f64],
        proptest::option::of(0..10_000u64),
    )
        .prop_map(|(slot, streams, transcodes, rate, bytes)| Sample {
            // Ten-second slots, as the sampler writes them.
            time: Timestamp(DAY0 + slot * 10_000),
            out_bytes_per_s: rate,
            bytes,
            streams,
            transcodes,
            ..Sample::default()
        })
}

/// A record of one day, as `from_sample` and `merge` make them.
fn record() -> impl Strategy<Value = DayRecord> {
    sample(1).prop_map(|s| from_sample(&s))
}

fn fold_all(samples: &[Sample]) -> BTreeMap<String, DayRecord> {
    let mut days = BTreeMap::new();
    for s in samples {
        fold(&mut days, s);
    }
    days
}

/// Cuts `samples` into chunks at the given cut points.
fn chunks(samples: &[Sample], cuts: &[usize]) -> Vec<Vec<Sample>> {
    let mut cuts: Vec<usize> = cuts.iter().map(|c| c % (samples.len() + 1)).collect();
    cuts.push(0);
    cuts.push(samples.len());
    cuts.sort();
    cuts.dedup();
    cuts.windows(2)
        .map(|w| samples[w[0]..w[1]].to_vec())
        .collect()
}

proptest! {
    #![proptest_config(config(1024))]

    /// `merge` is commutative and associative, so the order samples and writes arrive in does not matter.
    #[test]
    fn prop_merge_is_commutative_and_associative(a in record(), b in record(), c in record()) {
        prop_assert_eq!(merge(&a, &b), merge(&b, &a));
        prop_assert_eq!(merge(&merge(&a, &b), &c), merge(&a, &merge(&b, &c)));
        let m = merge(&a, &b);
        prop_assert_eq!(m.peak_streams, a.peak_streams.max(b.peak_streams));
        prop_assert_eq!(m.bytes, a.bytes + b.bytes);
        prop_assert!(
            (m.peak_at == a.peak_at && a.peak_streams == m.peak_streams)
                || (m.peak_at == b.peak_at && b.peak_streams == m.peak_streams)
        );
    }

    /// A sample's day never has negative peaks or bytes.
    #[test]
    fn prop_from_sample_is_never_negative(s in sample(2)) {
        let day = from_sample(&s);
        prop_assert!(sample_bytes(&s) >= 0);
        prop_assert!(day.peak_streams >= 0 && day.peak_transcodes >= 0);
        prop_assert!(day.peak_bytes_per_s >= 0 && day.bytes >= 0);
        prop_assert_eq!(day.day, utc_day(s.time));
    }

    /// Folding the samples in any order, in pieces merged afterwards, gives the same days as one fold.
    #[test]
    fn prop_fold_in_pieces_equals_one_fold(
        samples in proptest::collection::vec(sample(2), 0..40),
        shuffled in Just(()).prop_perturb(|_, mut rng| rng.random::<u64>()),
        cuts in proptest::collection::vec(any::<usize>(), 0..5),
    ) {
        let whole = fold_all(&samples);
        // Another order: a rotation and a reversal picked by the seed.
        let mut other = samples.clone();
        if !other.is_empty() {
            let n = other.len();
            other.rotate_left((shuffled as usize) % n);
        }
        if shuffled % 2 == 0 {
            other.reverse();
        }
        prop_assert_eq!(&fold_all(&other), &whole);
        let mut merged: BTreeMap<String, DayRecord> = BTreeMap::new();
        for chunk in chunks(&other, &cuts) {
            for (day, record) in fold_all(&chunk) {
                let next = match merged.get(&day) {
                    Some(have) => merge(have, &record),
                    None => record,
                };
                merged.insert(day, next);
            }
        }
        prop_assert_eq!(merged, whole);
    }
}

proptest! {
    #![proptest_config(config(32))]

    /// Samples flushed through `Daily` in pieces, as across restarts, store the fold of all of them: the SQL upsert applies `merge`'s rule.
    #[test]
    fn prop_flushed_pieces_store_the_fold(
        samples in proptest::collection::vec(sample(2), 1..30),
        cuts in proptest::collection::vec(any::<usize>(), 0..4),
    ) {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        runtime.block_on(async {
            let db = dbtest::open_test_db().await;
            for chunk in chunks(&samples, &cuts) {
                let daily = Daily::new(db.db().clone());
                for s in &chunk {
                    daily.record(s);
                }
                daily.flush().await.expect("flush");
            }
            let first = utc_day(Timestamp(DAY0));
            let last = utc_day(Timestamp(DAY0 + 2 * DAY_MS));
            let stored = read_days(db.db(), &first, &last).await.expect("read");
            prop_assert_eq!(stored, fold_all(&samples).into_values().collect::<Vec<_>>());
            Ok(())
        })?;
    }
}
