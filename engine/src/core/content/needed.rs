//! What a thing lacks: every value only it or its base can state that neither does, and every
//! value a default file must state and doesn't. Both are told by the schema before anything is
//! typed, so one load names them all.

use serde_json::{Map, Value};

use super::based::{Field, Holds, Lays, under};
use super::locate::unescape;
use super::report::{ContentProblem, article};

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
    /// The optional group it is missing in, by pointer: what could go instead.
    within: Option<String>,
    holds: Holds,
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
                    Some(within) => {
                        let group = worded(&within[1..]);
                        (
                            format!("{name}'s {group} has no {field}"),
                            format!("{wanted}, or the {group} taken off"),
                        )
                    }
                };
                Some(ContentProblem::new(NEEDED, found, expected).gap())
            }
        }
    }

    fn wanted(&self, field: &str) -> String {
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
                    let within = if field.may_go() {
                        Some(at.as_str())
                    } else {
                        within
                    };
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
                holds: field.holds,
            });
        }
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
                (Some(_), _) if field.essential => faults.essential.push(at),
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
