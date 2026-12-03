use std::collections::BTreeMap;
use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::SchemaMark;
use super::load::{ContentRegistry, shape_settings};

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

/// Works the shapes out anew rather than through [`ContentRegistry::shapes`], which keeps them:
/// a process that wants only the version, as every game process does, holds them no longer
/// than it takes to hash them.
pub fn compute(registry: &ContentRegistry) -> ContentVersion {
    let shapes = registry.shapes_in(&shape_settings());
    let shapes = canonical(serde_json::to_value(shapes).expect("shapes are json"));
    let text = serde_json::to_string(&shapes).expect("shapes are json");
    ContentVersion(blake3::hash(text.as_bytes()).to_hex()[..8].to_owned())
}

/// Keys sorted, prose and `x-` markers dropped, so neither field order in Rust, a doc comment nor
/// an editor hint moves the hash.
fn canonical(value: Value) -> Value {
    match value {
        Value::Object(fields) => Value::Object(
            fields
                .into_iter()
                .filter(|(key, _)| {
                    !matches!(key.as_str(), "title" | "description" | "$schema")
                        && SchemaMark::of_key(key).is_none()
                })
                .map(|(key, value)| (key, canonical(value)))
                .collect::<BTreeMap<String, Value>>()
                .into_iter()
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.into_iter().map(canonical).collect()),
        other => other,
    }
}
