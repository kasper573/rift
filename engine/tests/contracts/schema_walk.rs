//! The fields a file of content may state, down to every value of them that holds no other, as its
//! type's schema tells them: which there are, and which of them a file states.

use std::collections::BTreeSet;

use serde_json::{Map, Value};

/// The fields of one type of file.
pub struct Fields {
    schema: Value,
    /// What the schema calls what is not walked into: a field that holds one is a value by itself.
    whole: &'static [&'static str],
}

impl Fields {
    pub fn of(schema: Value, whole: &'static [&'static str]) -> Fields {
        Fields { schema, whole }
    }

    /// Every field that holds no other.
    pub fn all(&self) -> BTreeSet<String> {
        let mut all = BTreeSet::new();
        self.tell(&self.schema, "", &mut all);
        all
    }

    pub fn stated(&self, file: &Value) -> BTreeSet<String> {
        let mut stated = BTreeSet::new();
        self.note(&self.schema, "", file, &mut stated);
        stated
    }

    fn tell(&self, schema: &Value, field: &str, all: &mut BTreeSet<String>) {
        let mut holds = false;
        for schema in self.ways(schema) {
            for (key, schema) in named(schema, "properties") {
                holds = true;
                self.tell(schema, &format!("{field}/{key}"), all);
            }
            for held in ["items", "additionalProperties"] {
                if let Some(schema) = schema.get(held).filter(|schema| schema.is_object()) {
                    holds = true;
                    self.tell(schema, &format!("{field}/*"), all);
                }
            }
        }
        if !holds {
            all.insert(field.to_owned());
        }
    }

    fn note(&self, schema: &Value, field: &str, value: &Value, stated: &mut BTreeSet<String>) {
        let mut holds = false;
        let ways = self.ways(schema).into_iter();
        for way in ways.filter(|way| self.fits(way, value)) {
            let properties = named(way, "properties");
            let more = way
                .get("additionalProperties")
                .filter(|more| more.is_object());
            for (key, value) in value.as_object().into_iter().flatten() {
                let own = properties.clone().find(|(name, _)| *name == key);
                let (schema, name) = match (own, more) {
                    (Some((_, schema)), _) => (schema, &**key),
                    (None, Some(schema)) => (schema, "*"),
                    (None, None) => continue,
                };
                holds = true;
                self.note(schema, &format!("{field}/{name}"), value, stated);
            }
            let items = way.get("items");
            for (items, value) in items.into_iter().flat_map(|items| {
                let values = value.as_array().into_iter().flatten();
                values.map(move |value| (items, value))
            }) {
                holds = true;
                self.note(items, &format!("{field}/*"), value, stated);
            }
        }
        if !holds {
            stated.insert(field.to_owned());
        }
    }

    /// Each way a value of `schema` may be: none for what is not walked into.
    fn ways<'s>(&'s self, schema: &'s Value) -> Vec<&'s Value> {
        let defined = named(&self.schema, "$defs");
        let is_whole = (defined.clone())
            .filter(|(name, _)| self.whole.contains(&&***name))
            .any(|(name, defined)| {
                let named = schema.get("$ref").and_then(Value::as_str);
                named.is_some_and(|named| named.ends_with(&format!("/{name}")))
                    || CHOICES.iter().any(|choice| {
                        defined.get(choice).is_some() && defined.get(choice) == schema.get(choice)
                    })
            });
        if is_whole {
            return Vec::new();
        }
        let refers = schema.get("$ref").and_then(Value::as_str);
        let refers = refers.and_then(|name| {
            let name = name.rsplit('/').next()?;
            defined.clone().find(|(defined, _)| *defined == name)
        });
        let choices = CHOICES
            .iter()
            .filter_map(|choice| schema.get(choice)?.as_array())
            .flatten()
            .chain(refers.map(|(_, schema)| schema));
        std::iter::once(schema)
            .chain(choices.flat_map(|schema| self.ways(schema)))
            .collect()
    }

    /// Whether `value` is of `way`, one way its schema has it be, as far as tells the ways apart.
    fn fits(&self, way: &Value, value: &Value) -> bool {
        let kind = match value {
            Value::Null => "null",
            Value::Bool(_) => "boolean",
            Value::Number(number) if number.is_f64() => "number",
            Value::Number(_) => "integer",
            Value::String(_) => "string",
            Value::Array(_) => "array",
            Value::Object(_) => "object",
        };
        let is = |told: &Value| told == kind || (told == "number" && kind == "integer");
        let of_kind = match way.get("type") {
            Some(Value::Array(kinds)) => kinds.iter().any(is),
            Some(told) => is(told),
            None => true,
        };
        let is_it = way.get("const").is_none_or(|word| word == value);
        // A file leaves out what its type's default states, so what a way asks for doesn't tell.
        let told_apart = value.as_object().is_none_or(|fields| {
            named(way, "properties").all(|(name, schema)| {
                let word = schema.get("const");
                word.is_none() || fields.get(name) == word
            })
        });
        of_kind && is_it && told_apart
    }
}

/// What a schema calls the ways a value may be.
const CHOICES: [&str; 3] = ["oneOf", "anyOf", "allOf"];

fn named<'s>(
    schema: &'s Value,
    of: &str,
) -> impl Iterator<Item = (&'s String, &'s Value)> + Clone + use<'s> {
    let named = schema.get(of).and_then(Value::as_object);
    named.into_iter().flat_map(Map::iter)
}
