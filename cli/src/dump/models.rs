//! Every model file of the game as the game reads it, for a comparison to say what of one changed.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::Path;

use bevy::math::{Mat4, Vec3};
use editor::import::model::{DrawnFace, DrawnShape, Model};
use engine::core::content::gltf::{ClipLibrary, inspect};
use engine::core::units::Seconds;
use rayon::prelude::*;
use serde::Serialize;
use serde_json::Value;

use super::built::{hash, key_bytes};
use super::{canonical, files};

/// Writes what each model file of the game folder `game` holds into `folder`, under its path in the
/// game.
pub fn write(game: &Path, folder: &Path) -> io::Result<()> {
    files::under(game)?
        .into_par_iter()
        .filter(|(path, _)| path.to_lowercase().ends_with(".glb"))
        .try_for_each(|(path, file)| {
            let bytes = std::fs::read(&file)?;
            let told = match ToldModel::of(&bytes) {
                Ok(model) => Told::Model(model),
                Err(unread) => Told::Unread { unread },
            };
            canonical::write(&folder.join(format!("{path}.json")), &told)
        })
}

#[derive(Serialize)]
#[serde(untagged)]
enum Told {
    Model(ToldModel),
    /// A file nothing of the game may be drawn from, and why.
    Unread {
        unread: String,
    },
}

#[derive(Serialize)]
struct ToldModel {
    /// The shapes, by the names of their meshes.
    shapes: BTreeMap<String, ToldShape>,
    materials: BTreeMap<String, ToldMaterial>,
    clips: BTreeMap<String, ToldClip>,
    /// The joints and the named points, by name.
    points: BTreeMap<String, ToldPoint>,
    lamp: Option<ToldLamp>,
}

#[derive(Serialize)]
struct ToldShape {
    triangles: usize,
    #[serde(flatten)]
    fills: Room,
    /// A hash of where every triangle stands, whatever order the file holds them in, and one of
    /// each thing said of their corners, which a triangle moved alone leaves as it was.
    corners: String,
    normals: String,
    picture_spots: String,
    colors: String,
    joints: String,
    drawn_in: BTreeSet<String>,
    /// Which of it gives off light: none where none does.
    glow: Option<Glow>,
}

#[derive(Serialize)]
struct Glow {
    triangles: usize,
    #[serde(flatten)]
    fills: Room,
}

/// The box something fits in.
#[derive(Serialize)]
struct Room {
    low: Millimetred,
    high: Millimetred,
}

/// A place in metres to the millimetre, since another program hands back each a hair off.
#[derive(Serialize)]
struct Millimetred([f32; 3]);

#[derive(Serialize)]
struct ToldMaterial {
    two_sided: bool,
    look: Value,
    pictures: Vec<Option<String>>,
}

#[derive(Serialize)]
struct ToldClip {
    lasts: Seconds,
    /// A hash of how it moves every joint.
    keys: String,
}

#[derive(Serialize)]
struct ToldPoint {
    /// What it hangs from.
    on: Option<String>,
    /// Where it stands from there, as large as the model stands: a rig may be laid out in units of
    /// its own. And how it is turned: a quaternion to the thousandth.
    at: Millimetred,
    turned: [f32; 4],
}

#[derive(Serialize)]
struct ToldLamp {
    at: Millimetred,
    color: [f32; 3],
}

impl ToldModel {
    fn of(bytes: &[u8]) -> Result<ToldModel, String> {
        let model = Model::read(bytes)?;
        let tree = inspect(bytes)?.tree;
        let library = ClipLibrary::read(bytes)?;
        let clips = (model.clips().into_iter().enumerate()).map(|(index, name)| {
            let keys = library.keys(index)?;
            let told = ToldClip {
                lasts: keys.length,
                keys: hash(&key_bytes(&tree, &keys)),
            };
            Ok((name, told))
        });
        let worlds = tree.worlds();
        let points = tree.joints().map(|joint| {
            let node = &tree.nodes[joint];
            let above = node.parent.map_or(Mat4::IDENTITY, |parent| worlds[parent]);
            let metres = above.determinant().abs().cbrt();
            let point = ToldPoint {
                on: node.parent.map(|parent| tree.nodes[parent].name.clone()),
                at: (node.rest.translation * metres).into(),
                turned: turned(node.rest.rotation),
            };
            (node.name.clone(), point)
        });
        let materials = model.materials().into_iter().map(|name| {
            let look = model.material(&name).ok_or("a picture of it is missing")?;
            let told = ToldMaterial {
                two_sided: look.two_sided,
                look: serde_json::from_str(&look.values).map_err(|error| error.to_string())?,
                pictures: look.pictures,
            };
            Ok((name, told))
        });
        let shapes = model.drawn().into_iter();
        Ok(ToldModel {
            shapes: shapes
                .map(|(name, shape)| (name, ToldShape::of(shape)))
                .collect(),
            materials: told_apart(materials.collect::<Result<_, String>>()?),
            clips: told_apart(clips.collect::<Result<_, String>>()?),
            points: told_apart(points.collect()),
            lamp: model.lamp().map(|lamp| ToldLamp {
                at: lamp.at.into(),
                color: lamp.color,
            }),
        })
    }
}

impl ToldShape {
    fn of(shape: DrawnShape) -> ToldShape {
        let faces = &shape.faces;
        let glowing: Vec<&DrawnFace> = faces.iter().filter(|face| face.glows).collect();
        ToldShape {
            triangles: faces.len(),
            fills: Room::of(&faces.iter().collect::<Vec<_>>()),
            corners: hashed(faces, |face, corner| {
                floats(face.corners[corner].to_array().iter())
            }),
            normals: hashed(faces, |face, corner| {
                floats(face.said[corner].normal.iter().flatten())
            }),
            picture_spots: hashed(faces, |face, corner| {
                let spots = face.said[corner].spots.iter();
                let spots = spots.flat_map(|set| {
                    let mut bytes = vec![u8::from(set.is_some())];
                    bytes.extend(floats(set.iter().flatten()));
                    bytes
                });
                spots.collect()
            }),
            colors: hashed(faces, |face, corner| {
                let parts = face.said[corner].color.iter();
                parts.flat_map(|part| part.to_le_bytes()).collect()
            }),
            joints: hashed(faces, |face, corner| {
                let hangs = face.said[corner].hangs.iter();
                let hangs = hangs.flat_map(|(joint, by)| {
                    let mut bytes = joint.clone().into_bytes();
                    bytes.push(0);
                    bytes.extend(by.to_le_bytes());
                    bytes
                });
                hangs.collect()
            }),
            drawn_in: shape.materials.clone(),
            glow: (!glowing.is_empty()).then(|| Glow {
                triangles: glowing.len(),
                fills: Room::of(&glowing),
            }),
        }
    }
}

impl Room {
    fn of(faces: &[&DrawnFace]) -> Room {
        let corners = || faces.iter().flat_map(|face| face.corners);
        Room {
            low: corners().reduce(Vec3::min).unwrap_or_default().into(),
            high: corners().reduce(Vec3::max).unwrap_or_default().into(),
        }
    }
}

impl From<Vec3> for Millimetred {
    fn from(at: Vec3) -> Millimetred {
        Millimetred(at.to_array().map(thousandth))
    }
}

/// `turn` to the thousandth, one of the two ways to write it.
fn turned(turn: bevy::math::Quat) -> [f32; 4] {
    let [x, y, z, w] = turn.to_array().map(thousandth);
    let last = [w, z, y, x].into_iter().find(|part| *part != 0.0);
    let way = if last.is_some_and(|part| part < 0.0) {
        -1.0
    } else {
        1.0
    };
    // The sum with zero makes one zero of the two there are.
    [x, y, z, w].map(|part| part * way + 0.0)
}

fn thousandth(part: f32) -> f32 {
    (part * 1000.0).round() / 1000.0 + 0.0
}

/// A hash of what `said` reads of each corner of `faces`, the same whichever triangle and whichever
/// of its corners comes first.
fn hashed(faces: &[DrawnFace], said: impl Fn(&DrawnFace, usize) -> Vec<u8>) -> String {
    let mut written: Vec<Vec<u8>> = (faces.iter())
        .map(|face| {
            let corners = [0, 1, 2].map(|corner| said(face, corner));
            let orders = [[0, 1, 2], [1, 2, 0], [2, 0, 1]];
            let orders = orders.map(|order| order.map(|at| corners[at].as_slice()).concat());
            orders.into_iter().min().unwrap_or_default()
        })
        .collect();
    written.sort();
    hash(&written.concat())
}

fn floats<'f>(parts: impl Iterator<Item = &'f f32>) -> Vec<u8> {
    parts.flat_map(|part| (part + 0.0).to_le_bytes()).collect()
}

/// `things` by their names, those of one name told apart by a number.
fn told_apart<T>(things: Vec<(String, T)>) -> BTreeMap<String, T> {
    let mut told = BTreeMap::new();
    for (name, thing) in things {
        let mut named = name.clone();
        for number in 2.. {
            if !told.contains_key(&named) {
                break;
            }
            named = format!("{name} {number}");
        }
        told.insert(named, thing);
    }
    told
}
