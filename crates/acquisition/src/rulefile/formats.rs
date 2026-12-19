//! Custom formats: kownip's own JSON, and the JSON of Sonarr and Radarr (an
//! export of the app, an answer of its API, or a file of a guide) as a
//! kownip format. `docs/importer.md` 5.4 to 5.6.
//!
//! The rule for everything that cannot be translated: the format may match
//! less often than in the app, never more often. A condition that is left out
//! and would make it match more takes the whole format with it.

use std::collections::HashMap;

use serde_json::{Map, Value};

use moss_release::{
    Compiled, Condition, CustomFormat, FormatError, Kind, MAX_CONDITIONS, MAX_CONDITION_NAME,
    MAX_PATTERN, ORIGINAL,
};

use super::dotnet;
use super::starr::{self, App, Cell, Signs, Trait};
use super::{integer, number, text_of, Note, NoteCode};

const SOURCE: &str = "SourceSpecification";
const MODIFIER: &str = "QualityModifierSpecification";

/// A format as a file says it, before it is compared with the formats here.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Draft {
    /// Its name in the file.
    pub name: String,
    /// The format. `None` when it is left out; the notes say why.
    pub format: Option<CustomFormat>,
    /// The format does not match the same releases as in the app: a person
    /// must choose to take it as it is, or leave it out.
    pub choice: bool,
    /// With `choice`: the conditions at issue, as the app has them.
    pub source: Vec<String>,
    /// What was changed or left out.
    pub notes: Vec<Note>,
}

impl Draft {
    fn left_out(name: String, notes: Vec<Note>) -> Draft {
        Draft {
            name,
            format: None,
            choice: false,
            source: Vec::new(),
            notes,
        }
    }
}

/// Which patterns kownip can build, each built once for a file.
#[derive(Debug, Default)]
pub(super) struct Patterns {
    known: HashMap<String, Option<String>>,
    trusted: bool,
}

impl Patterns {
    /// Takes every pattern without building it: for a text that is part of
    /// kownip, which a test checks.
    pub(super) fn trusted() -> Patterns {
        Patterns {
            known: HashMap::new(),
            trusted: true,
        }
    }

    /// Why `pattern` cannot be used. `None` when it can.
    fn problem(&mut self, pattern: &str) -> Option<String> {
        if self.trusted {
            return None;
        }
        if let Some(known) = self.known.get(pattern) {
            return known.clone();
        }
        let kind = Kind::Title {
            pattern: pattern.to_string(),
        };
        let found = problem_of(&kind).map(|e| pattern_text(&e));
        self.known.insert(pattern.to_string(), found.clone());
        found
    }

    /// Why kownip cannot take the condition. `None` when it can.
    fn check(&mut self, kind: &Kind) -> Option<(NoteCode, String)> {
        match kind {
            Kind::Title { pattern } | Kind::Group { pattern } | Kind::Edition { pattern } => {
                self.problem(pattern).map(|why| (NoteCode::Pattern, why))
            }
            other => problem_of(other).map(|e| (NoteCode::BadValue, value_text(&e).to_string())),
        }
    }
}

fn problem_of(kind: &Kind) -> Option<FormatError> {
    Compiled::new(&CustomFormat {
        name: "condition".into(),
        conditions: vec![Condition {
            name: String::new(),
            kind: kind.clone(),
            negate: false,
            required: false,
        }],
        include_in_name: false,
    })
    .err()
}

fn pattern_text(error: &FormatError) -> String {
    match error {
        FormatError::EmptyValue(_) => "Its pattern is empty.".into(),
        FormatError::BadPattern(_, why) if why.starts_with("more than") => {
            format!("Its pattern is longer than {MAX_PATTERN} characters.")
        }
        FormatError::BadPattern(_, why) if why == "it is too large" => {
            "Its pattern is too large.".into()
        }
        FormatError::BadPattern(_, why) => format!("kownip cannot read its pattern: {why}."),
        _ => "kownip cannot read its pattern.".into(),
    }
}

fn value_text(error: &FormatError) -> &'static str {
    match error {
        FormatError::EmptyValue(_) => "It has no value.",
        FormatError::NoBounds(_) => "It has no first and no last value.",
        FormatError::BadRange(_) => {
            "Its numbers must be 0 or more, with the first not above the last."
        }
        _ => "kownip does not know its value.",
    }
}

// --- kownip's own ------------------------------------------------------------

/// A format of a kownip file.
pub(super) fn own(value: &Value, patterns: &mut Patterns) -> Draft {
    let name = text_of(value.get("name")).unwrap_or_default();
    let mut value = value.clone();
    if let Some(map) = value.as_object_mut() {
        // An answer of kownip's API has these too.
        for key in ["id", "origin", "created_at", "updated_at"] {
            map.remove(key);
        }
    }
    let format = match serde_json::from_value::<CustomFormat>(value) {
        Ok(format) => format,
        Err(e) => {
            let text = format!("The format is left out. kownip cannot read it: {e}.");
            return Draft::left_out(name, vec![Note::new(NoteCode::FormatLeftOut, text)]);
        }
    };
    let mut notes: Vec<Note> = Vec::new();
    for c in &format.conditions {
        if let Some((code, text)) = patterns.check(&c.kind) {
            notes.push(Note::of_condition(code, text, &c.name));
        } else if c.name.chars().count() > MAX_CONDITION_NAME {
            let text = format!("Its name is longer than {MAX_CONDITION_NAME} characters.");
            notes.push(Note::of_condition(NoteCode::BadValue, text, &c.name));
        }
    }
    notes.extend(count_note(&format));
    if !notes.is_empty() {
        notes.push(Note::new(
            NoteCode::FormatLeftOut,
            "The format is left out.",
        ));
        return Draft::left_out(name, notes);
    }
    Draft {
        name: format.name.trim().to_string(),
        format: Some(CustomFormat {
            name: format.name.trim().to_string(),
            ..format
        }),
        choice: false,
        source: Vec::new(),
        notes,
    }
}

/// What is wrong with the format as a whole: no name, no conditions, or too
/// many.
fn count_note(format: &CustomFormat) -> Option<Note> {
    let text = if format.name.trim().is_empty() {
        "The format has no name.".to_string()
    } else if format.conditions.is_empty() {
        "The format has no conditions.".to_string()
    } else if format.conditions.len() > MAX_CONDITIONS {
        format!(
            "The format has {} conditions. kownip takes {MAX_CONDITIONS} at most.",
            format.conditions.len()
        )
    } else {
        return None;
    };
    Some(Note::new(NoteCode::BadValue, text))
}

// --- Sonarr and Radarr ---------------------------------------------------------

/// One specification of an app's format.
#[derive(Debug)]
struct Spec {
    name: String,
    implementation: String,
    negate: bool,
    required: bool,
    /// Its values by name. Guides and the apps' export write an object, the
    /// API a list of `{name, value}`.
    fields: Map<String, Value>,
    /// The specification has a switch that is not true or false.
    broken: bool,
    info_link: String,
}

impl Spec {
    fn read(value: &Value) -> Spec {
        let mut broken = false;
        let mut switch = |key: &str| match value.get(key) {
            None | Some(Value::Null) => false,
            Some(Value::Bool(b)) => *b,
            Some(_) => {
                broken = true;
                false
            }
        };
        let (negate, required) = (switch("negate"), switch("required"));
        let fields = match value.get("fields") {
            Some(Value::Object(map)) => map.clone(),
            Some(Value::Array(list)) => list
                .iter()
                .filter_map(|f| {
                    let name = f.get("name")?.as_str()?.to_string();
                    Some((name, f.get("value").cloned().unwrap_or(Value::Null)))
                })
                .collect(),
            _ => Map::new(),
        };
        Spec {
            name: text_of(value.get("name"))
                .unwrap_or_default()
                .chars()
                .take(MAX_CONDITION_NAME)
                .collect(),
            implementation: text_of(value.get("implementation")).unwrap_or_default(),
            negate,
            required,
            fields,
            broken,
            info_link: text_of(value.get("infoLink")).unwrap_or_default(),
        }
    }

    fn field(&self, name: &str) -> Option<&Value> {
        self.fields
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v)
            .filter(|v| !v.is_null())
    }

    fn value(&self) -> Option<i64> {
        self.field("value").and_then(integer)
    }

    /// A switch of the fields. `None` when it is not true or false.
    fn switch(&self, name: &str) -> Option<bool> {
        match self.field(name) {
            None => Some(false),
            Some(v) => v.as_bool(),
        }
    }

    /// Whether the test is on the quality of a release.
    fn on_quality(&self) -> bool {
        self.implementation == SOURCE || self.implementation == MODIFIER
    }

    /// The test as the app shows it, for a person who must choose.
    fn describe(&self, app: App) -> String {
        let value = self.value().unwrap_or(-1);
        let (what, value) = if self.implementation == SOURCE {
            ("Source", starr::source_name(app, value))
        } else {
            ("Quality modifier", starr::modifier_name(value))
        };
        format!(
            "{what} {} {value}{}",
            if self.negate { "is not" } else { "is" },
            if self.required { " (required)" } else { "" }
        )
    }
}

fn specs(raw: &Value) -> Vec<Spec> {
    raw.get("specifications")
        .and_then(Value::as_array)
        .map(|list| list.iter().map(Spec::read).collect())
        .unwrap_or_default()
}

/// Notes what in the format only one of the apps can have written.
pub(super) fn signs(raw: &Value, signs: &mut Signs) {
    for spec in specs(raw) {
        // The API writes a link to the app's own help page. It is only read.
        if spec.info_link.contains("/sonarr/") {
            signs.add(App::Sonarr);
        } else if spec.info_link.contains("/radarr/") {
            signs.add(App::Radarr);
        }
        let has = |known: &dyn Fn(App, i64) -> bool| {
            spec.value()
                .map(|v| (known(App::Sonarr, v), known(App::Radarr, v)))
                .unwrap_or_default()
        };
        let (sonarr, radarr) = match spec.implementation.as_str() {
            "ReleaseTypeSpecification" => (true, false),
            "EditionSpecification" | "YearSpecification" | MODIFIER => (false, true),
            SOURCE => has(&|app, v| !starr::source(app, v).is_empty()),
            "LanguageSpecification" => {
                has(&|app, v| starr::language(app, v) != starr::Language::Bad)
            }
            "IndexerFlagSpecification" => has(&|app, v| starr::flag(app, v) != starr::Flag::Bad),
            _ => (false, false),
        };
        signs.only(sonarr, radarr);
    }
}

/// How many specifications the format has.
pub(super) fn size(raw: &Value) -> usize {
    ["specifications", "conditions"]
        .iter()
        .filter_map(|k| raw.get(k).and_then(Value::as_array))
        .map(Vec::len)
        .sum()
}

/// What one specification tests in kownip: one kind, or several that are
/// alternatives. The error says why it has no kownip form.
fn kinds(spec: &Spec, app: App, patterns: &mut Patterns) -> Result<Vec<Kind>, (NoteCode, String)> {
    let bad = |text: &str| Err((NoteCode::BadValue, text.to_string()));
    if spec.broken {
        return bad("Its Negate or Required is not true or false.");
    }
    let value = || {
        spec.value()
            .ok_or_else(|| (NoteCode::BadValue, "It has no usable value.".to_string()))
    };
    let pattern = || {
        let text = text_of(spec.field("value")).ok_or_else(|| {
            (
                NoteCode::BadValue,
                "It has no pattern in its value.".to_string(),
            )
        })?;
        dotnet::pattern(&text).map_err(|why| (NoteCode::Pattern, why))
    };
    let kinds = match spec.implementation.as_str() {
        "ReleaseTitleSpecification" => vec![Kind::Title {
            pattern: pattern()?,
        }],
        "ReleaseGroupSpecification" => vec![Kind::Group {
            pattern: pattern()?,
        }],
        "EditionSpecification" => vec![Kind::Edition {
            pattern: pattern()?,
        }],
        "ResolutionSpecification" => match value()? {
            0 => return bad("kownip has no condition for a release with no resolution."),
            v => match u16::try_from(v) {
                Ok(value) => vec![Kind::Resolution { value }],
                Err(_) => return bad("kownip does not know its resolution."),
            },
        },
        "SizeSpecification" => vec![Kind::Size {
            min_gb: spec.field("min").and_then(number),
            max_gb: spec.field("max").and_then(number),
        }],
        "YearSpecification" => {
            let year = |name: &str| {
                spec.field(name)
                    .and_then(integer)
                    .and_then(|v| u16::try_from(v).ok())
            };
            vec![Kind::Year {
                min: year("min"),
                max: year("max"),
            }]
        }
        SOURCE => match starr::source(app, value()?) {
            traits if traits.is_empty() => return bad("kownip does not know its source."),
            traits => traits.into_iter().map(kind_of).collect(),
        },
        MODIFIER => match starr::modifier(value()?) {
            None => return bad("kownip does not know its quality modifier."),
            Some(t) => vec![kind_of(t)],
        },
        "LanguageSpecification" => language(spec, app, value()?)?,
        "IndexerFlagSpecification" => match starr::flag(app, value()?) {
            starr::Flag::Known(value) => vec![Kind::IndexerFlag {
                value: value.into(),
            }],
            starr::Flag::Missing(name) => {
                let text = format!("kownip does not know the indexer flag {name}.");
                return Err((NoteCode::Flag, text));
            }
            starr::Flag::Bad => return bad("kownip does not know its indexer flag."),
        },
        "ReleaseTypeSpecification" => match value()? {
            4 => {
                let text = "kownip has no release type for a pack of several seasons.";
                return Err((NoteCode::ReleaseType, text.into()));
            }
            v => match starr::release_type(v) {
                Some(value) => vec![Kind::ReleaseType { value }],
                None => return bad("kownip does not know its release type."),
            },
        },
        "" => return bad("It does not say what kind of condition it is."),
        other => {
            let shown: String = other.chars().take(60).collect();
            let text = format!("kownip has no condition of the kind {shown}.");
            return Err((NoteCode::UnknownKind, text));
        }
    };
    for kind in &kinds {
        if let Some(problem) = patterns.check(kind) {
            return Err(problem);
        }
    }
    Ok(kinds)
}

fn language(spec: &Spec, app: App, value: i64) -> Result<Vec<Kind>, (NoteCode, String)> {
    let out = |text: String| Err((NoteCode::Language, text));
    match spec.switch("exceptLanguage") {
        Some(false) => {}
        Some(true) => {
            return out("kownip has no form for “Except language”.".into());
        }
        None => return out("Its “Except language” is not true or false.".into()),
    }
    match starr::language(app, value) {
        starr::Language::Known(name) => Ok(vec![Kind::Language { value: name.into() }]),
        starr::Language::Unread(name) => out(format!(
            "kownip does not read the language {name} from release names."
        )),
        starr::Language::Any => out("“Any” is not a language kownip can test for.".into()),
        starr::Language::Original => Ok(vec![Kind::Language {
            value: ORIGINAL.into(),
        }]),
        starr::Language::Bad => out("kownip does not know its language.".into()),
    }
}

fn kind_of(t: Trait) -> Kind {
    match t {
        Trait::Source(s) => Kind::Source {
            value: s.key().into(),
        },
        Trait::Modifier(m) => Kind::Modifier {
            value: m.key().into(),
        },
    }
}

/// A specification that has a kownip form.
struct Kept<'a> {
    spec: &'a Spec,
    kinds: Vec<Kind>,
}

impl Kept<'_> {
    /// The conditions of the specification. Several kinds are alternatives:
    /// "is one of them" is one plain condition each, and "is none of them"
    /// one negated, required condition each (conditions of one type are
    /// joined with "or", so plain negated ones would match everything).
    fn conditions(&self) -> impl Iterator<Item = Condition> + '_ {
        let split = self.kinds.len() > 1;
        self.kinds.iter().map(move |kind| Condition {
            name: self.spec.name.clone(),
            kind: kind.clone(),
            negate: self.spec.negate,
            required: if split {
                self.spec.negate
            } else {
                self.spec.required
            },
        })
    }

    /// Whether the conditions are not the specification one to one: it is
    /// split, or kownip counts it to another type.
    fn moved(&self) -> bool {
        let own = if self.spec.implementation == SOURCE {
            "source"
        } else {
            "modifier"
        };
        self.kinds.len() > 1 || self.kinds.iter().any(|k| k.name() != own)
    }
}

/// The format `raw` of `app`.
pub(super) fn translate(raw: &Value, app: App, patterns: &mut Patterns) -> Draft {
    let name = text_of(raw.get("name"))
        .unwrap_or_default()
        .trim()
        .to_string();
    let specs = specs(raw);
    let mut kept: Vec<Kept> = Vec::new();
    let mut out: Vec<(&Spec, Note)> = Vec::new();
    for spec in &specs {
        match kinds(spec, app, patterns) {
            Ok(kinds) => kept.push(Kept { spec, kinds }),
            Err((code, text)) => out.push((spec, Note::of_condition(code, text, &spec.name))),
        }
    }
    // A plain condition beside another of its type only added a way to match.
    let safe = out.iter().all(|(spec, _)| {
        !spec.negate
            && !spec.required
            && kept
                .iter()
                .any(|k| k.spec.implementation == spec.implementation)
    });
    let mut notes: Vec<Note> = out.into_iter().map(|(_, note)| note).collect();
    if !safe {
        notes.push(Note::new(
            NoteCode::FormatLeftOut,
            "The format is left out. Without the conditions above it would match more releases than in the app.",
        ));
        return Draft::left_out(name, notes);
    }

    let quality = settle(app, &kept);
    let (rewritten, choice, never) = match &quality {
        Settled::Same => (None, false, false),
        Settled::Rewritten(conditions) => (Some(conditions), false, false),
        Settled::Near => {
            notes.push(Note::new(
                NoteCode::Approximate,
                "kownip counts a remux as Blu-ray, Sonarr does not. The format can treat a remux differently.",
            ));
            (None, false, false)
        }
        Settled::Different => (None, true, false),
        Settled::Never => (None, false, true),
    };
    if never {
        notes.push(Note::new(
            NoteCode::FormatLeftOut,
            "The format is left out. Its source conditions exclude each other, so it never matches.",
        ));
        return Draft::left_out(name, notes);
    }
    let mut conditions: Vec<Condition> = Vec::new();
    let mut placed = false;
    for k in &kept {
        match rewritten {
            Some(new) if k.spec.on_quality() => {
                if !placed {
                    conditions.extend(new.iter().cloned());
                    placed = true;
                }
            }
            _ => conditions.extend(k.conditions()),
        }
    }
    if rewritten.is_some() {
        notes.push(Note::new(
            NoteCode::Rewritten,
            "The source conditions are written the way kownip counts sources. They match the same releases.",
        ));
    }
    let format = CustomFormat {
        name: name.clone(),
        conditions,
        include_in_name: raw
            .get("includeCustomFormatWhenRenaming")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    };
    if let Some(note) = count_note(&format) {
        notes.push(note);
        notes.push(Note::new(
            NoteCode::FormatLeftOut,
            "The format is left out.",
        ));
        return Draft::left_out(name, notes);
    }
    let source = if choice {
        notes.push(Note::new(
            NoteCode::Approximate,
            "kownip counts sources and modifiers differently. The translated format does not match the same releases as in the app.",
        ));
        kept.iter()
            .filter(|k| k.spec.on_quality())
            .map(|k| k.spec.describe(app))
            .collect()
    } else {
        Vec::new()
    };
    Draft {
        name,
        format: Some(format),
        choice,
        source,
        notes,
    }
}

// --- do the source and modifier conditions mean the same? ----------------------

#[derive(Debug)]
enum Settled {
    /// The conditions as translated match the same releases.
    Same,
    /// These match the same releases.
    Rewritten(Vec<Condition>),
    /// One to one, and only a remux can make a difference.
    Near,
    /// A condition changed its type and no kownip form has the same meaning.
    Different,
    /// No release can match in the app.
    Never,
}

/// The rule of both apps and of kownip for the conditions of one type: no
/// required one fails, and at least one matches.
fn group_passes(results: impl Iterator<Item = (bool, bool)>) -> bool {
    let mut any = false;
    for (hit, required) in results {
        if required && !hit {
            return false;
        }
        any |= hit;
    }
    any
}

/// Whether the app's conditions on the quality pass for `cell`.
fn app_passes(specs: &[&Spec], cell: &Cell) -> bool {
    [SOURCE, MODIFIER].into_iter().all(|implementation| {
        let mut own = specs
            .iter()
            .filter(|s| s.implementation == implementation)
            .peekable();
        own.peek().is_none()
            || group_passes(own.map(|s| {
                let value = if implementation == SOURCE {
                    cell.app_source
                } else {
                    cell.app_modifier
                };
                ((s.value() == Some(value)) != s.negate, s.required)
            }))
    })
}

/// Whether kownip's conditions on the quality pass for `cell`.
fn own_passes(conditions: &[Condition], cell: &Cell) -> bool {
    ["source", "modifier"].into_iter().all(|kind| {
        let mut own = conditions
            .iter()
            .filter(|c| c.kind.name() == kind)
            .peekable();
        own.peek().is_none()
            || group_passes(own.map(|c| {
                let hit = match &c.kind {
                    Kind::Source { value } => value == cell.source.key(),
                    Kind::Modifier { value } => value == cell.modifier.key(),
                    _ => false,
                };
                (hit != c.negate, c.required)
            }))
    })
}

/// Compares the source and modifier conditions of the app's format with the
/// translated ones, over every kind of quality the app gives a release.
fn settle(app: App, kept: &[Kept]) -> Settled {
    let on_quality: Vec<&Kept> = kept.iter().filter(|k| k.spec.on_quality()).collect();
    if on_quality.is_empty() {
        return Settled::Same;
    }
    let specs: Vec<&Spec> = on_quality.iter().map(|k| k.spec).collect();
    let modifiers: Vec<i64> = specs
        .iter()
        .filter(|s| s.implementation == MODIFIER)
        .filter_map(|s| s.value())
        .collect();
    let cells = starr::cells(app, &modifiers);
    let wanted: Vec<bool> = cells.iter().map(|c| app_passes(&specs, c)).collect();
    if !wanted.contains(&true) {
        return Settled::Never;
    }
    let direct: Vec<Condition> = on_quality.iter().flat_map(|k| k.conditions()).collect();
    let same = |conditions: &[Condition]| {
        cells
            .iter()
            .zip(&wanted)
            .all(|(c, want)| own_passes(conditions, c) == *want)
    };
    if same(&direct) {
        return Settled::Same;
    }
    let negated = specs.iter().all(|s| s.negate);
    let hits: Vec<&Cell> = cells
        .iter()
        .zip(&wanted)
        .filter(|(_, want)| **want)
        .map(|(c, _)| c)
        .collect();
    let sources = axis(&cells, &hits, negated, |c| Trait::Source(c.source));
    let modifiers = axis(&cells, &hits, negated, |c| Trait::Modifier(c.modifier));
    let named = |list: &[Trait]| -> Vec<Condition> {
        list.iter()
            .map(|t| {
                let kind = kind_of(*t);
                Condition {
                    name: on_quality
                        .iter()
                        .find(|k| k.kinds.contains(&kind))
                        .map(|k| k.spec.name.clone())
                        .unwrap_or_default(),
                    kind,
                    negate: negated,
                    required: negated,
                }
            })
            .collect()
    };
    let (by_source, by_modifier) = (named(&sources), named(&modifiers));
    let both: Vec<Condition> = by_source.iter().chain(&by_modifier).cloned().collect();
    for form in [by_source, by_modifier, both] {
        if !form.is_empty() && same(&form) {
            return Settled::Rewritten(form);
        }
    }
    if on_quality.iter().any(|k| k.moved()) {
        Settled::Different
    } else {
        Settled::Near
    }
}

/// The values of one side of the cells that match, or, for a format that only
/// says what a release is not, the values that never match.
fn axis(
    cells: &[Cell],
    hits: &[&Cell],
    negated: bool,
    side: impl Fn(&Cell) -> Trait,
) -> Vec<Trait> {
    let matching: Vec<Trait> = hits.iter().map(|c| side(c)).collect();
    let mut out: Vec<Trait> = Vec::new();
    for value in cells.iter().map(&side) {
        if matching.contains(&value) != negated && !out.contains(&value) {
            out.push(value);
        }
    }
    out
}

/// Whether the two formats have the same conditions, in any order and under
/// any names.
pub(super) fn same_conditions(a: &CustomFormat, b: &CustomFormat) -> bool {
    condition_keys(a) == condition_keys(b)
}

/// Each condition of the format as one text, without its name, in a fixed
/// order.
pub(super) fn condition_keys(format: &CustomFormat) -> Vec<String> {
    let mut keys: Vec<String> = format
        .conditions
        .iter()
        .map(|c| {
            let mut kind = c.kind.clone();
            if let Kind::Language { value } | Kind::IndexerFlag { value } = &mut kind {
                *value = value.trim().to_lowercase();
            }
            let kind = serde_json::to_string(&kind).expect("a condition is JSON");
            format!("{kind} {} {}", c.negate, c.required)
        })
        .collect();
    keys.sort();
    keys
}

#[cfg(test)]
pub(super) fn parts(
    source: moss_release::Source,
    modifier: moss_release::Modifier,
) -> (Kind, Kind) {
    (
        kind_of(Trait::Source(source)),
        kind_of(Trait::Modifier(modifier)),
    )
}
