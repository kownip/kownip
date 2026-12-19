//! A matcher for the patterns the `regex` crate has no engine for: those with
//! look-around or a back-reference. It only answers whether a pattern matches.
//!
//! It counts everything it does, so a [`Budget`] is a real limit. A program is
//! a list of instructions, and a look-around is a part of that list. The
//! matcher tries one way after another, but never the same instruction at the
//! same place of the text twice: what failed there once fails again, and what
//! matched there matches again, also when a look-around starts from another
//! place. So without a back-reference the work is at most instructions x
//! length of the text, however deep the look-around and the repeats are nested.
//!
//! With a back-reference the answer also depends on what the groups hold, so
//! the same place can count many times. Only the budget ends that.

use std::collections::{HashMap, HashSet};

use regex_syntax::hir::{Class, Hir, HirKind, Look};
use regex_syntax::is_word_character;

/// The most instructions of one program. The public guides need up to 1,100.
const MAX_PROGRAM: usize = 8_000;

/// The names of the groups that stand for something else in the pattern a
/// [`Program`] is built from (`super::expression` writes them). Each is
/// followed by a number, and can have more after a `_`.
pub(crate) const AHEAD: char = 'a';
pub(crate) const NOT_AHEAD: char = 'n';
pub(crate) const BEHIND: char = 'b';
pub(crate) const NOT_BEHIND: char = 'c';
/// A group that a back-reference names. The number is its slot.
pub(crate) const KEPT: char = 'g';
/// A back-reference. The group holds [`REFERENCE_LETTER`].
pub(crate) const REFERENCE: char = 'r';
/// With case switched off this letter is a class of characters, else a plain
/// letter. That tells how a back-reference compares.
pub(crate) const REFERENCE_LETTER: char = 'x';

/// The steps that the patterns may still take for one release.
#[derive(Debug)]
pub(crate) struct Budget {
    steps: u64,
}

impl Budget {
    pub(crate) fn new(steps: u64) -> Budget {
        Budget { steps }
    }

    /// The steps that are left.
    pub(crate) fn left(&self) -> u64 {
        self.steps
    }

    fn spend(&mut self, steps: usize) -> Result<(), Spent> {
        match self.steps.checked_sub(steps as u64) {
            Some(left) => {
                self.steps = left;
                Ok(())
            }
            None => {
                self.steps = 0;
                Err(Spent)
            }
        }
    }
}

/// The budget is used up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Spent;

/// A set of characters.
#[derive(Debug, Clone)]
struct Chars {
    ascii: u128,
    /// The ranges above ASCII, in order.
    ranges: Box<[(char, char)]>,
}

impl Chars {
    fn new(ranges: &[(char, char)]) -> Chars {
        let mut ascii = 0u128;
        let mut above = Vec::new();
        for &(from, to) in ranges {
            for c in from..=to.min('\x7f') {
                ascii |= 1 << u32::from(c);
            }
            if to > '\x7f' {
                above.push((from.max('\u{80}'), to));
            }
        }
        Chars {
            ascii,
            ranges: above.into(),
        }
    }

    fn has(&self, c: char) -> bool {
        if c.is_ascii() {
            return self.ascii >> u32::from(c) & 1 == 1;
        }
        self.ranges
            .binary_search_by(|&(from, to)| {
                if to < c {
                    std::cmp::Ordering::Less
                } else if from > c {
                    std::cmp::Ordering::Greater
                } else {
                    std::cmp::Ordering::Equal
                }
            })
            .is_ok()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Edge {
    Start,
    End,
    LineStart,
    LineEnd,
    Word,
    NotWord,
    WordStart,
    WordEnd,
}

impl Edge {
    fn of(look: Look) -> Option<Edge> {
        Some(match look {
            Look::Start => Edge::Start,
            Look::End => Edge::End,
            Look::StartLF => Edge::LineStart,
            Look::EndLF => Edge::LineEnd,
            Look::WordUnicode => Edge::Word,
            Look::WordUnicodeNegate => Edge::NotWord,
            Look::WordStartUnicode => Edge::WordStart,
            Look::WordEndUnicode => Edge::WordEnd,
            // They need a flag that `super::expression` does not let in.
            _ => return None,
        })
    }

    fn holds(self, text: &[char], at: usize) -> bool {
        let before = at.checked_sub(1).map(|i| text[i]);
        let after = text.get(at).copied();
        let word = |c: Option<char>| c.is_some_and(is_word_character);
        match self {
            Edge::Start => before.is_none(),
            Edge::End => after.is_none(),
            Edge::LineStart => before.is_none_or(|c| c == '\n'),
            Edge::LineEnd => after.is_none_or(|c| c == '\n'),
            Edge::Word => word(before) != word(after),
            Edge::NotWord => word(before) == word(after),
            Edge::WordStart => !word(before) && word(after),
            Edge::WordEnd => word(before) && !word(after),
        }
    }
}

/// One instruction. Each goes on with the one after it, if it says nothing else.
#[derive(Debug, Clone, Copy)]
enum Step {
    /// The next character (the one before, inside a look-behind) is in the set.
    Char {
        set: u32,
        back: bool,
    },
    Edge(Edge),
    /// Try `first`, then `second`.
    Split {
        first: u32,
        second: u32,
    },
    Jump(u32),
    /// The part that starts two instructions on matches here (or does not).
    Around {
        negative: bool,
    },
    /// The group of this number starts here.
    Open(u32),
    /// The group ends here and holds the text since its start.
    Close(u32),
    /// The text that the group of this number holds.
    Reference {
        group: u32,
        any_case: bool,
    },
    /// The program, or the part of a look-around, has matched.
    Found,
}

/// A pattern ready to match.
#[derive(Debug, Clone)]
pub(crate) struct Program {
    steps: Box<[Step]>,
    sets: Box<[Chars]>,
    /// How many groups are kept for back-references.
    groups: usize,
    /// It has a repeat that can come back to where it was without a character.
    empty_loops: bool,
}

const TOO_LARGE: &str = "it is too large";

impl Program {
    /// Builds the program of `hir`, a pattern with the group names above.
    /// `groups` is how many groups are kept.
    pub(crate) fn new(hir: &Hir, groups: usize) -> Result<Program, String> {
        let mut build = Build::default();
        build.add(hir, false)?;
        build.push(Step::Found)?;
        Ok(Program {
            empty_loops: build.empty_loops,
            steps: build.steps.into(),
            sets: build.sets.into(),
            groups,
        })
    }

    /// The memory of the program, in bytes.
    pub(crate) fn size(&self) -> usize {
        size_of_val(&*self.steps)
            + self
                .sets
                .iter()
                .map(|s| size_of::<Chars>() + size_of_val(&*s.ranges))
                .sum::<usize>()
    }

    /// Whether the pattern is somewhere in `text`.
    pub(crate) fn is_match(&self, text: &str, budget: &mut Budget) -> Result<bool, Spent> {
        let text: Vec<char> = text.chars().collect();
        if self.groups > 0 {
            let mut run = Keeping {
                program: self,
                text: &text,
                budget,
            };
            let empty = vec![NOWHERE; self.groups * SLOTS];
            for at in 0..=text.len() {
                if run.part(0, at, &empty)?.is_some() {
                    return Ok(true);
                }
            }
            return Ok(false);
        }
        let places = self.steps.len() * (text.len() + 1);
        let words = places.div_ceil(64);
        budget.spend(words / 8 + 1)?;
        let mut run = Run {
            program: self,
            text: &text,
            budget,
            seen: vec![0; words],
            won: vec![0; words],
            open: vec![0; if self.empty_loops { words } else { 0 }],
            branches: Vec::new(),
            path: Vec::new(),
            failed: Vec::new(),
        };
        for at in 0..=text.len() {
            if run.part(0, at)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Whether the character beside `at` is in `set`: the place after it.
    fn read(&self, text: &[char], at: usize, set: u32, back: bool) -> Option<usize> {
        let (next, at) = if back {
            let before = at.checked_sub(1)?;
            (before, before)
        } else {
            (at + 1, at)
        };
        let c = *text.get(at)?;
        self.sets[set as usize].has(c).then_some(next)
    }
}

#[derive(Default)]
struct Build {
    steps: Vec<Step>,
    sets: Vec<Chars>,
    known: HashMap<Vec<(char, char)>, u32>,
    empty_loops: bool,
}

impl Build {
    fn push(&mut self, step: Step) -> Result<usize, String> {
        if self.steps.len() >= MAX_PROGRAM {
            return Err(TOO_LARGE.to_string());
        }
        self.steps.push(step);
        Ok(self.steps.len() - 1)
    }

    /// The place of the next instruction.
    fn next(&self) -> u32 {
        self.steps.len() as u32
    }

    fn char(&mut self, ranges: Vec<(char, char)>, back: bool) -> Result<(), String> {
        let sets = &mut self.sets;
        let set = *self.known.entry(ranges).or_insert_with_key(|ranges| {
            sets.push(Chars::new(ranges));
            sets.len() as u32 - 1
        });
        self.push(Step::Char { set, back }).map(|_| ())
    }

    fn split(&mut self) -> Result<usize, String> {
        self.push(Step::Split {
            first: 0,
            second: 0,
        })
    }

    /// Sets where the split at `i` goes: the repeated part first, if `greedy`.
    fn aim(&mut self, i: usize, part: u32, after: u32, greedy: bool) {
        if let Step::Split { first, second } = &mut self.steps[i] {
            (*first, *second) = if greedy { (part, after) } else { (after, part) };
        }
    }

    /// Adds `hir`. `back`: it is read from right to left.
    fn add(&mut self, hir: &Hir, back: bool) -> Result<(), String> {
        match hir.kind() {
            HirKind::Empty => Ok(()),
            HirKind::Literal(text) => {
                let text = std::str::from_utf8(&text.0).map_err(|_| "it is not text")?;
                let mut chars: Vec<char> = text.chars().collect();
                if back {
                    chars.reverse();
                }
                chars
                    .into_iter()
                    .try_for_each(|c| self.char(vec![(c, c)], back))
            }
            HirKind::Class(Class::Unicode(class)) => {
                let ranges = class.iter().map(|r| (r.start(), r.end())).collect();
                self.char(ranges, back)
            }
            HirKind::Class(Class::Bytes(_)) => Err("it is not text".to_string()),
            HirKind::Look(look) => {
                let edge = Edge::of(*look).ok_or("it has an edge that is not known")?;
                self.push(Step::Edge(edge)).map(|_| ())
            }
            HirKind::Concat(parts) if back => {
                parts.iter().rev().try_for_each(|p| self.add(p, back))
            }
            HirKind::Concat(parts) => parts.iter().try_for_each(|p| self.add(p, back)),
            HirKind::Alternation(parts) => {
                let mut ends = Vec::new();
                for (n, part) in parts.iter().enumerate() {
                    if n + 1 == parts.len() {
                        self.add(part, back)?;
                        break;
                    }
                    let split = self.split()?;
                    let from = self.next();
                    self.add(part, back)?;
                    ends.push(self.push(Step::Jump(0))?);
                    let after = self.next();
                    self.aim(split, from, after, true);
                }
                let end = self.next();
                for i in ends {
                    self.steps[i] = Step::Jump(end);
                }
                Ok(())
            }
            HirKind::Repetition(repeat) => {
                let (part, greedy) = (&repeat.sub, repeat.greedy);
                for _ in 0..repeat.min {
                    let from = self.steps.len();
                    self.add(part, back)?;
                    // Nothing is nothing, however many times.
                    if self.steps.len() == from {
                        return Ok(());
                    }
                }
                let Some(max) = repeat.max else {
                    self.empty_loops |= can_be_empty(part);
                    let split = self.split()?;
                    let from = self.next();
                    self.add(part, back)?;
                    self.push(Step::Jump(split as u32))?;
                    let after = self.next();
                    self.aim(split, from, after, greedy);
                    return Ok(());
                };
                let mut splits = Vec::new();
                for _ in repeat.min..max {
                    splits.push(self.split()?);
                    self.add(part, back)?;
                }
                let after = self.next();
                for split in splits {
                    self.aim(split, split as u32 + 1, after, greedy);
                }
                Ok(())
            }
            HirKind::Capture(group) => {
                let name = group.name.as_deref().unwrap_or_default();
                let number = || {
                    name.get(1..)
                        .and_then(|n| n.split('_').next()?.parse::<u32>().ok())
                        .ok_or("it has a group that is not known")
                };
                match name.chars().next() {
                    Some(what @ (AHEAD | NOT_AHEAD | BEHIND | NOT_BEHIND)) => {
                        self.push(Step::Around {
                            negative: matches!(what, NOT_AHEAD | NOT_BEHIND),
                        })?;
                        let jump = self.push(Step::Jump(0))?;
                        self.add(&group.sub, matches!(what, BEHIND | NOT_BEHIND))?;
                        self.push(Step::Found)?;
                        self.steps[jump] = Step::Jump(self.next());
                        Ok(())
                    }
                    Some(REFERENCE) => self
                        .push(Step::Reference {
                            group: number()?,
                            any_case: !matches!(group.sub.kind(), HirKind::Literal(_)),
                        })
                        .map(|_| ()),
                    Some(KEPT) => {
                        let number = number()?;
                        self.push(Step::Open(number))?;
                        self.add(&group.sub, back)?;
                        self.push(Step::Close(number)).map(|_| ())
                    }
                    _ => self.add(&group.sub, back),
                }
            }
        }
    }
}

/// Whether `hir` can match without a character. A look-around needs none, and
/// a back-reference may need none.
fn can_be_empty(hir: &Hir) -> bool {
    match hir.kind() {
        HirKind::Empty | HirKind::Look(_) => true,
        HirKind::Literal(_) | HirKind::Class(_) => false,
        HirKind::Repetition(r) => r.min == 0 || can_be_empty(&r.sub),
        HirKind::Capture(group) => {
            let name = group.name.as_deref().unwrap_or_default();
            !name.starts_with(KEPT) || can_be_empty(&group.sub)
        }
        HirKind::Concat(parts) => parts.iter().all(can_be_empty),
        HirKind::Alternation(parts) => parts.iter().any(can_be_empty),
    }
}

fn has(bits: &[u64], i: usize) -> bool {
    bits[i / 64] >> (i % 64) & 1 == 1
}

fn set(bits: &mut [u64], i: usize) {
    bits[i / 64] |= 1 << (i % 64);
}

fn clear(bits: &mut [u64], i: usize) {
    bits[i / 64] &= !(1 << (i % 64));
}

/// One run of a program with no back-reference. A "place" is one instruction
/// at one position of the text.
struct Run<'a> {
    program: &'a Program,
    text: &'a [char],
    budget: &'a mut Budget,
    /// The places tried.
    seen: Vec<u64>,
    /// The places of a look-around from which its part has matched.
    won: Vec<u64>,
    /// The places of `path`. Only kept for a program with `empty_loops`.
    open: Vec<u64>,
    /// What is still to try: the instruction, the position, and how long the
    /// path was at the split.
    branches: Vec<(u32, u32, u32)>,
    /// The places on the way to where the run is now.
    path: Vec<u32>,
    /// The places that failed. Only kept for a program with `empty_loops`.
    failed: Vec<u32>,
}

impl Run<'_> {
    /// Whether the part of the program that starts at `start` matches from
    /// position `at`.
    fn part(&mut self, start: u32, at: usize) -> Result<bool, Spent> {
        let (branches, path, failed) = (self.branches.len(), self.path.len(), self.failed.len());
        let mut circled = false;
        let matched = self.walk(start, at, branches, &mut circled)?;
        if matched {
            for &i in &self.path[path..] {
                set(&mut self.won, i as usize);
            }
            // A way that came back to a place still being tried counted as
            // failed. That place has matched now, so those ways are open again.
            if circled {
                for &i in &self.failed[failed..] {
                    if !has(&self.won, i as usize) {
                        clear(&mut self.seen, i as usize);
                    }
                }
            }
        }
        self.step_back(path);
        self.branches.truncate(branches);
        self.failed.truncate(failed);
        Ok(matched)
    }

    /// Takes the places from `length` on off the path: they failed.
    fn step_back(&mut self, length: usize) {
        if self.program.empty_loops {
            for &i in &self.path[length..] {
                clear(&mut self.open, i as usize);
                self.failed.push(i);
            }
        }
        self.path.truncate(length);
    }

    /// `circled` is set when a way came back to a place still being tried.
    fn walk(
        &mut self,
        start: u32,
        at: usize,
        floor: usize,
        circled: &mut bool,
    ) -> Result<bool, Spent> {
        let program = self.program;
        let width = self.text.len() + 1;
        let (mut next, mut at) = (start as usize, at);
        loop {
            self.budget.spend(1)?;
            let step = program.steps[next];
            if let Step::Jump(to) = step {
                next = to as usize;
                continue;
            }
            let place = next * width + at;
            let mut goes_on = !has(&self.seen, place);
            if goes_on {
                set(&mut self.seen, place);
                self.path.push(place as u32);
                if program.empty_loops {
                    set(&mut self.open, place);
                }
                next += 1;
                match step {
                    Step::Char { set, back } => match program.read(self.text, at, set, back) {
                        Some(to) => at = to,
                        None => goes_on = false,
                    },
                    Step::Edge(edge) => goes_on = edge.holds(self.text, at),
                    Step::Split { first, second } => {
                        self.branches
                            .push((second, at as u32, self.path.len() as u32));
                        next = first as usize;
                    }
                    Step::Around { negative } => {
                        goes_on = self.part(next as u32 + 1, at)? != negative;
                    }
                    Step::Found => return Ok(true),
                    // A program with these runs in `Keeping`.
                    Step::Jump(_) | Step::Open(_) | Step::Close(_) | Step::Reference { .. } => {
                        goes_on = false;
                    }
                }
            } else if has(&self.won, place) {
                return Ok(true);
            } else if program.empty_loops {
                *circled |= has(&self.open, place);
            }
            if goes_on {
                continue;
            }
            if self.branches.len() == floor {
                return Ok(false);
            }
            let Some((instruction, position, length)) = self.branches.pop() else {
                return Ok(false);
            };
            (next, at) = (instruction as usize, position as usize);
            self.step_back(length as usize);
        }
    }
}

/// The slots of one group: where the text it holds starts and ends, and where
/// it was last opened. A back-reference inside its own group means the text
/// from the time before.
const SLOTS: usize = 3;
/// A slot that holds no place.
const NOWHERE: u32 = u32::MAX;

/// One run of a program with back-references.
struct Keeping<'a> {
    program: &'a Program,
    text: &'a [char],
    budget: &'a mut Budget,
}

impl Keeping<'_> {
    /// What the slots hold when the part that starts at `start` matches from
    /// `at`, with `slots` before it. `None`: it does not match.
    fn part(&mut self, start: u32, at: usize, slots: &[u32]) -> Result<Option<Vec<u32>>, Spent> {
        let program = self.program;
        let mut seen: HashSet<(usize, usize, Vec<u32>)> = HashSet::new();
        let mut branches = vec![(start as usize, at, slots.to_vec())];
        while let Some((mut next, mut at, mut slots)) = branches.pop() {
            loop {
                self.budget.spend(1)?;
                let step = program.steps[next];
                // Only a split can lead to the same place in two ways.
                if let Step::Split { .. } = step {
                    self.budget.spend(slots.len())?;
                    if !seen.insert((next, at, slots.clone())) {
                        break;
                    }
                }
                next += 1;
                match step {
                    Step::Char { set, back } => match program.read(self.text, at, set, back) {
                        Some(to) => at = to,
                        None => break,
                    },
                    Step::Edge(edge) => {
                        if !edge.holds(self.text, at) {
                            break;
                        }
                    }
                    Step::Split { first, second } => {
                        branches.push((second as usize, at, slots.clone()));
                        next = first as usize;
                    }
                    Step::Jump(to) => next = to as usize,
                    Step::Around { negative } => match self.part(next as u32 + 1, at, &slots)? {
                        Some(after) if !negative => slots = after,
                        None if negative => {}
                        _ => break,
                    },
                    Step::Open(group) => slots[group as usize * SLOTS + 2] = at as u32,
                    Step::Close(group) => {
                        let group = group as usize * SLOTS;
                        slots[group] = slots[group + 2];
                        slots[group + 1] = at as u32;
                    }
                    Step::Reference { group, any_case } => {
                        let group = group as usize * SLOTS;
                        // A group that took no part matches nothing.
                        if slots[group] == NOWHERE {
                            break;
                        }
                        let held = &self.text[slots[group] as usize..slots[group + 1] as usize];
                        self.budget.spend(held.len())?;
                        let same = self.text.get(at..at + held.len()).is_some_and(|here| {
                            here.iter()
                                .zip(held)
                                .all(|(a, b)| a == b || (any_case && same_letter(*a, *b)))
                        });
                        if !same {
                            break;
                        }
                        at += held.len();
                    }
                    Step::Found => return Ok(Some(slots)),
                }
            }
        }
        Ok(None)
    }
}

/// Whether two characters differ only in case.
fn same_letter(a: char, b: char) -> bool {
    a.to_lowercase().eq(b.to_lowercase()) || a.to_uppercase().eq(b.to_uppercase())
}
