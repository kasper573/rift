//! What a model that comes back from another program lost on the way and what of it is new, told
//! line by line, each of which can be kept as it was.

use std::collections::{BTreeSet, HashMap};

use bevy::math::{IVec3, Vec3};
use engine::core::content::gltf;
use ui::words::counted;

use super::model::{ClipChange, Face, MaterialLook, Model, MovedRest, StoodFace};

/// One part of a model that differs from the version kept of it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ModelPart {
    /// How it is turned, sized and lifted.
    Fit,
    /// How the joints and the points on them rest.
    Rests,
    Shape(String),
    Material(String),
    Point(String),
    /// The keys of every clip that still moves as it did.
    Clips,
    Clip(String),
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

/// A model that came back, beside the version it was before.
pub struct RepairedModel {
    was: Model,
    came: Model,
    pub changes: Vec<ModelChange>,
    /// What is kept as it was: whatever the export lost, and nothing of a model the editor set up
    /// the export of, where every difference is meant.
    pub kept: BTreeSet<ModelPart>,
}

impl RepairedModel {
    pub fn was(&self) -> &Model {
        &self.was
    }

    /// The model as it came, with all that is kept as it was.
    pub fn model(&self) -> Model {
        keeping(&self.was, self.came.clone(), &self.kept)
    }
}

/// Repairs the model `came` from `was`, a version of it from before another program saved it; or why
/// it can't be read.
pub fn repaired(was: &[u8], came: &[u8]) -> Result<RepairedModel, String> {
    gltf::inspect(came)?;
    let was = Model::read(was).map_err(|reason| format!("the old file: {reason}"))?;
    let mut came = Model::read(came)?;
    let meant = came.take_mark();
    let changes = changes(&was, &came);
    let lost = changes.iter().filter(|change| change.lost && !meant);
    let kept = lost.map(|change| change.part.clone()).collect();
    Ok(RepairedModel {
        was,
        came,
        changes,
        kept,
    })
}

/// How far a named point moves before anyone is told.
const MOVED: f32 = 0.002;
/// How far apart the corners of two triangles may be for them to be the same one.
const SAME_CORNER: f32 = 0.000_1;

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
    if came.has_joints() {
        let moved = came.moved_rests(was);
        if let Some(says) = told_of_rests(&moved) {
            tell(ModelPart::Rests, says, true);
            came.take_rests(was);
        }
    }
    let came = &came;
    let (was_meshes, came_meshes) = (was.meshes(), came.meshes());
    let (old, new) = (Triangles::of(was), Triangles::of(came));
    for name in &came_meshes {
        if !was_meshes.contains(name) {
            tell(
                ModelPart::Shape(name.clone()),
                format!("Shape: {name} is new"),
                false,
            );
            continue;
        }
        let fresh = new.missing_in(&old, name);
        let gone = old.missing_in(&new, name);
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
    let written_anew = (was.clips().iter())
        .filter(|name| came.clip_change(was, name) == Some(ClipChange::WrittenAnew))
        .count();
    if written_anew > 0 {
        tell(
            ModelPart::Clips,
            format!(
                "Clips: {} nobody changed came back with other keys",
                counted(written_anew, "clip")
            ),
            true,
        );
    }
    let mut clips = was.clips();
    clips.extend(
        came.clips()
            .into_iter()
            .filter(|name| was.clip_length(name).is_none()),
    );
    for name in clips {
        let (before, now) = (was.clip_length(&name), came.clip_length(&name));
        let says = match (before, now) {
            (Some(_), None) => format!("Clip: {name} is gone"),
            (None, _) => format!("Clip: {name} is new"),
            (Some(before), Some(now)) => {
                if came.clip_change(was, &name) != Some(ClipChange::Changed) {
                    continue;
                }
                match ((now.0 - before.0) * 1000.0).round() {
                    0.0 => format!("Clip: {name} changed"),
                    less if less < 0.0 => format!("Clip: {name} changed, {} ms shorter", -less),
                    more => format!("Clip: {name} changed, {more} ms longer"),
                }
            }
        };
        tell(ModelPart::Clip(name), says, false);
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
            ModelPart::Rests => came.take_rests(was),
            ModelPart::Shape(name) => came.take_shape(was, name),
            ModelPart::Material(name) => came.take_material(was, name),
            ModelPart::Point(name) => came.take_point(was, name),
            ModelPart::Clips => {
                for name in was.clips() {
                    if came.clip_change(was, &name) == Some(ClipChange::WrittenAnew) {
                        came.take_clip(was, &name);
                    }
                }
            }
            ModelPart::Clip(name) => came.take_clip(was, name),
            ModelPart::Glow => {
                let glowing = carried(was, &came);
                came.set_glowing(&glowing);
            }
        }
    }
    came
}

/// The joints that rest elsewhere, as one line: an export writes them all as they stood in the frame
/// that was open.
fn told_of_rests(moved: &[MovedRest]) -> Option<String> {
    let far = |rest: &MovedRest| {
        if rest.by.0 >= f64::from(MOVED) {
            format!("moved {:.0} mm", rest.by.0 * 1000.0)
        } else {
            format!("turned {:.0}°", rest.turned.0)
        }
    };
    let most = moved.iter().max_by(|a, b| {
        let how_far = |rest: &MovedRest| rest.by.0 + f64::from(rest.turned.0.to_radians());
        how_far(a).total_cmp(&how_far(b))
    })?;
    Some(match moved {
        [one] => format!("{} {}", one.joint, far(one)),
        many => format!(
            "Joints: {} rest otherwise, {} most of all: it {}",
            many.len(),
            most.joint,
            far(most)
        ),
    })
}

/// The triangles of `came` that glow in `was`: those with the same three corners that face the same
/// way, beside those that glow already.
fn carried(was: &Model, came: &Model) -> BTreeSet<Face> {
    let known = Triangles::of(was);
    let mut glowing = came.glowing();
    for face in came.faces() {
        let faces = facing(&face);
        let lit = |same: &StoodFace| same.glows && facing(same).dot(faces) > 0.0;
        if known.same_as(&face).any(lit) {
            glowing.insert(face.face);
        }
    }
    glowing
}

/// The triangles of a model by where they stand, to find the same ones in another version of it.
struct Triangles {
    meshes: Vec<String>,
    /// By the millimetre their middle is in.
    near: HashMap<IVec3, Vec<StoodFace>>,
}

impl Triangles {
    fn of(model: &Model) -> Triangles {
        let mut near: HashMap<IVec3, Vec<StoodFace>> = HashMap::new();
        for face in model.faces() {
            near.entry(place_of(&face)).or_default().push(face);
        }
        Triangles {
            meshes: model.meshes(),
            near,
        }
    }

    /// The triangles with the three corners of `face`.
    fn same_as<'t>(&'t self, face: &'t StoodFace) -> impl Iterator<Item = &'t StoodFace> {
        let at = place_of(face);
        let beside = (-1..=1).flat_map(move |x| {
            (-1..=1).flat_map(move |y| (-1..=1).map(move |z| at + IVec3::new(x, y, z)))
        });
        beside
            .filter_map(|at| self.near.get(&at))
            .flatten()
            .filter(|known| same_corners(&known.corners, &face.corners))
    }

    /// How many triangles of the mesh `name` `other` has none like in its mesh of that name.
    fn missing_in(&self, other: &Triangles, name: &str) -> usize {
        let faces = self.near.values().flatten();
        faces
            .filter(|face| self.meshes[face.face.mesh] == name)
            .filter(|face| {
                let mut same = other.same_as(face);
                !same.any(|same| other.meshes[same.face.mesh] == name)
            })
            .count()
    }
}

fn place_of(face: &StoodFace) -> IVec3 {
    let [a, b, c] = face.corners;
    ((a + b + c) / 3.0 * 1000.0).floor().as_ivec3()
}

/// Whether two triangles have the same corners, whichever comes first.
fn same_corners(one: &[Vec3; 3], other: &[Vec3; 3]) -> bool {
    let orders = [
        [0, 1, 2],
        [1, 2, 0],
        [2, 0, 1],
        [0, 2, 1],
        [2, 1, 0],
        [1, 0, 2],
    ];
    orders.iter().any(|order| {
        let corners = one.iter().zip(order);
        corners
            .into_iter()
            .all(|(corner, &at)| corner.abs_diff_eq(other[at], SAME_CORNER))
    })
}

fn are(count: usize) -> &'static str {
    if count == 1 { "is" } else { "are" }
}

fn facing(face: &StoodFace) -> Vec3 {
    let [a, b, c] = face.corners;
    (b - a).cross(c - a)
}
