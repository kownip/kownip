use proptest::prelude::*;

use super::*;
use crate::{parse, Candidate, Compiled, CompiledFormats, Condition, CustomFormat, Kind};
use crate::{ReleaseProfile, TermSet};

const NAME: &str = "The.Movie.2021.2160p.UHD.BluRay.REMUX.DTS-HD.MA.5.1.HEVC-GROUP";

fn found(pattern: &str, text: &str) -> bool {
    Expression::new(pattern)
        .unwrap_or_else(|e| panic!("{pattern}: {e}"))
        .is_match(text, &mut release_budget())
        .unwrap()
}

fn refused(pattern: &str) -> String {
    Expression::new(pattern).expect_err(pattern)
}

fn title(pattern: &str, negate: bool) -> Condition {
    Condition {
        name: String::new(),
        kind: Kind::Title {
            pattern: pattern.into(),
        },
        negate,
        required: false,
    }
}

fn format(name: &str, conditions: Vec<Condition>) -> CustomFormat {
    CustomFormat {
        name: name.into(),
        conditions,
        include_in_name: false,
    }
}

fn matches(conditions: Vec<Condition>, name: &str) -> bool {
    Compiled::new(&format("F", conditions))
        .unwrap()
        .matches(&Candidate::named(name, &parse(name)), None)
}

// --- which engine ---------------------------------------------------------------

#[test]
fn only_look_around_and_back_references_have_a_limit() {
    for plain in [
        r"\bremux\b",
        r"(?i)web[ ._-]?dl",
        r"\(\?=x\)",
        r"[(?=a)]+",
        r"(?<y>\d{4})",
    ] {
        assert!(!Expression::new(plain).unwrap().is_limited(), "{plain}");
    }
    for special in [
        r"a(?=b)",
        r"a(?!b)",
        r"(?<=a)b",
        r"(?<!a)b",
        r"(a)\1",
        r"(?<n>a)\k<n>",
    ] {
        let re = Expression::new(special).unwrap();
        assert!(re.is_limited(), "{special}");
        assert_eq!(re.as_str(), special);
    }
}

// --- the same answers as .NET ------------------------------------------------------

#[test]
fn look_around_and_back_references_match_as_in_dotnet() {
    for (pattern, text, want) in [
        (r"dts(?!-hd)", NAME, false),
        (r"dts(?=-hd)", NAME, true),
        (r"(?<!uhd\.)bluray", NAME, false),
        (r"(?<=uhd\.)bluray", NAME, true),
        // A look-behind of any length, also with a word edge and one inside another.
        (r"(?<!\b(remux).*?)\bgroup\b", NAME, false),
        (r"(?<=\b[12]\d{3}\b.*)\bhevc\b", NAME, true),
        (r"(?<=\b[12]\d{3}\b.*)\bmovie\b", NAME, false),
        (r"(?<=a(?!b).*)z", "ab a z", true),
        (r"(?<=a(?!b).*)z", "ab z", false),
        // From the start of the name, and more than one at the same place.
        (r"^(?=.*2160p)(?!.*web)(?=.*remux).*movie", NAME, true),
        (r"^(?=.*2160p)(?!.*hevc)", NAME, false),
        // A back-reference takes the same text, in any case.
        (r"([._-])iTunes\1HD", "Show.iTunes.HD", true),
        (r"([._-])iTunes\1HD", "Show.iTunes-HD", false),
        (r"(ab)-\1", "ab-AB", true),
        (r"(?<sep>[._-])uhd\k<sep>bluray", NAME, true),
        // A group kept inside a look-behind must not change the answer.
        (r"(?<=\Ba(a)?)", "ab ", false),
        (r"(?<=\ba(a)?)", "ba ", false),
        // A group that took no part matches nothing (not the empty text).
        (r"(?:(a)|b)\1", "b", false),
        // A group in a look-ahead keeps its text; one in a negative one never does.
        (r"(?=(a+))\1b", "aab", true),
        (r"(?=(a+))\1a", "aaa", false),
        (r"(?:(a)|b\1)+c", "abac", true),
        (r"^(?:(a|b\1))+$", "aba", true),
        // A repeat that can be empty inside a look-around, used from two places.
        (r"b(?=(?:(?:a|)(?:c|))*d)", "bacd", true),
        (r"^.*(?=(?:(?:a|)(?:c|))*d)ad", "ad", true),
        (r"^.*(?=[ab])(?=(?:(?:ba|)(?:a|)(?:c|))*d)bad", "bad", true),
        // Case and letters beyond ASCII.
        (r"(?<=É)TOILE", "étoile", true),
        (r"(?<!\w)ночь(?!\w)", "Белая.Ночь.2021", true),
        (r"(?<!\w)ночь(?!\w)", "Полночь.2021", false),
        (r"(?<=\d)年(?=第)", "２０２１年第", true),
        // `(?-i)` turns case back on.
        (r"(?-i)(?<=THE)\.movie", "THE.movie", true),
        (r"(?-i)(?<=THE)\.movie", "the.movie", false),
    ] {
        assert_eq!(found(pattern, text), want, "{pattern} on {text}");
    }
}

#[test]
fn what_dotnet_reads_in_another_way_is_refused_with_the_reason() {
    for (pattern, why) in [
        // .NET counts named groups after the others.
        (r"(?<a>x)(y)\1", COUNTED),
        // .NET reads a look-behind from right to left, so its groups hold other text.
        (r"(?<=(a+)(a+))b\1", IN_BEHIND),
        (r"(a)(?<=\1)b", IN_BEHIND),
        (r"(a)\2", UNKNOWN_GROUP),
        (r"(?<n>a)\k<m>", UNKNOWN_GROUP),
        (r"(a)\10", TWO_DIGITS),
        (r"(a)\k<-1>", TWO_DIGITS),
        (r"(a)\k", TWO_DIGITS),
        // Errors in .NET; here they would mean one thing or another by engine.
        (r"(?=a)a++", DOUBLE),
        (r"(?=a)a{2}+", DOUBLE),
        (r"(?=a)a*?+", DOUBLE),
        (r"(?x)a (?=b)", FLAG),
        (r"(?U)a+(?=b)", FLAG),
        (r"\b{start}a(?=b)", WORD_EDGE),
        (r"(?<n>a)(?<n>b)(?=c)", GROUP_NAME),
        (r"(?<1>a)(?=b)", GROUP_NAME),
    ] {
        assert_eq!(refused(pattern), why, "{pattern}");
    }
    // Syntax that `regex` does not have does not come in with a look-around.
    for pattern in [
        r"(?=a)(?>a+)",
        r"(?=a)\Ka",
        r"(?=a)\Ga",
        r"(?=a)\ha",
        r"(?=a)(?(1)a|b)",
        r"(?<n>a)(?=a)\g<n>",
        r"(?=a)(?&n)",
        r"(?=a)(*FAIL)",
        r"(?=a)a{,3}",
        r"(?=a)\R",
        r"(?=a",
        r"(?=a))",
        r"(?=a)[",
        r"(?=a)*+",
    ] {
        assert!(!refused(pattern).is_empty(), "{pattern}");
    }
}

// --- limits -----------------------------------------------------------------------

#[test]
fn the_size_of_a_pattern_is_limited() {
    assert_eq!(refused(&"a".repeat(501)), "more than 500 characters");
    let long = format!("(?=a){}", "a".repeat(495));
    assert!(Expression::new(&long).is_ok());
    assert_eq!(refused(&format!("{long}a")), "more than 500 characters");
    for nested in [
        r"(?:(?:(?=a)a{100}){100}){100}",
        r"(?:(?:(?:(?=a)a){90}){90}){90}",
        r"(?=(?:\w{200}){200})a",
    ] {
        assert_eq!(refused(nested), "it is too large", "{nested}");
    }
    assert!(Expression::new(&"(?=".repeat(160)).is_err());
    let deep = format!("{}a{}", "(?=".repeat(124), ")".repeat(124));
    assert!(found(&deep, "ba"));
}

/// Patterns that take more steps than one text may have. All have a
/// back-reference: without one the steps cannot grow so fast.
const SLOW: [&str; 3] = [
    r"(.*)(.*)(.*)\1\2\3z",
    r"(?:(a|aa)\1?)+z",
    r"(?=(a*)(a*)(a*)b\1\2\3)",
];

/// The steps `pattern` takes on `text`.
fn steps(pattern: &str, text: &str) -> u64 {
    let re = Expression::new(pattern).unwrap_or_else(|e| panic!("{pattern}: {e}"));
    let Engine::Around(re) = re.0 else {
        panic!("{pattern} has no limit");
    };
    let mut budget = Budget::new(u64::MAX);
    re.program.is_match(text, &mut budget).unwrap();
    u64::MAX - budget.left()
}

/// With another engine each of these took seconds or much longer, and it
/// counted next to nothing: what a look-around finds is thrown away.
#[test]
fn stacked_and_nested_look_around_takes_steps_in_line_with_the_text() {
    let nested = |depth: usize| {
        let inner = (0..depth).fold("(?=.*)".to_string(), |p, _| format!("(?=(?:{p}a)*)"));
        format!("{inner}z")
    };
    for (pattern, most) in [
        (format!("(?:{}a)+z", "(?=.*)".repeat(80)), 1_000),
        (format!("(?:{}a)*z", "(?!.*z)(?<=a.*|^)".repeat(25)), 1_000),
        (nested(1), 100),
        (nested(4), 100),
        (nested(40), 600),
        (r"(?=a)(?:a+(?=a|$)a*)+z".to_string(), 100),
        (r"(?:(?<=a.*)\w)+z$".to_string(), 100),
        (r"(?:(?=.*z)|.)*y".to_string(), 100),
        (r"(?=a)(a+)+$".to_string(), 100),
    ] {
        let (short, long) = (
            steps(&pattern, &"a".repeat(MAX_TEXT / 4)),
            steps(&pattern, &"a".repeat(MAX_TEXT)),
        );
        // Four times the text: four times the steps, and some to start with.
        assert!(long <= short * 5, "{pattern}: {short}, then {long}");
        let most = most * MAX_TEXT as u64;
        assert!(long < most, "{pattern}: {long} of {most}");
    }
}

/// Every step of a run counts, so a pattern ends whatever it is.
#[test]
fn a_slow_pattern_gives_up() {
    for pattern in SLOW {
        let re = Expression::new(pattern).unwrap();
        for text in ["a".repeat(MAX_TEXT), format!("{}!", "a".repeat(300))] {
            let mut budget = release_budget();
            assert_eq!(
                re.is_match(&text, &mut budget),
                Err(GaveUp::Steps),
                "{pattern}"
            );
            assert_eq!(budget.left(), RELEASE_STEPS - MAX_STEPS, "{pattern}");
        }
        let long = "a".repeat(30_000);
        assert_eq!(
            re.is_match(&long, &mut release_budget()),
            Err(GaveUp::Text),
            "{pattern}"
        );
    }
}

#[test]
fn a_release_has_one_budget_for_all_formats() {
    let name = "a".repeat(MAX_TEXT);
    let mut budget = release_budget();
    let slow = Expression::new(SLOW[0]).unwrap();
    for _ in 0..RELEASE_STEPS / MAX_STEPS {
        assert_eq!(slow.is_match(&name, &mut budget), Err(GaveUp::Steps));
    }
    assert_eq!(slow.is_match(&name, &mut budget), Err(GaveUp::Budget));
    let quick = Expression::new(r"^a(?=a)").unwrap();
    assert_eq!(quick.is_match(&name, &mut budget), Err(GaveUp::Budget));
    // A linear pattern has no limit.
    let linear = Expression::new("^a+$").unwrap();
    assert_eq!(linear.is_match(&name, &mut budget), Ok(true));

    // Through the formats: the quick ones first still get their answer.
    let slow: Vec<CustomFormat> = (0..20)
        .map(|n| format(&format!("F{n}"), vec![title(SLOW[0], false); 100]))
        .collect();
    let (quick, plain) = (
        format("quick", vec![title(r"^a(?=a)", false)]),
        format("plain", vec![title("^a+$", false)]),
    );
    let set = CompiledFormats::new(
        [("quick", &quick)]
            .into_iter()
            .chain(slow.iter().map(|f| ("slow", f)))
            .chain([("plain", &plain)]),
    )
    .for_title(None);
    let matched = set.matching(&Candidate::named(&name, &parse(&name)));
    assert_eq!(matched, ["quick", "plain"]);
}

#[test]
fn a_format_with_a_pattern_that_gives_up_does_not_match() {
    let name = "a".repeat(MAX_TEXT);
    assert!(!matches(vec![title(SLOW[0], false)], &name));
    // Also when the condition is the other way round: "no match" is not "not found".
    assert!(!matches(vec![title(SLOW[0], true)], &name));
    // A condition whose answer cannot change anything does not run.
    assert!(matches(
        vec![title(SLOW[0], false), title("^a", false)],
        &name
    ));
    // On a name it can read, the same format works.
    assert!(matches(vec![title(SLOW[1], true)], NAME));
}

#[test]
fn a_term_that_gives_up_is_not_in_the_name() {
    let profile = |required: &[&str], ignored: &[&str]| ReleaseProfile {
        name: "P".into(),
        enabled: true,
        required: required.iter().map(|t| format!("/{t}/")).collect(),
        ignored: ignored.iter().map(|t| format!("/{t}/")).collect(),
    };
    let name = "a".repeat(MAX_TEXT);
    let (needs, bans) = (profile(&[SLOW[0]], &[]), profile(&[], &[SLOW[0]]));
    assert!(!TermSet::new([&needs]).check(&name).passes());
    assert!(TermSet::new([&bans]).check(&name).passes());
    let look = profile(&[r"dts(?=-hd)"], &[r"(?<!uhd\.)bluray"]);
    assert!(TermSet::new([&look]).check(NAME).passes());
}

#[test]
fn giving_up_is_logged_once_with_the_name_of_the_format() {
    use std::sync::{Arc, Mutex};
    use tracing::field::{Field, Visit};

    #[derive(Clone, Default)]
    struct Lines(Arc<Mutex<Vec<String>>>);
    struct Text(String);
    impl Visit for Text {
        fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
            self.0.push_str(&format!("{}={value:?} ", field.name()));
        }
    }
    impl tracing::Subscriber for Lines {
        fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
            true
        }
        fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }
        fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
        fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
        fn event(&self, event: &tracing::Event<'_>) {
            let mut text = Text(String::new());
            event.record(&mut text);
            self.0.lock().unwrap().push(text.0);
        }
        fn enter(&self, _: &tracing::span::Id) {}
        fn exit(&self, _: &tracing::span::Id) {}
    }

    let lines = Lines::default();
    // For every thread: a subscriber of one thread can miss a line that
    // another test wrote first.
    tracing::subscriber::set_global_default(lines.clone()).unwrap();
    let name = "a".repeat(MAX_TEXT);
    let parsed = parse(&name);
    let candidate = Candidate::named(&name, &parsed);
    for _ in 0..3 {
        // Every search builds the formats again.
        let f = format("Logged once", vec![title(SLOW[2], false)]);
        assert!(!Compiled::new(&f).unwrap().matches(&candidate, None));
    }
    let lines = lines.0.lock().unwrap();
    let own = lines.iter().filter(|l| l.contains("name=Logged once"));
    assert_eq!(own.count(), 1, "{lines:?}");
}

// --- properties -------------------------------------------------------------------

/// Pieces of patterns, also broken ones.
fn pattern() -> impl Strategy<Value = String> {
    let piece = prop::sample::select(vec![
        "a", "b", ".", "é", "K", r"\b", r"\w", r"\d", r"\.", "^", "$", "|", "(", "(?:", ")", "(?=",
        "(?!", "(?<=", "(?<!", "(?<n>", r"\1", r"\2", r"\k<n>", "*", "+", "?", "{2}", "{1,3}", "{",
        "}", "[", "[^", "]", "-", "&&", "(?i)", "(?-i)", "(?s:", r"\", r"\p{L}", r"\B", ".*",
        ".*?", "(?>", r"\K", r"\G", r"\g<0>", r"\x{41}", "{,2}", "(?x)", "#", " ", r"\z", r"\h",
    ]);
    prop::collection::vec(piece, 1..14).prop_map(|p| p.concat())
}

/// Patterns with no look-around that are always whole.
fn whole() -> impl Strategy<Value = String> {
    let leaf = prop::sample::select(vec![
        "a",
        "b",
        "é",
        ".",
        r"\w",
        r"\d",
        r"\b",
        r"\B",
        "^",
        "$",
        "[ab]",
        "[^a-c]",
        r"\.",
        "[[:alpha:]&&[^b]]",
    ])
    .prop_map(String::from);
    leaf.prop_recursive(4, 24, 3, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 1..4).prop_map(|v| v.concat()),
            prop::collection::vec(inner.clone(), 2..4).prop_map(|v| format!("(?:{})", v.join("|"))),
            (
                inner,
                prop::sample::select(vec!["*", "+", "?", "{2}", "{1,2}?", "*?"])
            )
                .prop_map(|(p, q)| format!("({p}){q}")),
        ]
    })
}

/// One to three characters, each `a`, `b`, `c` or a class of them.
fn short() -> impl Strategy<Value = String> {
    let one = prop::sample::select(vec!["a", "b", "c", "[ab]", "."]);
    prop::collection::vec(one, 1..4).prop_map(|v| v.concat())
}

/// Whole patterns with look-around, and with a back-reference to a group in
/// front of them.
fn looking() -> impl Strategy<Value = String> {
    let leaf = prop::sample::select(vec!["a", "b", "é", ".", r"\b", "^", "$", "[^a-c]", ""])
        .prop_map(String::from);
    let pattern = leaf.prop_recursive(5, 30, 3, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 1..4).prop_map(|v| v.concat()),
            prop::collection::vec(inner.clone(), 2..4).prop_map(|v| format!("(?:{})", v.join("|"))),
            (
                inner.clone(),
                prop::sample::select(vec!["*", "+", "?", "{2}", "{1,2}?", "*?"])
            )
                .prop_map(|(p, q)| format!("(?:{p}){q}")),
            (inner, prop::sample::select(vec!["=", "!", "<=", "<!"]))
                .prop_map(|(p, look)| format!("(?{look}{p})")),
        ]
    });
    (pattern, any::<bool>()).prop_map(|(p, back)| match back {
        true => format!(r"(a|b.|é*)(?:{p})\1"),
        false => format!("(?=)(?:{p})"),
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2_000))]

    /// Nothing a person writes, on no name, makes it panic or run on.
    #[test]
    fn any_pattern_is_built_or_refused_and_ends(p in pattern(), text in "[abK1é. -]{0,60}") {
        match Expression::new(&p) {
            Ok(re) => { let _ = re.is_match(&text, &mut release_budget()); }
            Err(why) => prop_assert!(!why.is_empty()),
        }
    }

    #[test]
    fn any_text_at_all_is_built_or_refused(p in any::<String>(), text in any::<String>()) {
        if let Ok(re) = Expression::new(&p) {
            let _ = re.is_match(&text, &mut release_budget());
        }
    }

    /// A look-around that always holds does not change the answer, so both
    /// engines read the rest of a pattern the same way.
    #[test]
    fn both_engines_give_the_same_answer(p in whole(), text in "[abcé1. ]{0,12}") {
        let Ok(plain) = Expression::new(&p) else { return Ok(()) };
        prop_assert!(!plain.is_limited());
        let want = plain.is_match(&text, &mut release_budget()).unwrap();
        for same in [format!("(?:{p})(?=)"), format!("(?=)(?:{p})"), format!("(?!)|{p}")] {
            let Ok(re) = Expression::new(&same) else { continue };
            prop_assert!(re.is_limited());
            if let Ok(got) = re.is_match(&text, &mut release_budget()) {
                prop_assert_eq!(got, want, "{} on {:?}", same, text);
            }
        }
        // `(?=p)` at some place is `p` somewhere; `^(?!.*p)` is `p` nowhere.
        if let Ok(re) = Expression::new(&format!("(?={p})")) {
            if let Ok(got) = re.is_match(&text, &mut release_budget()) {
                prop_assert_eq!(got, want);
            }
        }
    }

    /// Look-around in any place, also nested and repeated, as another engine
    /// reads it (one that tries every way, with no memory of what failed).
    #[test]
    fn the_matcher_agrees_with_another_engine(p in looking(), text in "[abcé1. ]{0,10}") {
        let Ok(re) = Expression::new(&p) else { return Ok(()) };
        let Ok(other) = fancy_regex::RegexBuilder::new(&p).case_insensitive(true).build() else {
            return Ok(());
        };
        if let (Ok(got), Ok(want)) = (re.is_match(&text, &mut release_budget()), other.is_match(&text)) {
            prop_assert_eq!(got, want, "{} on {:?}", p, text);
        }
    }

    /// One look-ahead tried from several places, with a repeat that can go
    /// round without a character. There a place can look like a dead end only
    /// because the matcher is still busy with it.
    #[test]
    fn a_look_around_gives_the_same_answer_from_every_place(
        p in short(), q in short(), r in short(), gate in short(), end in short(), rest in short(),
        text in "[abc]{0,7}",
    ) {
        let p = format!("^.*(?={gate})(?=(?:(?:{p}|)(?:{q}|)(?:{r}|))*{end}){rest}");
        let other = fancy_regex::RegexBuilder::new(&p).case_insensitive(true).build().unwrap();
        prop_assert_eq!(found(&p, &text), other.is_match(&text).unwrap(), "{} on {:?}", p, text);
    }

    /// `(?<=p)q` and `p(?=q)` are `pq`, and each `q` is after a `p` or it is
    /// not. `regex` gives the right answers.
    #[test]
    fn look_around_agrees_with_the_linear_engine(p in whole(), q in whole(), text in "[abcé1. ]{0,12}") {
        let ask = |pattern: String| Expression::new(&pattern).map(|re| {
            re.is_match(&text, &mut release_budget())
        });
        // Two patterns together can be too large.
        let (Ok(Ok(both)), Ok(Ok(one))) = (ask(format!("(?:{p})(?:{q})")), ask(q.clone())) else {
            return Ok(());
        };
        if let Ok(Ok(got)) = ask(format!("(?:{p})(?={q})")) {
            prop_assert_eq!(got, both, "ahead");
        }
        let behind = ask(format!("(?<={p})(?:{q})"));
        if let Ok(Ok(got)) = behind {
            prop_assert_eq!(got, both, "behind");
            if let Ok(Ok(not)) = ask(format!("(?<!{p})(?:{q})")) {
                prop_assert_eq!(got || not, one, "behind or not");
            }
        }
        if let (Ok(Ok(yes)), Ok(Ok(not))) = (ask(format!("(?:{q})(?={p})")), ask(format!("(?:{q})(?!{p})"))) {
            prop_assert_eq!(yes || not, one, "ahead or not");
        }
    }
}
