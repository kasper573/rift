//! What a model that comes back from another program lost on the way and what of it is new, told
//! line by line, each of which can be kept as it was.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use bevy::math::{IVec3, Vec3};
use engine::core::content::gltf;
use engine::core::units::{Degrees, Millis};
use ui::words::{self, counted};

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
    Clip(String),
    /// Which of its triangles glow.
    Glow,
    /// A joint that came or went, which nothing can put back alone.
    Joint(String),
}

/// What is made of a part that differs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum PartChoice {
    AsItWas,
    New,
    /// The clip as it came, its keys spread over the time it ran before.
    NewAtItsOldLength,
}

/// A difference between two versions of a model.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelChange {
    pub part: ModelPart,
    pub says: String,
    /// More of it, where there is more to say.
    pub detail: String,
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
    /// The clips taken as they came, but as long as they were.
    stretched: BTreeSet<String>,
}

impl RepairedModel {
    pub fn was(&self) -> &Model {
        &self.was
    }

    /// The model as it came, with all that is kept as it was.
    pub fn model(&self) -> Model {
        let mut model = keeping(&self.was, self.came.clone(), &self.kept);
        for name in &self.stretched {
            if let Some(length) = self.was.clip_length(name) {
                model.stretch_clip(name, length);
            }
        }
        model
    }

    /// What can be made of `part`: nothing but to take it where nothing can put it back.
    pub fn choices(&self, part: &ModelPart) -> Vec<PartChoice> {
        let mut choices = match part {
            ModelPart::Joint(_) => Vec::new(),
            _ => vec![PartChoice::AsItWas, PartChoice::New],
        };
        if let ModelPart::Clip(name) = part
            && self.lengths(name).is_some_and(|(was, now)| was != now)
        {
            choices.push(PartChoice::NewAtItsOldLength);
        }
        choices
    }

    pub fn choice(&self, part: &ModelPart) -> PartChoice {
        match part {
            _ if self.kept.contains(part) => PartChoice::AsItWas,
            ModelPart::Clip(name) if self.stretched.contains(name) => PartChoice::NewAtItsOldLength,
            _ => PartChoice::New,
        }
    }

    pub fn choose(&mut self, part: &ModelPart, choice: PartChoice) {
        self.kept.remove(part);
        if let ModelPart::Clip(name) = part {
            self.stretched.remove(name);
            if choice == PartChoice::NewAtItsOldLength {
                self.stretched.insert(name.clone());
            }
        }
        if choice == PartChoice::AsItWas {
            self.kept.insert(part.clone());
        }
    }

    /// How long the clip `name` ran before, and runs as it came, to the millisecond.
    pub fn lengths(&self, name: &str) -> Option<(Millis, Millis)> {
        let whole = |model: &Model| Some(Millis(model.clip_length(name)?.millis().0.round()));
        Some((whole(&self.was)?, whole(&self.came)?))
    }

    /// What came back as it was, in words, naming `point` where it is among it: nothing where the
    /// model holds no clips and joints.
    pub fn unchanged(&self, point: Option<&str>) -> Option<String> {
        let told = |part: &dyn Fn(&ModelPart) -> bool| {
            self.changes
                .iter()
                .filter(|change| part(&change.part))
                .count()
        };
        let mut said = Vec::new();
        let (clips, changed) = (
            self.was.clips(),
            told(
                &|part| matches!(part, ModelPart::Clip(name) if self.was.clip_length(name).is_some()),
            ),
        );
        let alike = clips.len().saturating_sub(changed);
        if alike > 0 {
            let other = if changed > 0 { "other " } else { "" };
            said.push(match alike {
                1 => format!("the {other}one clip"),
                many => format!("the {other}{many} clips"),
            });
        }
        let joints = self.was.joints();
        let moved = |name: &String| {
            let mut parts = self.changes.iter().map(|change| &change.part);
            parts.any(|part| matches!(part, ModelPart::Point(point) if point == name))
        };
        let others = joints.iter().filter(|joint| !moved(joint)).count();
        if others > 1 && told(&|part| matches!(part, ModelPart::Joint(_) | ModelPart::Rests)) == 0 {
            let which = if others < joints.len() {
                "the other"
            } else {
                "all"
            };
            let among = (point.map(str::to_owned))
                .filter(|point| joints.contains(point) && !moved(point))
                .map(|point| format!(", {point} among them"));
            let among = among.unwrap_or_default();
            said.push(format!("{which} {others} joints{among}"));
        }
        (!said.is_empty()).then(|| words::join_and(&said))
    }
}

/// Repairs the model `came` from `was`, a version of it from before another program saved it; or why
/// it can't be read.
pub fn repaired(was: &[u8], came: &[u8]) -> Result<RepairedModel, String> {
    if ::gltf::binary::Glb::from_slice(came).is_err() {
        return Err("it isn't a whole glTF binary".to_owned());
    }
    gltf::inspect(came)?;
    let mut was = Model::read(was).map_err(|reason| format!("the old file: {reason}"))?;
    let mut came = Model::read(came)?;
    let meant = came.take_mark();
    if was.shows_nothing() {
        came.take_stand_in();
    }
    came.take_wrapping(&was);
    came.take_unnamed(&was);
    let (_, points, rests) = stood_as(&was, &came);
    let moved: BTreeSet<String> = rests.into_iter().map(|rest| rest.joint).collect();
    if came.has_joints() && moved.is_subset(&points) {
        // Another program hands every joint back a hair off.
        came.take_rests(&was, &moved);
    }
    let moved = moved.intersection(&points).cloned().collect();
    was.let_go_of(&moved);
    came.let_go_of(&moved);
    came.take_clips_alike(&was);
    let changes = changes(&was, &came);
    let lost = changes.iter().filter(|change| change.lost && !meant);
    let kept = lost.map(|change| change.part.clone()).collect();
    Ok(RepairedModel {
        was,
        came,
        changes,
        kept,
        stretched: BTreeSet::new(),
    })
}

/// How far a named point moves before anyone is told.
const MOVED: f32 = 0.002;
/// How far apart the corners of two triangles may be for them to be the same one.
const SAME_CORNER: f32 = 0.000_1;

/// `came` set right and its joints resting as in `was`, so that what else changed isn't told of
/// every triangle, with the points that stand by themselves left where they are, and all that rested
/// elsewhere.
fn stood_as(was: &Model, came: &Model) -> (Model, BTreeSet<String>, Vec<MovedRest>) {
    let mut stood = came.clone();
    stood.set_fit(was.fit().unwrap_or_default());
    if !stood.has_joints() && !was.shows_nothing() {
        return (stood, BTreeSet::new(), Vec::new());
    }
    let points = stood.lone_points(was);
    let rests = stood.moved_rests(was);
    if rests.iter().any(|rest| !points.contains(&rest.joint)) {
        stood.take_rests(was, &points);
    }
    (stood, points, rests)
}

/// Everything `came` holds otherwise than `was`.
pub fn changes(was: &Model, came: &Model) -> Vec<ModelChange> {
    let mut changes = Vec::new();
    let mut tell = |part: ModelPart, says: String, detail: String, lost: bool| {
        changes.push(ModelChange {
            part,
            says,
            detail,
            lost,
        });
    };
    let nothing = String::new;
    if was.fit() != came.fit() {
        let lost = came.fit().is_none();
        tell(
            ModelPart::Fit,
            if lost {
                "How it is turned, sized and lifted is gone".to_owned()
            } else {
                "It is turned, sized or lifted otherwise".to_owned()
            },
            nothing(),
            lost,
        );
    }
    let (came, points, rests) = stood_as(was, came);
    let turned: BTreeMap<&str, Degrees> = (rests.iter())
        .filter(|rest| points.contains(&rest.joint))
        .map(|rest| (rest.joint.as_str(), rest.turned))
        .collect();
    let joints = rests.iter().filter(|rest| !points.contains(&rest.joint));
    if let Some(says) = told_of_rests(&joints.collect::<Vec<_>>()) {
        tell(ModelPart::Rests, says, nothing(), true);
    }
    let came = &came;
    let (was_joints, came_joints) = (was.joints(), came.joints());
    for (joint, says) in (came_joints.difference(&was.names()))
        .map(|joint| (joint, "is new"))
        .chain((was_joints.difference(&came.names())).map(|joint| (joint, "is gone")))
    {
        let part = ModelPart::Joint(joint.clone());
        tell(part, format!("Joint: {joint} {says}"), nothing(), false);
    }
    let (was_meshes, came_meshes) = (was.meshes(), came.meshes());
    let (old, new) = (Triangles::of(was), Triangles::of(came));
    for name in &came_meshes {
        if !was_meshes.contains(name) {
            tell(
                ModelPart::Shape(name.clone()),
                format!("Shape: {name} is new"),
                nothing(),
                false,
            );
            continue;
        }
        let fresh = new.missing_in(&old, name);
        let gone = old.missing_in(&new, name);
        if fresh > 0 || gone > 0 {
            let (count, of, how) = if fresh > 0 {
                (fresh, new.count_in(name), "new or moved")
            } else {
                (gone, old.count_in(name), "gone")
            };
            let says = format!(
                "Shape: {} of its {} {} {how}",
                words::thousands(count),
                counted_thousands(of, "triangle"),
                are(count)
            );
            let detail = format!("The mesh {name}");
            tell(ModelPart::Shape(name.clone()), says, detail, false);
        }
    }
    for name in was_meshes.iter().filter(|name| !came_meshes.contains(name)) {
        tell(
            ModelPart::Shape(name.clone()),
            format!("Shape: {name} is gone"),
            nothing(),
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
        tell(ModelPart::Material(name.clone()), says, nothing(), lost);
    }
    let (was_points, came_points) = (was.points(), came.points());
    for (name, at) in &came_points {
        let Some(known) = was_points.get(name) else {
            continue;
        };
        let moved = known.distance(*at);
        let turned = turned.get(name.as_str()).filter(|turned| turned.0 >= 1.0);
        let says = match turned {
            _ if moved > MOVED => format!("{name} moved {:.0} mm", moved * 1000.0),
            Some(turned) => format!("{name} turned {:.0}°", turned.0),
            None => continue,
        };
        tell(ModelPart::Point(name.clone()), says, nothing(), false);
    }
    let mut clips = was.clips();
    clips.extend(
        came.clips()
            .into_iter()
            .filter(|name| was.clip_length(name).is_none()),
    );
    for name in clips {
        let millis = |model: &Model| Some(model.clip_length(&name)?.millis().0.round());
        let (says, detail) = match (millis(was), millis(came)) {
            (Some(_), None) => (format!("Clip: {name} is gone"), nothing()),
            (None, _) => (format!("Clip: {name} is new"), nothing()),
            (Some(before), Some(now)) => {
                if came.clip_change(was, &name) != Some(ClipChange::Changed) {
                    continue;
                }
                let says = match now - before {
                    0.0 => format!("{name} moves otherwise than before"),
                    less if less < 0.0 => {
                        format!("{name} is {:.0} ms shorter than before", -less)
                    }
                    more => format!("{name} is {more:.0} ms longer than before"),
                };
                let whole = |millis: f32| words::thousands(millis as usize);
                let detail = if now == before {
                    format!("{} ms, as it was", whole(now))
                } else {
                    format!("{} ms, was {}", whole(now), whole(before))
                };
                (says, detail)
            }
        };
        tell(ModelPart::Clip(name), says, detail, false);
    }
    let (known, glowing) = (carried(was, came), came.glowing());
    let dark = known.difference(&glowing).count();
    let lit = glowing.difference(&known).count();
    if dark > 0 || lit > 0 {
        let says = if dark > 0 {
            format!("Glow: {} lost it", counted(dark, "triangle"))
        } else {
            let give = if lit == 1 { "gives" } else { "give" };
            format!("Glow: {} {give} off light", counted(lit, "triangle"))
        };
        let detail = if was.glowing().is_empty() {
            "None did before".to_owned()
        } else {
            nothing()
        };
        tell(ModelPart::Glow, says, detail, glowing.is_empty());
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
            ModelPart::Rests => {
                let points = came.lone_points(was);
                came.take_rests(was, &points);
            }
            ModelPart::Shape(name) => came.take_shape(was, name),
            ModelPart::Material(name) => came.take_material(was, name),
            ModelPart::Point(name) => came.take_point(was, name),
            ModelPart::Clip(name) => came.take_clip(was, name),
            ModelPart::Glow => {
                let glowing = carried(was, &came);
                came.set_glowing(&glowing);
            }
            ModelPart::Joint(_) => {}
        }
    }
    came
}

/// The joints that rest elsewhere, as one line: an export writes them all as they stood in the frame
/// that was open.
fn told_of_rests(moved: &[&MovedRest]) -> Option<String> {
    let far = |rest: &MovedRest| {
        if rest.by.0 >= f64::from(MOVED) {
            format!("moved {:.0} mm", rest.by.0 * 1000.0)
        } else {
            format!("turned {:.0}°", rest.turned.0)
        }
    };
    let most = moved.iter().copied().max_by(|a, b| {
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

/// The triangles of `came` that glow where `was` says which do: one it has with the same three
/// corners facing the same way as it glows there, and one it lacks as it came.
fn carried(was: &Model, came: &Model) -> BTreeSet<Face> {
    let known = Triangles::of(was);
    let mut glowing = came.glowing();
    for face in came.faces() {
        let faces = facing(&face);
        let mut same = known
            .same_as(&face)
            .filter(|same| facing(same).dot(faces) > 0.0)
            .peekable();
        if same.peek().is_none() {
            continue;
        }
        if same.any(|same| same.glows) {
            glowing.insert(face.face);
        } else {
            glowing.remove(&face.face);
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

    fn count_in(&self, name: &str) -> usize {
        let faces = self.near.values().flatten();
        faces
            .filter(|face| self.meshes[face.face.mesh] == name)
            .count()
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

fn counted_thousands(count: usize, noun: &str) -> String {
    let plural = words::plural(count);
    format!("{} {noun}{plural}", words::thousands(count))
}

fn are(count: usize) -> &'static str {
    if count == 1 { "is" } else { "are" }
}

fn facing(face: &StoodFace) -> Vec3 {
    let [a, b, c] = face.corners;
    (b - a).cross(c - a)
}
