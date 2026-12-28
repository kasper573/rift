//! What a game holds once loaded, written so that two games compare value for value.
//!
//! A dump is a folder: `dump.json` says what was dumped, `definitions/` holds every loaded
//! definition, `stated/` which file states each of its values, and `built/` what the engine makes of
//! them. A definition is kept under its path in
//! the game folder, ending in `.json` once: `items/sword.item.json` for a file,
//! `props/crate.prop.json` for the fields of a bundle, and `yard.area/scene.json` for a part of
//! one that is itself JSON, `rules.json/stances/sword.json` for a row of the rules.
//! `built/files.json` tells the bytes of every other file of the game, such as its pictures, sounds,
//! models and painted ground, and a shader's code apart from its fields.
//! `models/` tells what a game reads of each of its models: its shapes and what of them glows, its
//! materials, its clips, its joints and points.
//! `built/conditions/` tells every condition a definition states by itself, of one character or of
//! the sky, as the tree it is lowered to, by where the definition states it: two games that state
//! one condition in other words hold the same there.

mod built;
mod canonical;
pub mod compare;
mod files;
mod models;
mod shape;

pub use built::GroundAsked;

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;

use engine::core::content::load::shape_settings;
use engine::core::content::{
    AnyTable, Content, ContentScope, FileWriter, Filed, FilesystemFolder, FolderReader, Layer,
    LoadPurpose, RULES_FILE, SETTINGS, SETTINGS_FILE, Worded, fields_file, fields_text, table_of,
    version, with_content, write_laid,
};
use engine::core::script::{Expr, Formula, condition};
use engine::systems::area::AreaDef;
use engine::systems::worlds::Worlds;
use engine::systems::{messages, registry};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use self::shape::{Conditions, Misshapen, Shape};
use crate::folder;

/// Writes what the game folder `game` holds once loaded whole into the folder `out`, which must
/// hold nothing yet, so nothing of an earlier dump is taken for this one's, with as much
/// of the ground of every area as `ground` asks for. Says why where it can't.
pub fn run(game: &Path, out: &Path, ground: GroundAsked) -> Result<(), String> {
    if holds_files(out) {
        return Err(format!("{}: holds files already", out.display()));
    }
    let content = folder::load(game, "dump", LoadPurpose::Check)
        .and_then(Content::held)
        .map_err(|report| report.to_string())?;
    let shapes = Shapes::load()?;
    let definitions = definitions(&content, &shapes)?;
    let count = definitions.len();
    let dumped: BTreeSet<String> = (definitions.iter())
        .map(|definition| definition.path.clone())
        .collect();
    let defined = |file: &str| {
        // What a default file states is in every definition that takes it, and what the rules list
        // is a definition a row.
        if registry().default_of(file).is_some() || file == RULES_FILE {
            return true;
        }
        let shape = shapes.of(file);
        shape.is_some_and(|(_, path)| dumped.contains(&path))
    };
    let written = definitions
        .into_par_iter()
        .try_for_each(|definition| {
            let Definition {
                path,
                value,
                conditions,
            } = definition;
            if !conditions.is_empty() {
                canonical::write(&out.join(CONDITIONS).join(&path), &conditions)?;
            }
            canonical::write(&out.join("definitions").join(path), &value)
        })
        .and_then(|()| {
            stated(&content, game)
                .into_par_iter()
                .try_for_each(|(path, values)| {
                    canonical::write(&out.join("stated").join(path), &values)
                })
        })
        .and_then(|()| models::write(game, &out.join("models")))
        .and_then(|()| {
            with_content(ContentScope::of(&content), || {
                canonical::write(&out.join("dump.json"), &Dumped::of(&content))?;
                let built = out.join("built");
                canonical::write(&built.join("messages.json"), messages::of(&content))?;
                canonical::write(&built.join("files.json"), &files::of(game, defined)?)?;
                built::write(&content, game, &built, ground)
            })
            .0
        });
    written.map_err(|error| format!("{}: {error}", out.display()))?;
    println!("{}: {count} definitions dumped", game.display());
    Ok(())
}

/// Where a dump keeps the trees of the conditions its definitions state.
const CONDITIONS: &str = "built/conditions";

/// What a dump is of.
#[derive(Serialize)]
struct Dumped {
    build: &'static str,
    content_version: version::ContentVersion,
    /// How many definitions of each kind the game holds.
    kinds: BTreeMap<&'static str, usize>,
    /// Every area in the order the server numbers their worlds, which seeds what each draws.
    areas: Vec<String>,
    /// The words of the rows of each table of the rules whose order means something, in that order.
    ordered: BTreeMap<&'static str, Vec<String>>,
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
            ordered: (registry.table_names().into_iter())
                .filter(|name| registry.ordered(name))
                .filter_map(|name| {
                    let table = content.table_named(name)?;
                    let mut words = table.paths().to_vec();
                    words.sort_by_key(|word| table.raw_of(word));
                    Some((name, words))
                })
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
    /// Of the tree a condition is lowered to.
    tree: Shape,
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
        let tree = shape_settings()
            .into_generator()
            .into_root_schema_for::<Expr>();
        let tree = read("a condition's tree", tree.as_value())?;
        if !unsaid.is_empty() {
            return Err(unsaid.join("\n"));
        }
        Ok(Shapes {
            settings,
            kinds,
            parts,
            tree,
        })
    }

    /// The tree `stated`, a condition a file of `content` states by itself, is lowered to, whole.
    fn tree_of(&self, content: &Content, stated: &Value) -> Result<Value, String> {
        let (tree, _) = with_content(ContentScope::of(content), || {
            let formula = Formula::deserialize(stated).map_err(|error| error.to_string())?;
            let tree = condition::lower(content, &formula)
                .map_err(|fault| format!("{}: wants {}", fault.rule, fault.expected))?;
            serde_json::to_value(tree).map_err(|error| error.to_string())
        });
        // A tree states no condition by itself, so nothing lowers what it holds.
        let as_it_is = |tree: &Value| Ok(tree.clone());
        let mut none = Conditions::lowered_by(&as_it_is);
        let whole = self.tree.whole(&tree?, &mut none);
        whole.map_err(|problem| told("a condition's tree", &problem))
    }

    /// The shape of what `file` of the game holds, and the path its definition is dumped at.
    fn of(&self, file: &str) -> Option<(&Shape, String)> {
        let kind = |path| table_of(path);
        if file == SETTINGS_FILE {
            return Some((&self.settings, file.to_owned()));
        }
        match registry().bundle_of(file) {
            Some((bundle, _)) if fields_file(bundle) == file => {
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

/// A definition as it is dumped.
struct Definition {
    /// Where it is dumped.
    path: String,
    value: Value,
    /// The tree of each condition it states by itself, by where it states it.
    conditions: BTreeMap<String, Value>,
}

/// Every definition `content` holds, with nothing left out.
fn definitions(content: &Content, shapes: &Shapes) -> Result<Vec<Definition>, String> {
    let tree = |stated: &Value| shapes.tree_of(content, stated);
    let mut writer =
        FileWriter::in_memory().only(|file| file.ends_with(".json") || holds_fields(file));
    write_laid(registry(), content, &mut writer).map_err(|error| error.to_string())?;
    let mut files = writer.into_files();
    let rules = files.remove(RULES_FILE);
    let mut definitions = files
        .into_par_iter()
        .map(|(file, bytes)| {
            let (shape, path) = shapes
                .of(&file)
                .ok_or_else(|| format!("{file}: its kind states no shape"))?;
            let text = String::from_utf8(bytes).map_err(|error| format!("{file}: {error}"))?;
            let fields: Value = serde_json::from_str(&fields_text(&file, &text))
                .map_err(|error| format!("{file}: {error}"))?;
            let mut conditions = Conditions::lowered_by(&tree);
            let mut whole = |own: &Value| {
                let whole = shape.whole(own, &mut conditions);
                whole.map_err(|problem| told(&file, &problem))
            };
            let value = if states_identity(&file) {
                let filed = Filed::<Value>::deserialize(fields)
                    .map_err(|error| format!("{file}: {error}"))?;
                let own = whole(&filed.own)?;
                serde_json::to_value(filed.with_own(own))
                    .map_err(|error| format!("{file}: {error}"))?
            } else {
                whole(&fields)?
            };
            Ok(Definition {
                path,
                value,
                conditions: conditions.found,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    if let Some(rules) = rules {
        definitions.extend(rows(&rules, shapes, &tree)?);
    }
    Ok(definitions)
}

/// A row as it is dumped: its word is its file's to say.
#[derive(Serialize)]
struct RowDefinition {
    #[serde(flatten)]
    own: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<String>,
}

/// Every row of `rules`, the file of the game's rules, by the path it is dumped at: under its table,
/// named by its word.
fn rows(
    rules: &[u8],
    shapes: &Shapes,
    tree: &(dyn Fn(&Value) -> Result<Value, String> + Sync),
) -> Result<Vec<Definition>, String> {
    let lists: BTreeMap<String, Vec<Worded<Value>>> =
        serde_json::from_slice(rules).map_err(|error| format!("{RULES_FILE}: {error}"))?;
    let mut definitions = Vec::new();
    for (table, rows) in lists {
        let shape = shapes
            .kinds
            .get(&table)
            .ok_or_else(|| format!("{RULES_FILE}: {table} states no shape"))?;
        for row in rows {
            let name = format!("{RULES_FILE}/{table}/{}", row.word);
            let mut conditions = Conditions::lowered_by(tree);
            let own = shape
                .whole(&row.own, &mut conditions)
                .map_err(|problem| told(&name, &problem))?;
            let value = serde_json::to_value(RowDefinition { own, id: row.id })
                .map_err(|error| format!("{name}: {error}"))?;
            definitions.push(Definition {
                path: format!("{name}.json"),
                value,
                conditions: conditions.found,
            });
        }
    }
    Ok(definitions)
}

/// Which file states each value of every content file and of the settings, as the game folder `game`
/// has them: the thing's own, the one it is based on or its kind's default. By the path its
/// definition is dumped at.
fn stated(content: &Content, game: &Path) -> Vec<(String, BTreeMap<String, Layer>)> {
    let folder = Arc::new(FilesystemFolder(game.to_path_buf()));
    let reader = FolderReader::new(registry(), folder);
    let mut things = vec![(SETTINGS, SETTINGS_FILE.to_owned())];
    for table in registry().table_names() {
        let paths = content.table_named(table).map_or(&[][..], AnyTable::paths);
        things.extend(paths.iter().map(|path| (table, path.clone())));
    }
    things
        .into_par_iter()
        .filter_map(|(table, path)| {
            let laid = reader.laid(&path)?;
            let values = registry().lays(table)?.values(laid.fields.as_object()?);
            let stated = values.into_iter().map(|pointer| {
                let layer = laid.from.of(&pointer);
                (pointer, layer)
            });
            let named = path.strip_suffix(".json").unwrap_or(&path);
            Some((format!("{named}.json"), stated.collect()))
        })
        .collect()
}

/// Whether `file` may state what saves know its definition by beside the definition's own fields.
fn states_identity(file: &str) -> bool {
    holds_fields(file) && table_of(thing_of(file)).is_some_and(|table| registry().saved(table))
}

/// Whether `file` is the one that holds a definition's own fields, among the files it is kept in.
fn holds_fields(file: &str) -> bool {
    fields_file(thing_of(file)) == file
}

fn thing_of(file: &str) -> &str {
    let part = registry().bundle_of(file);
    part.map_or(file, |(thing, _)| thing)
}

fn told(name: &str, misshapen: &Misshapen) -> String {
    format!("{name} {}: {}", misshapen.pointer, misshapen.problem)
}

fn holds_files(folder: &Path) -> bool {
    folder
        .read_dir()
        .is_ok_and(|mut entries| entries.next().is_some())
}
