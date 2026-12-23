//! What a model that comes back from another program lost on the way and what of it is new, told
//! line by line, each of which can be kept as it was.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use bevy::math::Vec3;
use ui::words::counted;

use super::model::{Face, MaterialLook, Model, StoodFace};

/// One part of a model that differs from the version kept of it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ModelPart {
    /// How it is turned, sized and lifted.
    Fit,
    Shape(String),
    Material(String),
    Point(String),
    /// Which of its triangles glow.
    Glow,
}

/// A difference between two versions of a model.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelChange {
    pub part: ModelPart,
    pub says: String,
    /// Whether the export lost it, rather than anyone meaning it to change.
    pub lost: bool,
}

/// How far a named point moves before anyone is told.
const MOVED: f32 = 0.002;

/// Everything `came` holds otherwise than `was`.
pub fn changes(was: &Model, came: &Model) -> Vec<ModelChange> {
    let mut changes = Vec::new();
    let mut tell = |part: ModelPart, says: String, lost: bool| {
        changes.push(ModelChange { part, says, lost });
    };
    if was.fit() != came.fit() {
        let lost = came.fit().is_none();
        tell(
            ModelPart::Fit,
            if lost {
                "How it is turned, sized and lifted is gone".to_owned()
            } else {
                "It is turned, sized or lifted otherwise".to_owned()
            },
            lost,
        );
    }
    // Set right the same way, so that what else changed isn't told of every triangle.
    let mut came = came.clone();
    came.set_fit(was.fit().unwrap_or_default());
    let came = &came;
    let (was_meshes, came_meshes) = (was.meshes(), came.meshes());
    let (old, new) = (shapes(was), shapes(came));
    for name in &came_meshes {
        if !was_meshes.contains(name) {
            tell(
                ModelPart::Shape(name.clone()),
                format!("Shape: {name} is new"),
                false,
            );
            continue;
        }
        let known = old.get(name).cloned().unwrap_or_default();
        let shape = new.get(name).cloned().unwrap_or_default();
        let fresh = shape.difference(&known).count();
        let gone = known.difference(&shape).count();
        if fresh > 0 || gone > 0 {
            let says = if fresh > 0 {
                format!(
                    "Shape: {} of {name} {} new or moved",
                    counted(fresh, "triangle"),
                    are(fresh)
                )
            } else {
                format!(
                    "Shape: {} of {name} {} gone",
                    counted(gone, "triangle"),
                    are(gone)
                )
            };
            tell(ModelPart::Shape(name.clone()), says, false);
        }
    }
    for name in was_meshes.iter().filter(|name| !came_meshes.contains(name)) {
        tell(
            ModelPart::Shape(name.clone()),
            format!("Shape: {name} is gone"),
            false,
        );
    }
    for name in came.materials() {
        let (Some(known), Some(now)) = (was.material(&name), came.material(&name)) else {
            continue;
        };
        if now == known {
            continue;
        }
        let one_sided = known.two_sided && !now.two_sided;
        let but_for_that = MaterialLook {
            two_sided: known.two_sided,
            ..now
        };
        let lost = one_sided && but_for_that == known;
        let says = if one_sided {
            format!("Material: {name} shows one side")
        } else {
            format!("Material: {name} looks different")
        };
        tell(ModelPart::Material(name.clone()), says, lost);
    }
    let (was_points, came_points) = (was.points(), came.points());
    for (name, at) in &came_points {
        let Some(known) = was_points.get(name) else {
            continue;
        };
        let moved = known.distance(*at);
        if moved > MOVED {
            tell(
                ModelPart::Point(name.clone()),
                format!("{name} moved {:.0} mm", moved * 1000.0),
                false,
            );
        }
    }
    let dark = carried(was, came).difference(&came.glowing()).count();
    if dark > 0 {
        tell(
            ModelPart::Glow,
            format!("Glow: {} lost it", counted(dark, "triangle")),
            came.glowing().is_empty(),
        );
    }
    changes
}

/// `came` with each of `kept` as `was` has it.
pub fn keeping(was: &Model, mut came: Model, kept: &BTreeSet<ModelPart>) -> Model {
    // The order of the parts is the order they are put back in: a glow is carried by the shape the
    // model ends up with.
    for part in kept {
        match part {
            ModelPart::Fit => came.set_fit(was.fit().unwrap_or_default()),
            ModelPart::Shape(name) => came.take_shape(was, name),
            ModelPart::Material(name) => came.take_material(was, name),
            ModelPart::Point(name) => came.take_point(was, name),
            ModelPart::Glow => {
                let glowing = carried(was, &came);
                came.set_glowing(&glowing);
            }
        }
    }
    came
}

/// The triangles of `came` that glow in `was`: those with the same three corners that face the same
/// way, beside those that glow already.
fn carried(was: &Model, came: &Model) -> BTreeSet<Face> {
    let mut lit: HashMap<[[i32; 3]; 3], Vec<(Vec3, bool)>> = HashMap::new();
    for face in was.faces() {
        lit.entry(corners_of(&face))
            .or_default()
            .push((facing(&face), face.glows));
    }
    let mut glowing = came.glowing();
    for face in came.faces() {
        let Some(known) = lit.get(&corners_of(&face)) else {
            continue;
        };
        let faces = facing(&face);
        if known
            .iter()
            .any(|(way, glows)| *glows && way.dot(faces) > 0.0)
        {
            glowing.insert(face.face);
        }
    }
    glowing
}

/// The triangles of each mesh by their corners.
fn shapes(model: &Model) -> BTreeMap<String, BTreeSet<[[i32; 3]; 3]>> {
    let names = model.meshes();
    let mut shapes: BTreeMap<String, BTreeSet<[[i32; 3]; 3]>> = BTreeMap::new();
    for face in model.faces() {
        let corners = corners_of(&face);
        shapes
            .entry(names[face.face.mesh].clone())
            .or_default()
            .insert(corners);
    }
    shapes
}

/// A triangle's corners to a tenth of a millimetre, whichever comes first.
fn corners_of(face: &StoodFace) -> [[i32; 3]; 3] {
    let mut corners = face
        .corners
        .map(|corner| (corner * 10_000.0).round().as_ivec3().to_array());
    corners.sort_unstable();
    corners
}

fn are(count: usize) -> &'static str {
    if count == 1 { "is" } else { "are" }
}

fn facing(face: &StoodFace) -> Vec3 {
    let [a, b, c] = face.corners;
    (b - a).cross(c - a)
}
