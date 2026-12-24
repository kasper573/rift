//! The joints a model moves on: how they rest, and the shapes that hang on them.

use std::collections::{BTreeMap, BTreeSet};

use bevy::math::{Mat3, Mat4, Vec3};
use engine::core::units::{Degrees, Meters};
use gltf::json;
use gltf::json::accessor::{ComponentType, Type};
use gltf::json::mesh::Semantic;
use gltf::json::validation::Checked;

use super::{Model, le, matrix_of, parts_of};

/// What a point says of each of the joints it hangs on.
type Hung<T> = [T; 4];

/// A joint that rests elsewhere than it did.
#[derive(Clone, Debug, PartialEq)]
pub struct MovedRest {
    pub joint: String,
    pub by: Meters,
    pub turned: Degrees,
}

/// How far a joint may rest from where it did before anyone is told.
const MOVED: f32 = 0.002;
const TURNED: f32 = 0.5;

/// The shape hung on the joints of a model that has none, for another program to open them by.
const STAND_IN: &str = "stand-in";

impl Model {
    /// The joints and points that rest elsewhere than in `was`, under the joint they hang from, by
    /// how far that is as the model stands: joints may be laid out in units of their own.
    pub fn moved_rests(&self, was: &Model) -> Vec<MovedRest> {
        let known = was.resting();
        let (worlds, parents) = (was.worlds(), was.parents());
        let moved = self.resting().into_iter().filter_map(|(joint, node)| {
            let (turn, _, at) = parts_of(&self.root.nodes[node]);
            let there = *known.get(&joint)?;
            let (known_turn, _, known_at) = parts_of(&was.root.nodes[there]);
            let above = parents[there].map_or(Mat4::IDENTITY, |parent| worlds[parent]);
            let by = above.transform_vector3(at - known_at).length();
            let turned = turn.angle_between(known_turn).to_degrees();
            (by > MOVED || turned > TURNED).then_some(MovedRest {
                joint,
                by: Meters(f64::from(by)),
                turned: Degrees(turned),
            })
        });
        moved.collect()
    }

    /// The names of the joints its shapes hang on, or its clips move where it shows nothing.
    pub fn joints(&self) -> BTreeSet<String> {
        let hung = self.root.skins.iter().flat_map(|skin| &skin.joints);
        let mut joints: BTreeSet<usize> = hung.map(|joint| joint.value()).collect();
        if joints.is_empty() {
            let channels = self.root.animations.iter().flat_map(|clip| &clip.channels);
            joints.extend(channels.map(|channel| channel.target.node.value()));
        }
        let named = joints.iter();
        named
            .filter_map(|&joint| self.root.nodes[joint].name.clone())
            .collect()
    }

    /// The name of every node.
    pub(crate) fn names(&self) -> BTreeSet<String> {
        let nodes = self.root.nodes.iter();
        nodes.filter_map(|node| node.name.clone()).collect()
    }

    /// Whether it holds no shape at all, as a file of clips does.
    pub fn shows_nothing(&self) -> bool {
        self.root.meshes.is_empty()
    }

    /// The points of this model and of `was` that stand by themselves: no shape hangs on them and
    /// no clip moves them, so one that stands elsewhere is moved by whoever edited the model,
    /// where a joint may only stand as the frame that was open left it.
    pub fn lone_points(&self, was: &Model) -> BTreeSet<String> {
        let (here, there) = (self.still_points(), was.still_points());
        here.intersection(&there).cloned().collect()
    }

    fn still_points(&self) -> BTreeSet<String> {
        // A file of clips shows nothing, which leaves nothing to tell a point from a joint by.
        if self.shows_nothing() || !self.has_joints() {
            return BTreeSet::new();
        }
        let mut points: BTreeSet<String> = (self.resting().into_iter())
            .filter(|(_, node)| {
                let children = &self.root.nodes[*node].children;
                children.as_ref().is_none_or(Vec::is_empty)
            })
            .map(|(name, _)| name)
            .collect();
        for joint in self.holding().into_iter().chain(self.moved_by_clips()) {
            points.remove(&joint);
        }
        points
    }

    /// The names of the joints some shape hangs on.
    fn holding(&self) -> BTreeSet<String> {
        let mut holding = BTreeSet::new();
        for skin in 0..self.root.skins.len() {
            let joints = self.joints_of(skin);
            for mesh in self.meshes_on(skin) {
                for of in &self.root.meshes[mesh].primitives {
                    let corners = self.corners(of);
                    let hung = corners.and_then(|corners| self.hung(of, corners));
                    for (on, weights) in hung.into_iter().flatten() {
                        let held = on.iter().zip(weights).filter(|(_, weight)| *weight > 0.0);
                        holding.extend(
                            held.map(|(joint, _)| usize::from(*joint))
                                .filter_map(|joint| joints.get(joint).copied()),
                        );
                    }
                }
            }
        }
        let named = holding.into_iter();
        named
            .filter_map(|joint| self.root.nodes[joint].name.clone())
            .collect()
    }

    /// Rests every joint and point as in `was` but those of `but`, and hangs the shapes on them as
    /// they hung there, each moved to look at rest as it does on the joints as `was` rests them.
    pub fn take_rests(&mut self, was: &Model, but: &BTreeSet<String>) {
        self.rest_as(was, |joint| !but.contains(joint));
    }

    pub(super) fn rest_as(&mut self, was: &Model, taken: impl Fn(&str) -> bool) {
        let known = was.resting();
        let binds_there = was.binds_by_name();
        let hung_here: Vec<Vec<Mat4>> = (0..self.root.skins.len())
            .map(|skin| self.binds(skin))
            .collect();
        for (name, node) in self.resting() {
            let Some(&there) = known.get(&name).filter(|_| taken(&name)) else {
                continue;
            };
            let there = &was.root.nodes[there];
            let (matrix, turn, size, at) =
                (there.matrix, there.rotation, there.scale, there.translation);
            let node = &mut self.root.nodes[node];
            node.matrix = matrix;
            node.rotation = turn;
            node.scale = size;
            node.translation = at;
        }
        let worlds = self.worlds();
        let parents = self.parents();
        for (skin, came) in hung_here.into_iter().enumerate() {
            let joints = self.joints_of(skin);
            let named: Vec<Option<Mat4>> = (joints.iter())
                .map(|&joint| {
                    let name = self.root.nodes[joint].name.as_ref()?;
                    binds_there.get(name).filter(|_| taken(name)).copied()
                })
                .collect();
            // One that isn't taken hangs as the nearest one above it that is.
            let binds: Vec<Mat4> = (joints.iter().enumerate())
                .map(|(index, &joint)| {
                    if let Some(bind) = named[index] {
                        return bind;
                    }
                    let mut above = std::iter::successors(parents[joint], |&above| parents[above]);
                    let known = above.find_map(|above| {
                        let index = joints.iter().position(|&joint| joint == above)?;
                        Some(worlds[above] * named[index]?)
                    });
                    known.map_or(came[index], |space| worlds[joint].inverse() * space)
                })
                .collect();
            let from: Vec<Mat4> = (joints.iter().zip(&came))
                .map(|(&joint, bind)| worlds[joint] * *bind)
                .collect();
            let to: Vec<Mat4> = (joints.iter().zip(&binds))
                .map(|(&joint, bind)| worlds[joint] * *bind)
                .collect();
            for mesh in self.meshes_on(skin) {
                self.carry(mesh, &from, &to);
            }
            self.set_binds(skin, &binds);
        }
    }

    /// Makes every named point that hangs under a joint of a skin a joint of it too, one no shape
    /// hangs on: another program keeps the joints of a skin where they are. Answers their names.
    pub fn make_points_joints(&mut self) -> Vec<String> {
        let worlds = self.worlds();
        let parents = self.parents();
        let mut made = Vec::new();
        for skin in 0..self.root.skins.len() {
            let joints = self.joints_of(skin);
            let mut binds = self.binds(skin);
            let mut added = Vec::new();
            for (node, held) in self.root.nodes.iter().enumerate() {
                let Some(name) = held.name.as_ref().filter(|_| is_point(held)) else {
                    continue;
                };
                if joints.contains(&node) {
                    continue;
                }
                let mut above = std::iter::successors(parents[node], |&above| parents[above]);
                let under = above.find_map(|above| joints.iter().position(|&held| held == above));
                if let Some(under) = under {
                    binds.push(worlds[node].inverse() * worlds[joints[under]] * binds[under]);
                    added.push(json::Index::new(node as u32));
                    made.push(name.clone());
                }
            }
            if !added.is_empty() {
                self.root.skins[skin].joints.extend(added);
                self.set_binds(skin, &binds);
            }
        }
        made
    }

    /// Hangs a shape nobody would notice on every joint of a model that shows nothing, as a file of
    /// clips does: another program opens joints as such only where a shape hangs on them.
    pub fn add_stand_in(&mut self) {
        let joints: Vec<usize> = self.resting().into_values().collect();
        if joints.is_empty() || !self.root.meshes.is_empty() {
            return;
        }
        let worlds = self.worlds();
        let binds: Vec<Mat4> = joints
            .iter()
            .map(|&joint| worlds[joint].inverse())
            .collect();
        let skin = self.root.push(json::Skin {
            joints: joints
                .iter()
                .map(|&joint| json::Index::new(joint as u32))
                .collect(),
            extensions: None,
            extras: Default::default(),
            inverse_bind_matrices: None,
            name: None,
            skeleton: None,
        });
        self.set_binds(skin.value(), &binds);
        const TINY: f32 = 0.000_1;
        let floats = |parts: &[f32]| parts.iter().flat_map(le).collect::<Vec<u8>>();
        let corners = [0.0, 0.0, 0.0, TINY, 0.0, 0.0, 0.0, TINY, 0.0];
        let bounds = Some((
            serde_json::json!([0.0, 0.0, 0.0]),
            serde_json::json!([TINY, TINY, 0.0]),
        ));
        let kind = (ComponentType::F32, Type::Vec3);
        let positions = self.push_data(&floats(&corners), 3, kind, (bounds, false));
        let weights = [1.0, 0.0, 0.0, 0.0].repeat(3);
        let kind = (ComponentType::F32, Type::Vec4);
        let weights = self.push_data(&floats(&weights), 3, kind, (None, false));
        let kind = (ComponentType::U16, Type::Vec4);
        let on = self.push_data(&[0; 24], 3, kind, (None, false));
        let attributes = [
            (Semantic::Positions, positions),
            (Semantic::Weights(0), weights),
            (Semantic::Joints(0), on),
        ];
        let mesh = self.root.push(json::Mesh {
            extensions: None,
            extras: Default::default(),
            name: Some(STAND_IN.to_owned()),
            primitives: vec![json::mesh::Primitive {
                attributes: attributes
                    .into_iter()
                    .map(|(semantic, accessor)| (Checked::Valid(semantic), accessor))
                    .collect(),
                extensions: None,
                extras: Default::default(),
                indices: None,
                material: None,
                mode: Checked::Valid(json::mesh::Mode::Triangles),
                targets: None,
            }],
            weights: None,
        });
        let node = self.root.push(json::Node {
            name: Some(STAND_IN.to_owned()),
            mesh: Some(mesh),
            skin: Some(skin),
            ..Default::default()
        });
        if let Some(scene) = self.shown_scene() {
            self.root.scenes[scene].nodes.push(node);
        }
    }

    /// Takes out what [`Model::add_stand_in`] hung on the joints, wherever another program put it.
    pub fn take_stand_in(&mut self) {
        let is_it = |name: &Option<String>| name.as_deref() == Some(STAND_IN);
        let Some(node) = self.root.nodes.iter().position(|node| is_it(&node.name)) else {
            return;
        };
        self.root.meshes.clear();
        self.root.skins.clear();
        self.root.materials.clear();
        for node in &mut self.root.nodes {
            node.mesh = None;
            node.skin = None;
        }
        self.drop_node(node);
    }

    /// Takes off the node another program put above all others, which does nothing: `was` hung from
    /// none.
    pub fn take_wrapping(&mut self, was: &Model) {
        let [scene] = self.root.scenes.as_slice() else {
            return;
        };
        let [top] = scene.nodes.as_slice() else {
            return;
        };
        let top = top.value();
        let node = &self.root.nodes[top];
        let known = (node.name.as_ref()).is_none_or(|name| was.names().contains(name));
        let does = node.mesh.is_some() || node.skin.is_some() || node.extensions.is_some();
        let stands = !matrix_of(node).abs_diff_eq(Mat4::IDENTITY, 1e-5);
        let clips = self.root.animations.iter();
        let mut moved = clips.flat_map(|clip| &clip.channels);
        let moves = moved.any(|channel| channel.target.node.value() == top);
        let skins = self.root.skins.iter();
        let holds = skins.flat_map(|skin| skin.joints.iter().chain(&skin.skeleton));
        let holds = holds.into_iter().any(|joint| joint.value() == top);
        if known || does || stands || moves || holds {
            return;
        }
        let children = self.root.nodes[top].children.take().unwrap_or_default();
        self.root.scenes[0].nodes.extend(children);
        self.drop_node(top);
    }

    /// Takes the node `node` out of the file, which nothing hangs from.
    fn drop_node(&mut self, node: usize) {
        let gone = |held: &json::Index<json::Node>| held.value() == node;
        let moved = |held: &mut json::Index<json::Node>| {
            if held.value() > node {
                *held = json::Index::new(held.value() as u32 - 1);
            }
        };
        self.root.nodes.remove(node);
        let children = self
            .root
            .nodes
            .iter_mut()
            .filter_map(|node| node.children.as_mut());
        let stood = self.root.scenes.iter_mut().map(|scene| &mut scene.nodes);
        for held in children.chain(stood) {
            held.retain(|held| !gone(held));
            held.iter_mut().for_each(moved);
        }
        for clip in &mut self.root.animations {
            clip.channels.retain(|channel| !gone(&channel.target.node));
            clip.channels
                .iter_mut()
                .for_each(|channel| moved(&mut channel.target.node));
        }
        for skin in &mut self.root.skins {
            skin.joints
                .iter_mut()
                .chain(&mut skin.skeleton)
                .for_each(moved);
        }
        for node in &mut self.root.nodes {
            node.children.take_if(|children| children.is_empty());
        }
    }

    /// Where the points of a primitive stand on the joints that hold them, where `node` hangs its
    /// mesh on joints.
    pub(super) fn on_joints(
        &self,
        node: usize,
        primitive: usize,
        positions: &[Vec3],
    ) -> Option<Vec<Vec3>> {
        let node = &self.root.nodes[node];
        let (mesh, skin) = (node.mesh?.value(), node.skin?.value());
        let worlds = self.worlds();
        let joints = self.joints_of(skin);
        let held: Vec<Mat4> = (joints.iter().zip(self.binds(skin)))
            .map(|(&joint, bind)| worlds[joint] * bind)
            .collect();
        let of = self.root.meshes[mesh].primitives.get(primitive)?;
        let hung = self.hung(of, positions.len())?;
        let stood = positions.iter().zip(&hung);
        Some(
            stood
                .map(|(at, hung)| mixed(hung, &held).transform_point3(*at))
                .collect(),
        )
    }

    /// Has the shapes the mesh `here` took from the mesh `there` of `other` hang on this model's
    /// joints of the same names, looking at rest as they did there.
    pub(super) fn hang_as(&mut self, here: usize, other: &Model, there: usize) {
        let (Some(skin), Some(from)) = (self.skin_of(here), other.skin_of(there)) else {
            return;
        };
        let joints = self.joints_of(skin);
        let place = |name: &str| {
            let named = |&joint: &usize| self.root.nodes[joint].name.as_deref() == Some(name);
            joints.iter().position(named)
        };
        let parents = other.parents();
        let others = other.joints_of(from);
        let places: Vec<usize> = (others.iter())
            .map(|&joint| {
                let mut up = std::iter::successors(Some(joint), |&joint| parents[joint]);
                up.find_map(|joint| place(other.root.nodes[joint].name.as_deref()?))
                    .unwrap_or_default()
            })
            .collect();
        let worlds = self.worlds();
        let binds = self.binds(skin);
        let to: Vec<Mat4> = (joints.iter().zip(&binds))
            .map(|(&joint, bind)| worlds[joint] * *bind)
            .collect();
        let their_worlds = other.worlds();
        let their: Vec<Mat4> = (others.iter().zip(other.binds(from)))
            .map(|(&joint, bind)| their_worlds[joint] * bind)
            .collect();
        for primitive in 0..self.root.meshes[here].primitives.len() {
            let of = self.root.meshes[here].primitives[primitive].clone();
            let Some(corners) = self.corners(&of) else {
                continue;
            };
            let Some(hung) = self.hung(&of, corners) else {
                continue;
            };
            let there = |joint: u16| places.get(usize::from(joint)).copied().unwrap_or_default();
            let mixes: Vec<Mat4> = (hung.iter())
                .map(|hung| {
                    let on = (hung.0.map(|joint| there(joint) as u16), hung.1);
                    mixed(&on, &to).inverse() * mixed(hung, &their)
                })
                .collect();
            self.move_points(here, primitive, &mixes);
            let named: Vec<u8> = (hung.iter())
                .flat_map(|(joints, _)| joints.map(|joint| there(joint) as u16))
                .flat_map(u16::to_le_bytes)
                .collect();
            let kind = (ComponentType::U16, Type::Vec4);
            let named = self.push_data(&named, corners, kind, (None, false));
            self.root.meshes[here].primitives[primitive]
                .attributes
                .insert(Checked::Valid(Semantic::Joints(0)), named);
        }
    }

    /// Moves the points of `mesh`, which hung on joints that held them as `from`, so that they look
    /// the same on joints that hold them as `to`.
    fn carry(&mut self, mesh: usize, from: &[Mat4], to: &[Mat4]) {
        for primitive in 0..self.root.meshes[mesh].primitives.len() {
            let of = self.root.meshes[mesh].primitives[primitive].clone();
            let Some(hung) = self
                .corners(&of)
                .and_then(|corners| self.hung(&of, corners))
            else {
                continue;
            };
            let mixes: Vec<Mat4> = (hung.iter())
                .map(|hung| mixed(hung, to).inverse() * mixed(hung, from))
                .collect();
            self.move_points(mesh, primitive, &mixes);
        }
    }

    /// Moves each point of a primitive by its own of `by`, and turns what it faces with it.
    fn move_points(&mut self, mesh: usize, primitive: usize, by: &[Mat4]) {
        if by.iter().all(|by| by.abs_diff_eq(Mat4::IDENTITY, 1e-6)) {
            return;
        }
        let of = self.root.meshes[mesh].primitives[primitive].clone();
        let held = |semantic| of.attributes.get(&Checked::Valid(semantic)).copied();
        let mut moved = Vec::new();
        if let Some(positions) = held(Semantic::Positions).and_then(|held| self.floats::<3>(held)) {
            let positions: Vec<Vec3> = (positions.into_iter().zip(by))
                .map(|(at, by)| by.transform_point3(at.into()))
                .collect();
            let bound = |pick: fn(Vec3, Vec3) -> Vec3| {
                let bound = positions.iter().copied().reduce(pick).unwrap_or_default();
                serde_json::json!(bound.to_array())
            };
            let bounds = Some((bound(Vec3::min), bound(Vec3::max)));
            let bytes = positions.iter().flat_map(|at| at.to_array());
            let bytes: Vec<u8> = bytes.flat_map(|part| le(&part)).collect();
            moved.push((Semantic::Positions, bytes, Type::Vec3, bounds));
        }
        if let Some(normals) = held(Semantic::Normals).and_then(|held| self.floats::<3>(held)) {
            let bytes: Vec<u8> = (normals.into_iter().zip(by))
                .flat_map(|(way, by)| {
                    let across = Mat3::from_mat4(*by).inverse().transpose();
                    (across * Vec3::from(way)).normalize_or_zero().to_array()
                })
                .flat_map(|part| le(&part))
                .collect();
            moved.push((Semantic::Normals, bytes, Type::Vec3, None));
        }
        if let Some(tangents) = held(Semantic::Tangents).and_then(|held| self.floats::<4>(held)) {
            let bytes: Vec<u8> = (tangents.into_iter().zip(by))
                .flat_map(|([x, y, z, side], by)| {
                    let way = by.transform_vector3(Vec3::new(x, y, z)).normalize_or_zero();
                    way.extend(side).to_array()
                })
                .flat_map(|part| le(&part))
                .collect();
            moved.push((Semantic::Tangents, bytes, Type::Vec4, None));
        }
        for (semantic, bytes, kind, bounds) in moved {
            let kind = (ComponentType::F32, kind);
            let accessor = self.push_data(&bytes, by.len(), kind, (bounds, false));
            self.root.meshes[mesh].primitives[primitive]
                .attributes
                .insert(Checked::Valid(semantic), accessor);
        }
    }

    /// Every named node that shows nothing itself, the first of a name.
    fn resting(&self) -> BTreeMap<String, usize> {
        let mut resting = BTreeMap::new();
        for (index, node) in self.root.nodes.iter().enumerate() {
            if let Some(name) = node.name.as_ref().filter(|_| is_point(node)) {
                resting.entry(name.clone()).or_insert(index);
            }
        }
        resting
    }

    /// The bind of each joint of the model's skins, by its name.
    fn binds_by_name(&self) -> BTreeMap<String, Mat4> {
        let mut binds = BTreeMap::new();
        for skin in 0..self.root.skins.len() {
            for (joint, bind) in self.joints_of(skin).into_iter().zip(self.binds(skin)) {
                if let Some(name) = self.root.nodes[joint].name.clone() {
                    binds.entry(name).or_insert(bind);
                }
            }
        }
        binds
    }

    /// Where every node rests, those the scene doesn't stand too.
    pub(super) fn worlds(&self) -> Vec<Mat4> {
        let parents = self.parents();
        let mut worlds = vec![None; self.root.nodes.len()];
        for node in 0..worlds.len() {
            let mut open = vec![node];
            let mut seen = BTreeSet::from([node]);
            while let Some(above) =
                parents[open[open.len() - 1]].filter(|&above| seen.insert(above))
            {
                if worlds[above].is_some() {
                    break;
                }
                open.push(above);
            }
            for node in open.into_iter().rev() {
                let above = parents[node].and_then(|above| worlds[above]);
                let above = above.unwrap_or(Mat4::IDENTITY);
                worlds[node].get_or_insert(above * matrix_of(&self.root.nodes[node]));
            }
        }
        worlds.into_iter().map(Option::unwrap_or_default).collect()
    }

    pub(super) fn joints_of(&self, skin: usize) -> Vec<usize> {
        let joints = self.root.skins[skin].joints.iter();
        joints.map(|joint| joint.value()).collect()
    }

    /// The inverse of where each joint of `skin` was as shapes were hung on it.
    fn binds(&self, skin: usize) -> Vec<Mat4> {
        let held = self.root.skins[skin].inverse_bind_matrices;
        let held = held.and_then(|held| self.floats::<16>(held));
        let held = held.unwrap_or_default();
        (0..self.root.skins[skin].joints.len())
            .map(|joint| {
                held.get(joint)
                    .map_or(Mat4::IDENTITY, Mat4::from_cols_array)
            })
            .collect()
    }

    fn set_binds(&mut self, skin: usize, binds: &[Mat4]) {
        let bytes: Vec<u8> = (binds.iter())
            .flat_map(|bind| bind.to_cols_array())
            .flat_map(|part| le(&part))
            .collect();
        let kind = (ComponentType::F32, Type::Mat4);
        let held = self.push_data(&bytes, binds.len(), kind, (None, false));
        self.root.skins[skin].inverse_bind_matrices = Some(held);
    }

    fn meshes_on(&self, skin: usize) -> BTreeSet<usize> {
        let nodes = self.root.nodes.iter();
        let on = nodes.filter(|node| node.skin.is_some_and(|held| held.value() == skin));
        on.filter_map(|node| Some(node.mesh?.value())).collect()
    }

    pub(super) fn skin_of(&self, mesh: usize) -> Option<usize> {
        let mut nodes = self.root.nodes.iter();
        nodes.find_map(|node| {
            let held = node.mesh.is_some_and(|held| held.value() == mesh);
            node.skin.filter(|_| held).map(|skin| skin.value())
        })
    }

    fn corners(&self, of: &json::mesh::Primitive) -> Option<usize> {
        let positions = of.attributes.get(&Checked::Valid(Semantic::Positions))?;
        Some(self.root.accessors[positions.value()].count.0 as usize)
    }

    /// The joints each of a primitive's `corners` hangs on, and by how much.
    pub(super) fn hung(
        &self,
        of: &json::mesh::Primitive,
        corners: usize,
    ) -> Option<Vec<(Hung<u16>, Hung<f32>)>> {
        let held = |semantic| of.attributes.get(&Checked::Valid(semantic)).copied();
        let joints = self.parts::<u16>(held(Semantic::Joints(0))?, |component, part| {
            match (component, part) {
                (ComponentType::U8, &[a]) => Some(u16::from(a)),
                (ComponentType::U16, &[a, b]) => Some(u16::from_le_bytes([a, b])),
                _ => None,
            }
        })?;
        let weights = self.parts::<f32>(held(Semantic::Weights(0))?, |component, part| {
            match (component, part) {
                (ComponentType::U8, &[a]) => Some(f32::from(a) / f32::from(u8::MAX)),
                (ComponentType::U16, &[a, b]) => {
                    Some(f32::from(u16::from_le_bytes([a, b])) / f32::from(u16::MAX))
                }
                (ComponentType::F32, &[a, b, c, d]) => Some(f32::from_le_bytes([a, b, c, d])),
                _ => None,
            }
        })?;
        let whole = joints.len() == corners && weights.len() == corners;
        whole.then(|| joints.into_iter().zip(weights).collect())
    }

    fn parts<T: Copy + Default>(
        &self,
        accessor: json::Index<json::Accessor>,
        read: impl Fn(ComponentType, &[u8]) -> Option<T>,
    ) -> Option<Vec<Hung<T>>> {
        let (component, kind) = self.kind_of(accessor);
        if kind != Type::Vec4 {
            return None;
        }
        let elements = self.elements(accessor).into_iter();
        elements
            .map(|element| {
                let mut out = [T::default(); 4];
                for (part, bytes) in out.iter_mut().zip(element.chunks(component.size())) {
                    *part = read(component, bytes)?;
                }
                Some(out)
            })
            .collect()
    }
}

fn is_point(node: &json::Node) -> bool {
    node.mesh.is_none() && node.camera.is_none()
}

/// How a point that hangs on several joints is held by all of them together.
fn mixed((joints, weights): &(Hung<u16>, Hung<f32>), held: &[Mat4]) -> Mat4 {
    let mut all = Mat4::ZERO;
    let mut whole = 0.0;
    for (&joint, &weight) in joints.iter().zip(weights) {
        if let Some(held) = held.get(usize::from(joint)).filter(|_| weight > 0.0) {
            all += *held * weight;
            whole += weight;
        }
    }
    if whole > 0.0 {
        all * (1.0 / whole)
    } else {
        Mat4::IDENTITY
    }
}
