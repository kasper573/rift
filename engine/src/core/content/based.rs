//! How a thing is read from more than its own file: what its type's default file states, under
//! what the thing it is based on states, under what it states itself.

use std::collections::BTreeMap;

use schemars::Schema;
use schemars::transform::{RecursiveTransform, Transform};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use strum::{EnumString, IntoStaticStr};

use super::locate::{escape, unescape};
use super::mark::SchemaMark;

/// How a value is laid over the same value of a lower layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, IntoStaticStr, EnumString)]
#[strum(serialize_all = "snake_case")]
pub enum How {
    /// Key by key: a key it leaves out keeps what the lower layer states.
    Group,
    /// Whole.
    Value,
}

/// Marks an object that only gathers values of whatever holds it, as a derive's `transform`.
pub fn laid_as_group(schema: &mut Schema) {
    mark(schema, How::Group);
}

/// Marks an object that is one value, as a derive's `transform`.
pub fn laid_as_value(schema: &mut Schema) {
    mark(schema, How::Value);
}

fn mark(schema: &mut Schema, how: How) {
    let word: &'static str = how.into();
    SchemaMark::Lays.set(schema, word);
}

/// Which things a field's value in a default file reaches: those that hold `holds` in `field`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DefaultFor {
    pub field: String,
    pub holds: Value,
}

impl DefaultFor {
    pub fn new(field: &str, holds: &str) -> DefaultFor {
        DefaultFor {
            field: field.to_owned(),
            holds: holds.into(),
        }
    }

    /// Marks a field's schema, as a derive's `transform`.
    pub fn marked(self) -> impl FnMut(&mut Schema) {
        let mark = serde_json::to_value(self).unwrap_or_default();
        SchemaMark::DefaultFor.with(mark)
    }

    /// Whether the default passes over the thing that holds `fields`. One that doesn't say yet
    /// takes it.
    fn passes_over(&self, fields: &Map<String, Value>) -> bool {
        fields
            .get(&self.field)
            .is_some_and(|held| *held != self.holds)
    }
}

/// One of the files a thing is read from, the lowest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Layer {
    /// The default file of the thing's type.
    Default,
    /// The thing it is based on.
    Base,
    /// Its own file.
    Own,
}

/// How the fields of a type are laid, worked out from its schema.
#[derive(Debug, Default)]
pub struct Lays {
    pub(super) fields: Vec<(String, Field)>,
    /// What each key holds that is a name of the designer's own.
    rest: Option<Box<Field>>,
    /// The fields of which only a thing can state one, and must state one at least.
    pub(super) either: Vec<String>,
    /// Every object the schema says neither way of, by its pointer and its type's name.
    pub(super) unsaid: Vec<(String, String)>,
    /// The schema of the whole type but for its words, which tells what a line of its lists must
    /// state. Groups leave it to the type they are in.
    pub(super) schema: Schema,
}

#[derive(Debug)]
pub(super) struct Field {
    /// How the fields of a group are laid, and nothing for a value.
    pub group: Option<Lays>,
    pub essential: bool,
    pub required: bool,
    /// Whether no file may take away what one under it states.
    kept: bool,
    /// Whether `null` is a value of the field rather than what takes one away.
    nullable: bool,
    /// Whether `null` states a value where the field may as well be left out.
    says_none: bool,
    /// Which things the default's value reaches, where it isn't all of them.
    default_for: Option<DefaultFor>,
    /// Whether it is itself said over something else's, so a `null` in it is said on to that.
    over: bool,
    /// Whether it only says how what the thing is based on is taken.
    pub(super) of_base: bool,
    pub holds: Holds,
    /// What a thing that lacks it is said to need, where its name doesn't say.
    pub lacked: Option<String>,
}

/// What a field holds, as far as leaving it empty and naming it in words ask.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Holds {
    One,
    List,
    Map,
}

impl Holds {
    pub(super) fn of(schema: &Schema) -> Holds {
        match () {
            () if is_type(schema, "array") => Holds::List,
            () if SchemaMark::AssetFolder.is_on(schema.as_value()) => Holds::List,
            () if map_values(schema).is_some() => Holds::Map,
            () => Holds::One,
        }
    }
}

impl Field {
    /// Whether the game loads without a value here.
    pub(super) fn may_go(&self) -> bool {
        !self.required && !self.essential && !self.kept && !self.says_none
    }

    /// Whether the default's value of the field isn't for the thing that holds `fields`.
    fn passed_over(&self, fields: &Map<String, Value>) -> bool {
        let reaches = self.default_for.as_ref();
        self.of_base || reaches.is_some_and(|reaches| reaches.passes_over(fields))
    }

    /// Whether `null` states that there is no value, whatever a lower layer says.
    pub(super) fn taken_by_null(&self) -> bool {
        self.may_go() || self.kept || !self.nullable
    }

    /// Whether `value` is a `null` that takes away what a thing can't be without.
    pub(super) fn must_not_be(&self, value: &Value) -> bool {
        value.is_null() && !self.may_go() && self.taken_by_null()
    }

    /// What states a value left at the type's own neutral one over a lower layer's.
    fn neutral(&self) -> Value {
        match (self.holds, &self.group) {
            (Holds::List, _) => Value::Array(Vec::new()),
            (Holds::Map, None) => Value::Object(Map::new()),
            _ => Value::Null,
        }
    }
}

impl Lays {
    /// How the type whose schema is `schema` is laid: the type itself is a group.
    pub fn of(mut schema: Schema) -> Lays {
        let group = Lays::group(&schema, &schema, "");
        // Kept for as long as the program runs, and no laying asks for a type's words.
        RecursiveTransform(without_words).transform(&mut schema);
        Lays { schema, ..group }
    }

    pub(super) fn field(&self, name: &str) -> Option<&Field> {
        self.fields
            .iter()
            .find(|(known, _)| known == name)
            .map(|(_, field)| field)
            .or(self.rest.as_deref())
    }

    /// Every field at any depth of groups only the thing itself or its base can state, by pointer.
    pub fn essentials(&self) -> Vec<String> {
        let either = |lays: &Lays| lays.either.clone();
        self.pointers_with(&|field| field.essential, &either)
    }

    /// Every field a default file must state, where it states the group that holds it.
    pub fn stated_by_default(&self) -> Vec<String> {
        self.pointers(&|field| field.required && !field.essential)
    }

    /// Every field that is a group, by pointer.
    pub fn groups(&self) -> Vec<String> {
        self.pointers(&|field| field.group.is_some())
    }

    /// Every value of `laid` that a file states whole, by pointer: all it holds but its groups.
    pub fn values(&self, laid: &Map<String, Value>) -> Vec<String> {
        let mut values = Vec::new();
        for (name, value) in laid {
            let pointer = under("", name);
            let group = self.field(name).and_then(|field| field.group.as_ref());
            match (group, value) {
                (Some(group), Value::Object(held)) => {
                    let inner = group.values(held).into_iter();
                    values.extend(inner.map(|inner| format!("{pointer}{inner}")));
                }
                _ => values.push(pointer),
            }
        }
        values
    }

    /// Every group `laid` holds, by pointer.
    pub fn groups_in(&self, laid: &Map<String, Value>) -> Vec<String> {
        let mut groups = Vec::new();
        for (name, value) in laid {
            let group = self.field(name).and_then(|field| field.group.as_ref());
            if let (Some(group), Value::Object(held)) = (group, value) {
                let pointer = under("", name);
                let inner = group.groups_in(held).into_iter();
                let inner: Vec<String> = inner.map(|inner| format!("{pointer}{inner}")).collect();
                groups.push(pointer);
                groups.extend(inner);
            }
        }
        groups
    }

    /// `own`, what a thing states over `lower`, without the value at `pointer`: what is laid under
    /// it shows there again. A group that states nothing more goes with it where one lies under.
    pub fn without(
        &self,
        own: &Map<String, Value>,
        lower: &Map<String, Value>,
        pointer: &str,
    ) -> Map<String, Value> {
        let mut left = own.clone();
        let mut segments = pointer.trim_start_matches('/').splitn(2, '/');
        let key = unescape(segments.next().unwrap_or_default());
        let Some(within) = segments.next() else {
            left.remove(&key);
            return left;
        };
        let group = self.field(&key).and_then(|field| field.group.as_ref());
        if let (Some(group), Some(Value::Object(held))) = (group, own.get(&key)) {
            let nothing = Map::new();
            let below = lower.get(&key).and_then(Value::as_object);
            let inner = group.without(held, below.unwrap_or(&nothing), within);
            if inner.is_empty() && below.is_some() {
                left.remove(&key);
            } else {
                left.insert(key, Value::Object(inner));
            }
        }
        left
    }

    fn pointers(&self, wanted: &dyn Fn(&Field) -> bool) -> Vec<String> {
        self.pointers_with(wanted, &|_| Vec::new())
    }

    /// Every field `wanted` at any depth of groups, and those `named` names of each group.
    fn pointers_with(
        &self,
        wanted: &dyn Fn(&Field) -> bool,
        named: &dyn Fn(&Lays) -> Vec<String>,
    ) -> Vec<String> {
        let named_here = named(self);
        let mut pointers = Vec::new();
        for (name, field) in &self.fields {
            let pointer = under("", name);
            let inner = (field.group.iter()).flat_map(|group| group.pointers_with(wanted, named));
            let inner: Vec<String> = inner.map(|inner| format!("{pointer}{inner}")).collect();
            if wanted(field) || named_here.contains(name) {
                pointers.push(pointer);
            }
            pointers.extend(inner);
        }
        pointers
    }

    fn group(schema: &Schema, root: &Schema, pointer: &str) -> Lays {
        let mut lays = Lays {
            either: SchemaMark::EitherOf
                .on(schema.as_value())
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|name| name.as_str().map(str::to_owned))
                .collect(),
            ..Lays::default()
        };
        let required: Vec<&str> = schema
            .get("required")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let properties = schema.get("properties").and_then(Value::as_object);
        for (name, property) in properties.into_iter().flatten() {
            let Ok(property) = <&Schema>::try_from(property) else {
                continue;
            };
            let at = under(pointer, name);
            let field = lays.read(property, root, &at, required.contains(&name.as_str()));
            lays.fields.push((name.clone(), field));
        }
        if let Some(rest) = map_values(schema) {
            let field = lays.read(rest, root, &under(pointer, "*"), false);
            lays.rest = Some(Box::new(field));
        }
        lays
    }

    fn read(&mut self, property: &Schema, root: &Schema, pointer: &str, required: bool) -> Field {
        let seen = Seen::of(property, root);
        let how = seen
            .marks
            .iter()
            .find_map(|schema| SchemaMark::Lays.text_on(schema.as_value()))
            .and_then(|word| word.parse::<How>().ok());
        let lacked = seen.lacked();
        let object = seen.schema.get("properties").is_some() || map_values(seen.schema).is_some();
        if how.is_none() && object {
            let named = seen.name.unwrap_or_else(|| "an unnamed object".to_owned());
            self.unsaid.push((pointer.to_owned(), named));
        }
        let mut group = (how == Some(How::Group)).then(|| Lays::group(seen.schema, root, pointer));
        if let Some(group) = &mut group {
            self.unsaid.append(&mut group.unsaid);
        }
        let marked = |mark: SchemaMark| {
            seen.marks
                .iter()
                .any(|schema| mark.is_on(schema.as_value()))
        };
        Field {
            group,
            essential: marked(SchemaMark::Essential),
            kept: marked(SchemaMark::Kept),
            required,
            nullable: seen.nullable,
            over: marked(SchemaMark::Over),
            of_base: marked(SchemaMark::OfBase),
            says_none: marked(SchemaMark::NoneSaid),
            default_for: seen
                .marks
                .iter()
                .find_map(|schema| SchemaMark::DefaultFor.on(schema.as_value()))
                .and_then(|mark| serde_json::from_value(mark.clone()).ok()),
            holds: Holds::of(seen.schema),
            lacked,
        }
    }
}

/// A property's schema with its references followed and what it may be besides `null`.
pub(super) struct Seen<'s> {
    pub schema: &'s Schema,
    /// Every schema passed through on the way, each of which may carry a mark.
    pub marks: Vec<&'s Schema>,
    nullable: bool,
    name: Option<String>,
}

impl<'s> Seen<'s> {
    pub fn of(schema: &'s Schema, root: &'s Schema) -> Seen<'s> {
        let mut seen = Seen {
            schema,
            marks: vec![schema],
            nullable: false,
            name: None,
        };
        while let Some(next) = seen.within(root) {
            seen.schema = next;
            seen.marks.push(next);
        }
        seen.nullable |= is_type(seen.schema, "null");
        seen
    }

    /// What the field is marked as being said to need.
    pub fn lacked(&self) -> Option<String> {
        self.marks
            .iter()
            .find_map(|schema| SchemaMark::Lacked.text_on(schema.as_value()))
            .map(str::to_owned)
    }

    fn within(&mut self, root: &'s Schema) -> Option<&'s Schema> {
        if let Some(reference) = self.schema.get("$ref").and_then(Value::as_str) {
            self.name = reference.rsplit('/').next().map(str::to_owned);
            let named = root.pointer(reference.strip_prefix('#')?)?;
            return <&Schema>::try_from(named).ok();
        }
        let choices = self.schema.get("anyOf")?.as_array()?;
        let (nulls, others): (Vec<&Schema>, Vec<&Schema>) = choices
            .iter()
            .filter_map(|choice| <&Schema>::try_from(choice).ok())
            .partition(|choice| is_type(choice, "null"));
        match (nulls.is_empty(), others.as_slice()) {
            (false, [only]) => {
                self.nullable = true;
                Some(only)
            }
            _ => None,
        }
    }
}

fn is_type(schema: &Schema, name: &str) -> bool {
    match schema.get("type") {
        Some(Value::String(only)) => only == name,
        Some(Value::Array(among)) => among.iter().any(|among| among == name),
        _ => false,
    }
}

/// The schema of what a map holds under keys its schema doesn't name.
pub(super) fn map_values(schema: &Schema) -> Option<&Schema> {
    let values = schema
        .get("additionalProperties")
        .filter(|values| values.is_object())
        .or_else(|| {
            let patterns = schema.get("patternProperties")?.as_object()?;
            patterns.values().next()
        })?;
    <&Schema>::try_from(values).ok()
}

pub(super) fn under(pointer: &str, key: &str) -> String {
    format!("{pointer}/{}", escape(key))
}

/// The files of one thing laid over one another, and which of them states what.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Laid {
    pub value: Map<String, Value>,
    pub from: Sources,
}

/// Which layer states each value of a laid thing, by pointer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sources {
    /// The layer of every value that isn't of the layer around it, the thing's own outermost.
    stated: BTreeMap<String, Layer>,
    /// Every value taken away, by the layer that takes it.
    taken: BTreeMap<String, Layer>,
    /// What the default file holds of each optional group that no thing asked for: switched off, for
    /// want of a value only the thing can state.
    waiting: BTreeMap<String, Map<String, Value>>,
}

impl Sources {
    /// The layer that states the value at `pointer`, or where nothing is there, the one that states
    /// what is around it.
    pub fn of(&self, pointer: &str) -> Layer {
        let mut at = pointer;
        loop {
            if let Some(layer) = self.stated.get(at) {
                return *layer;
            }
            match at.rfind('/') {
                Some(cut) => at = &at[..cut],
                None => return Layer::Own,
            }
        }
    }

    /// Tells that `layer` states the value at `pointer`.
    pub fn states(&mut self, pointer: String, layer: Layer) {
        self.stated.insert(pointer, layer);
    }

    /// Tells that nothing states the value at `pointer` any more.
    pub fn forget(&mut self, pointer: &str) {
        self.stated.remove(pointer);
    }

    /// The layer that takes the value at `pointer` away, where one does.
    pub fn taken_off(&self, pointer: &str) -> Option<Layer> {
        self.taken.get(pointer).copied()
    }
}

/// The layers of one group, the lowest first.
type Layered<'v> = Vec<(Layer, &'v Map<String, Value>)>;

impl Lays {
    /// `layers`, the fields each states, the lowest first, laid over one another.
    pub fn lay(&self, layers: Layered) -> Laid {
        let mut from = Sources::default();
        let value = self.lay_group(&layers, "", (Layer::Own, false), &mut from);
        Laid { value, from }
    }

    fn lay_group(
        &self,
        layers: &[(Layer, &Map<String, Value>)],
        pointer: &str,
        (around, over): (Layer, bool),
        from: &mut Sources,
    ) -> Map<String, Value> {
        let mut laid = Map::new();
        let mut keys: Vec<&String> = Vec::new();
        for key in layers.iter().flat_map(|(_, fields)| fields.keys()) {
            if !keys.contains(&key) {
                keys.push(key);
            }
        }
        for key in keys {
            let stated: Vec<(Layer, &Value)> = layers
                .iter()
                .rev()
                .filter_map(|(layer, fields)| Some((*layer, fields.get(key)?)))
                .collect();
            let at = under(pointer, key);
            let (layer, top) = stated[0];
            let field = self.field(key);
            let goes = field.is_some_and(|field| {
                let over_none = stated[1..].iter().all(|(_, under)| under.is_null());
                field.may_go() || field.kept && over_none
            });
            let over = over || field.is_some_and(|field| field.over);
            if top.is_null() && goes && !over {
                from.taken.insert(at, layer);
                continue;
            }
            if layer != around {
                from.stated.insert(at.clone(), layer);
            }
            let group = field.and_then(|field| Some((field, field.group.as_ref()?)));
            let Some((field, group)) = group.filter(|_| top.is_object()) else {
                laid.insert(key.clone(), top.clone());
                continue;
            };
            let mut inner: Layered = stated
                .iter()
                .map_while(|(layer, value)| Some((*layer, value.as_object()?)))
                .collect();
            inner.reverse();
            let asked = inner.iter().any(|(layer, _)| *layer != Layer::Default);
            let value = group.lay_group(&inner, &at, (layer, over), from);
            if !asked && field.may_go() && group.lacks_essential(&value) {
                from.waiting.insert(at, value);
            } else {
                laid.insert(key.clone(), Value::Object(value));
            }
        }
        self.pass_over(&mut laid, pointer, around, from);
        laid
    }

    /// Leaves out of `laid` each value only the default file states that isn't for such a thing.
    fn pass_over(
        &self,
        laid: &mut Map<String, Value>,
        pointer: &str,
        around: Layer,
        from: &mut Sources,
    ) {
        for (key, field) in &self.fields {
            let at = under(pointer, key);
            let layer = from.stated.get(&at).copied().unwrap_or(around);
            if layer == Layer::Default && field.passed_over(laid) && laid.remove(key).is_some() {
                from.stated.remove(&at);
            }
        }
    }

    /// What of `lower`, the files under a thing's own laid over one another, lies under the thing
    /// laid as `thing`: all but what the default file says for things of another sort.
    pub fn reaching(&self, lower: Laid, thing: &Map<String, Value>) -> Laid {
        let Laid {
            mut value,
            mut from,
        } = lower;
        self.keep_reaching(&mut value, thing, "", &mut from);
        Laid { value, from }
    }

    fn keep_reaching(
        &self,
        lower: &mut Map<String, Value>,
        thing: &Map<String, Value>,
        pointer: &str,
        from: &mut Sources,
    ) {
        for (key, field) in &self.fields {
            let at = under(pointer, key);
            if from.of(&at) == Layer::Default && field.passed_over(thing) {
                if lower.remove(key).is_some() {
                    from.forget(&at);
                }
            } else if let Some(group) = &field.group
                && let Some(Value::Object(below)) = lower.get_mut(key)
                && let Some(Value::Object(held)) = thing.get(key)
            {
                group.keep_reaching(below, held, &at, from);
            }
        }
    }

    /// Whether `value` lacks a value only a thing can state, in it or in a group it can't be
    /// without.
    fn lacks_essential(&self, value: &Map<String, Value>) -> bool {
        self.lacks_either(value).is_some()
            || self.fields.iter().any(|(name, field)| {
                let held = value.get(name);
                match (&field.group, held) {
                    (_, None) => field.essential,
                    (Some(group), Some(Value::Object(held))) => group.lacks_essential(held),
                    _ => false,
                }
            })
    }

    /// The first of the fields a thing must state one of, where `value` holds none of them.
    pub(super) fn lacks_either(&self, value: &Map<String, Value>) -> Option<&str> {
        let held = self.either.iter().any(|name| value.contains_key(name));
        self.either.first().filter(|_| !held).map(String::as_str)
    }

    /// What a thing states of its own for it to be laid as `after`, where `own` is what it states
    /// now, `lower` what is laid under it, and `before`, where it reads, how the two are laid now:
    /// it goes on stating all it states, even what is stated alike under it, and states what
    /// changed, a value its default has only for things of another sort among it.
    pub fn own_after(
        &self,
        own: &Map<String, Value>,
        lower: &Laid,
        before: Option<&Map<String, Value>>,
        after: &Map<String, Value>,
    ) -> Map<String, Value> {
        let waiting = &lower.from.waiting;
        self.own_within((own, &lower.value), before, after, ("", waiting))
    }

    /// [`Lays::own_after`] of the group at `pointer`, `waiting` what the default file holds of each
    /// group that is switched off until a thing asks for it.
    fn own_within(
        &self,
        (own, lower): (&Map<String, Value>, &Map<String, Value>),
        before: Option<&Map<String, Value>>,
        after: &Map<String, Value>,
        (pointer, waiting): (&str, &BTreeMap<String, Map<String, Value>>),
    ) -> Map<String, Value> {
        let mut result = Map::new();
        for key in self.ordered(after, own, lower) {
            let at = under(pointer, key);
            let field = self.field(key);
            let (stated, below) = (own.get(key), lower.get(key));
            let was = before.and_then(|before| before.get(key));
            let group = field.and_then(|field| field.group.as_ref());
            match (after.get(key), stated) {
                (Some(Value::Object(after)), None | Some(Value::Object(_)))
                    if let Some(group) = group
                        && below.is_none()
                        && let Some(waited) = waiting.get(&at) =>
                {
                    let nothing = Map::new();
                    let inner = group.own_within(
                        (
                            stated.and_then(Value::as_object).unwrap_or(&nothing),
                            waited,
                        ),
                        Some(was.and_then(Value::as_object).unwrap_or(waited)),
                        after,
                        (&at, waiting),
                    );
                    result.insert(key.clone(), Value::Object(inner));
                }
                (Some(Value::Object(after)), _)
                    if let Some(group) = group
                        && let Some(Value::Object(below)) = below
                        && !stated.is_some_and(|stated| !stated.is_object()) =>
                {
                    let nothing = Map::new();
                    let inner = group.own_within(
                        (stated.and_then(Value::as_object).unwrap_or(&nothing), below),
                        before.map(|_| was.and_then(Value::as_object).unwrap_or(&nothing)),
                        after,
                        (&at, waiting),
                    );
                    if stated.is_some() || !inner.is_empty() {
                        result.insert(key.clone(), Value::Object(inner));
                    }
                }
                (Some(Value::Object(after)), _)
                    if let Some(group) = group
                        && let Some(Value::Object(below)) = below =>
                {
                    let inner = group.difference(after, below, "", &|_| true);
                    result.insert(key.clone(), Value::Object(inner));
                }
                (Some(after), Some(_)) => {
                    result.insert(key.clone(), after.clone());
                }
                (Some(said), None) => {
                    // What the default says for things of another sort doesn't lie under this one.
                    let reaches = !field.is_some_and(|field| field.passed_over(after));
                    let under = was.or(below.filter(|_| reaches));
                    if !under.is_some_and(|under| alike(under, said)) {
                        result.insert(key.clone(), said.clone());
                    }
                }
                (None, Some(stated)) if was.is_none() => {
                    result.insert(key.clone(), stated.clone());
                }
                (None, _) => {
                    let gone = was.is_some() || before.is_none();
                    if gone
                        && below.is_some_and(|below| !below.is_null())
                        && let Some(field) =
                            field.filter(|field| field.may_go() && !field.passed_over(after))
                    {
                        result.insert(key.clone(), field.neutral());
                    }
                }
            }
        }
        result
    }

    /// `own` with its fields, and those of its groups, in the order the type has them, a key the type
    /// doesn't name after them.
    pub fn in_order(&self, own: Map<String, Value>) -> Map<String, Value> {
        let place = |key: &String| self.fields.iter().position(|(name, _)| name == key);
        let mut fields: Vec<(String, Value)> = own.into_iter().collect();
        fields.sort_by_key(|(key, _)| place(key).unwrap_or(self.fields.len()));
        let ordered = fields.into_iter().map(|(key, value)| {
            let group = self.field(&key).and_then(|field| field.group.as_ref());
            let value = match (group, value) {
                (Some(group), Value::Object(inner)) => Value::Object(group.in_order(inner)),
                (_, value) => value,
            };
            (key, value)
        });
        ordered.collect()
    }

    /// Every key of any of them, in the order `after` has its own, each other key after the one
    /// before it in the type.
    fn ordered<'v>(
        &'v self,
        after: &'v Map<String, Value>,
        own: &'v Map<String, Value>,
        lower: &'v Map<String, Value>,
    ) -> Vec<&'v String> {
        let mut keys: Vec<&String> = after.keys().collect();
        let place = |key: &String| self.fields.iter().position(|(name, _)| name == key);
        for key in own.keys().chain(lower.keys()) {
            if keys.contains(&key) {
                continue;
            }
            let before = place(key).and_then(|at| {
                self.fields[..at]
                    .iter()
                    .rev()
                    .find_map(|(name, _)| keys.iter().position(|known| *known == name))
            });
            match (place(key), before) {
                (Some(_), Some(before)) => keys.insert(before + 1, key),
                (Some(_), None) => keys.insert(0, key),
                (None, _) => keys.push(key),
            }
        }
        keys
    }

    /// What a thing laid as `laid` states of its own once it is based on the thing that is laid as
    /// `base` alone: each value unlike the base's, and that it lacks each one only the base has.
    /// Nothing, where the base has one no file may take away.
    pub fn based_on(&self, laid: &Laid, base: &Laid) -> Option<Map<String, Value>> {
        let held = self.fields.iter().any(|(name, field)| {
            field.kept && base.value.contains_key(name) && !laid.value.contains_key(name)
        });
        (!held).then(|| self.difference(&laid.value, &base.value, "", &|_| false))
    }

    /// What a thing laid as `laid` states of its own once it is based on nothing, where `default`
    /// is what its type's default file states: all that it or its base states.
    pub fn alone(&self, laid: &Laid, default: &Map<String, Value>) -> Map<String, Value> {
        let default = self.lay(vec![(Layer::Default, default)]);
        let mut laid = laid.clone();
        for (name, field) in &self.fields {
            if field.of_base {
                laid.value.remove(name);
            }
        }
        self.difference(&laid.value, &default.value, "", &|pointer| {
            laid.from.of(pointer) != Layer::Default
        })
    }

    /// What must be stated over `lower` for it to be laid as `laid`, and every value `kept` tells
    /// to state though it is the same.
    fn difference(
        &self,
        laid: &Map<String, Value>,
        lower: &Map<String, Value>,
        pointer: &str,
        kept: &dyn Fn(&str) -> bool,
    ) -> Map<String, Value> {
        let mut stated = Map::new();
        for (key, value) in laid {
            let at = under(pointer, key);
            let group = self.field(key).and_then(|field| field.group.as_ref());
            match (group, value, lower.get(key)) {
                (Some(group), Value::Object(value), Some(Value::Object(below))) => {
                    let inner = group.difference(value, below, &at, kept);
                    if !inner.is_empty() {
                        stated.insert(key.clone(), Value::Object(inner));
                    }
                }
                (_, value, below) => {
                    if kept(&at) || !below.is_some_and(|below| alike(below, value)) {
                        stated.insert(key.clone(), value.clone());
                    }
                }
            }
        }
        for key in lower.keys().filter(|key| !laid.contains_key(*key)) {
            let takes_off = |field: &Field| field.may_go() && !field.passed_over(laid);
            if self.field(key).is_some_and(takes_off) {
                stated.insert(key.clone(), Value::Null);
            }
        }
        stated
    }

    /// `default`, the fields of a default file, with each value it lacks as `other`, another
    /// default file of the type, states it. Nothing it states is touched.
    pub fn completed(
        &self,
        default: &Map<String, Value>,
        other: &Map<String, Value>,
    ) -> Map<String, Value> {
        let mut whole = default.clone();
        for (key, value) in other {
            let group = self.field(key).and_then(|field| field.group.as_ref());
            match (group, whole.get_mut(key), value) {
                (Some(group), Some(Value::Object(held)), Value::Object(value)) => {
                    *held = group.completed(held, value);
                }
                (_, Some(_), _) => {}
                (_, None, value) => {
                    whole.insert(key.clone(), value.clone());
                }
            }
        }
        whole
    }
}

/// Whether two values read alike, however each writes its numbers.
fn alike(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(a), Value::Number(b)) => a == b || a.as_f64() == b.as_f64(),
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| alike(a, b))
        }
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len()
                && a.iter()
                    .all(|(key, a)| b.get(key).is_some_and(|b| alike(a, b)))
        }
        _ => a == b,
    }
}

fn without_words(schema: &mut Schema) {
    schema.remove("title");
    schema.remove("description");
}
