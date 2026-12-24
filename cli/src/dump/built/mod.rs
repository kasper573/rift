//! What the engine makes of a game's content, in shapes that say nothing of how its files are laid
//! out, so two games that play alike give the same bytes however either is written down.

mod areas;
mod bodies;
mod effects;
mod exact;
mod owners;

pub use areas::LatticeSide;
pub(super) use bodies::key_bytes;

use std::io;
use std::path::{Path, PathBuf};

use engine::core::content::serial::json_of;
use engine::core::content::{Content, FileHash};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Writes what the engine builds from `content`, loaded from the folder `game`, into the folder
/// `out`, run in the content's scope, with the ground of every area taken on a lattice of
/// `side`.
pub fn write(content: &Content, game: &Path, out: &Path, side: LatticeSide) -> io::Result<()> {
    let areas = areas::write(content, &out.join("areas"), side)?;
    let bodies = bodies::write(content, game, &out.join("bodies"))?;
    let effects = effects::write(content, &out.join("effects"))?;
    let owners = owners::write(content, &out.join("owners"))?;
    println!(
        "{} areas of {} placed things, {bodies} bodies, {effects} effects and {owners} owners built",
        areas.areas, areas.placed
    );
    Ok(())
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

pub(super) fn hash(bytes: &[u8]) -> String {
    FileHash::of(bytes).hash
}
