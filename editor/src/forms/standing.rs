//! How the value of a field stands: set by the thing itself, by what it is based on or by its
//! kind's default, taken off, needed or empty.

use std::collections::HashSet;

use engine::core::content::based::{Laid, Layer, Lays, Sources};
use engine::core::content::reader::LaidThing;
use engine::core::content::{ErrorPlace, SETTINGS_FILE, SchemaMark};
use engine::systems::messages::MESSAGES_FILE;
use serde_json::{Map, Value};
use ui::field::FieldState;
use ui::words;

use super::FormCx;
use super::several::standing_of_several;
use super::values::settings_words;
use crate::names::title_of_file;
use crate::project::Project;
use crate::rules;
use crate::schema::{self, SchemaKind};

/// Which of a thing's files states each of its values.
pub struct LaidFields {
    pub base: Option<LaidBase>,
    /// Where in the form the thing stands, "" where the form is the thing's own.
    at: String,
    /// What a value of its kind's default file is said to come from.
    starts_as: String,
    from: Sources,
    under: Value,
    under_from: Sources,
    /// Every value a file states whole.
    values: Vec<String>,
    groups: HashSet<String>,
    /// Every line of its lists something lies under.
    lines: Vec<String>,
    /// Where it lacks a value it can't be without.
    pub needs: Vec<String>,
}

pub struct LaidBase {
    pub path: String,
    pub name: String,
}

impl LaidFields {
    pub fn of(project: &Project, path: &str) -> Option<LaidFields> {
        Some(LaidFields::laid(
            project,
            path,
            project.reader().laid(path)?,
        ))
    }

    /// What `laid` tells of the thing at `path`, which may not be there yet.
    pub fn laid(project: &Project, path: &str, laid: LaidThing) -> LaidFields {
        let from = told_apart(path, &laid);
        let needs = laid.gaps.into_iter().filter_map(|gap| match gap.at {
            ErrorPlace::Json { pointer, .. } => Some(pointer),
            _ => None,
        });
        let needs = needs.collect();
        let base = laid.header.based_on.map(|path| LaidBase {
            name: name_of_thing(project, &path),
            path,
        });
        let starts_as = if [SETTINGS_FILE, MESSAGES_FILE].contains(&path) {
            "the starter"
        } else {
            "the default"
        }
        .to_owned();
        LaidFields {
            base,
            at: String::new(),
            from,
            starts_as,
            under: laid.under,
            under_from: laid.under_from,
            values: laid.values,
            groups: laid.groups.into_iter().chain(laid.lines.clone()).collect(),
            lines: laid.lines,
            needs,
        }
    }

    /// Whether the thing itself states the value at `pointer`: one stands there, and it is not
    /// what a file under the thing's own says.
    pub(crate) fn is_own(&self, pointer: &str) -> bool {
        let stands = self.groups.contains(pointer) || self.values.iter().any(|at| at == pointer);
        stands && self.from.of(pointer) == Layer::Own
    }

    /// The fields of a part that says `own` over what lies `beneath` it, the lowest first, drawn at
    /// `at` of a form: they laid, what lies under them, and which states each value.
    pub fn over(
        lays: &Lays,
        own: &Map<String, Value>,
        beneath: &[Beneath],
        at: &str,
    ) -> (Map<String, Value>, Laid, LaidFields) {
        let (nearest, lowest) = match beneath {
            [] => (None, None),
            [only] => (Some(only), None),
            [lowest, .., nearest] => (Some(nearest), Some(lowest)),
        };
        let mut layers = Vec::new();
        layers.extend(lowest.map(|lowest| (Layer::Default, &lowest.fields)));
        layers.extend(nearest.map(|nearest| (Layer::Base, &nearest.fields)));
        let under = lays.lay(layers.clone());
        layers.push((Layer::Own, own));
        let laid = lays.lay(layers);
        let fields = LaidFields {
            base: nearest.map(|nearest| LaidBase {
                path: String::new(),
                name: nearest.whose.clone(),
            }),
            at: at.to_owned(),
            starts_as: lowest.map_or_else(String::new, |lowest| lowest.whose.clone()),
            values: lays.values(&laid.value),
            groups: lays.groups_in(&laid.value).into_iter().collect(),
            lines: Vec::new(),
            from: laid.from,
            under: Value::Object(under.value.clone()),
            under_from: under.from.clone(),
            needs: Vec::new(),
        };
        (laid.value, under, fields)
    }

    /// How many of the thing's values its base states, and how many it has.
    pub fn count_from_base(&self) -> (usize, usize) {
        let of_base = |pointer: &&String| self.from.of(pointer) == Layer::Base;
        (
            self.values.iter().filter(of_base).count(),
            self.values.len(),
        )
    }

    /// How many of the values of the thing, laid as `value`, it states itself, unlike what lies under it, and how many it
    /// has, those at `besides` left out.
    pub fn count_unlike(&self, value: &Value, besides: &[&str]) -> (usize, usize) {
        let within = |pointer: &str, whole: &str| {
            let rest = pointer.strip_prefix(whole);
            rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        };
        let counted = |pointer: &&String| !besides.iter().any(|whole| within(pointer, whole));
        let values = || self.values.iter().filter(counted);
        let unlike = values().filter(|pointer| {
            let under = self.beneath(pointer).map(|(value, _)| value);
            self.is_own(pointer) && under.is_none_or(|under| value.pointer(pointer) != Some(under))
        });
        (unlike.count(), values().count())
    }

    /// Which of the thing's files states the value at `pointer`.
    pub(super) fn layer_of(&self, pointer: &str) -> Layer {
        self.from.of(pointer)
    }

    /// Whether what the thing is based on states the value at `pointer`.
    pub fn is_of_base(&self, pointer: &str) -> bool {
        self.from.of(pointer) == Layer::Base
    }

    /// How the entry of a map at `pointer` stands, where the thing `says` one.
    pub fn standing_at(&self, pointer: &str, says: bool) -> Standing {
        if self.from.taken_off(pointer) == Some(Layer::Own)
            && let Some((_, whose)) = self.beneath(pointer)
        {
            let gone = format!("none, though {whose} has one");
            return Standing::TakenOff { gone };
        }
        if !says {
            return Standing::Empty;
        }
        match self.from.of(pointer) {
            Layer::Own => match self.beneath(pointer) {
                Some((_, whose)) => Standing::Changed {
                    back: format!("as {whose} has it"),
                },
                None => Standing::Set { off: true },
            },
            layer => Standing::Inherited {
                from: format!("from {}", self.whose(layer)),
                off: true,
            },
        }
    }

    /// Whether something the thing is laid over says a value at `pointer`.
    pub fn lies_under(&self, pointer: &str) -> bool {
        self.beneath(pointer).is_some()
    }

    /// Where in the thing the field at `path` of the form is, when it is laid by itself: it stands
    /// in the thing or a group of it, or in what a line of a list takes whole from under it.
    fn laid_at<'p>(&self, path: &'p str) -> Option<&'p str> {
        let pointer = path.strip_prefix(self.at.as_str())?;
        let around = pointer.rsplit_once('/').map_or("", |(around, _)| around);
        let taken = || {
            let within = |line: &String| {
                let rest = pointer.strip_prefix(line.as_str());
                rest.is_some_and(|rest| rest.starts_with('/'))
            };
            !self.is_own(pointer) && self.lines.iter().any(within)
        };
        (around.is_empty() || self.groups.contains(around) || taken()).then_some(pointer)
    }

    fn whose(&self, layer: Layer) -> &str {
        match (layer, &self.base) {
            (Layer::Base, Some(base)) => &base.name,
            _ => &self.starts_as,
        }
    }

    /// What lies under the value at `pointer`, and whose it is.
    pub(crate) fn beneath(&self, pointer: &str) -> Option<(&Value, &str)> {
        let value = self
            .under
            .pointer(pointer)
            .filter(|value| !value.is_null())?;
        Some((value, self.whose(self.under_from.of(pointer))))
    }
}

/// Which file states each value of the thing at `path`, where one the settings or the words of the
/// game state no otherwise than the starter's counts as the starter's.
fn told_apart(path: &str, laid: &LaidThing) -> Sources {
    let mut from = laid.from.clone();
    if ![SETTINGS_FILE, MESSAGES_FILE].contains(&path) {
        return from;
    }
    for pointer in &laid.values {
        let same = laid.under.pointer(pointer).filter(|under| {
            from.of(pointer) == Layer::Own && laid.fields.pointer(pointer) == Some(*under)
        });
        if same.is_some() {
            from.states(pointer.clone(), laid.under_from.of(pointer));
        }
    }
    from
}

/// What lies under a part of a form, and whose it is.
pub struct Beneath {
    pub whose: String,
    pub fields: Map<String, Value>,
}

/// How a field's value stands, in the words the form says it in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Standing {
    Set {
        off: bool,
    },
    Needed,
    Empty,
    Inherited {
        from: String,
        off: bool,
    },
    Changed {
        back: String,
    },
    TakenOff {
        gone: String,
    },
    /// Several things edited as one hold different ones, as `said` sums up.
    Mixed {
        said: String,
    },
    /// Only some of several things edited as one have it, and what those hold may be `mixed`.
    HeldBySome {
        said: String,
        mixed: Option<String>,
    },
    /// A default file lacks it and must state it, though the starter's may have one.
    Lacking {
        offered: bool,
    },
    /// A default file states it though nothing asks it to, for all that take it from there: `off`
    /// names what taking it off does.
    Added {
        off: String,
    },
    /// The thing says it has none of what is under it, and can't take it back as it now is.
    Barred {
        why: String,
    },
    /// Only a thing of the kind can say it, not what all of them start from.
    EachItsOwn {
        said: String,
    },
}

impl Standing {
    pub fn state(&self) -> FieldState<'_> {
        match self {
            Standing::Set { off } => FieldState::Set { off: *off },
            Standing::Needed => FieldState::Needed,
            Standing::Empty => FieldState::Empty,
            Standing::Inherited { from, off } => FieldState::Inherited { from, off: *off },
            Standing::Changed { back } => FieldState::Changed { back },
            Standing::TakenOff { gone } => FieldState::TakenOff { gone },
            Standing::Mixed { .. } => FieldState::Mixed { said: None },
            Standing::HeldBySome { said, .. } => FieldState::HeldBySome { said },
            Standing::Lacking { offered } => FieldState::Lacking { offered: *offered },
            Standing::Added { off } => FieldState::SetForAll { off },
            Standing::Barred { why } => FieldState::NotHere { said: why },
            Standing::EachItsOwn { said } => FieldState::NotHere { said },
        }
    }

    /// How the several things edited as one differ here, where they do.
    pub fn mixed(&self) -> Option<&str> {
        match self {
            Standing::Mixed { said } => Some(said),
            Standing::HeldBySome { mixed, .. } => mixed.as_deref(),
            _ => None,
        }
    }

    /// Whether the thing itself says something here, if only that it has none.
    pub fn is_own(&self) -> bool {
        matches!(
            self,
            Standing::Set { .. } | Standing::Changed { .. } | Standing::TakenOff { .. }
        )
    }
}

/// A field of an object as its type gives it.
#[derive(Clone, Copy)]
pub struct FieldOf<'s> {
    pub name: &'s str,
    pub schema: &'s Value,
    pub required: bool,
}

impl FieldOf<'_> {
    /// What the field is called: by the title its type gives it, else by its name.
    pub fn label(&self) -> String {
        schema::label(self.name, self.schema)
    }

    pub fn essential(&self, root: &Value) -> bool {
        marked(root, self.schema, SchemaMark::Essential)
    }

    /// Whether it only says how what a thing is based on is taken.
    pub fn of_base(&self, root: &Value) -> bool {
        marked(root, self.schema, SchemaMark::OfBase)
    }

    /// Whether what holds it can be without it. A box ticked for yes is taken off by its tick.
    pub fn may_go(&self, root: &Value) -> bool {
        self.may_lack(root)
            && !marked(root, self.schema, SchemaMark::Kept)
            && !SchemaMark::Ticked.is_on(self.schema)
    }

    /// Whether a thing of the form can be without what it has at `path`: a value no file may take
    /// away still goes where nothing under the thing states one.
    pub fn may_go_at(&self, root: &Value, laid: Option<&LaidFields>, path: &str) -> bool {
        let beneath = || {
            let pointer = laid.and_then(|laid| Some((laid, laid.laid_at(path)?)));
            pointer.is_some_and(|(laid, pointer)| laid.lies_under(pointer))
        };
        self.may_go(root)
            || marked(root, self.schema, SchemaMark::Kept) && self.may_lack(root) && !beneath()
    }

    /// Whether a thing may state none of it where nothing under the thing has one.
    pub fn may_lack(&self, root: &Value) -> bool {
        (!self.required || schema::is_optional(self.schema)) && !self.essential(root)
    }
}

fn marked(root: &Value, schema: &Value, mark: SchemaMark) -> bool {
    mark.is_on(schema) || mark.is_on(schema::non_null(root, schema))
}

pub fn standing(cx: &FormCx, field: FieldOf, value: Option<&Value>, path: &str) -> Standing {
    if cx.mixed.contains(path) {
        let said = "mixed".to_owned();
        return Standing::Mixed { said };
    }
    let stands = match (&cx.several, &cx.starts) {
        (Some(several), _) => standing_of_several(cx, several, field, path),
        (None, Some(starts)) => starts.standing(cx, field, value, path),
        (None, None) => stands(cx, cx.laid.as_deref(), field, value, path),
    };
    match stands {
        Standing::Empty if cx.waited_for(path) => Standing::Needed,
        stands => stands,
    }
}

/// How the value of `field` at `path` stands in the thing `laid` is of.
pub(super) fn stands(
    cx: &FormCx,
    laid: Option<&LaidFields>,
    field: FieldOf,
    value: Option<&Value>,
    path: &str,
) -> Standing {
    let off = field.may_go_at(cx.root, laid, path);
    let value = value.filter(|value| !says_nothing(cx.root, field, value));
    let missing = if field.may_lack(cx.root) {
        Standing::Empty
    } else {
        Standing::Needed
    };
    let Some((laid, path)) = laid.and_then(|laid| Some((laid, laid.laid_at(path)?))) else {
        return match value {
            Some(_) => Standing::Set { off },
            None => missing,
        };
    };
    if laid.from.taken_off(path) == Some(Layer::Own)
        && let Some((beneath, whose)) = laid.beneath(path)
    {
        let gone = match worded(cx, field.schema, beneath) {
            Some(had) => format!("taken off, {whose} has {had}"),
            None => format!("none, though {whose} has one"),
        };
        return Standing::TakenOff { gone };
    }
    if value.is_none() {
        return missing;
    }
    match laid.from.of(path) {
        Layer::Own => match laid.beneath(path) {
            // The fields of a group are laid one by one, so there is no whole of it to go back to.
            Some(_) if laid.groups.contains(path) => Standing::Set { off },
            Some((beneath, whose)) => Standing::Changed {
                back: match worded(cx, field.schema, beneath) {
                    Some(was) => format!(
                        "{}, from {whose}",
                        was.trim_end_matches(['.', ',', ';', ':'])
                    ),
                    None => format!("as {whose} has it"),
                },
            },
            None => Standing::Set { off },
        },
        layer => Standing::Inherited {
            from: format!("from {}", laid.whose(layer)),
            off,
        },
    }
}

/// What lies under the value at `pointer` of the thing `laid` is of.
pub(super) fn beneath_of<'l>(laid: &'l LaidFields, pointer: &str) -> Option<&'l Value> {
    laid.beneath(pointer).map(|(value, _)| value)
}

/// Whether `value` names no file though the field is there to name one.
pub(super) fn says_nothing(root: &Value, field: FieldOf, value: &Value) -> bool {
    let names_a_file = || {
        let schema = schema::non_null(root, field.schema);
        [
            SchemaMark::Table,
            SchemaMark::Asset,
            SchemaMark::AssetFolder,
        ]
        .iter()
        .any(|mark| mark.is_on(schema))
    };
    value.is_null() || value.as_str() == Some("") && names_a_file()
}

/// `value` in a word or two, where it is something a word or two can say.
pub fn worded(cx: &FormCx, schema: &Value, value: &Value) -> Option<String> {
    worded_in(cx.project, cx.root, schema, value)
}

/// `value`, which `schema` of `root` describes, as `worded` says it.
pub(crate) fn worded_in(
    project: &Project,
    root: &Value,
    schema: &Value,
    value: &Value,
) -> Option<String> {
    let schema = schema::non_null(root, schema);
    Some(match value {
        Value::Number(number) => words::figure(number.as_f64()?),
        Value::Bool(true) => "yes".to_owned(),
        Value::Bool(false) => "no".to_owned(),
        Value::String(text) => {
            let named = named_in(project, root, schema, text);
            named.unwrap_or_else(|| words::clip(text, WORDED))
        }
        Value::Array(_) if let Some(shape) = schema::stacks_of(root, schema) => {
            super::said_stacks(project, &shape, value)
        }
        _ => return None,
    })
}

/// What `text` stands for, where `schema` of `root` has it name something: a thing or a row of
/// the rules by its name, a file by its title, one of a type's words by what the type calls it.
pub(crate) fn named_in(
    project: &Project,
    root: &Value,
    schema: &Value,
    text: &str,
) -> Option<String> {
    let schema = schema::non_null(root, schema);
    if let Some(table) = schema::table_of(schema) {
        return Some(name_in(project, table, text));
    }
    if let Some((table, words)) = schema::row_or_word(root, schema) {
        let called = words.into_iter().find(|(word, _)| word == text);
        return Some(called.map_or_else(|| name_in(project, table, text), |(_, called)| called));
    }
    if SchemaMark::Asset.is_on(schema) || SchemaMark::AssetFolder.is_on(schema) {
        return Some(title_of_file(text));
    }
    let own = schema::marker(schema).and_then(|marker| settings_words(project, marker));
    if let Some(words) = own {
        let called = words.into_iter().find(|(word, _)| word == text);
        return called.map(|(_, called)| called);
    }
    match schema::kind(root, schema) {
        SchemaKind::Enum(_) => Some(schema::called(root, schema, text)),
        SchemaKind::Choice(shapes) => {
            let value = Value::from(text);
            let shape = shapes
                .iter()
                .find(|shape| schema::fits(root, shape, &value))?;
            named_in(project, root, shape, text)
        }
        _ => None,
    }
}

/// What the thing of `table` that references name `key` is called, a file by its path or a row of
/// the rules by its word: one that reads like another of its table with what tells them apart.
pub fn name_in(project: &Project, table: &str, key: &str) -> String {
    if rules::lists(table) {
        rules::name_among(project, table, key)
    } else {
        name_of_thing(project, key)
    }
}

/// What the thing of `table` called `text` is named by: its path, or its word.
pub(crate) fn thing_called(project: &Project, table: &str, text: &str) -> Option<String> {
    let reader = project.reader();
    let keys = reader.scope().paths_named(table);
    if let Some(key) = keys.iter().find(|key| key.as_str() == text) {
        return Some(key.clone());
    }
    let called = text.to_lowercase();
    let same = |key: &&String| name_in(project, table, key).to_lowercase() == called;
    keys.iter().find(same).cloned()
}

/// The things of `table` whose names hold `text`, each by what names it and what it is called: those
/// that begin with it first.
pub(crate) fn names_like(project: &Project, table: &str, text: &str) -> Vec<(String, String)> {
    let sought = text.trim().to_lowercase();
    let reader = project.reader();
    let keys = reader.scope().paths_named(table).iter();
    let mut like: Vec<(String, String)> = keys
        .map(|key| (key.clone(), name_in(project, table, key)))
        .filter(|(_, name)| name.to_lowercase().contains(&sought))
        .collect();
    like.sort_by_cached_key(|(_, name)| {
        let name = name.to_lowercase();
        (!name.starts_with(&sought), name)
    });
    like
}

/// What the thing at `path` is called: the name players read, or its file's.
pub fn name_of_thing(project: &Project, path: &str) -> String {
    let named = engine::core::content::table_of(path).and_then(|table| {
        let laid = project.laid_json(path)?;
        engine::systems::registry().shown_name(table, &laid)
    });
    named
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| title_of_file(path))
}

const WORDED: usize = 24;
