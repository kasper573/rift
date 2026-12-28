//! What the engine makes of a game's content, in shapes that say nothing of how its files are laid
//! out, so two games that play alike give the same bytes however either is written down.

mod areas;
mod bodies;
mod effects;
mod exact;
mod owners;
mod tiles;

pub use areas::GroundAsked;
pub(super) use bodies::key_bytes;

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use engine::core::content::serial::json_of;
use engine::core::content::{Content, FileHash};
use engine::systems::area::AreaDef;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use walkdir::WalkDir;

/// Writes what the engine builds from `content`, loaded from the folder `game`, into the folder
/// `out`, run in the content's scope, with as much of the ground of every area as
/// `ground` asks for.
pub fn write(content: &Content, game: &Path, out: &Path, ground: GroundAsked) -> io::Result<()> {
    let areas = areas::write(content, &out.join("areas"), ground)?;
    let bodies = bodies::write(content, game, &out.join("bodies"))?;
    let effects = effects::write(content, &out.join("effects"))?;
    let owners = owners::write(content, &out.join("owners"))?;
    println!(
        "{} areas of {} placed things, {bodies} bodies, {effects} effects and {owners} owners built",
        areas.areas, areas.placed
    );
    for id in content.ids::<AreaDef>() {
        let path = id.path(content);
        println!("{} {path}", area_hash(out, path)?);
    }
    Ok(())
}

/// A hash of all that is told in `built` of the area at `path`: how it stands and what its scripts
/// do.
fn area_hash(built: &Path, path: &str) -> io::Result<String> {
    let mut told = Vec::new();
    for product in ["areas", "owners"] {
        let file = file_in(&built.join(product), path);
        let beside = WalkDir::new(file.with_extension("")).sort_by_file_name();
        for entry in WalkDir::new(&file).into_iter().chain(beside) {
            // An area with nothing to tell of a product has no file of it.
            if let Ok(entry) = entry
                && entry.file_type().is_file()
            {
                told.extend(fs::read(entry.path())?);
            }
        }
    }
    Ok(hash(&told))
}

/// Where what was built from the content at `path` is written in `folder`.
fn file_in(folder: &Path, path: &str) -> PathBuf {
    let path = path.strip_suffix(".json").unwrap_or(path);
    folder.join(format!("{path}.json"))
}

/// A value of a kind the game's systems registered, by the kind's name.
#[derive(Clone, Serialize)]
struct Kinded {
    kind: String,
    values: Value,
}

/// A value of a registered kind as its engine type writes it.
#[derive(Deserialize)]
struct Tagged {
    #[serde(alias = "event")]
    r#type: String,
    #[serde(flatten)]
    values: Map<String, Value>,
}

impl Kinded {
    fn of<T: Serialize>(value: &T) -> io::Result<Kinded> {
        let Tagged { r#type, values } = serde_json::from_value(json_of(value)?)?;
        Ok(Kinded {
            kind: r#type,
            values: Value::Object(values),
        })
    }
}

/// `value` as it reads written down, to put things whose own order means nothing in one.
fn written<T: Serialize>(value: &T) -> io::Result<String> {
    let mut json = json_of(value)?;
    json.sort_all_objects();
    Ok(json.to_string())
}

/// Sorts `values`, whose order means nothing, by how each reads written down.
fn sort_written<T: Serialize>(values: &mut Vec<T>) -> io::Result<()> {
    let mut read = std::mem::take(values)
        .into_iter()
        .map(|value| Ok((written(&value)?, value)))
        .collect::<io::Result<Vec<_>>>()?;
    read.sort_by(|(a, _), (b, _)| a.cmp(b));
    *values = read.into_iter().map(|(_, value)| value).collect();
    Ok(())
}

/// Things by what each is and where it stands, whatever order the engine holds them in.
type Named<T> = BTreeMap<String, T>;

/// `things` by their names, those of one name numbered in the order of how they read written down.
fn named<T: Serialize>(things: impl IntoIterator<Item = (String, T)>) -> io::Result<Named<T>> {
    let mut alike: BTreeMap<String, Vec<T>> = BTreeMap::new();
    for (name, thing) in things {
        alike.entry(name).or_default().push(thing);
    }
    let mut named = Named::new();
    for (name, mut things) in alike {
        sort_written(&mut things)?;
        for (index, thing) in things.into_iter().enumerate() {
            let name = match index {
                0 => name.clone(),
                _ => format!("{name} ({})", index + 1),
            };
            named.insert(name, thing);
        }
    }
    Ok(named)
}

pub(super) fn hash(bytes: &[u8]) -> String {
    FileHash::of(bytes).hash
}
