use std::any::TypeId;
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::sync::{LazyLock, Mutex, PoisonError};

use engine::core::content::AssetKind;
use engine::core::content::load::TableShape;
use engine::core::content::{self, SchemaMark};
use engine::core::content::{
    Content, ContentFile, ContentScope, FileShape, fields_file, locate, parent_of, with_content,
};
use engine::core::math::Pos;
use engine::core::script::ComesTo;
use engine::core::units::Meters;
use engine::core::work::{Work, WorkKind, WorkStep, wait_for};
use engine::systems::area::Place;
use engine::systems::area::character_select;
use engine::systems::area::{self, Area, AreaDef, AreaModule, AreaWalk};
use engine::systems::registry;
use imbl::OrdSet;
use schemars::JsonSchema;
use serde_json::{Map, Value};

use ui::words;

use crate::does;
use crate::project::{Project, ProjectFiles};

pub struct SchemaShapes {
    pub tables: BTreeMap<String, TableShape>,
    /// The types with files of their own.
    pub order: Vec<String>,
    pub settings: Value,
    /// The shape of the file listing every row of the types too small for files of their own.
    pub rules: Value,
    /// The shape of one module of an area's or a saved group's scene.
    pub scene_module: Value,
}

impl SchemaShapes {
    /// The shapes of this build's content, which change only with the build: worked out once,
    /// by whoever reads them first, so holding them costs nothing.
    pub fn load() -> &'static LazyLock<SchemaShapes> {
        static SHAPES: LazyLock<SchemaShapes> = LazyLock::new(SchemaShapes::of_build);
        &SHAPES
    }

    fn of_build() -> SchemaShapes {
        let mut shapes = registry().shapes().clone();
        for table in &mut shapes.tables {
            unwrap_lines(&mut table.shape);
            crate::views::world::words::put(&table.table, &mut table.shape);
        }
        SchemaShapes {
            order: shapes
                .tables
                .iter()
                .filter(|table| !table.listed)
                .map(|table| table.table.clone())
                .collect(),
            tables: shapes
                .tables
                .into_iter()
                .map(|mut table| {
                    table.shape = table.own_shape();
                    (table.table.clone(), table)
                })
                .collect(),
            settings: unwrapped(shapes.settings.unwrap_or_default()),
            rules: unwrapped(shapes.rules),
            scene_module: shape_alone::<AreaModule>(),
        }
    }

    /// The kinds of module a scene can hold, each with its shape within `scene_module`.
    pub fn scene_variants(&self) -> Vec<SchemaVariant<'_>> {
        match kind(&self.scene_module, &self.scene_module) {
            SchemaKind::Union(variants) => variants,
            _ => Vec::new(),
        }
    }

    pub fn table(&self, name: &str) -> Option<&TableShape> {
        self.tables.get(name)
    }

    pub fn shape_of(&self, name: &str) -> &Value {
        static NULL: Value = Value::Null;
        self.tables.get(name).map_or(&NULL, |table| &table.shape)
    }
}

pub enum SchemaKind<'a> {
    Object,
    Array(&'a Value),
    Map(&'a Value),
    Union(Vec<SchemaVariant<'a>>),
    Choice(Vec<&'a Value>),
    Enum(Vec<String>),
    Const(&'a Value),
    Text,
    Integer,
    Number,
    Boolean,
    Null,
    Any,
}

pub struct SchemaVariant<'a> {
    pub field: String,
    pub tag: String,
    pub schema: &'a Value,
}

pub fn resolve<'a>(root: &'a Value, schema: &'a Value) -> &'a Value {
    if let Some(reference) = schema.get("$ref").and_then(Value::as_str)
        && let Some(pointer) = reference.strip_prefix('#')
        && let Some(at) = root.pointer(pointer)
    {
        return at;
    }
    schema
}

pub fn at_pointer<'a>(
    root: &'a Value,
    schema: &'a Value,
    value: &Value,
    pointer: &str,
) -> Option<&'a Value> {
    let mut schema = settle(root, schema, value);
    let mut value = value;
    for segment in pointer.split('/').skip(1) {
        let segment = locate::unescape(segment);
        let field = match kind(root, schema) {
            SchemaKind::Object => schema.get("properties")?.get(&segment)?,
            SchemaKind::Map(values) => values,
            SchemaKind::Array(items) => items,
            _ => return None,
        };
        value = match value {
            Value::Object(fields) => fields.get(&segment)?,
            Value::Array(items) => items.get(segment.parse::<usize>().ok()?)?,
            _ => return None,
        };
        schema = settle(root, field, value);
    }
    Some(schema)
}

/// The field `pointer` leads to within `value`, the object `root` describes, as whatever holds it
/// describes it rather than the shape its value has.
pub(crate) fn field_at<'a>(root: &'a Value, value: &Value, pointer: &str) -> Option<&'a Value> {
    let (within, name) = pointer.rsplit_once('/')?;
    let holds = at_pointer(root, root, value, within)?;
    match kind(root, holds) {
        SchemaKind::Map(values) => Some(values),
        _ => holds.get("properties")?.get(&*locate::unescape(name)),
    }
}

pub fn settle<'a>(root: &'a Value, schema: &'a Value, value: &Value) -> &'a Value {
    let schema = resolve(root, schema);
    match kind(root, schema) {
        SchemaKind::Union(variants) => variants
            .into_iter()
            .find(|variant| {
                value.get(&variant.field).and_then(Value::as_str) == Some(variant.tag.as_str())
            })
            .map_or(schema, |variant| variant.schema),
        SchemaKind::Choice(alternatives) => said_by_key(root, &alternatives, value)
            .or_else(|| {
                let fitting = alternatives
                    .into_iter()
                    .find(|alternative| fits(root, alternative, value));
                fitting.map(|alternative| resolve(root, alternative))
            })
            .unwrap_or(schema),
        _ => schema,
    }
}

/// The word the row `value` is written with and the shape of what it holds under it, where
/// `schema` describes rows that each say what they are by their one key.
pub fn keyed_row<'a>(
    root: &'a Value,
    schema: &'a Value,
    value: &Value,
) -> Option<(&'a String, &'a Value)> {
    let kinds = alternatives(non_null(root, schema));
    let keyed = |kind: &Value| only_field(resolve(root, kind)).is_some();
    if kinds.len() < 2 || !kinds.iter().all(keyed) {
        return None;
    }
    let fields = value.as_object().filter(|fields| fields.len() == 1)?;
    let word = fields.keys().next()?;
    let mut held = kinds
        .iter()
        .filter_map(|kind| only_field(resolve(root, kind)));
    held.find(|(name, _)| *name == word)
}

/// The one of `alternatives` that is told by the one field it can't be without, which `value`
/// holds, with the one value that field may have where it may have but one: what says by it what
/// it is is of that kind whatever it still lacks. Every other field of `value` is one it has.
fn said_by_key<'a>(
    root: &'a Value,
    alternatives: &[&'a Value],
    value: &Value,
) -> Option<&'a Value> {
    let fields = value.as_object().filter(|fields| !fields.is_empty())?;
    let is_said = |kind: &&'a Value| {
        let [word] = required(kind)[..] else {
            return false;
        };
        let has = |field: &String| !property(kind, field).is_null();
        let only = property(kind, word).get("const");
        let told = fields.get(word);
        told.is_some_and(|told| only.is_none_or(|only| only == told)) && fields.keys().all(has)
    };
    let kinds = alternatives.iter().copied().map(|kind| resolve(root, kind));
    let mut said = kinds.filter(is_said);
    said.next().filter(|_| said.next().is_none())
}

/// What an optional schema holds when it holds something: the one alternative beside null, its
/// own nesting left whole.
pub fn non_null<'a>(root: &'a Value, schema: &'a Value) -> &'a Value {
    let schema = resolve(root, schema);
    let Some(alternatives) = schema
        .get("anyOf")
        .or_else(|| schema.get("oneOf"))
        .and_then(Value::as_array)
    else {
        return schema;
    };
    let mut taken = alternatives
        .iter()
        .filter(|alternative| type_names(resolve(root, alternative)) != ["null"]);
    match (taken.next(), taken.next()) {
        (Some(only), None) if alternatives.len() > 1 => resolve(root, only),
        _ => schema,
    }
}

/// Whether the field `schema` describes may hold nothing at all.
pub fn takes_null(root: &Value, schema: &Value) -> bool {
    let schema = resolve(root, schema);
    let alternatives = schema.get("anyOf").or_else(|| schema.get("oneOf"));
    type_names(schema).contains(&"null")
        || (alternatives.and_then(Value::as_array).into_iter().flatten())
            .any(|alternative| type_names(resolve(root, alternative)) == ["null"])
}

/// The table and the few words a value is one of, where it is a thing of the table or a word: each
/// word with what it is called.
pub(crate) fn row_or_word<'a>(
    root: &'a Value,
    field: &'a Value,
) -> Option<(&'a str, Vec<(String, String)>)> {
    let SchemaKind::Choice(shapes) = kind(root, non_null(root, field)) else {
        return None;
    };
    let [words, row] = shapes.as_slice() else {
        return None;
    };
    let table = table_of(row)?;
    let SchemaKind::Enum(_) = kind(root, words) else {
        return None;
    };
    let words = words_of(root, words).into_iter();
    let shape = shapes[0];
    let called = words.map(|word| {
        let called = called(root, shape, &word);
        (word, called)
    });
    Some((table, called.collect()))
}

/// The table whose things `field` names, one alone or several in a list, where it holds no more than
/// names: either is written the one way.
pub(crate) fn names_several<'a>(root: &'a Value, field: &'a Value) -> Option<&'a str> {
    let schema = non_null(root, field);
    let of = |schema: &'a Value| table_of(resolve(root, schema));
    match kind(root, schema) {
        SchemaKind::Array(items) => SchemaMark::Ready.is_on(field).then(|| of(items))?,
        SchemaKind::Choice(shapes) => {
            let [one, several] = shapes.as_slice() else {
                return None;
            };
            let SchemaKind::Array(items) = kind(root, several) else {
                return None;
            };
            of(one).filter(|table| of(items) == Some(*table))
        }
        _ => None,
    }
}

/// The fields of a stack of things: which it is of, and how many.
pub(crate) struct StackShape<'a> {
    pub table: &'a str,
    /// What may stand in the place of a thing, each with what it is called.
    pub words: Vec<(String, String)>,
    pub thing: &'a str,
    pub count: &'a str,
}

impl<'a> StackShape<'a> {
    /// The fields `thing` and `count` of `object`, which has the shape.
    pub fn fields<'o>(&'o self, object: &'o Value) -> ((&'o str, &'o Value), (&'o str, &'o Value)) {
        let field = |name: &'o str| (name, property(object, name));
        (field(self.thing), field(self.count))
    }
}

/// How the entries of the list `field` name a thing each and how many of it, where they say no more.
pub(crate) fn stacks_of<'a>(root: &'a Value, field: &'a Value) -> Option<StackShape<'a>> {
    match kind(root, non_null(root, field)) {
        SchemaKind::Array(items) => stack_of(root, items),
        _ => None,
    }
}

/// How the object `field` names a thing and how many of it, where it says no more and each is
/// written out.
pub(crate) fn stack_of<'a>(root: &'a Value, field: &'a Value) -> Option<StackShape<'a>> {
    let shape = counted_of(root, field)?;
    let thing = property(non_null(root, field), shape.thing);
    table_of(non_null(root, thing)).is_some().then_some(shape)
}

/// The same for the entries of the list `field`, where a script may work out either.
pub(crate) fn all_counted_of<'a>(root: &'a Value, field: &'a Value) -> Option<StackShape<'a>> {
    match kind(root, non_null(root, field)) {
        SchemaKind::Array(items) => counted_of(root, items),
        _ => None,
    }
}

/// How the object `field` names a thing and how many of it, where it says no more. A script may
/// work out either.
fn counted_of<'a>(root: &'a Value, field: &'a Value) -> Option<StackShape<'a>> {
    let object = non_null(root, field);
    if !matches!(kind(root, object), SchemaKind::Object) {
        return None;
    }
    let fields = properties(object);
    let [(thing, of), (count, number)] = fields.as_slice() else {
        return None;
    };
    let (table, words) = does::field::thing_or_word(root, of)?;
    counts(root, number, of).then_some(StackShape {
        table,
        words,
        thing: thing.as_str(),
        count: count.as_str(),
    })
}

/// Whether the field `number`, which stands right after `thing`, is how many there are of what that
/// names.
pub(crate) fn counts(root: &Value, number: &Value, thing: &Value) -> bool {
    SchemaMark::Count.is_on(number) && does::field::thing_or_word(root, thing).is_some()
}

/// What one entry of the list `field` is.
pub(crate) fn item_of<'a>(root: &'a Value, field: &'a Value) -> Option<&'a Value> {
    match kind(root, non_null(root, field)) {
        SchemaKind::Array(items) => Some(resolve(root, items)),
        _ => None,
    }
}

/// What one number of `field` is, where it holds a number told at every step of something.
pub(crate) fn step_of<'a>(root: &'a Value, field: &'a Value) -> Option<Cow<'a, Value>> {
    let schema = non_null(root, field);
    if !SchemaMark::Steps.is_on(schema) {
        return None;
    }
    let shapes = schema.get("anyOf")?.as_array()?;
    shapes.first().map(|one| bounded(field, resolve(root, one)))
}

/// What a formula in the field `schema` describes comes to, where it says: a field that takes a
/// formula or something else says it of the formula.
pub(crate) fn comes_to(root: &Value, schema: &Value) -> Option<ComesTo> {
    let held = resolve(root, schema);
    (ComesTo::on(schema).or_else(|| ComesTo::on(held))).or_else(|| {
        alternatives(held)
            .iter()
            .find_map(|one| comes_to(root, one))
    })
}

/// The number `held` describes, bounded and told as the field that holds it says.
pub(crate) fn bounded<'a>(field: &Value, held: &'a Value) -> Cow<'a, Value> {
    let mut held = Cow::Borrowed(held);
    for mark in [SchemaMark::Least, SchemaMark::Above, SchemaMark::Share] {
        if let Some(bound) = mark.on(field)
            && !mark.is_on(&held)
        {
            mark.put(held.to_mut(), bound.clone());
        }
    }
    held
}

pub(crate) fn number_shorthand(root: &Value, field: &Value, number: f64) -> Option<String> {
    let number = words::figure(number);
    if SchemaMark::Unit.text_on(non_null(root, field)) == Some("%") {
        Some(format!("{number}%"))
    } else if SchemaMark::Count.is_on(field) {
        Some(format!("× {number}"))
    } else {
        None
    }
}

/// The schema of the field `name` of the object `schema` describes.
pub fn property<'a>(schema: &'a Value, name: &str) -> &'a Value {
    static NONE: Value = Value::Null;
    schema
        .get("properties")
        .and_then(|properties| properties.get(name))
        .unwrap_or(&NONE)
}

/// A short line of each field of `value`, the object `shape` describes within `root`: what a
/// folded card or a comparison shows of it.
pub fn lines_of(root: &Value, shape: &Value, value: &Value) -> String {
    let mut lines: Vec<String> = Vec::new();
    for (name, field) in value.as_object().into_iter().flatten() {
        if tag_of(shape).is_some_and(|(tag, _)| tag == *name) {
            continue;
        }
        let field_shape = property(shape, name);
        match field {
            Value::Array(items) => {
                let item_shape = match kind(root, non_null(root, field_shape)) {
                    SchemaKind::Array(items) => resolve(root, items),
                    _ => &Value::Null,
                };
                for item in items {
                    match item.as_object() {
                        Some(_) => lines.push(entry_cells(root, item_shape, item).join("  ")),
                        None => lines.push(item.to_string()),
                    }
                }
            }
            Value::Object(_) => lines.push(format!("{name} …")),
            other => lines.push(format!("{name} {}", cell(root, field_shape, other))),
        }
    }
    lines.join("\n")
}

fn entry_cells(root: &Value, shape: &Value, entry: &Value) -> Vec<String> {
    let fields = properties(settle(root, shape, entry));
    if fields.is_empty() {
        return entry
            .as_object()
            .into_iter()
            .flatten()
            .map(|(_, value)| cell(root, &Value::Null, value))
            .collect();
    }
    fields
        .into_iter()
        .filter_map(|(name, field)| match entry.get(name.as_str()) {
            Some(value) if !value.is_null() => Some(cell(root, field, value)),
            _ if SchemaMark::Count.is_on(field) => field
                .get("default")
                .map(|default| cell(root, field, default)),
            _ => SchemaMark::Blank.text_on(field).map(str::to_owned),
        })
        .collect()
}

fn cell(root: &Value, field: &Value, value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Number(number) => {
            let number = words::figure(number.as_f64().unwrap_or(0.0));
            if SchemaMark::Unit.text_on(non_null(root, field)) == Some("%") {
                format!("{number}%")
            } else {
                number
            }
        }
        other => other.to_string(),
    }
}

/// A few words of the fields of `value` that `shape`, which describes it within `root`, tells
/// of: each text as it is, each number in its unit, and each list by its length.
pub(crate) fn summary_of(root: &Value, shape: &Value, value: &Value) -> String {
    let mut parts = Vec::new();
    let fields = shape.get("properties");
    for (name, field) in value.as_object().into_iter().flatten() {
        if tag_of(shape).is_some_and(|(tag, _)| tag == *name) {
            continue;
        }
        if fields.is_some_and(|fields| fields.get(name).is_none()) {
            continue;
        }
        let of = property(shape, name);
        let called_so = || label(name, of).to_lowercase();
        match field {
            Value::String(text)
                if matches!(kind(root, non_null(root, of)), SchemaKind::Enum(_)) =>
            {
                parts.push(called(root, of, text));
            }
            Value::String(text) => parts.push(text.clone()),
            Value::Number(number) => {
                let number = number.as_f64().unwrap_or(0.0);
                parts.push(
                    number_shorthand(root, of, number)
                        .unwrap_or_else(|| format!("{} {}", called_so(), words::figure(number))),
                );
            }
            Value::Array(_) if cells(root, non_null(root, of)).is_some() => parts.push(called_so()),
            Value::Array(items) => parts.push(format!("{} {}", items.len(), called_so())),
            _ => {}
        }
        if parts.len() >= 3 {
            break;
        }
    }
    parts.join(" · ")
}

/// What leaving the field `schema` describes empty means, in words.
pub fn blank_words<'a>(root: &'a Value, schema: &'a Value) -> Option<&'a str> {
    SchemaMark::Blank
        .text_on(schema)
        .or_else(|| SchemaMark::Blank.text_on(non_null(root, schema)))
}

/// What the field `schema` describes holds where nothing says otherwise.
pub fn usual(schema: &Value) -> Option<&Value> {
    schema.get("default").filter(|usual| !usual.is_null())
}

/// The words `schema` lists to choose among.
pub fn words_of(root: &Value, schema: &Value) -> Vec<String> {
    let schema = resolve(root, schema);
    fn listed(schema: &Value) -> impl Iterator<Item = &str> {
        let words = schema.get("enum").and_then(Value::as_array);
        words.into_iter().flatten().filter_map(Value::as_str)
    }
    let alternatives = schema.get("oneOf").or_else(|| schema.get("anyOf"));
    let Some(alternatives) = alternatives.and_then(Value::as_array) else {
        return listed(schema).map(str::to_owned).collect();
    };
    alternatives
        .iter()
        .map(|alternative| resolve(root, alternative))
        .flat_map(|alternative| {
            let only = alternative.get("const").and_then(Value::as_str);
            only.into_iter().chain(listed(alternative))
        })
        .map(str::to_owned)
        .collect()
}

/// The title given to `word`, one of those `schema` lists.
fn titled<'a>(root: &'a Value, schema: &'a Value, word: &str) -> Option<&'a str> {
    let schema = non_null(root, schema);
    let alternatives = schema.get("oneOf").or_else(|| schema.get("anyOf"))?;
    let mut alternatives = alternatives.as_array()?.iter();
    let of_word = alternatives.find_map(|alternative| {
        let alternative = resolve(root, alternative);
        (alternative.get("const")?.as_str()? == word).then_some(alternative)
    });
    of_word?.get("title")?.as_str()
}

/// How few and how many numbers a colour that `schema` describes is written with.
pub(crate) fn channels(schema: &Value) -> (usize, usize) {
    let bound = |key: &str| schema.get(key).and_then(Value::as_u64);
    let most = bound("maxItems").map_or(4, |most| most.clamp(3, 4) as usize);
    let least = bound("minItems").map_or(most, |least| least.clamp(3, 4) as usize);
    (least, most)
}

/// Between which numbers one may be.
#[derive(Clone, Copy, Debug, Default)]
pub struct Bounds {
    least: Option<f64>,
    above: Option<f64>,
    most: Option<f64>,
    below: Option<f64>,
}

impl Bounds {
    pub fn of(schema: &Value) -> Bounds {
        let bound = |key: &str| schema.get(key).and_then(Value::as_f64);
        let refused = |mark: SchemaMark| mark.on(schema).and_then(Value::as_f64);
        Bounds {
            least: refused(SchemaMark::Least).or(bound("minimum")),
            above: refused(SchemaMark::Above).or(bound("exclusiveMinimum")),
            most: bound("maximum"),
            below: bound("exclusiveMaximum"),
        }
    }

    /// Why `number` can't be, when it can't.
    pub fn refuse(self, number: f64) -> Option<String> {
        let low = self.least.is_some_and(|least| number < least)
            || self.above.is_some_and(|above| number <= above);
        if let Some(above) = self.above.filter(|_| low) {
            return Some(format!("must be more than {above}"));
        }
        let high = self.most.is_some_and(|most| number > most)
            || self.below.is_some_and(|below| number >= below);
        if !low && !high {
            return None;
        }
        Some(match (self.least, self.most) {
            (Some(least), Some(most)) => format!("must be from {least} to {most}"),
            (Some(least), _) if low => format!("must be {least} or more"),
            (_, Some(most)) if high => format!("must be {most} or less"),
            _ => match self.below {
                Some(below) => format!("must be less than {below}"),
                None => "can't be that".to_owned(),
            },
        })
    }
}

/// Whether `schema` takes a single value, which naming it among choices already picks.
pub(crate) fn is_one_value(schema: &Value) -> bool {
    matches!(kind(schema, schema), SchemaKind::Enum(values) if values.len() == 1)
}

/// What a value of `schema` is called among others no tag tells it from.
pub fn told_as(schema: &Value) -> String {
    if let Some(title) = called_itself(schema) {
        return title.to_owned();
    }
    if let Some(table) = SchemaMark::Table.text_on(schema) {
        return title(table);
    }
    if let Some(marker) = marker(schema) {
        return title(marker.word());
    }
    match kind(schema, schema) {
        SchemaKind::Enum(ref values) if let [only] = values.as_slice() => return title(only),
        SchemaKind::Const(Value::String(only)) => return title(only),
        _ => {}
    }
    if let Some((_, tag)) = tag_of(schema) {
        return title(&tag);
    }
    // A shape that holds one value is told by what that value is called.
    if let [(only, _)] = properties(schema).as_slice() {
        return title(only);
    }
    if schema.get("oneOf").is_some() || schema.get("anyOf").is_some() {
        return "Expression".to_owned();
    }
    let types = type_names(schema);
    let named = types.iter().find(|name| **name != "null");
    match named.copied() {
        Some("integer") => "Whole number".to_owned(),
        Some("string") => "Text".to_owned(),
        Some("boolean") => "Yes or no".to_owned(),
        Some("array") => "List".to_owned(),
        Some(name) => title(name),
        None => "Nothing".to_owned(),
    }
}

/// Gives a new entry of a list whose name is blank one of its own, so it is valid as it lands and
/// can be told from its `siblings`.
pub(crate) fn name_newcomer(entry: &mut Value, siblings: &[Value], noun: &str) {
    let Some(name) = entry.get_mut("name").filter(|name| *name == "") else {
        return;
    };
    let taken = siblings
        .iter()
        .filter_map(|sibling| Some(sibling.get("name")?.as_str()?.to_owned()))
        .collect();
    *name = Value::String(crate::rows::free_name(noun, &taken));
}

pub fn kind<'a>(root: &'a Value, schema: &'a Value) -> SchemaKind<'a> {
    let schema = resolve(root, schema);
    if let Some(value) = schema.get("const") {
        return SchemaKind::Const(value);
    }
    if let Some(values) = schema.get("enum").and_then(Value::as_array) {
        return SchemaKind::Enum(
            values
                .iter()
                .filter_map(|value| value.as_str().map(str::to_owned))
                .collect(),
        );
    }
    let alternatives = schema
        .get("oneOf")
        .or_else(|| schema.get("anyOf"))
        .and_then(Value::as_array);
    if let Some(alternatives) = alternatives {
        let words_alone = alternatives.iter().all(|alternative| {
            let alternative = resolve(root, alternative);
            alternative.get("const").is_some_and(Value::is_string)
                || alternative.get("enum").is_some()
        });
        if words_alone {
            let words = words_of(root, schema).into_iter();
            return SchemaKind::Enum(words.collect());
        }
        let mut variants = Vec::new();
        let mut plain = Vec::new();
        for alternative in alternatives {
            collect_variants(root, alternative, &mut variants, &mut plain);
        }
        if !variants.is_empty() && plain.is_empty() {
            return SchemaKind::Union(variants);
        }
        if variants.is_empty() {
            return SchemaKind::Choice(plain);
        }
        let mut all = plain;
        all.extend(variants.into_iter().map(|variant| variant.schema));
        return SchemaKind::Choice(all);
    }
    let types = type_names(schema);
    let base = types.iter().find(|name| **name != "null").copied();
    match base {
        Some("object") => {
            if schema.get("properties").is_some() {
                SchemaKind::Object
            } else if let Some(values) = schema.get("additionalProperties")
                && values.is_object()
            {
                SchemaKind::Map(values)
            } else if let Some(patterns) =
                schema.get("patternProperties").and_then(Value::as_object)
                && let Some((_, values)) = patterns.iter().next()
            {
                SchemaKind::Map(values)
            } else {
                SchemaKind::Object
            }
        }
        Some("array") => SchemaKind::Array(schema.get("items").unwrap_or(&Value::Null)),
        Some("string") => SchemaKind::Text,
        Some("integer") => SchemaKind::Integer,
        Some("number") => SchemaKind::Number,
        Some("boolean") => SchemaKind::Boolean,
        Some("null") => SchemaKind::Null,
        _ => SchemaKind::Any,
    }
}

/// The values a list of `schema` holds, each by its place, when it holds the same few every time:
/// a moment and what holds then, or the three measures of a size.
pub fn cells<'a>(root: &'a Value, schema: &'a Value) -> Option<Vec<&'a Value>> {
    let schema = resolve(root, schema);
    if let Some(places) = schema.get("prefixItems").and_then(Value::as_array) {
        return Some(places.iter().collect());
    }
    let items = schema.get("items")?;
    let count = |bound: &str| schema.get(bound).and_then(Value::as_u64);
    let count = count("minItems").filter(|least| count("maxItems") == Some(*least))?;
    let number = matches!(kind(root, items), SchemaKind::Number | SchemaKind::Integer);
    let few = (2..=4).contains(&count);
    (number && few).then(|| vec![items; count as usize])
}

fn collect_variants<'a>(
    root: &'a Value,
    schema: &'a Value,
    variants: &mut Vec<SchemaVariant<'a>>,
    plain: &mut Vec<&'a Value>,
) {
    let schema = resolve(root, schema);
    if let Some(nested) = schema
        .get("oneOf")
        .or_else(|| schema.get("anyOf"))
        .and_then(Value::as_array)
        && schema.get("properties").is_none()
        && marker(schema).is_none()
        && !SchemaMark::Called.is_on(schema)
    {
        for alternative in nested {
            collect_variants(root, alternative, variants, plain);
        }
        return;
    }
    if let Some((field, tag)) = tag_of(schema) {
        variants.push(SchemaVariant { field, tag, schema });
    } else {
        plain.push(schema);
    }
}

/// The variants of a union flattened into an object of `schema`, which share its value: each
/// alternative fixes the same field, the tag, to a word of its own.
pub(crate) fn flattened_variants<'a>(root: &'a Value, schema: &'a Value) -> Vec<SchemaVariant<'a>> {
    schema.get("properties").map_or(Vec::new(), |_| {
        let Some(alternatives) = schema.get("oneOf").and_then(Value::as_array) else {
            return Vec::new();
        };
        let alternatives: Vec<&Value> = alternatives
            .iter()
            .map(|alternative| resolve(root, alternative))
            .collect();
        let tag_in = |alternative: &Value, field: &str| {
            Some(
                alternative
                    .get("properties")?
                    .get(field)?
                    .get("const")?
                    .as_str()?
                    .to_owned(),
            )
        };
        let Some(field) = alternatives.first().and_then(|first| {
            properties(first).into_iter().find_map(|(field, _)| {
                alternatives
                    .iter()
                    .all(|alternative| tag_in(alternative, field).is_some())
                    .then(|| field.clone())
            })
        }) else {
            return Vec::new();
        };
        alternatives
            .into_iter()
            .filter_map(|schema| {
                Some(SchemaVariant {
                    tag: tag_in(schema, &field)?,
                    field: field.clone(),
                    schema,
                })
            })
            .collect()
    })
}

/// The tagged variants among the alternatives `schema` is, within `root`.
pub fn tagged_variants<'a>(root: &'a Value, schema: &'a Value) -> Vec<SchemaVariant<'a>> {
    match kind(root, schema) {
        SchemaKind::Union(variants) => variants,
        SchemaKind::Choice(alternatives) => alternatives
            .into_iter()
            .filter_map(|schema| {
                let (field, tag) = tag_of(schema)?;
                Some(SchemaVariant { field, tag, schema })
            })
            .collect(),
        _ => Vec::new(),
    }
}

pub fn tag_of(schema: &Value) -> Option<(String, String)> {
    let properties = schema.get("properties")?.as_object()?;
    for field in ["type", "event"] {
        if let Some(tag) = properties.get(field).and_then(|p| p.get("const")?.as_str()) {
            return Some((field.to_owned(), tag.to_owned()));
        }
    }
    None
}

pub fn is_optional(schema: &Value) -> bool {
    type_names(schema).contains(&"null")
        || schema
            .get("anyOf")
            .and_then(Value::as_array)
            .is_some_and(|alternatives| {
                alternatives
                    .iter()
                    .any(|alternative| type_names(alternative) == vec!["null"])
            })
}

pub fn fits(root: &Value, schema: &Value, value: &Value) -> bool {
    let schema = resolve(root, schema);
    if let Some(constant) = schema.get("const") {
        return constant == value;
    }
    if let Some(options) = schema.get("enum").and_then(Value::as_array) {
        return options.contains(value);
    }
    if let Some(alternatives) = schema
        .get("oneOf")
        .or_else(|| schema.get("anyOf"))
        .and_then(Value::as_array)
    {
        return alternatives
            .iter()
            .any(|alternative| fits(root, alternative, value));
    }
    if let (Some(table), Some(path)) = (SchemaMark::Table.text_on(schema), value.as_str())
        && content::table_of(path).is_some_and(|of| of != table)
    {
        return false;
    }
    let types = type_names(schema);
    if types.is_empty() {
        return true;
    }
    types.iter().any(|name| match *name {
        "null" => value.is_null(),
        "boolean" => value.is_boolean(),
        "integer" => value.is_i64() || value.is_u64(),
        "number" => value.is_number(),
        "string" => value.is_string(),
        "array" => value.is_array(),
        "object" => {
            value.is_object()
                && required(schema)
                    .iter()
                    .all(|name| value.get(name).is_some())
                && schema
                    .get("properties")
                    .and_then(Value::as_object)
                    .is_none_or(|properties| {
                        properties
                            .iter()
                            .filter(|(name, _)| value.get(*name).is_some())
                            .all(|(name, field)| fits(root, field, &value[name]))
                    })
        }
        _ => true,
    })
}

pub(crate) fn type_names(schema: &Value) -> Vec<&str> {
    match schema.get("type") {
        Some(Value::String(name)) => vec![name.as_str()],
        Some(Value::Array(names)) => names.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    }
}

/// The shapes `schema` says it is one of, as it states them: none where it is one shape.
pub fn alternatives(schema: &Value) -> &[Value] {
    schema
        .get("oneOf")
        .or_else(|| schema.get("anyOf"))
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

/// The one field of `schema`, where it is an object of exactly one.
pub fn only_field(schema: &Value) -> Option<(&String, &Value)> {
    match properties(schema).as_slice() {
        [only] => Some(*only),
        _ => None,
    }
}

pub fn properties(schema: &Value) -> Vec<(&String, &Value)> {
    schema
        .get("properties")
        .and_then(Value::as_object)
        .map(|properties| properties.iter().collect())
        .unwrap_or_default()
}

/// Whether two fields hold the same, however each is described.
pub(crate) fn alike(one: &Value, other: &Value) -> bool {
    let undescribed = |field: &Value| {
        let mut field = field.clone();
        if let Some(said) = field.as_object_mut() {
            said.remove("description");
        }
        field
    };
    undescribed(one) == undescribed(other)
}

pub fn required(schema: &Value) -> Vec<&str> {
    schema
        .get("required")
        .and_then(Value::as_array)
        .map(|names| names.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default()
}

/// What is said of the field `schema` describes under its name, for one that is marked as needing
/// it.
pub fn explanation(schema: &Value) -> Option<&str> {
    SchemaMark::Explained.on(schema)?;
    let description = schema.get("description")?.as_str()?;
    Some(description.split("\n\n").next().unwrap_or(description))
}

pub fn marker(schema: &Value) -> Option<SchemaMark> {
    SchemaMark::first_on(schema)
}

/// Whether what `schema`, resolved, describes is words players read, styled by tags or not.
pub(crate) fn is_words(schema: &Value) -> bool {
    SchemaMark::Words.is_on(schema) || SchemaMark::Line.is_on(schema)
}

pub fn table_of(schema: &Value) -> Option<&str> {
    SchemaMark::Table.text_on(schema)
}

/// The table whose things a map's keys name, where they name any.
pub(crate) fn keyed_table(map: &Value) -> Option<&str> {
    table_of(map.get("propertyNames")?)
}

/// The kind of name a map's keys are, when they are names a body lists.
pub fn key_names(map: &Value) -> Option<crate::body_names::NameKind> {
    crate::body_names::kind_of_schema(map.get("propertyNames")?)
}

pub fn minimum(schema: &Value) -> Option<f64> {
    schema.get("minimum").and_then(Value::as_f64)
}

pub fn maximum(schema: &Value) -> Option<f64> {
    schema.get("maximum").and_then(Value::as_f64)
}

/// Where a fresh value is written, so a template names content and media that is there: the file
/// it goes in, and the files of the game around it.
#[derive(Clone, Copy)]
pub struct Nearby<'a> {
    pub files: &'a ProjectFiles,
    /// The file the value is written into, when it is known yet.
    pub from: Option<&'a str>,
    /// The game as it last loaded, whose maps say where a fresh place may stand.
    pub loaded: Option<&'a Content>,
}

impl<'a> Nearby<'a> {
    /// Values written into `from` in `project`.
    pub fn of(project: &'a Project, from: Option<&'a str>) -> Nearby<'a> {
        Nearby {
            files: &project.files,
            from,
            loaded: project.content.as_ref(),
        }
    }

    /// Values made for no game, naming nothing: what a catalogue of every kind of value reads.
    pub fn nowhere() -> Nearby<'static> {
        static NONE: LazyLock<ProjectFiles> = LazyLock::new(ProjectFiles::default);
        Nearby {
            files: &NONE,
            from: None,
            loaded: None,
        }
    }

    /// The same, for a value only its maker knows what it is of: it names no thing of the game, so
    /// each it needs is a gap to choose for.
    pub fn leaving_choices(self) -> Nearby<'a> {
        Nearby {
            files: Nearby::nowhere().files,
            ..self
        }
    }

    /// A place on the walkable cell nearest the corner of the area written into, or else of the
    /// area nearest the file written into: never in the character select scene, which is no
    /// place to be.
    fn place(&self) -> Option<Value> {
        let content = self.loaded?;
        let select = character_select::area(content).map(|area| area.path(content));
        let area = self
            .from
            .filter(|&from| Some(from) != select)
            .and_then(|from| content.by_path::<AreaDef>(from))
            .or_else(|| {
                let nearest = self.content_besides(AreaDef::TABLE, select.as_slice())?;
                content.by_path::<AreaDef>(&nearest)
            })?;
        let corner = Pos::new(0.0, 0.0);
        let at = stood_now(area::loaded(content, area)?, |walk| walk.nearest(corner))?;
        let place = Place::ground(area, at);
        with_content(ContentScope::of(content), || serde_json::to_value(place))
            .0
            .ok()
    }

    /// `place` moved to the walkable cell of its area nearest where it stands, as a place whose
    /// area changed starts.
    pub fn walkable(&self, place: &Value) -> Option<Value> {
        let content = self.loaded?;
        let scope = || ContentScope::of(content);
        let mut place: Place = with_content(scope(), || serde_json::from_value(place.clone()))
            .0
            .ok()?;
        let area = area::loaded(content, place.area)?;
        place.at = stood_now(area, |walk| walk.nearest(place.at))?;
        with_content(scope(), || serde_json::to_value(place)).0.ok()
    }

    /// The file of `table` nearest the file written into, by how far up their paths meet, or the
    /// first row the rules list of it.
    pub fn content(&self, table: &str) -> Option<String> {
        self.content_besides(table, &[])
    }

    /// Whether the game holds a file or a row of `table` besides the file written into.
    pub(crate) fn holds_content(&self, table: &str) -> bool {
        self.content(table).is_some()
    }

    /// The file or the row of `table` that `content` gives, but those `taken`.
    pub(crate) fn content_besides(&self, table: &str, taken: &[&str]) -> Option<String> {
        if registry().shape_of(table) == Some(FileShape::Row) {
            let rows = ContentScope::of(self.loaded?);
            let mut words = rows.files_named(table)?.paths().iter();
            return words.find(|word| !taken.contains(&word.as_str())).cloned();
        }
        let from = self.from.map(fields_file);
        let index = self.files.index();
        self.nearest(index.content.get(table)?, |path| {
            Some(fields_file(path)) != from && !taken.contains(&path)
        })
    }

    /// The file of `table` nearest the file written into of those that `fit`.
    pub(crate) fn content_that(&self, table: &str, fit: impl Fn(&str) -> bool) -> Option<String> {
        let from = self.from.map(fields_file);
        let index = self.files.index();
        self.nearest(index.content.get(table)?, |path| {
            Some(fields_file(path)) != from && fit(path)
        })
    }

    /// The first thing a body plays that a move or a gesture can ask it for.
    fn asked(&self) -> Option<String> {
        crate::body_names::first_asked(self.loaded?)
    }
    /// The media file of `kind` nearest the file written into.
    pub fn media(&self, kind: AssetKind) -> Option<String> {
        let index = self.files.index();
        self.nearest(&index.media, |path| AssetKind::of(path) == Some(kind))
    }

    /// The first of `paths` that `fits` in the folder of the file written into, or else in the
    /// closest folder above it that holds one.
    fn nearest(&self, paths: &OrdSet<String>, fits: impl Fn(&str) -> bool) -> Option<String> {
        let mut folder = self.from.map_or("", parent_of);
        loop {
            let within = match folder {
                "" => String::new(),
                folder => format!("{folder}/"),
            };
            let mut held =
                (paths.range(within.clone()..)).take_while(|path| path.starts_with(&within));
            if let Some(nearest) = held.find(|path| fits(path)) {
                return Some(nearest.clone());
            }
            if folder.is_empty() {
                return None;
            }
            folder = parent_of(folder);
        }
    }
}

/// Where a body stands in `area` that `find` finds, worked out as the form that was just pressed
/// asks: it writes the place on the frame of the press.
pub fn stood_now(
    area: &Area,
    find: impl FnOnce(&AreaWalk) -> Option<Pos<Meters>>,
) -> Option<Pos<Meters>> {
    wait_for(|off| find(&area.whole(off).walk()))
}

/// A fresh value of `schema`: its default, else its example, where leaving it out stands for
/// something no value of it says, or the least value of its shape, naming the content and
/// media nearest where it is written wherever it names some.
pub fn template(root: &Value, schema: &Value, nearby: Nearby) -> Value {
    let example = || schema.get("examples")?.get(0);
    let start = SchemaMark::Start.on(schema);
    let start = start.or_else(|| SchemaMark::Start.on(resolve(root, schema)));
    if let Some(start) = start.or_else(|| schema.get("default")).or_else(example) {
        return start.clone();
    }
    let fresh = match marker(resolve(root, schema)) {
        Some(SchemaMark::Place) => nearby.place(),
        Some(SchemaMark::Move | SchemaMark::Gesture) => nearby.asked().map(Value::String),
        _ => None,
    };
    if let Some(fresh) = fresh {
        return fresh;
    }
    let least = minimum(schema);
    let schema = resolve(root, schema);
    let least = least.or_else(|| minimum(schema)).unwrap_or(0.0);
    match kind(root, schema) {
        SchemaKind::Const(value) => value.clone(),
        SchemaKind::Enum(values) => Value::String(values.first().cloned().unwrap_or_default()),
        SchemaKind::Union(variants) => variants
            .first()
            .map(|variant| variant_template(root, variant, nearby))
            .unwrap_or(Value::Null),
        SchemaKind::Choice(alternatives) => alternatives
            .iter()
            .find(|alternative| !type_names(alternative).contains(&"null"))
            .map(|alternative| template(root, alternative, nearby))
            .unwrap_or(Value::Null),
        SchemaKind::Object => {
            let required = required(schema);
            let mut object = Map::new();
            for (name, field) in properties(schema) {
                if !required.contains(&name.as_str()) {
                    continue;
                }
                let value = template(root, field, nearby);
                // The game has none to name yet, so it is left as a gap for whoever fills it.
                if value == "" && names_a_file(resolve(root, field)) {
                    continue;
                }
                object.insert(name.clone(), value);
            }
            Value::Object(object)
        }
        SchemaKind::Array(_) if let Some(cells) = cells(root, schema) => {
            let cells = cells.into_iter();
            Value::Array(cells.map(|cell| template(root, cell, nearby)).collect())
        }
        SchemaKind::Array(items) => {
            let least = schema["minItems"].as_u64().unwrap_or(0);
            Value::Array((0..least).map(|_| template(root, items, nearby)).collect())
        }
        SchemaKind::Map(_) => Value::Object(Map::new()),
        SchemaKind::Text => Value::String(named(schema, nearby).unwrap_or_default()),
        SchemaKind::Integer => Value::from(least as i64),
        SchemaKind::Number => Value::from(least),
        SchemaKind::Boolean => Value::Bool(false),
        SchemaKind::Null | SchemaKind::Any => Value::Null,
    }
}

pub fn variant_template(root: &Value, variant: &SchemaVariant, nearby: Nearby) -> Value {
    let mut value = template(root, variant.schema, nearby);
    if let Some(object) = value.as_object_mut() {
        object.insert(variant.field.clone(), Value::String(variant.tag.clone()));
    }
    value
}

fn names_a_file(schema: &Value) -> bool {
    table_of(schema).is_some()
        || SchemaMark::Asset.text_on(schema).is_some()
        || SchemaMark::AssetFolder.is_on(schema)
}

/// The content or media file nearest where a text of `schema` is written, when it names one.
fn named(schema: &Value, nearby: Nearby) -> Option<String> {
    if let Some(table) = table_of(schema) {
        return nearby.content(table);
    }
    let kind = SchemaMark::Asset.text_on(schema)?;
    nearby.media(kind.parse().ok()?)
}

pub(crate) fn variant_of<'a>(
    variants: &'a [SchemaVariant<'a>],
    value: &Value,
) -> Option<&'a SchemaVariant<'a>> {
    variants.iter().find(|variant| {
        value
            .get(&variant.field)
            .and_then(Value::as_str)
            .is_some_and(|tag| tag == variant.tag)
    })
}

/// What the field `name`, which `schema` describes, is called on its page.
pub fn label(name: &str, schema: &Value) -> String {
    called_itself(schema).map_or_else(|| title(name), str::to_owned)
}

/// What `schema` says that what it describes is called.
pub(crate) fn called_itself(schema: &Value) -> Option<&str> {
    schema.get("title")?.as_str()
}

/// What `word`, one of those the values `schema` describes may be, is called.
pub fn called(root: &Value, schema: &Value, word: &str) -> String {
    let given = SchemaMark::Called
        .on(schema)
        .or_else(|| SchemaMark::Called.on(non_null(root, schema)));
    match given
        .and_then(|given| given.get(word))
        .and_then(Value::as_str)
    {
        Some(given) => words::capitalised(given),
        None => titled(root, schema, word).map_or_else(|| title(word), str::to_owned),
    }
}

pub fn title(name: &str) -> String {
    let mut out = String::new();
    for (index, part) in name.split('_').enumerate() {
        if index > 0 {
            out.push(' ');
        }
        let mut chars = part.chars();
        if let Some(first) = chars.next() {
            if index == 0 {
                out.extend(first.to_uppercase());
            } else {
                out.push(first);
            }
            out.push_str(chars.as_str());
        }
    }
    out
}

fn shape_alone<T: JsonSchema>() -> Value {
    let shape = engine::core::content::load::shape_settings()
        .into_generator()
        .into_root_schema_for::<T>();
    unwrapped(shape.to_value())
}

/// `schema` with each paragraph of its descriptions on one line: they are wrapped where they
/// are shown, not where their comments were.
fn unwrapped(mut schema: Value) -> Value {
    unwrap_lines(&mut schema);
    schema
}

fn unwrap_lines(schema: &mut Value) {
    match schema {
        Value::Object(fields) => {
            for (name, held) in fields {
                match held {
                    Value::String(words) if name == "description" => {
                        let paragraphs: Vec<String> = words
                            .split("\n\n")
                            .map(|paragraph| paragraph.replace('\n', " "))
                            .collect();
                        *words = paragraphs.join("\n\n");
                    }
                    _ if ["default", "examples", "const", "enum"].contains(&name.as_str()) => {}
                    held => unwrap_lines(held),
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(unwrap_lines),
        _ => {}
    }
}

/// Calls the field `name` of what lies at the path `of` within `shape`, the shape's own for `""`,
/// `title` on screen: whether there is such a field.
pub(crate) fn call_field(shape: &mut Value, of: &str, name: &str, title: &str) -> bool {
    let field = held_at(shape, of)
        .and_then(|held| held.get_mut("properties")?.get_mut(name)?.as_object_mut());
    field
        .map(|field| field.insert("title".to_owned(), title.into()))
        .is_some()
}

/// Calls the word `word` of those the field at the path `of` within `shape` lists `title` on
/// screen: whether it lists that word.
pub(crate) fn call_word(shape: &mut Value, of: &str, word: &str, title: &str) -> bool {
    listed_word(shape, of, word)
        .map(|listed| listed.insert("title".to_owned(), title.into()))
        .is_some()
}

fn listed_word<'a>(
    shape: &'a mut Value,
    of: &str,
    word: &str,
) -> Option<&'a mut Map<String, Value>> {
    held_at(shape, of).and_then(|held| {
        let key = ["oneOf", "anyOf"]
            .into_iter()
            .find(|key| held.get(key).is_some())?;
        held.get_mut(key)?
            .as_array_mut()?
            .iter_mut()
            .find(|choice| choice.get("const").and_then(Value::as_str) == Some(word))?
            .as_object_mut()
    })
}

/// Has no form show the field `name` of what lies at the path `of` within `shape`: whether there
/// was such a field.
pub(crate) fn leave_out(shape: &mut Value, of: &str, name: &str) -> bool {
    let Some(of) = held_at(shape, of) else {
        return false;
    };
    if let Some(required) = of.get_mut("required").and_then(Value::as_array_mut) {
        required.retain(|known| known.as_str() != Some(name));
    }
    let properties = of.get_mut("properties").and_then(Value::as_object_mut);
    properties.is_some_and(|properties| properties.shift_remove(name).is_some())
}

/// Marks the field `name` of what lies at the path `of` within `shape` with `mark`, holding
/// `with`: whether there is such a field.
pub(crate) fn mark_field(
    shape: &mut Value,
    of: &str,
    name: &str,
    mark: SchemaMark,
    with: Value,
) -> bool {
    let field = held_at(shape, of).and_then(|of| of.get_mut("properties")?.get_mut(name));
    field.is_some_and(|field| {
        mark.put(field, with);
        true
    })
}

/// What holds the fields or the words at the path of field names `of` within `shape`.
fn held_at<'a>(shape: &'a mut Value, of: &str) -> Option<&'a mut Value> {
    let mut held = entered(shape)?;
    for name in of.split('/').skip(1) {
        held = entered(held.get_mut("properties")?.get_mut(name)?)?;
    }
    Some(held)
}

/// `shape`, or what it holds where it is an optional or a list.
fn entered(shape: &mut Value) -> Option<&mut Value> {
    let null = |held: &Value| held.get("type").and_then(Value::as_str) == Some("null");
    let optional = ["anyOf", "oneOf"].into_iter().find_map(|key| {
        let among = shape.get(key)?.as_array()?;
        let stated = among.iter().position(|held| !null(held))?;
        (among.len() == 2 && among.iter().any(null)).then_some((key, stated))
    });
    if let Some((key, stated)) = optional {
        return entered(shape.get_mut(key)?.get_mut(stated)?);
    }
    if shape.get("items").is_some() {
        return entered(shape.get_mut("items")?);
    }
    Some(shape)
}

/// Has the field `name` of `shape`, which holds only what differs from something under it, hold
/// all of what `whole` describes: it keeps what is said of the field itself.
pub(crate) fn put_whole(shape: &mut Value, name: &str, whole: &Value) {
    let field = shape
        .get_mut("properties")
        .and_then(|fields| fields.get_mut(name))
        .and_then(Value::as_object_mut);
    let (Some(field), Some(whole)) = (field, whole.as_object()) else {
        return;
    };
    field.remove(SchemaMark::Over.key());
    for (key, value) in whole {
        let of_the_type = matches!(key.as_str(), "$schema" | "title" | "type");
        if key == "properties" || !of_the_type && !field.contains_key(key) {
            field.insert(key.clone(), value.clone());
        }
    }
}

/// The schema of `T` as the game reads it, made once per type.
pub fn of_type<T: schemars::JsonSchema + 'static>() -> &'static Value {
    if let Some(&made) = made_schemas().get(&TypeId::of::<T>()) {
        return made;
    }
    let mut schema = unwrapped(schema_of::<T>());
    crate::views::area::words::call(TypeId::of::<T>(), &mut schema);
    let schema: &'static Value = Box::leak(Box::new(schema));
    made_schemas().entry(TypeId::of::<T>()).or_insert(schema)
}

/// The schema of `T` as [`of_type`] makes it, once it is made: the first ask sets it making on
/// the view's task threads, as a big type's takes several frames' time, and finds none.
pub fn at_hand<T: schemars::JsonSchema + 'static>(work: &Work) -> Option<&'static Value> {
    if let Some(&made) = made_schemas().get(&TypeId::of::<T>()) {
        return Some(made);
    }
    MISSED.with_borrow_mut(|missed| missed.push(TypeId::of::<T>()));
    let first = making().insert(TypeId::of::<T>());
    if first {
        work.spawn(&MAKING_SCHEMAS, async {
            of_type::<T>();
            making().remove(&TypeId::of::<T>());
        })
        .detach();
    }
    None
}

static MAKING_SCHEMAS: WorkKind = WorkKind::new("Making forms", WorkStep::Preparing);

/// Waits until every schema [`at_hand`] found missing on this thread, since the last wait, is
/// made, telling whether there was any: a frame that showed a form without its schema is
/// followed by one that shows it.
pub fn wait_for_missed() -> bool {
    let missed = MISSED.take();
    while missed.iter().any(|kind| !made_schemas().contains_key(kind)) {
        std::thread::yield_now();
    }
    !missed.is_empty()
}

thread_local! {
    static MISSED: std::cell::RefCell<Vec<TypeId>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn making() -> std::sync::MutexGuard<'static, std::collections::HashSet<TypeId>> {
    static MAKING: LazyLock<Mutex<std::collections::HashSet<TypeId>>> =
        LazyLock::new(Mutex::default);
    MAKING.lock().unwrap_or_else(PoisonError::into_inner)
}

fn made_schemas() -> std::sync::MutexGuard<'static, HashMap<TypeId, &'static Value>> {
    static MADE: LazyLock<Mutex<HashMap<TypeId, &'static Value>>> = LazyLock::new(Mutex::default);
    MADE.lock().unwrap_or_else(PoisonError::into_inner)
}

fn schema_of<T: schemars::JsonSchema>() -> Value {
    let schema = schemars::generate::SchemaSettings::draft2020_12()
        .with(|settings| settings.inline_subschemas = true)
        .into_generator()
        .into_root_schema_for::<T>();
    serde_json::to_value(schema).expect("a schema is json")
}

/// Where `value`, a value of the type whose schema is `root`, holds a field whose schema carries
/// `mark`, as pointers into it.
pub fn marked_fields(root: &Value, value: &Value, mark: SchemaMark) -> Vec<String> {
    let mut found = Vec::new();
    collect_marked(root, root, value, mark, "", &mut found);
    found.sort();
    found.dedup();
    found
}

fn collect_marked(
    root: &Value,
    schema: &Value,
    value: &Value,
    mark: SchemaMark,
    pointer: &str,
    found: &mut Vec<String>,
) {
    let schema = resolve(root, schema);
    if mark.is_on(schema) {
        found.push(pointer.to_owned());
        return;
    }
    for (key, all) in [("oneOf", false), ("anyOf", false), ("allOf", true)] {
        for alternative in schema
            .get(key)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let alternative = resolve(root, alternative);
            let taken = match tag_of(alternative) {
                Some((field, tag)) => {
                    value.get(&field).and_then(Value::as_str) == Some(tag.as_str())
                }
                None => all || fits(root, alternative, value),
            };
            if taken {
                collect_marked(root, alternative, value, mark, pointer, found);
            }
        }
    }
    match value {
        Value::Object(fields) => {
            for (name, child) in fields {
                let field = schema
                    .get("properties")
                    .and_then(|properties| properties.get(name))
                    .or_else(|| {
                        schema
                            .get("additionalProperties")
                            .filter(|all| all.is_object())
                    })
                    .or_else(|| {
                        schema
                            .get("patternProperties")
                            .and_then(Value::as_object)
                            .and_then(|patterns| patterns.values().next())
                    });
                if let Some(field) = field {
                    let at = format!("{pointer}/{}", locate::escape(name));
                    collect_marked(root, field, child, mark, &at, found);
                }
            }
        }
        Value::Array(items) => {
            if let Some(item) = schema.get("items") {
                for (index, child) in items.iter().enumerate() {
                    collect_marked(
                        root,
                        item,
                        child,
                        mark,
                        &format!("{pointer}/{index}"),
                        found,
                    );
                }
            }
        }
        _ => {}
    }
}
