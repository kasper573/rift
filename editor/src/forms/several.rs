//! Several things of one kind in one form: the values they agree on stand plain, the rest are told
//! to be mixed, and an edit reaches each of them.

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, PoisonError};

use engine::core::content::SchemaMark;
use engine::core::content::based::Layer;
use engine::core::content::locate::{escape, unescape};
use serde_json::{Map, Value};
use ui::egui::{self, Ui};
use ui::field::{FieldAct, FieldRoom, FieldRow, FieldShown, FieldState};
use ui::fold::FoldCard;
use ui::{controls, list_row, menu, words};

use super::lists::{fresh_once_asked, noun_at, sentence};
use super::standing::{FieldOf, LaidFields, Standing, beneath_of, stands, worded};
use super::{FormChange, FormCx, Holding, heading, report};
use crate::does::AmountUnit;
use crate::project::Project;
use crate::relative::number_typed;
use crate::schema::{self, SchemaKind};

/// What several things of one kind hold, each as it is laid.
pub(crate) struct SeveralThings {
    things: Vec<OneOfSeveral>,
    /// What the form shows: each value of the first of them that has one.
    shown: Value,
    /// The lists kept in no order that they hold apart, by where they are, and which row of each
    /// thing's own list each row shown is.
    rows: HashMap<String, Vec<Vec<Option<usize>>>>,
    /// How the value at each place drawn stands, worked out once, as every one of them says.
    stands: Mutex<HashMap<String, Standing>>,
}

struct OneOfSeveral {
    path: String,
    value: Value,
    laid: LaidFields,
    /// Which of the others it is based on.
    base: Option<usize>,
}

/// What an edit does to one of several things.
pub(crate) struct SeveralWrite {
    pub thing: usize,
    /// Where in the thing itself.
    pub pointer: String,
    /// The value it has there now: none where it is taken off.
    pub value: Option<Value>,
}

/// What was done in the form of several things while it was drawn.
#[derive(Default)]
pub(crate) struct SeveralEdits {
    pub writes: Vec<SeveralWrite>,
    /// How many of them the edit passed over, as they follow another of them.
    pub following: usize,
    /// How many of them hold no number where one was worked on.
    pub without_number: usize,
    /// The parts drawn that only some of them have.
    in_some: Vec<String>,
    /// The places whose value was set whole where they held different ones.
    whole: HashSet<String>,
    /// Whether a number was worked on in each, which is all there is to write.
    worked: bool,
}

impl SeveralThings {
    /// The things at `paths`, in the order they were marked: none where one of them doesn't read.
    pub(crate) fn of(project: &Project, root: &Value, paths: &[String]) -> Option<SeveralThings> {
        let mut things = Vec::new();
        for path in paths {
            let laid = LaidFields::of(project, path)?;
            let base = laid.base.as_ref();
            let base = base.and_then(|base| paths.iter().position(|path| *path == base.path));
            things.push(OneOfSeveral {
                path: path.clone(),
                value: (*project.laid_json(path)?).clone(),
                laid,
                base,
            });
        }
        let mut rows = HashMap::new();
        let values: Vec<Option<&Value>> = things.iter().map(|thing| Some(&thing.value)).collect();
        let shown = together(root, root, &values, "", &mut rows);
        Some(SeveralThings {
            things,
            shown,
            rows,
            stands: Mutex::default(),
        })
    }

    pub(crate) fn shown(&self) -> &Value {
        &self.shown
    }

    pub(crate) fn len(&self) -> usize {
        self.things.len()
    }

    pub(crate) fn paths(&self) -> impl Iterator<Item = &str> {
        self.things.iter().map(|thing| thing.path.as_str())
    }

    pub(crate) fn value(&self, thing: usize) -> &Value {
        &self.things[thing].value
    }

    pub(super) fn matches_rows(&self, list: &str) -> bool {
        self.rows.contains_key(list)
    }

    /// Where the thing at `thing` has what the form shows at `pointer`: nowhere where that is in a
    /// row its list lacks.
    pub(crate) fn own_place(&self, thing: usize, pointer: &str) -> Option<String> {
        let mut shown = String::new();
        let mut own = String::new();
        for segment in pointer.split('/').skip(1) {
            let segment = without_shape(segment);
            let matched = self.rows.get(&shown);
            let index = matched.and_then(|rows| rows.get(segment.parse::<usize>().ok()?));
            shown = format!("{shown}/{segment}");
            own = match (matched, index) {
                (None, _) => format!("{own}/{segment}"),
                (Some(_), index) => format!("{own}/{}", (*index?.get(thing)?)?),
            };
        }
        Some(own)
    }

    fn held(&self, thing: usize, pointer: &str) -> Option<&Value> {
        let own = self.own_place(thing, pointer)?;
        let value = self.things[thing].value.pointer(&own);
        value.filter(|value| !value.is_null())
    }

    /// Whether the value at `pointer` of `thing` comes from another of them.
    fn follows(&self, thing: usize, pointer: &str) -> bool {
        let one = &self.things[thing];
        one.base.is_some()
            && self
                .own_place(thing, pointer)
                .is_some_and(|own| one.laid.layer_of(&own) == Layer::Base)
    }
}

/// `path`, of a form, as a pointer into the file it is of.
pub(crate) fn plain_pointer(path: &str) -> String {
    let segments = path.split('/').skip(1);
    segments
        .map(|segment| format!("/{}", without_shape(segment)))
        .collect()
}

/// A segment of a form's path without which of several shapes the form says the value has.
pub(super) fn without_shape(segment: &str) -> &str {
    match segment.rsplit_once('~') {
        Some((stem, shape)) if !stem.is_empty() && shape.parse::<usize>().is_ok() => {
            // A name that ends in an escaped `~` or `/` reads alike, and no field has one.
            stem
        }
        _ => segment,
    }
}

/// `values`, each what `schema` describes, as one: what the first that has a value states, an empty
/// list only where none holds more, as a form leaves out a field that holds nothing, the rows of a
/// list kept in no order told apart by what they say but for their numbers.
fn together(
    root: &Value,
    schema: &Value,
    values: &[Option<&Value>],
    at: &str,
    rows: &mut HashMap<String, Vec<Vec<Option<usize>>>>,
) -> Value {
    let there = |value: &Option<&Value>| value.is_some_and(|value| !value.is_null());
    let holds = |value: &Option<&Value>| there(value) && *value != Some(&Value::Array(Vec::new()));
    let first = values.iter().find(|value| holds(value));
    let first = first.or_else(|| values.iter().find(|value| there(value)));
    let Some(first) = first.copied().flatten() else {
        return Value::Null;
    };
    let shape = schema::non_null(root, schema);
    let objects = values
        .iter()
        .flatten()
        .all(|value| value.is_object() || value.is_null());
    if let SchemaKind::Object = schema::kind(root, shape)
        && objects
    {
        let mut whole = Map::new();
        for held in values
            .iter()
            .flatten()
            .filter_map(|value| value.as_object())
        {
            for key in held
                .keys()
                .filter(|key| !whole.contains_key(*key))
                .cloned()
                .collect::<Vec<_>>()
            {
                let inner: Vec<Option<&Value>> = values
                    .iter()
                    .map(|value| value.and_then(|value| value.as_object()?.get(&key)))
                    .collect();
                let place = format!("{at}/{}", escape(&key));
                let field = schema::property(shape, &key);
                let value = together(root, field, &inner, &place, rows);
                whole.insert(key, value);
            }
        }
        return Value::Object(whole);
    }
    let unordered = SchemaMark::Unordered.is_on(schema)
        || SchemaMark::Unordered.is_on(shape)
        || crate::does::last(root, shape);
    if first.is_array() && unordered && values.iter().any(|value| *value != Some(first)) {
        return matched(values, at, rows);
    }
    first.clone()
}

/// Every row of the lists `values`, a row that several of them have once.
fn matched(
    values: &[Option<&Value>],
    at: &str,
    rows: &mut HashMap<String, Vec<Vec<Option<usize>>>>,
) -> Value {
    let mut shown: Vec<Value> = Vec::new();
    let mut said: Vec<(Value, usize)> = Vec::new();
    let mut places: Vec<Vec<Option<usize>>> = Vec::new();
    for (thing, list) in values.iter().enumerate() {
        let mut seen: Vec<Value> = Vec::new();
        for (index, row) in list
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .enumerate()
        {
            let says = but_for_numbers(row);
            let nth = seen.iter().filter(|seen| **seen == says).count();
            seen.push(says.clone());
            let key = (says, nth);
            let place = said
                .iter()
                .position(|known| *known == key)
                .unwrap_or_else(|| {
                    said.push(key);
                    shown.push(row.clone());
                    places.push(vec![None; values.len()]);
                    places.len() - 1
                });
            places[place][thing] = Some(index);
        }
    }
    rows.insert(at.to_owned(), places);
    Value::Array(shown)
}

fn but_for_numbers(value: &Value) -> Value {
    match value {
        Value::Number(_) => Value::Null,
        Value::Array(items) => items.iter().map(but_for_numbers).collect(),
        Value::Object(fields) => {
            let fields = fields.iter();
            Value::Object(
                fields
                    .map(|(name, value)| (name.clone(), but_for_numbers(value)))
                    .collect(),
            )
        }
        value => value.clone(),
    }
}

/// How the value of `field` at `path` stands among the things the form is of.
pub(super) fn standing_of_several(
    cx: &FormCx,
    several: &SeveralThings,
    field: FieldOf,
    path: &str,
) -> Standing {
    let known = || {
        several
            .stands
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    };
    if let Some(stands) = known().get(path) {
        return stands.clone();
    }
    let stands = found_among(cx, several, field, path);
    known().insert(path.to_owned(), stands.clone());
    stands
}

fn found_among(cx: &FormCx, several: &SeveralThings, field: FieldOf, path: &str) -> Standing {
    let among = reached(cx, several, path);
    let having: Vec<(usize, &Value)> = among
        .iter()
        .filter_map(|&thing| Some((thing, several.held(thing, path)?)))
        .collect();
    let of_one = |thing: usize| {
        let one = &several.things[thing];
        let own = several.own_place(thing, path).unwrap_or_default();
        stands(cx, Some(&one.laid), field, several.held(thing, path), &own)
    };
    let off = field.may_go(cx.root);
    let Some(&(first, value)) = having.first() else {
        return among
            .first()
            .map_or(Standing::Empty, |&thing| of_one(thing));
    };
    let holding = Holding::of(cx.root, field.schema);
    let alike = having.iter().all(|(_, held)| *held == value);
    let differs = !alike
        && !told_within(cx.root, field.schema, holding, &having)
        && !several.matches_rows(path);
    let mixed = || mixed_words(cx, field, path, &having, among.len());
    if having.len() < among.len() && holding.is_part(cx.root, field) {
        return Standing::HeldBySome {
            said: format!("{} of {} have this", having.len(), among.len()),
            mixed: differs.then(mixed),
        };
    }
    if differs || having.len() < among.len() {
        return Standing::Mixed { said: mixed() };
    }
    if !alike {
        return Standing::Set { off };
    }
    let all: Vec<Standing> = having.iter().map(|&(thing, _)| of_one(thing)).collect();
    match &all[0] {
        Standing::Inherited { from, off } if all.iter().all(|other| *other == all[0]) => {
            Standing::Inherited {
                from: match all.len() {
                    1 => from.clone(),
                    count => format!("{from}, in all {count}"),
                },
                off: *off,
            }
        }
        _ if all
            .iter()
            .any(|one| matches!(one, Standing::Changed { .. })) =>
        {
            let under = beneath_of(&several.things[first].laid, path);
            let same = having.iter().all(|&(thing, _)| {
                let own = several.own_place(thing, path).unwrap_or_default();
                beneath_of(&several.things[thing].laid, &own) == under
            });
            let was = under.and_then(|under| worded(cx, field.schema, under));
            Standing::Changed {
                back: match was.filter(|_| same) {
                    Some(was) => format!("{was}, in all {}", having.len()),
                    None => "as each would have it".to_owned(),
                },
            }
        }
        _ => Standing::Set { off },
    }
}

/// Whether what the things hold apart shows further in, under the field itself.
fn told_within(root: &Value, field: &Value, holding: Holding, having: &[(usize, &Value)]) -> bool {
    match holding {
        Holding::Part => true,
        Holding::Choice => {
            let shape = shape_of(root, field, having[0].1);
            shape.is_some()
                && having
                    .iter()
                    .all(|(_, value)| shape_of(root, field, value) == shape)
        }
        _ => false,
    }
}

/// Which of its several shapes `value` has.
fn shape_of(root: &Value, field: &Value, value: &Value) -> Option<usize> {
    match schema::kind(root, schema::non_null(root, field)) {
        SchemaKind::Union(variants) => {
            let of = schema::variant_of(&variants, value)?;
            variants.iter().position(|variant| variant.tag == of.tag)
        }
        SchemaKind::Choice(among) => among
            .iter()
            .position(|shape| schema::fits(root, shape, value))
            .filter(|at| Holding::of(root, among[*at]) == Holding::Part),
        _ => None,
    }
}

/// The things that have what holds the value at `path`.
fn reached(cx: &FormCx, several: &SeveralThings, path: &str) -> Vec<usize> {
    let edits = &cx.edits;
    let around = edits.in_some.iter().filter(|part| {
        path.strip_prefix(part.as_str())
            .is_some_and(|rest| rest.starts_with(['/', '~']))
    });
    let around: Vec<&String> = around.collect();
    (0..several.len())
        .filter(|&thing| several.own_place(thing, path).is_some())
        .filter(|&thing| {
            around
                .iter()
                .all(|part| several.held(thing, part).is_some())
        })
        .collect()
}

/// How the values `having`, held by some of `count` things, are told to differ.
fn mixed_words(
    cx: &FormCx,
    field: FieldOf,
    path: &str,
    having: &[(usize, &Value)],
    count: usize,
) -> String {
    let mut distinct: Vec<&Value> = Vec::new();
    for (_, value) in having {
        if !distinct.contains(value) {
            distinct.push(value);
        }
    }
    let shape = schema::non_null(cx.root, field.schema);
    let unit = crate::does::unit_at(cx, field.schema, path);
    let number = |value: &Value| match unit {
        Some(unit) => unit.said(value).as_f64(),
        None => value.as_f64(),
    };
    let numbers: Option<Vec<f64>> = distinct.iter().map(|value| number(value)).collect();
    let mut said = match numbers {
        Some(numbers) if !numbers.is_empty() => {
            let least = numbers.iter().copied().fold(f64::INFINITY, f64::min);
            let most = numbers.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            let (low, high) = (words::figure(least), words::figure(most));
            if least == most {
                format!("mixed · {low}")
            } else {
                format!("mixed · {low}–{high}")
            }
        }
        _ if distinct.iter().all(|value| value.is_boolean()) => {
            let yes = having
                .iter()
                .filter(|(_, value)| **value == Value::Bool(true));
            let yes = yes.count();
            format!("mixed · {yes} yes, {} no", having.len() - yes)
        }
        _ => {
            let different = distinct.len();
            let one = distinct.len() == 1;
            match (
                Holding::of(cx.root, field.schema),
                schema::kind(cx.root, shape),
            ) {
                (Holding::List | Holding::Map | Holding::Given, _) => {
                    format!("mixed · {different} different lists")
                }
                (_, SchemaKind::Text) if schema::marker(shape).is_none() => {
                    format!("mixed · {different} different lines")
                }
                _ if one => "mixed".to_owned(),
                _ if crate::does::holds_a_formula(cx.root, field.schema) => {
                    format!("mixed · {different} different expressions")
                }
                _ => format!("mixed · {different} {}", in_the_plural(field.name)),
            }
        }
    };
    let without = count - having.len();
    if without > 0 {
        said.push_str(&format!(", {without} without"));
    }
    said
}

/// What several of what the field `name` holds are called, whose name may be a plural already.
fn in_the_plural(name: &str) -> String {
    let named = schema::title(name).to_lowercase();
    if named.ends_with('s') && !named.ends_with("ss") && !named.ends_with("us") {
        named
    } else {
        words::several(&named)
    }
}

impl FormCx<'_> {
    /// Has every one of the several things that has what is around `path` hold `value` there, or
    /// nothing.
    pub(crate) fn set_in_all(&mut self, path: &str, value: Option<&Value>) {
        let Some(several) = self.several.clone() else {
            return;
        };
        let list = path.rsplit_once('/').map_or("", |(list, _)| list);
        let row = several.matches_rows(list);
        for thing in reached(self, &several, path) {
            if several.held(thing, path) == value {
                continue;
            }
            if several.follows(thing, path) {
                self.edits.following += 1;
                continue;
            }
            let Some(own) = several.own_place(thing, path) else {
                continue;
            };
            if value.is_none() && row {
                self.take_row(&several, thing, &own);
                continue;
            }
            self.edits.writes.push(SeveralWrite {
                thing,
                pointer: own,
                value: value.cloned(),
            });
        }
    }

    fn take_row(&mut self, several: &SeveralThings, thing: usize, own: &str) {
        let Some((list, index)) = own.rsplit_once('/') else {
            return;
        };
        let held = several.things[thing].value.pointer(list);
        let mut held = held.and_then(Value::as_array).cloned().unwrap_or_default();
        if let Ok(index) = index.parse::<usize>()
            && index < held.len()
        {
            held.remove(index);
            self.edits.writes.push(SeveralWrite {
                thing,
                pointer: list.to_owned(),
                value: Some(Value::Array(held)),
            });
        }
    }

    /// Gives the part or the row at `path` to each of the several things that lacks it, as the first
    /// that has it states it.
    pub(super) fn add_to_all(&mut self, path: &str) {
        let Some(several) = self.several.clone() else {
            return;
        };
        let Some(value) = several.shown.pointer(&plain_pointer(path)) else {
            return;
        };
        if let Some((list, _)) = path.rsplit_once('/')
            && several.matches_rows(list)
        {
            let lacking: Vec<usize> = (0..several.len())
                .filter(|&thing| several.own_place(thing, path).is_none())
                .collect();
            self.append_to(list, value, &lacking);
            return;
        }
        for thing in reached(self, &several, path) {
            if several.held(thing, path).is_none() {
                self.edits.writes.push(SeveralWrite {
                    thing,
                    pointer: several.own_place(thing, path).unwrap_or_default(),
                    value: Some(value.clone()),
                });
            }
        }
    }

    /// Adds `row` to the list at `list` of each of `things`.
    pub(crate) fn append_to(&mut self, list: &str, row: &Value, things: &[usize]) {
        let Some(several) = self.several.clone() else {
            return;
        };
        for &thing in things {
            let Some(own) = several.own_place(thing, list) else {
                continue;
            };
            let held = several.held(thing, list).and_then(Value::as_array);
            let mut held = held.cloned().unwrap_or_default();
            held.push(row.clone());
            self.edits.writes.push(SeveralWrite {
                thing,
                pointer: own,
                value: Some(Value::Array(held)),
            });
        }
    }

    /// Has each of the several things hold at `path` what `rework` makes of what it holds there,
    /// passing over one that takes it from another of them.
    pub(crate) fn rework_in_all(&mut self, path: &str, rework: &dyn Fn(&Value) -> Value) {
        let Some(several) = self.several.clone() else {
            return;
        };
        for thing in reached(self, &several, path) {
            if let Some(held) = several.held(thing, path)
                && !several.follows(thing, path)
            {
                self.edits.writes.push(SeveralWrite {
                    thing,
                    pointer: several.own_place(thing, path).unwrap_or_default(),
                    value: Some(rework(held)),
                });
            }
        }
    }

    /// Works `typed`, as `+20%`, on the number each of the several things holds at `path`, as its
    /// page says it in `unit`, passing over one that takes it from another of them: why it can't
    /// be, where one would be refused.
    pub(crate) fn work_on_each(
        &mut self,
        path: &str,
        typed: &str,
        unit: Option<AmountUnit>,
        (bounds, whole): (&schema::Bounds, bool),
    ) -> Result<(), String> {
        let Some(several) = self.several.clone() else {
            return Ok(());
        };
        let mut edits = Vec::new();
        let (mut following, mut without_number) = (0, 0);
        for thing in reached(self, &several, path) {
            let Some(before) = several.held(thing, path) else {
                continue;
            };
            if several.follows(thing, path) {
                following += 1;
                continue;
            }
            let said = unit.map_or_else(|| before.clone(), |unit| unit.said(before));
            let Some(before) = said.as_f64() else {
                without_number += 1;
                continue;
            };
            let wanted = if whole { "a whole number" } else { "a number" };
            let number = number_typed(typed, Some(before), whole)
                .ok_or_else(|| format!("must be {wanted}"))?;
            if let Some(reason) = bounds.refuse(number) {
                return Err(format!("{before} would be {number}: {reason}"));
            }
            if number != before {
                let number = if whole {
                    Value::from(number as i64)
                } else {
                    Value::from(number)
                };
                edits.push(SeveralWrite {
                    thing,
                    pointer: several.own_place(thing, path).unwrap_or_default(),
                    value: Some(unit.map_or(number.clone(), |unit| unit.stated(&number))),
                });
            }
        }
        self.edits.worked = true;
        self.edits.writes.extend(edits);
        self.edits.following += following;
        self.edits.without_number += without_number;
        Ok(())
    }

    /// Tells that the several things held different values at `path`, all set to one now.
    pub(super) fn set_whole(&mut self, path: &str) {
        self.edits.whole.insert(plain_pointer(path));
    }

    /// Takes the change the form made at `path` of what it showed, `after` now, to every thing.
    pub(crate) fn reach_all(&mut self, path: &str, after: &Value) {
        let Some(several) = self.several.clone() else {
            return;
        };
        if self.edits.writes.is_empty() && !self.edits.worked {
            let place = plain_pointer(path);
            let (before, after) = (several.shown.pointer(&place), after.pointer(&place));
            self.reach_with(&place, before, after);
        }
    }

    fn reach_with(&mut self, path: &str, before: Option<&Value>, after: Option<&Value>) {
        let whole = self.edits.whole.contains(path);
        if !whole && before == after {
            return;
        }
        if let (false, Some(Value::Object(before)), Some(Value::Object(after))) =
            (whole, before, after)
        {
            let keys: HashSet<&String> = before.keys().chain(after.keys()).collect();
            for key in keys {
                let place = format!("{path}/{}", escape(key));
                self.reach_with(&place, before.get(key), after.get(key));
            }
            return;
        }
        self.set_in_all(path, after.filter(|after| !after.is_null()));
    }

    /// Tells that only some of the several things have the part at `path`, which is drawn next.
    pub(super) fn only_in_some(&mut self, path: &str) {
        self.edits.in_some.push(path.to_owned());
    }
}

/// Draws the fields of a row of a list at a place.
type RowBody<'b> = dyn FnMut(&mut Ui, &mut FormCx, &mut Value, &str) -> FormChange + 'b;

/// The rows of a list kept in no order that the several things hold apart: each once, with how
/// many have it, and the row that adds one to all of them.
pub(super) fn shared_rows(
    ui: &mut Ui,
    cx: &mut FormCx,
    item: &Value,
    held: &mut [Value],
    path: &str,
    body: &mut RowBody,
) -> FormChange {
    let Some(several) = cx.several.clone() else {
        return FormChange::default();
    };
    let mut changed = FormChange::default();
    let variants = schema::tagged_variants(cx.root, item);
    for (index, row) in held.iter_mut().enumerate() {
        let at = format!("{path}/{index}");
        let having = reached(cx, &several, &at).len();
        let of = reached(cx, &several, path).len();
        let kind = schema::variant_of(&variants, row);
        let keyed = schema::keyed_row(cx.root, item, row);
        let title = match (kind, keyed) {
            (Some(variant), _) => schema::title(&variant.tag),
            (None, Some((word, _))) => schema::title(word),
            (None, None) => schema::title(&noun_at(path)),
        };
        let said_by = kind.map(|variant| variant.schema);
        let about = said_by
            .or(keyed.map(|(_, held)| held))
            .and_then(schema::description);
        let said = format!("{having} of {of} have this");
        let some = having < of;
        let stands = if some {
            Standing::HeldBySome {
                said: said.clone(),
                mixed: None,
            }
        } else {
            Standing::Set { off: true }
        };
        let folds = cx.folds_at(&at);
        let open = !cx.state.folded.contains(&folds);
        let sentence = shared_sentence(cx, &several, item, (row, &at));
        let shown = FoldCard {
            id: egui::Id::new(("shared row", &folds)),
            title: &title,
            about: about.filter(|_| cx.room == FieldRoom::Page),
            sentence: &sentence,
            state: stands.state(),
            said: some.then_some(said.as_str()),
            open,
            marked: false,
            room: cx.room,
        }
        .show(
            ui,
            |_| {},
            |ui| {
                cx.within += 1;
                changed |= body(ui, cx, row, &at);
                cx.within -= 1;
            },
        );
        ui.add_space(4.0);
        if shown.turned {
            cx.state.turn(&folds, open);
        }
        let shown = FieldShown {
            rect: shown.rect,
            beside: shown.beside,
        };
        report(ui, cx, (&title, &stands, &at), Some(sentence), &shown);
        match shown.beside.act {
            Some(FieldAct::AddToAll) => {
                cx.add_to_all(&at);
                changed |= FormChange::at(&at);
            }
            Some(_) => {
                cx.set_in_all(&at, None);
                changed |= FormChange::at(&at);
            }
            None => {}
        }
    }
    changed
}

/// The row `row` at `at` in a sentence: only what all that have it say of it, and that the rest is
/// mixed, where they hold it apart.
fn shared_sentence(
    cx: &FormCx,
    several: &SeveralThings,
    item: &Value,
    (row, at): (&Value, &str),
) -> String {
    let mut agreed = row.clone();
    for thing in 0..several.len() {
        if let Some(other) = several.held(thing, at) {
            keep_alike(&mut agreed, other);
        }
    }
    let said = sentence(cx, item, &agreed);
    if agreed == *row {
        said
    } else {
        format!("{said} · mixed")
    }
}

/// Leaves in `value` only what `other` says too.
fn keep_alike(value: &mut Value, other: &Value) {
    if let (Value::Object(fields), Value::Object(others)) = (value, other) {
        fields.retain(|name, held| match (&mut *held, others.get(name)) {
            (Value::Object(_), Some(other)) => {
                keep_alike(held, other);
                true
            }
            (held, other) => other == Some(&*held),
        });
    }
}

/// The row that adds one more to the list at `path` of every one of the several things.
pub(super) fn add_row_to_all(
    ui: &mut Ui,
    cx: &mut FormCx,
    item_of: &Value,
    held: &[Value],
    path: &str,
) -> FormChange {
    let Some(several) = cx.several.clone() else {
        return FormChange::default();
    };
    let noun = noun_at(path);
    let adder = list_row::adder(ui, true, &schema::title(&noun));
    let wanted = adder.clicked();
    let Some(fresh) = fresh_once_asked(ui, cx, &adder, (item_of, held), path, wanted) else {
        return FormChange::default();
    };
    let all = reached(cx, &several, path);
    cx.append_to(path, &fresh, &all);
    FormChange::at(path)
}

/// A list the several things hold apart, which can only be replaced whole: by one that any of them
/// has, or by none.
pub(super) fn differing(
    ui: &mut Ui,
    cx: &mut FormCx,
    field: FieldOf,
    stands: &Standing,
    path: &str,
) -> FormChange {
    let Some(several) = cx.several.clone() else {
        return FormChange::default();
    };
    let said = match stands {
        Standing::Mixed { said } => said.clone(),
        Standing::HeldBySome { mixed, .. } => mixed.clone().unwrap_or_default(),
        _ => String::new(),
    };
    let title = schema::label(field.name, field.schema);
    let list_schema = schema::non_null(cx.root, field.schema);
    let mut lists: Vec<(&Value, Vec<String>)> = Vec::new();
    for thing in reached(cx, &several, path) {
        let Some(held) = several.held(thing, path) else {
            continue;
        };
        let name = super::name_of_thing(cx.project, &several.things[thing].path);
        match lists.iter_mut().find(|(list, _)| *list == held) {
            Some((_, names)) => names.push(name),
            None => lists.push((held, vec![name])),
        }
    }
    let mut replaced: Option<Option<Value>> = None;
    let shown = FieldRow {
        label: &title,
        about: super::about(cx.root, field.schema),
        state: match stands {
            Standing::HeldBySome { said, .. } => FieldState::HeldBySome { said },
            _ => FieldState::Mixed { said: None },
        },
        refused: None,
        width: None,
        room: cx.room,
    }
    .show(ui, |ui| {
        let button = controls::dropdown(ui, format!("{said} · replace…"));
        egui::Popup::menu(&button)
            .id(ui.id().with(path).with("replace"))
            .show(|ui| {
                ui.label(ui::face::small_faint(format!(
                    "One for all {}, in place of what each has",
                    several.len()
                )));
                for (list, names) in &lists {
                    let holds = sentence(cx, list_schema, list);
                    let line = format!("As {} has it: {holds}", names[0]);
                    let entry = menu::entry(ui, line).on_hover_text(names.join(", "));
                    if entry.clicked() {
                        replaced = Some(Some((*list).clone()));
                        ui.close();
                    }
                }
                if menu::entry(ui, "Nothing, in any of them").clicked() {
                    replaced = Some(None);
                    ui.close();
                }
            });
    });
    heading(cx, &title, shown.rect);
    report(ui, cx, (&title, stands, path), Some(said), &shown);
    match (replaced, shown.beside.act) {
        (Some(list), _) => {
            cx.set_in_all(path, list.as_ref());
            FormChange::at(path)
        }
        (None, Some(FieldAct::AddToAll)) => {
            cx.add_to_all(path);
            FormChange::at(path)
        }
        (None, Some(_)) => {
            cx.set_in_all(path, None);
            FormChange::at(path)
        }
        (None, None) => FormChange::default(),
    }
}

/// The value `json` holds at `pointer` once `value` is put there, or taken off.
pub(crate) fn put_at(json: &mut Value, pointer: &str, value: Option<Value>) {
    let Some((parent, key)) = pointer.rsplit_once('/') else {
        return;
    };
    if value.is_some() && json.pointer(parent).is_none_or(Value::is_null) {
        put_at(json, parent, Some(Value::Object(Map::new())));
    }
    let key = unescape(key);
    match (json.pointer_mut(parent), value) {
        (Some(Value::Object(fields)), Some(value)) => {
            fields.insert(key, value);
        }
        (Some(Value::Object(fields)), None) => {
            fields.shift_remove(&key);
        }
        (Some(Value::Array(items)), Some(value)) => {
            if let Some(held) = key.parse::<usize>().ok().and_then(|at| items.get_mut(at)) {
                *held = value;
            }
        }
        _ => {}
    }
}
