//! A type's JSON Schema as a dump reads it: what every field of a value is, and what a field the
//! type leaves out of its files stands for.

use std::collections::{BTreeMap, BTreeSet};

use engine::core::content::locate::escape;
use engine::core::content::serial::json_of;
use engine::core::script::Fill;
use serde::Deserialize;
use serde::de::IgnoredAny;
use serde_json::{Map, Value};

/// The shape of the values of one type.
#[derive(Deserialize)]
pub struct Shape {
    #[serde(flatten)]
    root: Rules,
    #[serde(rename = "$defs", default)]
    definitions: BTreeMap<String, Schema>,
}

/// A place in a value, or in a shape, and what is wrong there.
#[derive(Debug)]
pub struct Misshapen {
    pub pointer: String,
    pub problem: String,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Schema {
    Always(bool),
    Rules(Box<Rules>),
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Rules {
    #[serde(rename = "$ref")]
    reference: Option<String>,
    #[serde(rename = "const")]
    constant: Option<Value>,
    #[serde(rename = "enum")]
    options: Option<Vec<Value>>,
    default: Option<Value>,
    #[serde(rename = "type")]
    types: Types,
    format: Option<String>,
    properties: BTreeMap<String, Schema>,
    required: BTreeSet<String>,
    additional_properties: Option<Schema>,
    /// Stated only of a map, whose keys these are: one it doesn't hold is none of its fields.
    property_names: Option<Schema>,
    pattern_properties: BTreeMap<String, Schema>,
    items: Option<Schema>,
    prefix_items: Vec<Schema>,
    unique_items: bool,
    one_of: Vec<Schema>,
    any_of: Vec<Schema>,
    all_of: Vec<Schema>,
    /// Whether its values hold only what differs from what they lie over, which says the rest.
    #[serde(rename = "x-over")]
    over: bool,
    /// Whether its values are conditions a file states by itself, of one character or of the sky.
    #[serde(rename = "x-condition")]
    condition: bool,
    #[serde(rename = "x-sky-condition")]
    sky_condition: bool,
}

/// The conditions a value states by itself, of one character or of the sky, as it is walked.
pub struct Conditions<'t> {
    /// The tree a condition is lowered to, or why it has none.
    tree: &'t (dyn Fn(&Value) -> Result<Value, String> + Sync),
    /// The tree of each one found, by where the value states it.
    pub found: BTreeMap<String, Value>,
}

impl<'t> Conditions<'t> {
    pub fn lowered_by(tree: &'t (dyn Fn(&Value) -> Result<Value, String> + Sync)) -> Self {
        Conditions {
            tree,
            found: BTreeMap::new(),
        }
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Types {
    One(Type),
    Several(Vec<Type>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Type {
    Null,
    Boolean,
    Integer,
    Number,
    String,
    Array,
    Object,
}

impl Shape {
    /// Every field of the shape a value may leave out without the shape saying what that stands
    /// for, and every one whose default is no value of it.
    pub fn unsaid(&self) -> Vec<Misshapen> {
        let mut found = Vec::new();
        self.unsaid_in(&self.root, "", &mut found);
        for (name, schema) in &self.definitions {
            self.unsaid_under(schema, &format!("/{name}"), &mut found);
        }
        found
    }

    /// `value`, a value of the shape as its type writes it, with every field the type left out
    /// there too, each number in the shortest text of its own width, and every set sorted by the
    /// text of its entries. Every condition it states by itself is found into `conditions`.
    pub fn whole(&self, value: &Value, conditions: &mut Conditions) -> Result<Value, Misshapen> {
        self.whole_under(&[], Some(&self.root), value, "", conditions)
    }

    fn whole_under(
        &self,
        schemas: &[&Schema],
        root: Option<&Rules>,
        value: &Value,
        pointer: &str,
        conditions: &mut Conditions,
    ) -> Result<Value, Misshapen> {
        if is_hole(value) {
            return Ok(value.clone());
        }
        let misshapen = |problem: String| Misshapen {
            pointer: pointer.to_owned(),
            problem,
        };
        let mut rules = Vec::new();
        let applying = root
            .map_or(Ok(()), |root| self.applying(root, value, &mut rules))
            .and_then(|()| {
                schemas
                    .iter()
                    .try_for_each(|schema| self.applying_of(schema, value, &mut rules))
            });
        applying.map_err(misshapen)?;
        if rules.iter().any(|rules| rules.over) {
            self.find_stated(&rules, value, pointer, conditions)?;
            return Ok(value.clone());
        }
        if states_condition(&rules, value) {
            let tree = (conditions.tree)(value).map_err(misshapen)?;
            conditions.found.insert(pointer.to_owned(), tree);
        }
        match value {
            Value::Object(fields) => self.whole_object(&rules, fields, pointer, conditions),
            Value::Array(entries) => self.whole_list(&rules, entries, pointer, conditions),
            Value::Number(number) => {
                let written = rules
                    .iter()
                    .find(|rules| rules.types.has(Type::Number))
                    .and_then(|rules| Some((rules, number.as_f64()?)))
                    .map(|(rules, wide)| match rules.format.as_deref() {
                        Some(SINGLE_WIDTH) => json_of(&(wide as f32)),
                        _ => json_of(&wide),
                    });
                match written {
                    Some(written) => written.map_err(|error| misshapen(error.to_string())),
                    None => Ok(value.clone()),
                }
            }
            _ => Ok(value.clone()),
        }
    }

    /// Finds into `conditions` every condition stated in `value`, which `rules` hold and which is
    /// written as it stands: one that holds only what differs from what it lies over.
    fn find_stated(
        &self,
        rules: &[&Rules],
        value: &Value,
        pointer: &str,
        conditions: &mut Conditions,
    ) -> Result<(), Misshapen> {
        let misshapen = |problem: String| Misshapen {
            pointer: pointer.to_owned(),
            problem,
        };
        if states_condition(rules, value) {
            let tree = (conditions.tree)(value).map_err(misshapen)?;
            conditions.found.insert(pointer.to_owned(), tree);
            return Ok(());
        }
        let parts: Vec<(String, Vec<&Schema>, &Value)> = match value {
            Value::Object(fields) => fields
                .iter()
                .map(|(name, part)| {
                    let declared: Vec<&Schema> = rules
                        .iter()
                        .filter_map(|rules| rules.properties.get(name))
                        .collect();
                    let schemas = if declared.is_empty() {
                        of_any_name(rules)
                    } else {
                        declared
                    };
                    (format!("{pointer}/{}", escape(name)), schemas, part)
                })
                .collect(),
            Value::Array(entries) => entries
                .iter()
                .enumerate()
                .map(|(index, part)| {
                    let schemas = rules
                        .iter()
                        .filter_map(|rules| rules.prefix_items.get(index).or(rules.items.as_ref()))
                        .collect();
                    (format!("{pointer}/{index}"), schemas, part)
                })
                .collect(),
            _ => Vec::new(),
        };
        for (at, schemas, part) in parts {
            let mut held = Vec::new();
            // What differs may be less than its type asks for, down to a null that takes a field
            // off, so a part its shape doesn't hold is left as it stands.
            let fits = schemas
                .into_iter()
                .all(|schema| self.applying_of(schema, part, &mut held).is_ok());
            if fits {
                self.find_stated(&held, part, &at, conditions)?;
            }
        }
        Ok(())
    }

    fn whole_object(
        &self,
        rules: &[&Rules],
        fields: &Map<String, Value>,
        pointer: &str,
        conditions: &mut Conditions,
    ) -> Result<Value, Misshapen> {
        let mut declared: BTreeMap<&str, Vec<&Schema>> = BTreeMap::new();
        for (name, schema) in rules.iter().flat_map(|rules| &rules.properties) {
            declared.entry(name).or_default().push(schema);
        }
        let of_any_name = of_any_name(rules);
        let mut whole = Map::new();
        for (name, value) in fields {
            let schemas = declared.get(name.as_str()).unwrap_or(&of_any_name);
            let at = format!("{pointer}/{}", escape(name));
            if schemas.is_empty() && !declared.is_empty() {
                return Err(Misshapen {
                    pointer: at,
                    problem: "is no field of its type".to_owned(),
                });
            }
            whole.insert(
                name.clone(),
                self.whole_under(schemas, None, value, &at, conditions)?,
            );
        }
        let is_map = rules.iter().any(|rules| rules.property_names.is_some());
        for (name, schemas) in declared {
            if is_map || fields.contains_key(name) {
                continue;
            }
            let at = format!("{pointer}/{}", escape(name));
            let left_out = self.left_out(&schemas).ok_or_else(|| Misshapen {
                pointer: at.clone(),
                problem: NO_DEFAULT.to_owned(),
            })?;
            whole.insert(
                name.to_owned(),
                self.whole_under(&schemas, None, &left_out, &at, conditions)?,
            );
        }
        Ok(Value::Object(whole))
    }

    fn whole_list(
        &self,
        rules: &[&Rules],
        entries: &[Value],
        pointer: &str,
        conditions: &mut Conditions,
    ) -> Result<Value, Misshapen> {
        let mut whole = Vec::new();
        for (index, entry) in entries.iter().enumerate() {
            let schemas: Vec<&Schema> = rules
                .iter()
                .filter_map(|rules| rules.prefix_items.get(index).or(rules.items.as_ref()))
                .collect();
            let at = format!("{pointer}/{index}");
            whole.push(self.whole_under(&schemas, None, entry, &at, conditions)?);
        }
        if rules.iter().any(|rules| rules.unique_items) {
            whole.sort_by_cached_key(Value::to_string);
        }
        Ok(Value::Array(whole))
    }

    /// Gathers every rule `value` is held to by `schema`: of its alternatives, the first the value
    /// fits, as the types read them.
    fn applying_of<'s>(
        &'s self,
        schema: &'s Schema,
        value: &Value,
        into: &mut Vec<&'s Rules>,
    ) -> Result<(), String> {
        match schema {
            Schema::Always(_) => Ok(()),
            Schema::Rules(rules) => self.applying(rules, value, into),
        }
    }

    fn applying<'s>(
        &'s self,
        rules: &'s Rules,
        value: &Value,
        into: &mut Vec<&'s Rules>,
    ) -> Result<(), String> {
        if !rules.types.hold(value) {
            return Err(format!("{value} is not of its type"));
        }
        into.push(rules);
        if let Some(defined) = self.defined(rules) {
            self.applying_of(defined, value, into)?;
        }
        for schema in &rules.all_of {
            self.applying_of(schema, value, into)?;
        }
        for alternatives in [&rules.one_of, &rules.any_of] {
            if alternatives.is_empty() {
                continue;
            }
            let taken = alternatives
                .iter()
                .find(|schema| self.fits(schema, value))
                .ok_or_else(|| format!("{value} is none of what it may be"))?;
            self.applying_of(taken, value, into)?;
        }
        Ok(())
    }

    fn fits(&self, schema: &Schema, value: &Value) -> bool {
        match schema {
            Schema::Always(fits) => *fits,
            Schema::Rules(rules) => is_hole(value) || self.fits_rules(rules, value),
        }
    }

    fn fits_rules(&self, rules: &Rules, value: &Value) -> bool {
        if rules.constant.as_ref().is_some_and(|only| only != value)
            || rules
                .options
                .as_ref()
                .is_some_and(|options| !options.contains(value))
            || !rules.types.hold(value)
        {
            return false;
        }
        let holds = match value {
            Value::Object(fields) => self.fits_object(rules, fields),
            Value::Array(entries) => rules
                .items
                .as_ref()
                .is_none_or(|items| entries.iter().all(|entry| self.fits(items, entry))),
            _ => true,
        };
        holds
            && self
                .defined(rules)
                .is_none_or(|schema| self.fits(schema, value))
            && rules.all_of.iter().all(|schema| self.fits(schema, value))
            && [&rules.one_of, &rules.any_of]
                .into_iter()
                .all(|any| any.is_empty() || any.iter().any(|schema| self.fits(schema, value)))
    }

    fn fits_object(&self, rules: &Rules, fields: &Map<String, Value>) -> bool {
        let closed = matches!(rules.additional_properties, Some(Schema::Always(false)));
        // The tag is judged before what lies deeper, so a tree is not walked once for every
        // variant each of its branches might be.
        rules.required.iter().all(|name| fields.contains_key(name))
            && fields
                .iter()
                .all(|(name, value)| match rules.properties.get(name) {
                    Some(schema) => self.may_be(schema, value),
                    None => !closed || !rules.pattern_properties.is_empty(),
                })
            && fields.iter().all(|(name, value)| {
                rules
                    .properties
                    .get(name)
                    .is_none_or(|schema| self.fits(schema, value))
            })
    }

    /// Whether `value` is not already ruled out by the one value `schema` allows.
    fn may_be(&self, schema: &Schema, value: &Value) -> bool {
        match schema {
            Schema::Always(_) => true,
            Schema::Rules(rules) => rules.constant.as_ref().is_none_or(|only| only == value),
        }
    }

    /// What a field of `schemas` stands for where its file leaves it out: its default, else null
    /// where it may be null, else the empty list or map.
    fn left_out(&self, schemas: &[&Schema]) -> Option<Value> {
        let mut rules = Vec::new();
        for schema in schemas {
            self.at_once(schema, &mut rules);
        }
        let default = rules.iter().find_map(|rules| rules.default.clone());
        let empty = |of: Type| {
            rules
                .iter()
                .any(|rules| rules.types.has(of) && rules.properties.is_empty())
        };
        default
            .or_else(|| {
                schemas
                    .iter()
                    .any(|schema| self.fits(schema, &Value::Null))
                    .then_some(Value::Null)
            })
            .or_else(|| empty(Type::Array).then(|| Value::Array(Vec::new())))
            .or_else(|| {
                let varies = rules
                    .iter()
                    .any(|rules| !rules.one_of.is_empty() || !rules.any_of.is_empty());
                (empty(Type::Object) && !varies).then(|| Value::Object(Map::new()))
            })
    }

    /// Gathers the rules `schema` holds any value to, whichever of its alternatives it is.
    fn at_once<'s>(&'s self, schema: &'s Schema, into: &mut Vec<&'s Rules>) {
        let Schema::Rules(rules) = schema else {
            return;
        };
        into.push(rules);
        for schema in self.defined(rules).into_iter().chain(&rules.all_of) {
            self.at_once(schema, into);
        }
    }

    fn defined(&self, rules: &Rules) -> Option<&Schema> {
        let name = rules.reference.as_deref()?.strip_prefix(DEFINITIONS)?;
        self.definitions.get(name)
    }

    fn unsaid_under(&self, schema: &Schema, pointer: &str, found: &mut Vec<Misshapen>) {
        if let Schema::Rules(rules) = schema {
            self.unsaid_in(rules, pointer, found);
        }
    }

    fn unsaid_in(&self, rules: &Rules, pointer: &str, found: &mut Vec<Misshapen>) {
        if rules.over {
            return;
        }
        for (name, schema) in &rules.properties {
            let at = format!("{pointer}/{}", escape(name));
            if rules.property_names.is_none() && !rules.required.contains(name) {
                let problem = match self.left_out(&[schema]) {
                    None => Some(NO_DEFAULT.to_owned()),
                    Some(value) if !self.fits(schema, &value) => {
                        Some(format!("its default {value} is no value of it"))
                    }
                    Some(_) => None,
                };
                found.extend(problem.map(|problem| Misshapen {
                    pointer: at.clone(),
                    problem,
                }));
            }
            self.unsaid_under(schema, &at, found);
        }
        let named = rules
            .additional_properties
            .iter()
            .chain(rules.pattern_properties.values());
        for schema in named.chain(&rules.items).chain(&rules.prefix_items) {
            self.unsaid_under(schema, &format!("{pointer}/*"), found);
        }
        for schema in rules
            .one_of
            .iter()
            .chain(&rules.any_of)
            .chain(&rules.all_of)
        {
            let at = match schema {
                Schema::Rules(variant) => format!("{pointer}{}", variant.tag()),
                Schema::Always(_) => pointer.to_owned(),
            };
            self.unsaid_under(schema, &at, found);
        }
    }
}

impl Rules {
    /// The one word a variant's tag may be, in brackets, for telling variants apart in a problem.
    fn tag(&self) -> String {
        self.properties
            .values()
            .find_map(|schema| match schema {
                Schema::Rules(rules) => rules.constant.as_ref()?.as_str(),
                Schema::Always(_) => None,
            })
            .map_or_else(String::new, |tag| format!("[{tag}]"))
    }
}

impl Default for Types {
    fn default() -> Types {
        Types::Several(Vec::new())
    }
}

impl Types {
    fn all(&self) -> &[Type] {
        match self {
            Types::One(only) => std::slice::from_ref(only),
            Types::Several(several) => several,
        }
    }

    fn has(&self, wanted: Type) -> bool {
        self.all().contains(&wanted)
    }

    fn hold(&self, value: &Value) -> bool {
        self.all().is_empty()
            || self.all().iter().any(|allowed| match allowed {
                Type::Null => value.is_null(),
                Type::Boolean => value.is_boolean(),
                Type::Integer => value.is_i64() || value.is_u64(),
                Type::Number => value.is_number(),
                Type::String => value.is_string(),
                Type::Array => value.is_array(),
                Type::Object => value.is_object(),
            })
    }
}

/// Whether `value` stands for one a script leaves to one of its variables, which every shape takes
/// in the place of a value of its own.
/// What `rules` hold a field to whose name they don't declare.
fn of_any_name<'s>(rules: &[&'s Rules]) -> Vec<&'s Schema> {
    rules
        .iter()
        .flat_map(|rules| {
            rules
                .additional_properties
                .iter()
                .chain(rules.pattern_properties.values())
        })
        .collect()
}

/// Whether `value`, which `rules` hold, is a condition a file states by itself.
fn states_condition(rules: &[&Rules], value: &Value) -> bool {
    let marked = |rules: &&Rules| rules.condition || rules.sky_condition;
    !value.is_null() && rules.iter().any(marked)
}

fn is_hole(value: &Value) -> bool {
    value.as_object().is_some_and(|fields| fields.len() == 1)
        && matches!(Fill::<IgnoredAny>::deserialize(value), Ok(Fill::Var { .. }))
}

const NO_DEFAULT: &str = "may be left out, but its type states no default";

/// How a schema names what it defines once and refers to.
const DEFINITIONS: &str = "#/$defs/";

/// The format of a number held in 32 bits, which holds it in fewer digits than a wider one would.
const SINGLE_WIDTH: &str = "float";
