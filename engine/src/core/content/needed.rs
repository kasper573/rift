//! What a thing lacks: every value only it or its base can state that neither does, and every
//! value a default file must state and doesn't. Both are told by the schema before anything is
//! typed, so one load names them all.

use schemars::Schema;
use serde_json::{Map, Value};

use super::based::{Field, Holds, Lays, Seen, map_values, under};
use super::locate::unescape;
use super::mark::SchemaMark;
use super::report::{ContentProblem, article};
use super::serial::TypeTag;

/// The rule a thing breaks that lacks a value only it can state.
pub const NEEDED: &str = "needed";

/// The rule a default file breaks that lacks a value or states one it may not.
pub const DEFAULT: &str = "default";

const TAKEN_OFF: &str = "taken off";

/// A value a thing lacks once its files are laid over one another.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Lack {
    pub pointer: String,
    pub kind: LackKind,
    /// The optional group or the line of a list it is missing in, in words: what could go instead.
    within: Option<String>,
    /// The line of a list or the entry of a map it is missing in, by pointer.
    pub line: Option<String>,
    /// Whether only the thing itself can state it.
    pub essential: bool,
    holds: Holds,
    /// What it is said to need, where the field's name doesn't say.
    lacked: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LackKind {
    /// Only the thing or its base can state it.
    Needed,
    /// Its type's default file must state it.
    Unstated,
    /// It is `null` where nothing stands in for it.
    TakenOff,
}

impl Lack {
    /// What is wrong with a thing named `name` that lacks it. Nothing, where that is its default
    /// file's fault.
    pub fn problem(&self, name: &str, takes_base: bool) -> Option<ContentProblem> {
        let field = worded(self.pointer.rsplit('/').next().unwrap_or_default());
        match self.kind {
            LackKind::Unstated => None,
            LackKind::TakenOff => Some(ContentProblem::new(
                TAKEN_OFF,
                field,
                "a value, since nothing stands in for it",
            )),
            LackKind::Needed => {
                let wanted = self.wanted(&field);
                let from = if takes_base {
                    ", from itself or what it is based on"
                } else {
                    ""
                };
                let (found, expected) = match &self.within {
                    None => {
                        let whole = worded(&self.pointer[1..]);
                        (
                            format!("{name} has no {whole}"),
                            format!("{}{from}", self.wanted(&whole)),
                        )
                    }
                    Some(group) => (
                        format!("{name}'s {group} has no {field}"),
                        format!("{wanted}, or the {group} taken off"),
                    ),
                };
                Some(ContentProblem::new(NEEDED, found, expected).gap())
            }
        }
    }

    fn wanted(&self, field: &str) -> String {
        if let Some(lacked) = &self.lacked {
            return lacked.clone();
        }
        match self.holds {
            Holds::One => format!("{} {field}", article(field)),
            Holds::List | Holds::Map => field.to_owned(),
        }
    }
}

/// A key, or a pointer without its first slash, in words.
fn worded(pointer: &str) -> String {
    let words: Vec<String> = pointer.split('/').map(unescape).collect();
    words.join(" ").replace('_', " ")
}

impl Lays {
    /// Every value `laid` lacks, where `default` is what the type's default file states, if the
    /// type has one.
    pub(super) fn lacks(
        &self,
        laid: &Map<String, Value>,
        default: Option<&Map<String, Value>>,
    ) -> Vec<Lack> {
        let mut lacks = Vec::new();
        self.gather(laid, default, "", None, &mut lacks);
        lacks
    }

    fn gather(
        &self,
        laid: &Map<String, Value>,
        default: Option<&Map<String, Value>>,
        pointer: &str,
        within: Option<&str>,
        lacks: &mut Vec<Lack>,
    ) {
        if let Some(name) = self.lacks_either(laid) {
            lacks.push(Lack {
                pointer: under(pointer, name),
                kind: LackKind::Needed,
                within: within.map(str::to_owned),
                holds: self.field(name).map_or(Holds::One, |field| field.holds),
                lacked: self.field(name).and_then(|field| field.lacked.clone()),
                line: None,
                essential: true,
            });
        }
        let empty = Map::new();
        for (name, field) in &self.fields {
            let at = under(pointer, name);
            let asked = |group: &Lays| !field.may_go() && !group.essentials().is_empty();
            let kind = match (laid.get(name), &field.group) {
                (Some(value), _) if field.must_not_be(value) => LackKind::TakenOff,
                (Some(Value::Object(held)), Some(group)) => {
                    let below = match default.map(|default| default.get(name)) {
                        Some(Some(Value::Object(below))) => Some(below),
                        Some(_) if !field.may_go() => Some(&empty),
                        _ => None,
                    };
                    let own = field.may_go().then(|| worded(&at[1..]));
                    let within = own.as_deref().or(within);
                    group.gather(held, below, &at, within, lacks);
                    continue;
                }
                (None, Some(group)) if !field.essential && asked(group) => {
                    group.gather(&empty, default.map(|_| &empty), &at, within, lacks);
                    continue;
                }
                (None, _) if field.essential => LackKind::Needed,
                (None, _) if field.required && default.is_some() => LackKind::Unstated,
                (None, _) if field.required => LackKind::Needed,
                _ => continue,
            };
            lacks.push(Lack {
                pointer: at,
                kind,
                within: within.map(str::to_owned),
                line: None,
                essential: field.essential,
                holds: field.holds,
                lacked: field.lacked.clone(),
            });
        }
    }

    /// Every value a line of a list or an entry of a map lacks in `laid` that its type needs. The
    /// type says as much when it reads the thing, but only of the first it comes to, and of a line
    /// that may be of several types not which value.
    pub(super) fn lacks_in_lines(&self, laid: &Map<String, Value>) -> Vec<Lack> {
        let mut lacks = Vec::new();
        let types = LineTypes { root: &self.schema };
        types.fields(&self.schema, laid, "", None, &mut lacks);
        lacks
    }

    /// Every value `default`, the fields of a default file, must state and doesn't, and every one
    /// it states that only a thing can, by pointer.
    pub(super) fn faults(&self, default: &Map<String, Value>) -> DefaultFaults {
        let mut faults = DefaultFaults::default();
        self.fault(default, "", &mut faults);
        faults
    }

    fn fault(&self, default: &Map<String, Value>, pointer: &str, faults: &mut DefaultFaults) {
        for (name, field) in &self.fields {
            let at = under(pointer, name);
            match (default.get(name), &field.group) {
                (Some(_), _) if field.essential || field.of_base || self.either.contains(name) => {
                    faults.essential.push(at);
                }
                (Some(Value::Object(held)), Some(group)) => group.fault(held, &at, faults),
                (Some(Value::Null), _) if field.taken_by_null() && field.required => {
                    faults.lacking.push(at);
                }
                (None, group) if field.required && !field.essential => match group {
                    Some(group) if !group.essentials().is_empty() => {
                        group.fault(&Map::new(), &at, faults);
                    }
                    _ => faults.lacking.push(at),
                },
                _ => {}
            }
        }
    }

    /// `default`, the fields of a default file, in pieces that can each be typed until it comes to
    /// what a default file may lack: all but the groups that lack a value, and each of those with
    /// the rest, so what every one of them holds is read.
    pub(super) fn typable(&self, default: &Map<String, Value>) -> Vec<Map<String, Value>> {
        let mut whole = default.clone();
        let mut pieces: Vec<(&String, Map<String, Value>)> = Vec::new();
        for (name, field) in &self.fields {
            // Told as a value that isn't there, so not as one of the wrong type too.
            if default
                .get(name)
                .is_some_and(|value| field.must_not_be(value))
            {
                whole.remove(name);
                continue;
            }
            let (Some(group), Some(Value::Object(held))) = (&field.group, default.get(name)) else {
                continue;
            };
            let mut inner = group.typable(held).into_iter();
            let rest = inner.next().unwrap_or_default();
            if group.incomplete(&rest) {
                whole.remove(name);
                pieces.push((name, rest));
            } else {
                whole.insert(name.clone(), Value::Object(rest));
            }
            pieces.extend(inner.map(|piece| (name, piece)));
        }
        let mut typable = vec![whole];
        for (name, piece) in pieces {
            let mut with = typable[0].clone();
            with.insert(name.clone(), Value::Object(piece));
            typable.push(with);
        }
        typable
    }

    fn incomplete(&self, held: &Map<String, Value>) -> bool {
        self.fields.iter().any(|(name, field): &(String, Field)| {
            (field.required || field.essential) && !held.contains_key(name)
        })
    }
}

/// The types of the lines a type's lists hold, as its schema `root` has them.
struct LineTypes<'s> {
    root: &'s Schema,
}

/// The line of a list or the entry of a map that a value is in.
#[derive(Clone, Copy)]
struct Line<'l> {
    pointer: &'l str,
    words: &'l str,
}

impl<'s> LineTypes<'s> {
    fn value(
        &self,
        schema: &'s Schema,
        value: &Value,
        pointer: &str,
        line: Option<Line>,
        lacks: &mut Vec<Lack>,
    ) {
        let schema = Seen::of(schema, self.root).schema;
        match value {
            Value::Object(held) => {
                self.fields(schema, held, pointer, line, lacks);
                if let Some(variant) = self.variant(schema, held) {
                    self.fields(variant, held, pointer, line, lacks);
                }
            }
            Value::Array(held) => {
                let Some(items) = self.items(schema) else {
                    return;
                };
                for (at, item) in held.iter().enumerate() {
                    let words = format!("{} {}", worded(&pointer[1..]), at + 1);
                    self.line(items, item, &under(pointer, &at.to_string()), &words, lacks);
                }
            }
            _ => {}
        }
    }

    fn line(
        &self,
        schema: &'s Schema,
        value: &Value,
        pointer: &str,
        words: &str,
        lacks: &mut Vec<Lack>,
    ) {
        let tag = TypeTag::of_json(value).map(|tag| worded(&tag));
        let line = Line {
            pointer,
            words: tag.as_deref().unwrap_or(words),
        };
        self.value(schema, value, pointer, Some(line), lacks);
    }

    fn fields(
        &self,
        schema: &'s Schema,
        held: &Map<String, Value>,
        pointer: &str,
        line: Option<Line>,
        lacks: &mut Vec<Lack>,
    ) {
        let properties = schema.get("properties").and_then(Value::as_object);
        let property = |name: &str| schema_of(properties?.get(name)?);
        if let Some(line) = line {
            let required = schema.get("required").and_then(Value::as_array);
            let needed = required.into_iter().flatten().filter_map(Value::as_str);
            for name in needed.filter(|name| !held.contains_key(*name)) {
                lacks.push(Lack {
                    pointer: under(pointer, name),
                    kind: LackKind::Needed,
                    within: Some(line.words.to_owned()),
                    line: Some(line.pointer.to_owned()),
                    essential: property(name).is_some_and(|property| {
                        let marks = Seen::of(property, self.root).marks;
                        let mut marks = marks.iter();
                        marks.any(|schema| SchemaMark::Essential.is_on(schema.as_value()))
                    }),
                    holds: property(name).map_or(Holds::One, |property| {
                        Holds::of(Seen::of(property, self.root).schema)
                    }),
                    lacked: property(name)
                        .and_then(|property| Seen::of(property, self.root).lacked()),
                });
            }
        }
        for (name, value) in held {
            let at = under(pointer, name);
            match (property(name), map_values(schema)) {
                (Some(property), _) => self.value(property, value, &at, line, lacks),
                (None, Some(entry)) => self.line(entry, value, &at, &worded(&at[1..]), lacks),
                (None, None) => {}
            }
        }
    }

    /// What a line of a list of the type `schema` is, the list being all of the type or one of
    /// those it leaves open.
    fn items(&self, schema: &'s Schema) -> Option<&'s Schema> {
        let own = schema.get("items").and_then(schema_of);
        own.or_else(|| choices(schema).find_map(|one| self.items(Seen::of(one, self.root).schema)))
    }

    /// The one type among those `schema` leaves open that `held` says it is of.
    fn variant(&self, schema: &'s Schema, held: &Map<String, Value>) -> Option<&'s Schema> {
        choices(schema).find_map(|choice| {
            let seen = Seen::of(choice, self.root);
            let mut fixed = seen
                .marks
                .iter()
                .filter_map(|passed| passed.get("properties")?.as_object())
                .flatten()
                .filter_map(|(name, property)| Some((name, property.get("const")?)))
                .peekable();
            let named =
                fixed.peek().is_some() && fixed.all(|(name, only)| held.get(name) == Some(only));
            if named || keyed_by(seen.schema, held) {
                return Some(seen.schema);
            }
            self.variant(seen.schema, held)
        })
    }
}

/// The types `schema` leaves open.
fn choices(schema: &Schema) -> impl Iterator<Item = &Schema> {
    let open = ["oneOf", "anyOf"].into_iter();
    open.filter_map(|choices| schema.get(choices)?.as_array())
        .flatten()
        .filter_map(schema_of)
}

/// Whether `schema` is what goes by the one key it can't be without, which `held` has among none
/// that `schema` doesn't know: a row or a node of several kinds says which it is by that key.
fn keyed_by(schema: &Schema, held: &Map<String, Value>) -> bool {
    let required = schema.get("required").and_then(Value::as_array);
    let known = schema.get("properties").and_then(Value::as_object);
    match (required.map(Vec::as_slice), known) {
        (Some([Value::String(key)]), Some(known)) => {
            held.contains_key(key) && held.keys().all(|key| known.contains_key(key))
        }
        _ => false,
    }
}

fn schema_of(value: &Value) -> Option<&Schema> {
    <&Schema>::try_from(value).ok()
}

/// What is wrong with a default file as a default file.
#[derive(Default)]
pub(super) struct DefaultFaults {
    pub essential: Vec<String>,
    pub lacking: Vec<String>,
}

/// What a default file at `file` that lacks the value at `pointer` breaks.
pub(super) fn default_lacks(file: &str, pointer: &str) -> ContentProblem {
    ContentProblem::new(
        DEFAULT,
        format!("{file} has no {}", worded(&pointer[1..])),
        "a value, since this release reads one",
    )
    .gap()
}

/// What a default file of things called `kind` breaks that states the value at `pointer`.
pub(super) fn default_states(kind: &str, pointer: &str) -> ContentProblem {
    ContentProblem::new(
        DEFAULT,
        format!("{:?} is set", worded(&pointer[1..])),
        format!("only values every {} could share", worded(kind)),
    )
}

/// What a default file breaks that states `key`, one of the keys the loader reads in every file.
pub(super) fn default_heads(key: &str) -> ContentProblem {
    ContentProblem::new(DEFAULT, format!("{key:?} is set"), "none in a default file")
}
