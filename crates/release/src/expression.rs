//! The regular expressions of custom formats and release terms: one type that
//! hides which engine runs.
//!
//! The engine of the `regex` crate reads a pattern first. It needs time linear in the text.
//! It has no look-around and no back-references, and the patterns people share
//! for Sonarr and Radarr use both. Only a pattern with one of them runs on the
//! matcher of [`super::around`]. These limits hold for it:
//!
//! - The pattern without its look-around and back-references must build with
//!   `regex`, under the same size limit. So adding a look-around never changes
//!   what the rest means.
//! - Every instruction the matcher runs is one step, also inside a look-around
//!   and also when what it found is thrown away. One pattern may take
//!   [`MAX_STEPS`] on one text, and all patterns on one release together the
//!   steps of one [`Budget`]. So the time for one release has an end, however
//!   many formats there are and whatever its name is.
//! - A text of more than [`MAX_TEXT`] bytes is not searched.
//!
//! The limits count steps and not time, so a busy server scores a release the
//! same as an idle one.
//!
//! A pattern that reaches a limit gives up ([`GaveUp`]): the format or term it
//! belongs to does not match that release.
//!
//! The apps use .NET's engine. What it reads in another way is refused with
//! the reason: groups counted in another order, and captures made inside a
//! look-behind (.NET reads one from right to left). Case, `\b`, `\w` and `\d`
//! follow Unicode in both; they differ only for a few rare characters, such as
//! the number forms `Ⅷ`, which are part of a word here and not in .NET.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{LazyLock, Mutex, PoisonError};

use regex_automata::{meta, util::syntax};

use super::around::{
    Budget, Program, Spent, AHEAD, BEHIND, KEPT, NOT_AHEAD, NOT_BEHIND, REFERENCE, REFERENCE_LETTER,
};

/// The longest regular expression, in characters.
pub const MAX_PATTERN: usize = 500;
/// The largest compiled regular expression, in bytes.
const REGEX_BYTES: usize = 256 * 1024;
/// The most memory one pattern uses to remember where it was in a text, in
/// bytes, on each thread that runs it. A built pattern is kept for as long as
/// the formats do not change.
const REGEX_CACHE: usize = 128 * 1024;
/// The most steps of one pattern on one text. The public guides need up to
/// 35,000, on a name of 600 characters; 5,000 on one of 260 is common.
const MAX_STEPS: u64 = 150_000;
/// The most steps of all patterns on one release. All formats of the public
/// guides for both apps together need up to 320,000. It is a few milliseconds.
const RELEASE_STEPS: u64 = 1_500_000;
/// The longest text a pattern with look-around searches, in bytes: a release
/// name of 300 characters in an alphabet with two bytes each.
const MAX_TEXT: usize = 600;

/// Why a pattern gave up on a text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GaveUp {
    /// The text is longer than [`MAX_TEXT`].
    Text,
    /// The pattern reached [`MAX_STEPS`].
    Steps,
    /// The [`Budget`] of the release is used up.
    Budget,
}

impl fmt::Display for GaveUp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            GaveUp::Text => "the name is too long for a pattern with look-around",
            GaveUp::Steps => "the pattern takes too many steps",
            GaveUp::Budget => "the patterns together take too many steps",
        })
    }
}

/// The budget of one release.
pub(crate) fn release_budget() -> Budget {
    Budget::new(RELEASE_STEPS)
}

#[derive(Debug, Clone)]
enum Engine {
    Linear(Box<Linear>),
    Around(Box<Around>),
}

#[derive(Debug, Clone)]
struct Linear {
    /// The pattern as written.
    source: String,
    regex: meta::Regex,
}

#[derive(Debug, Clone)]
struct Around {
    /// The pattern as written.
    source: String,
    program: Program,
}

/// A pattern ready to match. Case does not matter.
#[derive(Debug, Clone)]
pub(crate) struct Expression(Engine);

impl Expression {
    /// Builds `pattern`. The error says why it cannot, with no full stop.
    pub(crate) fn new(pattern: &str) -> Result<Expression, String> {
        if pattern.chars().count() > MAX_PATTERN {
            return Err(format!("more than {MAX_PATTERN} characters"));
        }
        let refused = match linear(pattern) {
            Ok(regex) => {
                return Ok(Expression(Engine::Linear(Box::new(Linear {
                    source: pattern.to_string(),
                    regex,
                }))))
            }
            Err(why) => why,
        };
        match Scan::of(pattern) {
            Scan { special: false, .. } => Err(refused),
            scan => around(pattern, scan),
        }
    }

    /// Whether the pattern has look-around or a back-reference: it takes steps
    /// of the budget and can give up.
    pub(crate) fn is_limited(&self) -> bool {
        matches!(self.0, Engine::Around(_))
    }

    /// The memory the pattern takes, in bytes.
    pub(crate) fn size(&self) -> usize {
        match &self.0 {
            Engine::Linear(re) => re.regex.memory_usage(),
            Engine::Around(re) => re.program.size(),
        }
    }

    /// The pattern as written.
    pub(crate) fn as_str(&self) -> &str {
        match &self.0 {
            Engine::Linear(re) => &re.source,
            Engine::Around(re) => &re.source,
        }
    }

    /// Whether the pattern is somewhere in `text`.
    pub(crate) fn is_match(&self, text: &str, budget: &mut Budget) -> Result<bool, GaveUp> {
        let re = match &self.0 {
            Engine::Linear(re) => return Ok(re.regex.is_match(text)),
            Engine::Around(re) => re,
        };
        if text.len() > MAX_TEXT {
            return Err(GaveUp::Text);
        }
        let left = budget.left();
        let mut own = Budget::new(left.min(MAX_STEPS));
        let found = re.program.is_match(text, &mut own);
        *budget = Budget::new(left - (left.min(MAX_STEPS) - own.left()));
        found.map_err(|Spent| {
            if left < MAX_STEPS {
                GaveUp::Budget
            } else {
                GaveUp::Steps
            }
        })
    }
}

fn linear(pattern: &str) -> Result<meta::Regex, String> {
    meta::Regex::builder()
        .configure(
            meta::Config::new()
                .nfa_size_limit(Some(REGEX_BYTES))
                .hybrid_cache_capacity(REGEX_CACHE),
        )
        .syntax(syntax::Config::new().case_insensitive(true))
        .build(pattern)
        .map_err(|e| match e.syntax_error() {
            Some(e) => short(&e.to_string()),
            None => "it is too large".to_string(),
        })
}

/// The last line of a syntax error names the problem; the rest repeats the
/// pattern.
fn short(message: &str) -> String {
    let line = message.lines().last().unwrap_or("not valid").trim();
    line.trim_start_matches("error: ").to_string()
}

fn around(pattern: &str, scan: Scan) -> Result<Expression, String> {
    if let Some(why) = scan.refused {
        return Err(why.to_string());
    }
    linear(&scan.marked)?;
    let hir = regex_syntax::ParserBuilder::new()
        .case_insensitive(true)
        .build()
        .parse(&scan.marked)
        .map_err(|e| short(&e.to_string()))?;
    Ok(Expression(Engine::Around(Box::new(Around {
        source: pattern.to_string(),
        program: Program::new(&hir, scan.kept)?,
    }))))
}

/// What a walk over a pattern finds: whether it has look-around or a
/// back-reference, the pattern in a form that `regex` can read, and the first
/// thing that does not work together with them.
#[derive(Debug, Default)]
struct Scan {
    special: bool,
    /// The pattern with each look-around and each back-reference as a group
    /// whose name says what it is (the names are in [`super::around`]), and
    /// with no other group kept than those a back-reference names.
    marked: String,
    /// How many groups are kept.
    kept: usize,
    refused: Option<&'static str>,
}

/// A piece of the pattern, until the walk has seen every back-reference.
enum Piece {
    Text(String),
    /// The start of the group with this number, 1 for the first.
    Group(usize),
    /// A back-reference: to a number, or to a name.
    Reference(Result<usize, String>),
}

const COUNTED: &str =
    "a back-reference with a number does not work together with named groups: use \\k<name>";
const UNKNOWN_GROUP: &str = "a back-reference names a group that does not exist";
const TWO_DIGITS: &str = "a back-reference can only be \\1 to \\9 or \\k<name>";
const IN_BEHIND: &str = "a back-reference does not work together with a group inside a look-behind";
const FLAG: &str = "only the flags i, m and s work together with look-around or a back-reference";
const GROUP_NAME: &str = "a group name is not valid or is there twice";
const DOUBLE: &str = "a repeat cannot repeat again";
const WORD_EDGE: &str = "\\b{…} does not work together with look-around or a back-reference";

impl Scan {
    fn of(pattern: &str) -> Scan {
        let c: Vec<char> = pattern.chars().collect();
        let starts =
            |i: usize, with: &str| with.chars().eq(c[i..].iter().copied().take(with.len()));
        let mut scan = Scan::default();
        let refuse = |slot: &mut Option<&'static str>, why| {
            slot.get_or_insert(why);
        };
        let mut pieces: Vec<Piece> = Vec::new();
        let text = |pieces: &mut Vec<Piece>, t: &[char]| match pieces.last_mut() {
            Some(Piece::Text(last)) => last.extend(t),
            _ => pieces.push(Piece::Text(t.iter().collect())),
        };
        // For each open group, whether it is inside a look-behind.
        let mut open: Vec<bool> = Vec::new();
        let (mut groups, mut looks) = (0usize, 0usize);
        let mut names: HashMap<String, usize> = HashMap::new();
        let (mut group_behind, mut reference_behind) = (false, false);
        let mut i = 0;
        while i < c.len() {
            let from = i;
            let behind = open.last().copied().unwrap_or(false);
            match c[i] {
                '\\' => match c.get(i + 1) {
                    Some(d @ '1'..='9') => {
                        scan.special = true;
                        reference_behind |= behind;
                        pieces.push(Piece::Reference(Ok(*d as usize - '0' as usize)));
                        i += 2;
                        if c.get(i).is_some_and(char::is_ascii_digit) {
                            refuse(&mut scan.refused, TWO_DIGITS);
                        }
                        continue;
                    }
                    Some('k') => {
                        scan.special = true;
                        reference_behind |= behind;
                        let name: String = match c.get(i + 2) {
                            Some('<') => c[i + 3..].iter().take_while(|c| **c != '>').collect(),
                            _ => String::new(),
                        };
                        i = (i + 4 + name.chars().count()).min(c.len());
                        if !is_name(&name) {
                            refuse(&mut scan.refused, TWO_DIGITS);
                        }
                        pieces.push(Piece::Reference(Err(name)));
                        continue;
                    }
                    Some('b') if c.get(i + 2) == Some(&'{') => {
                        refuse(&mut scan.refused, WORD_EDGE);
                        i += 2;
                    }
                    // `\p{…}` and `\x{…}`: the braces are not a repeat.
                    Some('p' | 'P' | 'x' | 'u' | 'U') if c.get(i + 2) == Some(&'{') => {
                        i += c[i..].iter().take_while(|c| **c != '}').count() + 1;
                    }
                    _ => i += 2,
                },
                '[' => i = class_end(&c, i),
                '(' => {
                    let look = [
                        ("(?=", AHEAD),
                        ("(?!", NOT_AHEAD),
                        ("(?<=", BEHIND),
                        ("(?<!", NOT_BEHIND),
                    ]
                    .into_iter()
                    .find(|(with, _)| starts(i, with));
                    if let Some((with, what)) = look {
                        scan.special = true;
                        i += with.len();
                        looks += 1;
                        let group: Vec<char> = format!("(?P<{what}{looks}>").chars().collect();
                        text(&mut pieces, &group);
                        open.push(behind || matches!(what, BEHIND | NOT_BEHIND));
                        continue;
                    }
                    open.push(behind);
                    if starts(i, "(?<") || starts(i, "(?P<") {
                        i += if c[i + 2] == 'P' { 4 } else { 3 };
                        let name: String = c[i..].iter().take_while(|c| **c != '>').collect();
                        i += name.chars().count() + 1;
                        groups += 1;
                        group_behind |= behind;
                        pieces.push(Piece::Group(groups));
                        if !is_name(&name) || names.insert(name, groups).is_some() {
                            refuse(&mut scan.refused, GROUP_NAME);
                        }
                        continue;
                    }
                    if !starts(i, "(?") {
                        i += 1;
                        groups += 1;
                        group_behind |= behind;
                        pieces.push(Piece::Group(groups));
                        continue;
                    }
                    i += 2;
                    while let Some(flag) = c.get(i).filter(|c| !matches!(c, ':' | ')')) {
                        if !matches!(flag, 'i' | 'm' | 's' | '-') {
                            refuse(&mut scan.refused, FLAG);
                        }
                        i += 1;
                    }
                    // `(?i)` opens no group.
                    if c.get(i) != Some(&':') {
                        open.pop();
                    }
                    i += 1;
                }
                ')' => {
                    open.pop();
                    i += 1;
                }
                '*' | '+' | '?' | '{' => {
                    if c[i] == '{' {
                        i += c[i..].iter().take_while(|c| **c != '}').count();
                    }
                    i = (i + 1).min(c.len());
                    if c.get(i) == Some(&'?') {
                        i += 1;
                    }
                    if matches!(c.get(i), Some('*' | '+' | '?' | '{')) {
                        refuse(&mut scan.refused, DOUBLE);
                    }
                }
                _ => i += 1,
            }
            i = i.min(c.len());
            text(&mut pieces, &c[from..i]);
        }

        // The groups that a back-reference names, each with its slot.
        let mut slots: HashMap<usize, usize> = HashMap::new();
        let (mut numbers, mut references) = (false, 0usize);
        for piece in &mut pieces {
            let Piece::Reference(to) = piece else {
                continue;
            };
            references += 1;
            numbers |= to.is_ok();
            let group = match to {
                Ok(number) => Some(*number).filter(|n| *n <= groups),
                Err(name) => names.get(name).copied(),
            };
            let Some(group) = group else {
                refuse(&mut scan.refused, UNKNOWN_GROUP);
                continue;
            };
            let next = slots.len();
            *to = Ok(*slots.entry(group).or_insert(next));
        }
        if numbers && !names.is_empty() {
            scan.refused = Some(COUNTED);
        }
        if reference_behind || (references > 0 && group_behind) {
            refuse(&mut scan.refused, IN_BEHIND);
        }
        scan.kept = slots.len();
        for (n, piece) in pieces.into_iter().enumerate() {
            match piece {
                Piece::Text(text) => scan.marked.push_str(&text),
                Piece::Group(group) => match slots.get(&group) {
                    Some(slot) => scan.marked.push_str(&format!("(?P<{KEPT}{slot}>")),
                    None => scan.marked.push_str("(?:"),
                },
                // Each name may be there once: the place in the pattern comes
                // after the number.
                Piece::Reference(slot) => scan.marked.push_str(&format!(
                    "(?P<{REFERENCE}{}_{n}>{REFERENCE_LETTER})",
                    slot.unwrap_or_default()
                )),
            }
        }
        scan
    }
}

/// Whether `name` can name a group, as `regex` sees it.
fn is_name(name: &str) -> bool {
    name.starts_with(|c: char| c == '_' || c.is_alphabetic())
        && name.chars().all(|c| c == '_' || c.is_alphanumeric())
}

/// The place after the character class that starts at `i`.
fn class_end(c: &[char], i: usize) -> usize {
    let mut depth = 0usize;
    let mut i = i;
    while i < c.len() {
        match c[i] {
            '\\' => i += 1,
            '[' => {
                depth += 1;
                if c.get(i + 1) == Some(&'^') {
                    i += 1;
                }
                // A `]` in first place is a plain character.
                if c.get(i + 1) == Some(&']') {
                    i += 1;
                }
            }
            ']' => {
                depth -= 1;
                if depth == 0 {
                    return i + 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
    c.len()
}

/// Writes one line to the log the first time `pattern` of `owner` (a format,
/// or a release profile) gives up. A pattern can be built many times, so the
/// memory is here and not with the pattern.
pub(crate) fn log_give_up(owner: &str, name: &str, pattern: &str, why: GaveUp) {
    /// Enough for every pattern of one server. Then the log stays quiet.
    const MAX_LOGGED: usize = 1_000;
    static LOGGED: LazyLock<Mutex<HashSet<u64>>> = LazyLock::new(Mutex::default);
    let mut hasher = DefaultHasher::new();
    (owner, name, pattern).hash(&mut hasher);
    let mut logged = LOGGED.lock().unwrap_or_else(PoisonError::into_inner);
    if logged.len() < MAX_LOGGED && logged.insert(hasher.finish()) {
        tracing::warn!(
            %owner, %name, %pattern, reason = %why,
            "a pattern gave up on a release: it counts as no match"
        );
    }
}

#[cfg(test)]
#[path = "expression_tests.rs"]
mod tests;
