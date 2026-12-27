//! The fields a file of content may state, down to every value of them that holds no other, as its
//! type's schema tells them: which there are, which of them a file states, and what else each may
//! be.

use std::collections::BTreeSet;

use engine::core::content::table_of;
use serde_json::{Map, Value, json};

/// The fields of one type of file.
pub struct Fields {
    schema: Value,
    /// What the schema calls what is not walked into: a field that holds one is a value by itself.
    whole: &'static [&'static str],
}

/// A value a file states, or what holds some.
pub struct Place {
    /// Where the file states it.
    pub pointer: String,
    /// Which of the type's fields it is: the same for each entry of a list.
    pub field: String,
    /// Whether it holds no other.
    pub last: bool,
    /// What else its schema has it be.
    words: Vec<Value>,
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

    /// Every place of `file` that is one of the fields, those holding others among them.
    pub fn places(&self, file: &Value) -> Vec<Place> {
        let mut places = Vec::new();
        self.place(
            &self.schema,
            (String::new(), String::new()),
            file,
            &mut places,
        );
        places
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

    fn place(
        &self,
        schema: &Value,
        (pointer, field): (String, String),
        value: &Value,
        places: &mut Vec<Place>,
    ) {
        let ways = self.ways(schema);
        let words = (ways.iter())
            .flat_map(|way| {
                let listed = way.get("enum").and_then(Value::as_array);
                (way.get("const").into_iter()).chain(listed.into_iter().flatten())
            })
            .filter(|word| *word != value)
            .cloned()
            .collect();
        let mut last = true;
        for way in ways.into_iter().filter(|way| self.fits(way, value)) {
            let properties = named(way, "properties");
            let more = way
                .get("additionalProperties")
                .filter(|more| more.is_object());
            for (key, value) in value.as_object().into_iter().flatten() {
                let (schema, name) = match (properties.clone().find(|(name, _)| *name == key), more)
                {
                    (Some((_, schema)), _) => (schema, &**key),
                    (None, Some(schema)) => (schema, "*"),
                    (None, None) => continue,
                };
                last = false;
                let key = key.replace('~', "~0").replace('/', "~1");
                let at = (format!("{pointer}/{key}"), format!("{field}/{name}"));
                self.place(schema, at, value, places);
            }
            let Some(items) = way.get("items") else {
                continue;
            };
            for (index, value) in value.as_array().into_iter().flatten().enumerate() {
                last = false;
                let at = (format!("{pointer}/{index}"), format!("{field}/*"));
                self.place(items, at, value, places);
            }
        }
        places.push(Place {
            pointer,
            field,
            last,
            words,
        });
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

impl Place {
    /// What else `value`, which stands here, may be, among the files at `paths`: whoever reads the
    /// file tells which of them it takes.
    pub fn others<'p>(&self, value: &Value, paths: impl Iterator<Item = &'p String>) -> Vec<Value> {
        let mut others = self.words.clone();
        match value {
            Value::Bool(is) => others.push(json!(!is)),
            Value::Number(number) => match number.as_i64() {
                Some(whole) => others.extend([json!(whole + 1), json!(whole - 1)]),
                None => {
                    let number = number.as_f64().expect("a number");
                    others.extend([json!(number * 0.5 + 0.125), json!(number + 1.0)]);
                }
            },
            Value::String(named) => {
                let kind = |path: &str| {
                    let ends = path.rsplit_once('.').map(|(_, ends)| ends.to_owned());
                    table_of(path).map(str::to_owned).or(ends)
                };
                let of_its_kind = |path: &&String| {
                    named.contains('.') && kind(path) == kind(named) && *path != named
                };
                let things: BTreeSet<String> = paths
                    .map(|path| path.strip_suffix(".json").unwrap_or(path).to_owned())
                    .collect();
                others.extend(things.iter().filter(of_its_kind).cloned().map(Value::from));
                others.push(json!(format!("{named} so")));
            }
            Value::Null | Value::Array(_) | Value::Object(_) => {}
        }
        others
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
