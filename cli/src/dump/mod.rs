//! What a game holds once loaded, written so that two games compare value for value.
//!
//! A dump is a folder: `dump.json` says what was dumped, `definitions/` holds every loaded
//! definition, and `built/` what the engine makes of them. A definition is kept under its path in
//! the game folder, ending in `.json` once: `items/sword.item.json` for a file,
//! `props/crate.prop.json` for the fields of a bundle, and `yard.area/scene.json` for a part of
//! one that is itself JSON. `built/files.json` tells the bytes of every other file of the game, such
//! as its pictures, sounds, models and painted ground.

mod built;
mod canonical;
pub mod compare;
mod files;
mod shape;

pub use built::LatticeSide;

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use engine::core::content::{
    AnyTable, CONFIG_FILE, Content, ContentScope, FileWriter, Filed, LoadPurpose, SETTINGS_FILE,
    fields_file, table_of, version, with_content, write_into,
};
use engine::systems::area::AreaDef;
use engine::systems::worlds::Worlds;
use engine::systems::{messages, registry};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use self::shape::{Misshapen, Shape};
use crate::folder;

/// Writes what the game folder `game` holds once loaded whole into the folder `out`, which must
/// hold nothing yet, so nothing of an earlier dump is taken for this one's, with the ground
/// of every area taken on a lattice of `side`. Says why where it can't.
pub fn run(game: &Path, out: &Path, side: LatticeSide) -> Result<(), String> {
    if holds_files(out) {
        return Err(format!("{}: holds files already", out.display()));
    }
    let content = folder::load(game, "dump", LoadPurpose::Check)
        .and_then(Content::held)
        .map_err(|report| report.to_string())?;
    let shapes = Shapes::load()?;
    let definitions = definitions(&content, &shapes)?;
    let count = definitions.len();
    let dumped: BTreeSet<String> = definitions.iter().map(|(path, _)| path.clone()).collect();
    let defined = |file: &str| {
        let shape = shapes.of(file);
        shape.is_some_and(|(_, path)| dumped.contains(&path))
    };
    let written = definitions
        .into_par_iter()
        .try_for_each(|(path, definition)| {
            canonical::write(&out.join("definitions").join(path), &definition)
        })
        .and_then(|()| {
            with_content(ContentScope::of(&content), || {
                canonical::write(&out.join("dump.json"), &Dumped::of(&content))?;
                let built = out.join("built");
                canonical::write(&built.join("messages.json"), messages::of(&content))?;
                canonical::write(&built.join("files.json"), &files::of(game, defined)?)?;
                built::write(&content, game, &built, side)
            })
            .0
        });
    written.map_err(|error| format!("{}: {error}", out.display()))?;
    println!("{}: {count} definitions dumped", game.display());
    Ok(())
}

/// What a dump is of.
#[derive(Serialize)]
struct Dumped {
    build: &'static str,
    content_version: version::ContentVersion,
    /// How many definitions of each kind the game holds.
    kinds: BTreeMap<&'static str, usize>,
    /// Every area in the order the server numbers their worlds, which seeds what each draws.
    areas: Vec<String>,
}

impl Dumped {
    fn of(content: &Content) -> Dumped {
        let registry = registry();
        Dumped {
            build: version::build(),
            content_version: registry.version(),
            kinds: registry
                .table_names()
                .into_iter()
                .map(|name| {
                    let held = content.table_named(name).map(AnyTable::paths);
                    (name, held.map_or(0, <[String]>::len))
                })
                .collect(),
            areas: Worlds::of(content)
                .iter()
                .map(|area| content.table::<AreaDef>().path(area).to_owned())
                .collect(),
        }
    }
}

/// The shape of every file a game keeps its definitions in.
struct Shapes {
    settings: Shape,
    kinds: BTreeMap<String, Shape>,
    /// By the kind of the bundle and the part's name in it.
    parts: BTreeMap<(String, String), Shape>,
}

impl Shapes {
    /// The shapes of this build's content. Refused, with every field at fault, when one doesn't
    /// say what a file that leaves a field out means by it.
    fn load() -> Result<Shapes, String> {
        let shapes = registry().shapes();
        let settings = shapes.settings.as_ref().unwrap_or(&Value::Null);
        let mut unsaid = Vec::new();
        let mut read = |name: &str, schema: &Value| {
            let shape =
                Shape::deserialize(schema).map_err(|error| format!("the shape of {name}: {error}"));
            shape.inspect(|shape| {
                unsaid.extend(shape.unsaid().iter().map(|field| told(name, field)));
            })
        };
        let mut kinds = BTreeMap::new();
        let mut parts = BTreeMap::new();
        for kind in &shapes.tables {
            kinds.insert(kind.table.clone(), read(&kind.table, &kind.own_shape())?);
            for (part, schema) in &kind.part_shapes {
                let name = format!("{} {part}", kind.table);
                parts.insert((kind.table.clone(), part.clone()), read(&name, schema)?);
            }
        }
        let settings = read("settings", settings)?;
        if !unsaid.is_empty() {
            return Err(unsaid.join("\n"));
        }
        Ok(Shapes {
            settings,
            kinds,
            parts,
        })
    }

    /// The shape of what `file` of the game holds, and the path its definition is dumped at.
    fn of(&self, file: &str) -> Option<(&Shape, String)> {
        let kind = |path| table_of(path);
        if file == SETTINGS_FILE {
            return Some((&self.settings, file.to_owned()));
        }
        match registry().bundle_of(file) {
            Some((bundle, CONFIG_FILE)) => {
                Some((self.kinds.get(kind(bundle)?)?, format!("{bundle}.json")))
            }
            Some((bundle, part)) => {
                let of = (kind(bundle)?.to_owned(), part.to_owned());
                Some((self.parts.get(&of)?, file.to_owned()))
            }
            None => Some((self.kinds.get(kind(file)?)?, file.to_owned())),
        }
    }
}

/// Every definition `content` holds, by the path it is dumped at, with nothing left out.
fn definitions(content: &Content, shapes: &Shapes) -> Result<Vec<(String, Value)>, String> {
    let mut writer = FileWriter::in_memory().only(|file| file.ends_with(".json"));
    write_into(registry(), content, &mut writer).map_err(|error| error.to_string())?;
    writer
        .into_files()
        .into_par_iter()
        .map(|(file, bytes)| {
            let (shape, path) = shapes
                .of(&file)
                .ok_or_else(|| format!("{file}: its kind states no shape"))?;
            let fields: Value =
                serde_json::from_slice(&bytes).map_err(|error| format!("{file}: {error}"))?;
            let whole = |own: &Value| shape.whole(own).map_err(|problem| told(&file, &problem));
            let definition = if states_identity(&file) {
                let filed = Filed::<Value>::deserialize(fields)
                    .map_err(|error| format!("{file}: {error}"))?;
                let own = whole(&filed.own)?;
                serde_json::to_value(filed.with_own(own))
                    .map_err(|error| format!("{file}: {error}"))?
            } else {
                whole(&fields)?
            };
            Ok((path, definition))
        })
        .collect()
}

/// Whether `file` may state what saves know its definition by beside the definition's own fields.
fn states_identity(file: &str) -> bool {
    let path = registry()
        .bundle_of(file)
        .map_or(file, |(bundle, _)| bundle);
    fields_file(path) == file && table_of(path).is_some_and(|table| registry().saved(table))
}

fn told(name: &str, misshapen: &Misshapen) -> String {
    format!("{name} {}: {}", misshapen.pointer, misshapen.problem)
}

fn holds_files(folder: &Path) -> bool {
    folder
        .read_dir()
        .is_ok_and(|mut entries| entries.next().is_some())
}
