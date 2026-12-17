//! Property tests (verify-acquisition-renames): a rename of a custom format
//! never changes which formats a naming pattern picks. The pattern names a
//! format by its name, so [`Config::rename_format`] must rewrite every
//! reference (in any case, in an include or an exclude list) and only those.

use proptest::prelude::*;

use super::{Config, FileInfo, MovieInfo};

/// Ten format names. No name is a part of another, so a rendered name can be
/// found in a file name by text.
fn old_name(i: usize) -> String {
    format!("Fa{i:02}")
}

/// A new name: also no part of any old name, and with the characters a
/// pattern can hold (`+`, `-` inside, a space).
fn new_name() -> impl Strategy<Value = String> {
    (
        0..100u32,
        prop::sample::select(vec!["", " Plus", "+", "-Max", " HDR10+"]),
    )
        .prop_map(|(n, tail)| format!("Gz{n:02}{tail}"))
}

/// A name as a pattern writes it: in any case.
fn written(name: &str, upper: &[bool]) -> String {
    name.chars()
        .zip(upper.iter().cycle())
        .map(|(c, up)| {
            if *up {
                c.to_ascii_uppercase()
            } else {
                c.to_ascii_lowercase()
            }
        })
        .collect()
}

#[derive(Debug, Clone)]
enum Token {
    One(usize),
    Many {
        exclude: bool,
        names: Vec<usize>,
        optional: bool,
    },
    All,
}

fn token() -> impl Strategy<Value = Token> {
    prop_oneof![
        (0..10usize).prop_map(Token::One),
        (
            any::<bool>(),
            prop::collection::vec(0..10usize, 1..4),
            any::<bool>()
        )
            .prop_map(|(exclude, names, optional)| Token::Many {
                exclude,
                names,
                optional
            }),
        Just(Token::All),
    ]
}

fn render(tokens: &[Token], upper: &[bool]) -> String {
    let mut out = String::from("{Movie Title}");
    for t in tokens {
        out.push(' ');
        match t {
            Token::One(i) => out.push_str(&format!(
                "{{Custom Format:{}}}",
                written(&old_name(*i), upper)
            )),
            Token::Many {
                exclude,
                names,
                optional,
            } => {
                let list: Vec<String> = names
                    .iter()
                    .map(|i| written(&old_name(*i), upper))
                    .collect();
                let sign = if *exclude { "-" } else { "" };
                let body = format!("Custom Formats:{sign}{}", list.join(","));
                out.push_str(&if *optional {
                    format!("{{[{body}]}}")
                } else {
                    format!("{{{body}}}")
                });
            }
            Token::All => out.push_str("{Custom Formats}"),
        }
    }
    out
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    /// R1: the file name after a rename is the file name before it, with the
    /// old name replaced by the new one. Nothing else moves.
    #[test]
    fn prop_a_format_rename_keeps_what_the_patterns_pick(
        movie in prop::collection::vec(token(), 0..6),
        episode in prop::collection::vec(token(), 0..6),
        upper in prop::collection::vec(any::<bool>(), 1..6),
        matched in prop::collection::btree_set(0..10usize, 0..6),
        renamed in 0..10usize,
        new in new_name(),
    ) {
        let before = Config {
            movie_file: render(&movie, &upper),
            standard_episode: render(&episode, &upper).replace("{Movie Title}", "{Series Title}"),
            ..Config::default()
        };
        let old = old_name(renamed);
        let mut after = before.clone();
        let changed = after.rename_format(&old, &new);
        prop_assert_eq!(changed, before.names_format(&old));

        let m = MovieInfo { title: "Film".into(), ..MovieInfo::default() };
        let file = |names: Vec<String>| FileInfo { custom_formats: names, ..FileInfo::default() };
        let names_before: Vec<String> = matched.iter().map(|i| old_name(*i)).collect();
        let names_after: Vec<String> = names_before
            .iter()
            .map(|n| if *n == old { new.clone() } else { n.clone() })
            .collect();
        let got = after.movie_file_name(&m, &file(names_after));
        let want = before.movie_file_name(&m, &file(names_before)).replace(&old, &new);
        prop_assert_eq!(got, want, "pattern {:?} renamed {} to {}", before.movie_file, old, new);
    }

    /// R2: after a rename, the refs are the refs before it with the old name
    /// (in any case) replaced by the new one, in the same fields and order.
    #[test]
    fn prop_a_format_rename_rewrites_only_its_refs(
        movie in prop::collection::vec(token(), 0..6),
        episode in prop::collection::vec(token(), 0..6),
        upper in prop::collection::vec(any::<bool>(), 1..6),
        renamed in 0..10usize,
        new in new_name(),
    ) {
        let before = Config {
            movie_file: render(&movie, &upper),
            standard_episode: render(&episode, &upper).replace("{Movie Title}", "{Series Title}"),
            ..Config::default()
        };
        let old = old_name(renamed);
        let mut after = before.clone();
        after.rename_format(&old, &new);
        let want: Vec<(&str, String)> = before
            .format_refs()
            .into_iter()
            .map(|r| (r.field, if r.name.eq_ignore_ascii_case(&old) { new.clone() } else { r.name }))
            .collect();
        let got: Vec<(&str, String)> = after.format_refs().into_iter().map(|r| (r.field, r.name)).collect();
        prop_assert_eq!(got, want);
        prop_assert!(!after.names_format(&old));
    }
}
