use std::time::Duration;

use super::*;
use crate::quality::{Batch, New};
use moss_platform::db::dbtest;
use moss_platform::timestamp::Timestamp;
use moss_release::{parse, Candidate, Condition, Kind};

fn condition(kind: Kind) -> Condition {
    Condition {
        name: String::new(),
        kind,
        negate: false,
        required: false,
    }
}

fn pattern(name: &str, pattern: &str) -> CustomFormat {
    CustomFormat {
        name: name.into(),
        conditions: vec![condition(Kind::Title {
            pattern: pattern.into(),
        })],
        include_in_name: false,
    }
}

/// A format with `count` conditions that have no pattern.
fn wide(name: &str, count: usize) -> CustomFormat {
    let resolution = condition(Kind::Resolution { value: 1080 });
    CustomFormat {
        conditions: vec![resolution; count],
        ..pattern(name, "x")
    }
}

fn batch(formats: impl IntoIterator<Item = CustomFormat>) -> Batch {
    Batch {
        formats: formats
            .into_iter()
            .map(|item| New {
                id: format!("id {}", item.name),
                item,
                origin: None,
            })
            .collect(),
        ..Batch::default()
    }
}

fn row(id: &str, format: &CustomFormat) -> FormatRow {
    FormatRow {
        id: id.into(),
        body: body_of(format),
        origin: None,
        created_at: 1,
        updated_at: 1,
    }
}

async fn matches(store: &Store, name: &str) -> Vec<String> {
    let set = store.formats().await.unwrap().compiled.for_title(None);
    let parsed = parse(name);
    let found = set.matching(&Candidate::named(name, &parsed));
    found.into_iter().map(str::to_string).collect()
}

#[tokio::test]
async fn the_set_follows_every_write_to_the_formats() {
    let db = dbtest::open_test_db().await;
    let (one, two) = (Store::new(db.db().clone()), Store::new(db.db().clone()));
    assert!(one.formats().await.unwrap().stored.is_empty());
    one.create_format("a", &pattern("A", "alpha"), Timestamp(1))
        .await
        .unwrap();
    assert_eq!(matches(&two, "Alpha.Beta").await, ["a"]);
    two.update_format("a", &pattern("A", "gamma"), Timestamp(2))
        .await
        .unwrap();
    assert!(matches(&one, "Alpha.Beta").await.is_empty());
    two.import_rules(&batch([pattern("B", "beta")]), Timestamp(3))
        .await
        .unwrap();
    assert_eq!(matches(&one, "Alpha.Beta").await, ["id B"]);
    assert_eq!(one.formats().await.unwrap().name_of("id B"), Some("B"));
    one.delete_format("id B", Timestamp(4)).await.unwrap();
    assert!(matches(&two, "Alpha.Beta").await.is_empty());
}

#[test]
fn only_a_format_that_changed_is_built_again() {
    let (a, b) = (pattern("A", "alpha"), pattern("B", "beta"));
    let old = build(
        vec![row("a", &a), row("b", &b)],
        &BuiltFormats::default(),
        HashMap::new(),
    )
    .unwrap();
    let c = pattern("C", "gamma");
    let made = Arc::new(Compiled::new(&c).unwrap());
    let fresh = HashMap::from([(body_of(&c), Arc::clone(&made))]);
    let next = build(vec![row("a", &a), row("b", &c)], &old, fresh).unwrap();
    assert!(Arc::ptr_eq(
        &next.built[&body_of(&a)],
        &old.built[&body_of(&a)]
    ));
    assert!(Arc::ptr_eq(&next.built[&body_of(&c)], &made));
    assert_eq!(next.built.len(), 2);
}

#[test]
fn a_stored_format_that_is_not_valid_is_left_out_of_the_set() {
    let rows = vec![
        row("bad", &pattern("Bad", "(")),
        row("ok", &pattern("Ok", "a")),
    ];
    let built = build(rows, &BuiltFormats::default(), HashMap::new()).unwrap();
    assert_eq!(built.stored.len(), 2);
    let parsed = parse("a (");
    let set = built.compiled.for_title(None);
    assert_eq!(set.matching(&Candidate::named("a (", &parsed)), ["ok"]);
}

#[tokio::test]
async fn the_conditions_of_all_formats_together_have_a_limit() {
    let db = dbtest::open_test_db().await;
    let store = Store::new(db.db().clone());
    let full = (0..50).map(|n| wide(&format!("W{n}"), 200));
    store
        .import_rules(&batch(full), Timestamp(1))
        .await
        .unwrap();

    // One more, by each way in.
    let refused = Error::TooMuch(Limit::Conditions).to_string();
    let one = store
        .create_format("more", &wide("More", 1), Timestamp(2))
        .await;
    assert_eq!(one.unwrap_err().to_string(), refused);
    let file = store
        .import_rules(&batch([wide("More", 1)]), Timestamp(2))
        .await;
    assert_eq!(file.unwrap_err().error.to_string(), refused);
    assert_eq!(store.list_formats().await.unwrap().len(), 50);

    // A format can change in its own room, and leave some.
    let in_place = wide("W0", 200);
    store
        .update_format("id W0", &in_place, Timestamp(3))
        .await
        .unwrap();
    store
        .update_format("id W0", &wide("W0", 150), Timestamp(3))
        .await
        .unwrap();
    let grown = store
        .create_format("more", &wide("More", 51), Timestamp(4))
        .await;
    assert_eq!(grown.unwrap_err().to_string(), refused);
    store
        .create_format("more", &wide("More", 50), Timestamp(4))
        .await
        .unwrap();
}

#[test]
fn a_server_over_a_limit_can_only_get_smaller() {
    let load = |formats, conditions, bytes| Load {
        formats,
        conditions,
        bytes,
    };
    let full = load(MAX_FORMATS, MAX_CONDITIONS, MAX_BUILT_BYTES);
    assert_eq!(full.over(Load::default()), None);
    for (more, limit) in [
        (load(1, 0, 0), Limit::Formats),
        (load(0, 1, 0), Limit::Conditions),
        (load(0, 0, 1), Limit::Patterns),
    ] {
        let over = load(
            full.formats + more.formats,
            full.conditions + more.conditions,
            full.bytes + more.bytes,
        );
        assert_eq!(over.over(full), Some(limit));
        assert_eq!(over.over(over), None, "{limit:?}");
        assert!(!limit.text().is_empty());
    }
}

#[tokio::test]
async fn a_format_that_breaks_a_rule_is_named_and_stores_nothing() {
    let db = dbtest::open_test_db().await;
    let store = Store::new(db.db().clone());
    let error = store
        .import_rules(
            &batch([pattern("Good", "a"), pattern("Bad", "(")]),
            Timestamp(1),
        )
        .await
        .unwrap_err();
    assert_eq!(error.name.as_deref(), Some("Bad"));
    assert!(matches!(error.error, Error::Invalid(_)), "{error}");
    assert!(store.list_formats().await.unwrap().is_empty());
}

/// The test has one thread for everything else. It goes on while a score is
/// worked out.
#[tokio::test]
async fn scoring_leaves_the_other_threads_free() {
    let (ready, wait) = std::sync::mpsc::channel::<()>();
    let job = tokio::spawn(scoring(move || {
        wait.recv_timeout(Duration::from_secs(30)).is_ok()
    }));
    tokio::task::yield_now().await;
    ready.send(()).unwrap();
    assert!(job.await.unwrap());
}

#[test]
fn the_original_language_has_the_name_custom_formats_use() {
    for (provider, name) in [
        ("en", Some("English")),
        ("ja", Some("Japanese")),
        ("cn", Some("Chinese")),
        ("eng", Some("English")),
        // A language with no name here is still not English.
        ("sw", Some("sw")),
        ("xx", None),
        ("und", None),
        ("", None),
    ] {
        assert_eq!(original_language(provider).as_deref(), name, "{provider}");
    }
}
