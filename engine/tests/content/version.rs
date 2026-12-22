use std::collections::BTreeMap;

use engine::core::content::{
    Bundle, ContentFile, ContentRegistry, FileShape, FileWriter, PartSpec, Parts, SchemaMark,
    laid_as_group, laid_as_value,
};
use schemars::JsonSchema;
use schemars::generate::SchemaSettings;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::support::game;

#[test]
fn another_version_is_refused_last() {
    let report = game()
        .edit_settings(|settings| {
            settings["content_version"] = json!("deadbeef");
            settings["initial_spawn"]["area"] = json!("strat.area");
        })
        .try_load()
        .err()
        .expect("refused");

    let rules: Vec<&str> = report
        .errors
        .iter()
        .map(|error| error.problem.rule)
        .collect();
    assert_eq!(rules.last(), Some(&"content version"));
    assert!(rules.contains(&"missing file"), "{rules:?}");
    let version = report.errors.last().expect("an error");
    assert_eq!(version.problem.found, "\"deadbeef\"");
}

#[test]
fn only_a_changed_shape_moves_the_version() {
    assert_eq!(version_of::<Narrow>(), version_of::<SameShape>());
    assert_ne!(version_of::<Narrow>(), version_of::<Wide>());
    assert_ne!(version_of::<Narrow>(), version_of::<Retyped>());
    assert_eq!(version_of::<Holding>(), version_of::<HoldingRenamed>());
    assert_ne!(version_of::<Holding>(), version_of::<HoldingWide>());
    assert_ne!(
        bundle_version_of::<KeepsNarrow>(),
        bundle_version_of::<KeepsWide>(),
        "a part held as JSON moves the version as its shape changes"
    );
    assert_ne!(
        version_of::<Narrow>(),
        version_of::<Needing>(),
        "a value only a thing can say is asked of every one of them"
    );
    assert_ne!(
        version_of::<LaidByKey>(),
        version_of::<LaidWhole>(),
        "what a file means where it is laid over another moves the version"
    );
    assert_eq!(version_of::<Narrow>().len(), 8);
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Narrow {
    name: String,
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Wide {
    name: String,
    #[serde(default)]
    weight: u32,
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Retyped {
    name: Vec<String>,
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct SameShape {
    name: String,
}

/// The narrow row whose name only the thing itself can say.
#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Needing {
    #[schemars(transform = SchemaMark::Essential.with(true))]
    name: String,
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[schemars(transform = laid_as_group)]
struct Grouped {
    name: String,
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[schemars(transform = laid_as_value)]
struct Whole {
    name: String,
}

#[derive(Serialize, Deserialize, JsonSchema)]
struct LaidByKey {
    held: Grouped,
}

#[derive(Serialize, Deserialize, JsonSchema)]
struct LaidWhole {
    held: Whole,
}

impl ContentFile for Needing {
    const TABLE: &'static str = "thing";
}
impl ContentFile for LaidByKey {
    const TABLE: &'static str = "holding";
}
impl ContentFile for LaidWhole {
    const TABLE: &'static str = "holding";
}
impl ContentFile for Narrow {
    const TABLE: &'static str = "thing";
}
impl ContentFile for Wide {
    const TABLE: &'static str = "thing";
}
impl ContentFile for Retyped {
    const TABLE: &'static str = "thing";
}
impl ContentFile for SameShape {
    const TABLE: &'static str = "thing";
}

/// A row whose field is a type of its own, which the shapes define once and refer to.
#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Holding {
    held: Vec<Narrow>,
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct HoldingRenamed {
    held: Vec<SameShape>,
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct HoldingWide {
    held: Vec<Wide>,
}

impl ContentFile for Holding {
    const TABLE: &'static str = "holding";
}
impl ContentFile for HoldingRenamed {
    const TABLE: &'static str = "holding";
}
impl ContentFile for HoldingWide {
    const TABLE: &'static str = "holding";
}

/// A bundle keeping a part as JSON, the one of the narrow shape and the other of the wide.
#[derive(Serialize, Deserialize, JsonSchema)]
struct KeepsNarrow {}

#[derive(Serialize, Deserialize, JsonSchema)]
struct KeepsWide {}

const HELD: PartSpec = PartSpec::File {
    name: "held",
    exts: &["json"],
};

macro_rules! keeps {
    ($row:ident, $held:ty) => {
        impl ContentFile for $row {
            const TABLE: &'static str = "keeps";
            const SHAPE: FileShape = FileShape::Bundle;
        }
        impl Bundle for $row {
            const PARTS: &'static [PartSpec] = &[HELD];

            fn part_shapes(settings: &SchemaSettings) -> BTreeMap<&'static str, Value> {
                let held = settings
                    .clone()
                    .into_generator()
                    .into_root_schema_for::<$held>()
                    .to_value();
                BTreeMap::from([("held.json", held)])
            }

            fn read_parts(&mut self, _: &mut Parts) {}

            fn write_parts(&self, _: &str, _: &mut FileWriter) -> std::io::Result<()> {
                Ok(())
            }
        }
    };
}
keeps!(KeepsNarrow, Narrow);
keeps!(KeepsWide, Wide);

fn bundle_version_of<Row: Bundle>() -> String {
    let mut registry = ContentRegistry::default();
    registry.bundle::<Row>();
    registry.version().0
}

fn version_of<Row: ContentFile>() -> String {
    let mut registry = ContentRegistry::default();
    registry.file::<Row>();
    registry.version().0
}
