use std::collections::HashMap;
use std::fmt;

use schemars::JsonSchema;
use schemars::generate::SchemaSettings;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::SchemaMark;
use super::load::ContentRegistry;

/// Eight hex digits of the hash over every row shape, so a folder states which engine shapes it
/// was written for.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(transparent)]
pub struct ContentVersion(pub String);

impl fmt::Display for ContentVersion {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.0)
    }
}

pub fn build() -> &'static str {
    env!("RIFT_BUILD")
}

/// Works the shapes out anew rather than through [`ContentRegistry::shapes`], which keeps them,
/// and with every subschema defined once rather than written out where it is used: a process that
/// wants only the version, as every game process does, holds them no longer than it takes to hash
/// them, and hashes each definition once.
pub fn compute(registry: &ContentRegistry) -> ContentVersion {
    let shapes = serde_json::to_value(registry.shapes_in(&SchemaSettings::draft2020_12()))
        .expect("shapes are json");
    let hash = Hashing::default().of(&shapes, None);
    ContentVersion(hash.to_hex()[..8].to_owned())
}

/// The hash of a shape as it reads with every reference written out where it is used, so neither
/// what a definition is called nor field order in Rust, a doc comment or an editor hint moves it:
/// keys sorted, prose and `x-` markers dropped, all but those that say how files are laid over one
/// another. A definition's hash is worked out once and stands for it wherever it is used; a
/// reference back into a definition it lies within is hashed as how many definitions out it leads.
#[derive(Default)]
struct Hashing {
    known: HashMap<*const Value, blake3::Hash>,
    within: Vec<*const Value>,
    /// The outermost of `within` a reference led back to since the definition being hashed began.
    reached: Option<usize>,
}

impl Hashing {
    /// The hash of `value`, its references resolved against `root`, the nearest schema around it
    /// that holds definitions.
    fn of<'a>(&mut self, value: &'a Value, root: Option<&'a Value>) -> blake3::Hash {
        match value {
            Value::Object(fields) => {
                let root = fields.contains_key(DEFINITIONS).then_some(value).or(root);
                let mut keys: Vec<&String> = fields
                    .keys()
                    .filter(|key| {
                        !matches!(
                            key.as_str(),
                            "title" | "description" | "$schema" | DEFINITIONS
                        ) && SchemaMark::of_key(key).is_none_or(SchemaMark::of_laying)
                    })
                    .collect();
                keys.sort_unstable();
                let mut hasher = blake3::Hasher::new();
                hasher.update(b"{");
                for key in keys {
                    let field = &fields[key];
                    let defined = (key == "$ref")
                        .then(|| field.as_str())
                        .flatten()
                        .and_then(|reference| root?.pointer(reference.strip_prefix('#')?));
                    let hash = match defined {
                        Some(definition) => self.definition(definition, root),
                        None => self.of(field, root),
                    };
                    hasher.update(&(key.len() as u64).to_le_bytes());
                    hasher.update(key.as_bytes());
                    hasher.update(hash.as_bytes());
                }
                hasher.finalize()
            }
            Value::Array(items) => {
                let mut hasher = blake3::Hasher::new();
                hasher.update(b"[");
                for item in items {
                    hasher.update(self.of(item, root).as_bytes());
                }
                hasher.finalize()
            }
            other => leaf(other),
        }
    }

    fn definition<'a>(&mut self, definition: &'a Value, root: Option<&'a Value>) -> blake3::Hash {
        let key: *const Value = definition;
        if let Some(at) = self.within.iter().position(|&within| within == key) {
            self.reached = Some(self.reached.map_or(at, |reached| reached.min(at)));
            let out = (self.within.len() - at).to_string();
            return blake3::hash(format!("recursion {out}").as_bytes());
        }
        if let Some(known) = self.known.get(&key) {
            return *known;
        }
        let depth = self.within.len();
        let outer = self.reached.take();
        self.within.push(key);
        let hash = self.of(definition, root);
        self.within.pop();
        let reached = std::mem::replace(&mut self.reached, outer);
        match reached {
            Some(at) if at < depth => {
                self.reached = Some(self.reached.map_or(at, |reached| reached.min(at)));
            }
            _ => {
                self.known.insert(key, hash);
            }
        }
        hash
    }
}

/// Where a schema holds the subschemas its references name.
const DEFINITIONS: &str = "$defs";

fn leaf(value: &Value) -> blake3::Hash {
    blake3::hash(&serde_json::to_vec(value).expect("a json value"))
}
