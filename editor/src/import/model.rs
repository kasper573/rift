//! A model of a thing or a body as the editor changes it: how it is set right without the program it
//! was made in, which of its triangles glow, how its joints rest and what its clips move, and what an
//! import owes it. Everything it holds that nothing here changes stays as its program wrote it.

mod clips;
mod drawn;
mod joined;
mod skin;

pub use clips::ClipChange;
pub use drawn::{CornerSaid, DrawnFace, DrawnShape};
pub use skin::MovedRest;

use std::collections::{BTreeMap, BTreeSet, HashMap};

use bevy::asset::RenderAssetUsages;
use bevy::math::{EulerRot, IVec3, Mat4, Quat, Vec2, Vec3};
use bevy::mesh::{Indices, Mesh, PrimitiveTopology, VertexAttributeValues};
use engine::core::content::gltf::{glb, push_accessor, sign};
use engine::core::units::{Degrees, Meters};
use gltf::json;
use gltf::json::accessor::{ComponentType, GenericComponentType, Type};
use gltf::json::validation::{Checked, USize64};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The node a model hangs from when it is turned, sized or lifted here and had no such node.
const FIT_NODE: &str = "fit";

/// What the export set up by the editor writes into a model, so its import knows every difference
/// is meant.
pub const MEANT_MARK: &str = "opened from the game";

#[derive(Clone)]
pub struct Model {
    root: json::Root,
    bin: Vec<u8>,
}

/// How a model is set right without its program.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fit {
    /// How far the model is turned on the spot.
    pub turn: Degrees,
    /// How many times the size it was made in the model is.
    #[serde(rename = "size")]
    pub scale: f32,
    /// How far the model is raised off the ground.
    pub lift: Meters,
}

impl Default for Fit {
    fn default() -> Fit {
        Fit {
            turn: Degrees(0.0),
            scale: 1.0,
            lift: Meters(0.0),
        }
    }
}

/// A triangle of a model by where its file holds it: the mesh, its primitive and the place among
/// that primitive's triangles.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Face {
    pub mesh: usize,
    pub primitive: usize,
    pub triangle: usize,
}

/// A triangle as the model stands.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StoodFace {
    pub face: Face,
    pub corners: [Vec3; 3],
    pub glows: bool,
}

/// A lamp a model holds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ModelLamp {
    pub at: Vec3,
    pub color: [f32; 3],
}

/// How a material of a model looks, wherever the model's file holds its pictures.
#[derive(Clone, Debug, PartialEq)]
pub struct MaterialLook {
    pub two_sided: bool,
    pub values: String,
    pub pictures: Vec<Option<String>>,
}

impl Model {
    pub fn read(bytes: &[u8]) -> Result<Model, String> {
        let parsed = gltf::Gltf::from_slice(bytes).map_err(|error| error.to_string())?;
        let bin = parsed.blob.unwrap_or_default();
        let root = parsed.document.into_json();
        if root.buffers.iter().any(|buffer| buffer.uri.is_some()) {
            return Err("it keeps its shape in a file of its own".to_owned());
        }
        let model = Model { root, bin };
        model.check_held()?;
        Ok(model)
    }

    /// The model as a file, signed as taken in.
    pub fn write(mut self) -> Vec<u8> {
        self.compact();
        self.root.buffers = if self.root.buffer_views.is_empty() {
            Vec::new()
        } else {
            vec![json::Buffer {
                byte_length: USize64::from(self.bin.len()),
                extensions: None,
                extras: Default::default(),
                name: None,
                uri: None,
            }]
        };
        let written = glb(&self.root, self.bin);
        sign(&written).unwrap_or(written)
    }

    /// Whether the export the editor sets up wrote it. The mark is taken out.
    pub fn take_mark(&mut self) -> bool {
        let marked = self.root.asset.copyright.as_deref() == Some(MEANT_MARK);
        if marked {
            self.root.asset.copyright = None;
        }
        marked
    }

    pub fn materials(&self) -> Vec<String> {
        let materials = self.root.materials.iter();
        materials
            .map(|material| material.name.clone().unwrap_or_default())
            .collect()
    }

    pub fn has_joints(&self) -> bool {
        !self.root.skins.is_empty()
    }

    /// Whether every shape drawn in the material `name` says how a second picture lies on it.
    pub fn has_second_spots(&self, name: &str) -> bool {
        let materials = self.materials();
        let spots = Checked::Valid(json::mesh::Semantic::TexCoords(1));
        let primitives = (self.root.meshes.iter()).flat_map(|mesh| &mesh.primitives);
        primitives
            .filter(|of| {
                let drawn_in = of.material.and_then(|index| materials.get(index.value()));
                drawn_in.is_some_and(|held| held == name)
            })
            .all(|of| of.attributes.contains_key(&spots))
    }

    // -- how it is set right ------------------------------------------------------------------

    /// How the model stands beside how it was made; none where nothing here ever set it right.
    pub fn fit(&self) -> Option<Fit> {
        let node = &self.root.nodes[self.fit_node()?];
        let (turn, scale, translation) = parts_of(node);
        let (turn, _, _) = turn.to_euler(EulerRot::YXZ);
        Some(Fit {
            turn: Degrees(round(turn.to_degrees(), 3)),
            scale: scale.x,
            lift: Meters(f64::from(round(translation.y, 4))),
        })
    }

    pub fn set_fit(&mut self, fit: Fit) {
        let node = match self.fit_node() {
            Some(node) => node,
            None if fit == Fit::default() => return,
            None => self.hang_from_fit(),
        };
        let turn = Quat::from_rotation_y(fit.turn.0.to_radians());
        let node = &mut self.root.nodes[node];
        node.matrix = None;
        node.rotation = Some(json::scene::UnitQuaternion(turn.to_array()));
        node.scale = Some([fit.scale; 3]);
        node.translation = Some([0.0, fit.lift.0 as f32, 0.0]);
    }

    fn fit_node(&self) -> Option<usize> {
        let [only] = self.scene_nodes() else {
            return None;
        };
        let node = &self.root.nodes[only.value()];
        (node.name.as_deref() == Some(FIT_NODE) && node.mesh.is_none()).then(|| only.value())
    }

    fn hang_from_fit(&mut self) -> usize {
        let hung = self.scene_nodes().to_vec();
        let fit = self.root.push(json::Node {
            name: Some(FIT_NODE.to_owned()),
            children: Some(hung),
            ..Default::default()
        });
        if let Some(scene) = self.shown_scene() {
            self.root.scenes[scene].nodes = vec![fit];
        }
        fit.value()
    }

    fn shown_scene(&self) -> Option<usize> {
        let shown = self.root.scene.map_or(0, |scene| scene.value());
        (shown < self.root.scenes.len()).then_some(shown)
    }

    fn scene_nodes(&self) -> &[json::Index<json::Node>] {
        self.shown_scene()
            .map_or(&[], |scene| &self.root.scenes[scene].nodes)
    }

    // -- its triangles ------------------------------------------------------------------------

    /// Every triangle the model stands with, those of a mesh that stands twice twice.
    pub fn faces(&self) -> Vec<StoodFace> {
        let shapes: Vec<Vec<Option<Shape>>> = (self.root.meshes.iter())
            .map(|mesh| mesh.primitives.iter().map(|of| self.shape(of)).collect())
            .collect();
        let mut faces = Vec::new();
        for (node, world) in self.stood_nodes() {
            let Some(mesh) = self.root.nodes[node].mesh.map(|mesh| mesh.value()) else {
                continue;
            };
            for (primitive, shape) in shapes[mesh].iter().enumerate() {
                let Some(shape) = shape else {
                    continue;
                };
                let stood = self.on_joints(node, primitive, &shape.positions);
                let place = |corner: u32| match &stood {
                    Some(stood) => stood[corner as usize],
                    None => world.transform_point3(shape.positions[corner as usize]),
                };
                for (triangle, corners) in shape.indices.as_chunks::<3>().0.iter().enumerate() {
                    let glows = (shape.alphas.as_ref()).is_some_and(|alphas| {
                        corners.iter().all(|&corner| alphas[corner as usize] < 0.5)
                    });
                    faces.push(StoodFace {
                        face: Face {
                            mesh,
                            primitive,
                            triangle,
                        },
                        corners: corners.map(place),
                        glows,
                    });
                }
            }
        }
        faces
    }

    /// The triangles of the piece `face` is of: those that hang together by their corners.
    pub fn piece_of(&self, face: Face) -> BTreeSet<Face> {
        let faces: Vec<StoodFace> = (self.faces().into_iter())
            .filter(|stood| stood.face.mesh == face.mesh)
            .collect();
        let place = |corner: Vec3| (corner * 10_000.0).round().as_ivec3();
        let mut at_corner: HashMap<IVec3, Vec<usize>> = HashMap::new();
        for (index, stood) in faces.iter().enumerate() {
            for corner in stood.corners {
                at_corner.entry(place(corner)).or_default().push(index);
            }
        }
        let mut piece = BTreeSet::new();
        let start = faces.iter().position(|stood| stood.face == face);
        let mut open: Vec<usize> = start.into_iter().collect();
        while let Some(index) = open.pop() {
            if !piece.insert(faces[index].face) {
                continue;
            }
            for corner in faces[index].corners {
                open.extend(at_corner.remove(&place(corner)).unwrap_or_default());
            }
        }
        piece
    }

    pub fn glowing(&self) -> BTreeSet<Face> {
        let faces = self.faces().into_iter().filter(|stood| stood.glows);
        faces.map(|stood| stood.face).collect()
    }

    /// Has `glowing` give off light, and nothing else of the model.
    pub fn set_glowing(&mut self, glowing: &BTreeSet<Face>) {
        let was = self.glowing();
        let changed: BTreeSet<(usize, usize)> = was
            .symmetric_difference(glowing)
            .map(|face| (face.mesh, face.primitive))
            .collect();
        for (mesh, primitive) in changed {
            let lit = |triangle: usize| {
                glowing.contains(&Face {
                    mesh,
                    primitive,
                    triangle,
                })
            };
            self.light(mesh, primitive, lit);
        }
    }

    /// Writes one primitive's triangles anew, each corner that a lit one and an unlit one share as
    /// two, and how lit each corner is into its colour's fourth part.
    fn light(&mut self, mesh: usize, primitive: usize, lit: impl Fn(usize) -> bool) {
        let of = self.root.meshes[mesh].primitives[primitive].clone();
        let Some(shape) = self.shape(&of) else {
            return;
        };
        let mut place: HashMap<(u32, bool), u32> = HashMap::new();
        let mut from: Vec<(u32, bool)> = Vec::new();
        let indices: Vec<u32> = (shape.indices.iter().enumerate())
            .map(|(corner, &index)| {
                let key = (index, lit(corner / 3));
                *place.entry(key).or_insert_with(|| {
                    from.push(key);
                    from.len() as u32 - 1
                })
            })
            .collect();
        let colors = self.colors(&of, shape.positions.len());
        let mut attributes = BTreeMap::new();
        for (semantic, accessor) in &of.attributes {
            if *semantic == Checked::Valid(json::mesh::Semantic::Colors(0)) {
                continue;
            }
            let picked = from.iter().map(|(index, _)| *index as usize);
            attributes.insert(semantic.clone(), self.picked(*accessor, picked));
        }
        let colors: Vec<u8> = (from.iter())
            .flat_map(|&(index, lit)| {
                let [r, g, b, a] = colors[index as usize];
                let alpha = match (lit, a < u16::MAX / 2) {
                    (true, _) => 0,
                    (false, true) => u16::MAX,
                    (false, false) => a,
                };
                [r, g, b, alpha]
            })
            .flat_map(u16::to_le_bytes)
            .collect();
        let colors = self.push_data(
            &colors,
            from.len(),
            (ComponentType::U16, Type::Vec4),
            (None, true),
        );
        attributes.insert(Checked::Valid(json::mesh::Semantic::Colors(0)), colors);
        let written = &mut self.root.meshes[mesh].primitives[primitive];
        written.attributes = attributes;
        let indices = self.push_indices(&indices);
        self.root.meshes[mesh].primitives[primitive].indices = Some(indices);
    }

    // -- what an import owes it ---------------------------------------------------------------

    /// Works out the tangents of every shape that has a picture laid on it, for a relief to be
    /// turned by, and lacks them.
    pub fn add_tangents(&mut self) {
        for mesh in 0..self.root.meshes.len() {
            for primitive in 0..self.root.meshes[mesh].primitives.len() {
                let of = self.root.meshes[mesh].primitives[primitive].clone();
                if let Some(tangents) = self.tangents(&of) {
                    let bytes: Vec<u8> = tangents.iter().flatten().flat_map(le).collect();
                    let accessor = push_accessor(
                        &mut self.root,
                        &mut self.bin,
                        &bytes,
                        tangents.len(),
                        Type::Vec4,
                        None,
                    );
                    self.root.meshes[mesh].primitives[primitive]
                        .attributes
                        .insert(Checked::Valid(json::mesh::Semantic::Tangents), accessor);
                }
            }
        }
    }

    fn tangents(&self, of: &json::mesh::Primitive) -> Option<Vec<[f32; 4]>> {
        let held = |semantic| of.attributes.get(&Checked::Valid(semantic)).copied();
        if held(json::mesh::Semantic::Tangents).is_some() {
            return None;
        }
        let shape = self.shape(of)?;
        let normals = self.floats::<3>(held(json::mesh::Semantic::Normals)?)?;
        let uvs = self.floats::<2>(held(json::mesh::Semantic::TexCoords(0))?)?;
        let positions: Vec<[f32; 3]> = shape.positions.iter().map(Vec3::to_array).collect();
        let mesh = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::MAIN_WORLD,
        )
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
        .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, normals)
        .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, uvs)
        .with_inserted_indices(Indices::U32(shape.indices))
        .with_generated_tangents()
        .ok()?;
        match mesh.attribute(Mesh::ATTRIBUTE_TANGENT)? {
            VertexAttributeValues::Float32x4(tangents) => Some(tangents.clone()),
            _ => None,
        }
    }

    /// Lays a picture by where each corner lies, along the axis its triangle faces most, a metre of
    /// the model to one of the picture: for every shape of the material `named` nothing says how a
    /// picture lies on.
    pub fn project_pictures(&mut self, named: &str) {
        let materials = self.materials();
        for mesh in 0..self.root.meshes.len() {
            for primitive in 0..self.root.meshes[mesh].primitives.len() {
                let of = &self.root.meshes[mesh].primitives[primitive];
                let uvs = Checked::Valid(json::mesh::Semantic::TexCoords(0));
                let drawn_in = of.material.and_then(|index| materials.get(index.value()));
                if drawn_in.is_none_or(|name| name != named) || of.attributes.contains_key(&uvs) {
                    continue;
                }
                self.project(mesh, primitive);
            }
        }
    }

    fn project(&mut self, mesh: usize, primitive: usize) {
        let of = self.root.meshes[mesh].primitives[primitive].clone();
        let Some(shape) = self.shape(&of) else {
            return;
        };
        let mut place: HashMap<(u32, usize), u32> = HashMap::new();
        let mut from: Vec<(u32, usize)> = Vec::new();
        let mut indices = Vec::with_capacity(shape.indices.len());
        for corners in shape.indices.as_chunks::<3>().0 {
            let [a, b, c] = corners.map(|corner| shape.positions[corner as usize]);
            let faces = (b - a).cross(c - a).abs();
            let axis = if faces.x >= faces.y && faces.x >= faces.z {
                0
            } else if faces.y >= faces.z {
                1
            } else {
                2
            };
            for &corner in corners {
                let next = from.len() as u32;
                indices.push(*place.entry((corner, axis)).or_insert_with(|| {
                    from.push((corner, axis));
                    next
                }));
            }
        }
        let mut attributes = BTreeMap::new();
        for (semantic, accessor) in &of.attributes {
            let picked = from.iter().map(|(index, _)| *index as usize);
            attributes.insert(semantic.clone(), self.picked(*accessor, picked));
        }
        let spots: Vec<u8> = (from.iter())
            .flat_map(|&(index, axis)| {
                let at = shape.positions[index as usize];
                let spot = match axis {
                    0 => Vec2::new(at.z, -at.y),
                    1 => Vec2::new(at.x, at.z),
                    _ => Vec2::new(at.x, -at.y),
                };
                spot.to_array()
            })
            .flat_map(|value| value.to_le_bytes())
            .collect();
        let spots = push_accessor(
            &mut self.root,
            &mut self.bin,
            &spots,
            from.len(),
            Type::Vec2,
            None,
        );
        attributes.insert(Checked::Valid(json::mesh::Semantic::TexCoords(0)), spots);
        let indices = self.push_indices(&indices);
        let written = &mut self.root.meshes[mesh].primitives[primitive];
        written.attributes = attributes;
        written.indices = Some(indices);
    }

    /// The first lamp the model holds.
    pub fn lamp(&self) -> Option<ModelLamp> {
        let document = gltf::Document::from_json(self.root.clone()).ok()?;
        let nodes = self.stood_nodes();
        nodes.into_iter().find_map(|(node, world)| {
            let light = document.nodes().nth(node)?.light()?;
            Some(ModelLamp {
                at: world.transform_point3(Vec3::ZERO),
                color: light.color(),
            })
        })
    }

    // -- carrying over from another version ---------------------------------------------------

    /// Every named point of the model: a node that shows nothing itself, with where it stands.
    pub fn points(&self) -> BTreeMap<String, Vec3> {
        let stood = self.stood_nodes().into_iter();
        stood
            .filter_map(|(index, world)| {
                let node = &self.root.nodes[index];
                let name = node.name.clone().filter(|name| name != FIT_NODE)?;
                let shows = node.mesh.is_some() || node.children.is_some();
                (!shows).then(|| (name, world.transform_point3(Vec3::ZERO)))
            })
            .collect()
    }

    /// Moves the point `name` to where `other` has it.
    pub fn take_point(&mut self, other: &Model, name: &str) {
        if self.has_joints() {
            self.rest_as(other, |joint| joint == name);
            return;
        }
        let Some(&wanted) = other.points().get(name) else {
            return;
        };
        let parents = self.parents();
        let stood: HashMap<usize, Mat4> = self.stood_nodes().into_iter().collect();
        let found = (0..self.root.nodes.len()).find(|&index| {
            let node = &self.root.nodes[index];
            node.name.as_deref() == Some(name) && node.mesh.is_none() && node.children.is_none()
        });
        let Some(index) = found else {
            return;
        };
        let above = parents[index].and_then(|parent| stood.get(&parent));
        let local = above.map_or(wanted, |above| above.inverse().transform_point3(wanted));
        let (turn, scale, _) = parts_of(&self.root.nodes[index]);
        let node = &mut self.root.nodes[index];
        node.matrix = None;
        node.rotation = Some(json::scene::UnitQuaternion(turn.to_array()));
        node.scale = Some(scale.to_array());
        node.translation = Some(local.to_array());
    }

    /// How the material `name` looks.
    pub fn material(&self, name: &str) -> Option<MaterialLook> {
        let index = self.materials().iter().position(|held| held == name)?;
        let mut material = self.root.materials[index].clone();
        let mut pictures = Vec::new();
        for texture in textures_of(&mut material) {
            let source = self.root.textures.get(texture.value())?.source;
            let image = self.root.images.get(source.value())?;
            pictures.push(image.uri.clone().or_else(|| image.name.clone()));
            *texture = json::Index::new(0);
        }
        let two_sided = std::mem::take(&mut material.double_sided);
        Some(MaterialLook {
            two_sided,
            values: serde_json::to_string(&material).ok()?,
            pictures,
        })
    }

    /// Takes the material `name` as `other` has it, with the pictures it names.
    pub fn take_material(&mut self, other: &Model, name: &str) {
        let find = |model: &Model| model.materials().iter().position(|held| held == name);
        let (Some(here), Some(there)) = (find(self), find(other)) else {
            return;
        };
        let mut material = other.root.materials[there].clone();
        for texture in textures_of(&mut material) {
            let Some(mut taken) = other.root.textures.get(texture.value()).cloned() else {
                return;
            };
            let Some(image) = other.root.images.get(taken.source.value()).cloned() else {
                return;
            };
            if image.buffer_view.is_some() {
                return;
            }
            let sampler = taken.sampler.and_then(|sampler| {
                let sampler = other.root.samplers.get(sampler.value())?.clone();
                Some(self.root.push(sampler))
            });
            let held = (self.root.images.iter()).position(|held| held.uri == image.uri);
            taken.source = match held {
                Some(held) => json::Index::new(held as u32),
                None => self.root.push(image),
            };
            taken.sampler = sampler;
            *texture = self.root.push(taken);
        }
        self.root.materials[here] = material;
        for used in &other.root.extensions_used {
            if !self.root.extensions_used.contains(used) {
                self.root.extensions_used.push(used.clone());
            }
        }
    }

    /// The names of the meshes, in the order of the file; an unnamed one goes by its place.
    pub fn meshes(&self) -> Vec<String> {
        let meshes = self.root.meshes.iter().enumerate();
        meshes
            .map(|(index, mesh)| {
                let name = mesh.name.clone().filter(|name| !name.is_empty());
                name.unwrap_or_else(|| format!("{}", index + 1))
            })
            .collect()
    }

    /// Calls each mesh `was` had without a name so again: other programs give every mesh one, by
    /// which it would be told as another.
    pub fn take_unnamed(&mut self, was: &Model) {
        let known = was.meshes();
        let unnamed = was.root.meshes.iter();
        let unnamed = unnamed.filter(|mesh| mesh.name.as_ref().is_none_or(String::is_empty));
        let here = self.meshes();
        let fresh = (self.root.meshes.iter_mut().zip(&here))
            .filter(|(_, name)| !known.contains(name))
            .map(|(mesh, _)| mesh);
        for (mesh, was) in fresh.zip(unnamed) {
            mesh.name = was.name.clone();
        }
    }

    /// Takes the shape of the mesh `name` as `other` has it, drawn in this model's materials of the
    /// same names.
    pub fn take_shape(&mut self, other: &Model, name: &str) {
        let find = |model: &Model| model.meshes().iter().position(|held| held == name);
        let (Some(here), Some(there)) = (find(self), find(other)) else {
            return;
        };
        let materials = self.materials();
        let others = other.materials();
        let mut primitives = other.root.meshes[there].primitives.clone();
        for primitive in &mut primitives {
            for accessor in primitive.attributes.values_mut() {
                *accessor = self.adopted(other, *accessor);
            }
            primitive.indices = primitive
                .indices
                .map(|indices| self.adopted(other, indices));
            primitive.targets = None;
            primitive.material = primitive.material.and_then(|material| {
                let named = others.get(material.value())?;
                let here = materials.iter().position(|held| held == named)?;
                Some(json::Index::new(here as u32))
            });
        }
        self.root.meshes[here].primitives = primitives;
        self.hang_as(here, other, there);
    }

    fn adopted(
        &mut self,
        other: &Model,
        accessor: json::Index<json::Accessor>,
    ) -> json::Index<json::Accessor> {
        let held = other.root.accessors[accessor.value()].clone();
        let elements = other.elements(accessor);
        let (component, kind) = other.kind_of(accessor);
        self.push_data(
            &elements.concat(),
            elements.len(),
            (component, kind),
            (held.min.zip(held.max), held.normalized),
        )
    }

    // -- how its data lies --------------------------------------------------------------------

    /// The nodes the scene stands, each with where it stands.
    fn stood_nodes(&self) -> Vec<(usize, Mat4)> {
        let mut stood = Vec::new();
        let mut open: Vec<(usize, Mat4)> = (self.scene_nodes().iter().rev())
            .map(|node| (node.value(), Mat4::IDENTITY))
            .collect();
        while let Some((index, above)) = open.pop() {
            let node = &self.root.nodes[index];
            let world = above * matrix_of(node);
            stood.push((index, world));
            let children = node.children.iter().flatten().rev();
            open.extend(children.map(|child| (child.value(), world)));
        }
        stood
    }

    fn parents(&self) -> Vec<Option<usize>> {
        let mut parents = vec![None; self.root.nodes.len()];
        for (index, node) in self.root.nodes.iter().enumerate() {
            for child in node.children.iter().flatten() {
                parents[child.value()] = Some(index);
            }
        }
        parents
    }

    fn shape(&self, of: &json::mesh::Primitive) -> Option<Shape> {
        if of.mode != Checked::Valid(json::mesh::Mode::Triangles) {
            return None;
        }
        let held = |semantic| of.attributes.get(&Checked::Valid(semantic)).copied();
        let positions: Vec<Vec3> = self
            .floats::<3>(held(json::mesh::Semantic::Positions)?)?
            .into_iter()
            .map(Vec3::from)
            .collect();
        let indices = match of.indices {
            Some(accessor) => self.indices(accessor)?,
            None => (0..positions.len() as u32).collect(),
        };
        let fits = (indices.iter()).all(|&index| (index as usize) < positions.len());
        let colors = held(json::mesh::Semantic::Colors(0));
        let alphas = colors.map(|_| {
            let colors = self.colors(of, positions.len()).into_iter();
            colors
                .map(|[.., alpha]| f32::from(alpha) / f32::from(u16::MAX))
                .collect()
        });
        fits.then_some(Shape {
            positions,
            indices,
            alphas,
        })
    }

    /// The colour of each of a primitive's `corners`, white where it has none.
    fn colors(&self, of: &json::mesh::Primitive, corners: usize) -> Vec<[u16; 4]> {
        let white = || vec![[u16::MAX; 4]; corners];
        let colors = Checked::Valid(json::mesh::Semantic::Colors(0));
        let Some(&accessor) = of.attributes.get(&colors) else {
            return white();
        };
        let (component, _) = self.kind_of(accessor);
        let read: Vec<[u16; 4]> = (self.elements(accessor).into_iter())
            .map(|element| {
                let parts: Vec<u16> = match component {
                    ComponentType::U8 => {
                        element.iter().map(|&part| u16::from(part) * 257).collect()
                    }
                    ComponentType::U16 => {
                        let parts = element.as_chunks::<2>().0.iter();
                        parts.map(|part| u16::from_le_bytes(*part)).collect()
                    }
                    _ => {
                        let parts = element.as_chunks::<4>().0.iter();
                        parts
                            .map(|part| {
                                let share = f32::from_le_bytes(*part).clamp(0.0, 1.0);
                                (share * f32::from(u16::MAX)).round() as u16
                            })
                            .collect()
                    }
                };
                let part = |index: usize| parts.get(index).copied().unwrap_or(u16::MAX);
                [part(0), part(1), part(2), part(3)]
            })
            .collect();
        if read.len() == corners { read } else { white() }
    }

    fn kind_of(&self, accessor: json::Index<json::Accessor>) -> (ComponentType, Type) {
        let accessor = &self.root.accessors[accessor.value()];
        let component = match accessor.component_type {
            Checked::Valid(GenericComponentType(component)) => component,
            Checked::Invalid => ComponentType::F32,
        };
        let kind = match accessor.type_ {
            Checked::Valid(kind) => kind,
            Checked::Invalid => Type::Scalar,
        };
        (component, kind)
    }

    /// The bytes of each element of an accessor.
    fn elements(&self, accessor: json::Index<json::Accessor>) -> Vec<&[u8]> {
        let (component, kind) = self.kind_of(accessor);
        let size = component.size() * kind.multiplicity();
        let accessor = &self.root.accessors[accessor.value()];
        let Some(view) = accessor.buffer_view else {
            return Vec::new();
        };
        let view = &self.root.buffer_views[view.value()];
        let start = offset(view.byte_offset).saturating_add(offset(accessor.byte_offset));
        let stride = match view.byte_stride {
            Some(stride) if stride.0 > 0 => stride.0,
            _ => size,
        };
        (0..accessor.count.0 as usize)
            .map_while(|index| {
                let from = index.checked_mul(stride)?.checked_add(start)?;
                self.bin.get(from..from.checked_add(size)?)
            })
            .collect()
    }

    fn floats<const N: usize>(
        &self,
        accessor: json::Index<json::Accessor>,
    ) -> Option<Vec<[f32; N]>> {
        let (component, kind) = self.kind_of(accessor);
        if component != ComponentType::F32 || kind.multiplicity() != N {
            return None;
        }
        let elements = self.elements(accessor).into_iter();
        elements
            .map(|element| {
                let mut out = [0.0; N];
                for (part, bytes) in out.iter_mut().zip(element.as_chunks::<4>().0) {
                    *part = f32::from_le_bytes(*bytes);
                }
                out.iter().all(|part| part.is_finite()).then_some(out)
            })
            .collect()
    }

    fn indices(&self, accessor: json::Index<json::Accessor>) -> Option<Vec<u32>> {
        let (component, _) = self.kind_of(accessor);
        let elements = self.elements(accessor).into_iter();
        elements
            .map(|element| match (component, element) {
                (ComponentType::U8, &[a]) => Some(u32::from(a)),
                (ComponentType::U16, &[a, b]) => Some(u32::from(u16::from_le_bytes([a, b]))),
                (ComponentType::U32, &[a, b, c, d]) => Some(u32::from_le_bytes([a, b, c, d])),
                _ => None,
            })
            .collect()
    }

    /// The elements `picked` of an accessor, as one of its own.
    fn picked(
        &mut self,
        accessor: json::Index<json::Accessor>,
        picked: impl Iterator<Item = usize>,
    ) -> json::Index<json::Accessor> {
        let (component, kind) = self.kind_of(accessor);
        let elements = self.elements(accessor);
        let chosen: Vec<&[u8]> = picked
            .filter_map(|index| elements.get(index).copied())
            .collect();
        let (bytes, count) = (chosen.concat(), chosen.len());
        let held = self.root.accessors[accessor.value()].clone();
        self.push_data(
            &bytes,
            count,
            (component, kind),
            (held.min.zip(held.max), held.normalized),
        )
    }

    fn push_indices(&mut self, indices: &[u32]) -> json::Index<json::Accessor> {
        let bytes: Vec<u8> = indices
            .iter()
            .flat_map(|index| index.to_le_bytes())
            .collect();
        self.push_data(
            &bytes,
            indices.len(),
            (ComponentType::U32, Type::Scalar),
            (None, false),
        )
    }

    fn push_data(
        &mut self,
        bytes: &[u8],
        count: usize,
        (component, kind): (ComponentType, Type),
        (bounds, normalized): (Option<(serde_json::Value, serde_json::Value)>, bool),
    ) -> json::Index<json::Accessor> {
        while !self.bin.len().is_multiple_of(4) {
            self.bin.push(0);
        }
        let size = component.size() * kind.multiplicity();
        // Every element of a list of several parts starts at a multiple of four.
        let stride =
            (kind != Type::Scalar && !size.is_multiple_of(4)).then(|| size.next_multiple_of(4));
        let spread: Vec<u8> = match stride {
            Some(stride) => (bytes.chunks(size))
                .flat_map(|element| element.iter().copied().chain(vec![0; stride - size]))
                .collect(),
            None => bytes.to_vec(),
        };
        let pushed = push_accessor(&mut self.root, &mut self.bin, &spread, count, kind, None);
        let accessor = &mut self.root.accessors[pushed.value()];
        accessor.component_type = Checked::Valid(GenericComponentType(component));
        accessor.normalized = normalized;
        if let Some((min, max)) = bounds {
            accessor.min = Some(min);
            accessor.max = Some(max);
        }
        let view = accessor.buffer_view.map(|view| view.value());
        if let Some(view) = view {
            self.root.buffer_views[view].byte_stride = stride.map(json::buffer::Stride);
        }
        pushed
    }

    /// Refuses a model whose data lies outside its file or is spread in a way nothing here reads.
    fn check_held(&self) -> Result<(), String> {
        for (index, accessor) in self.root.accessors.iter().enumerate() {
            if accessor.sparse.is_some() {
                return Err(format!("its data {index} is sparse, which isn't read"));
            }
            let held = self.elements(json::Index::new(index as u32)).len();
            if held as u64 != accessor.count.0 {
                return Err(format!("its data {index} lies outside the file"));
            }
        }
        let count =
            |accessor: &json::Index<json::Accessor>| self.root.accessors[accessor.value()].count.0;
        let meshes = self.root.meshes.iter();
        for primitive in meshes.flat_map(|mesh| &mesh.primitives) {
            let mut counts = primitive.attributes.values().map(count);
            let first = counts.next();
            if !counts.all(|count| Some(count) == first) {
                return Err("the corners of one of its shapes don't each say the same".to_owned());
            }
        }
        for view in &self.root.buffer_views {
            let end = offset(view.byte_offset).checked_add(view.byte_length.0 as usize);
            if end.is_none_or(|end| end > self.bin.len()) {
                return Err("it is cut short".to_owned());
            }
        }
        let nodes = self.root.nodes.len();
        let mut seen = vec![false; nodes];
        let mut open: Vec<usize> = self.scene_nodes().iter().map(json::Index::value).collect();
        while let Some(index) = open.pop() {
            if std::mem::replace(&mut seen[index], true) {
                return Err("one of its nodes hangs in two places".to_owned());
            }
            let children = self.root.nodes[index].children.iter().flatten();
            open.extend(children.map(json::Index::value));
        }
        Ok(())
    }

    /// Leaves out the data nothing of the model reads any more.
    fn compact(&mut self) {
        let mut read: BTreeSet<usize> = BTreeSet::new();
        self.each_accessor(&mut |accessor| {
            read.insert(accessor.value());
        });
        let views: BTreeSet<usize> = (read.iter())
            .filter_map(|&accessor| self.root.accessors[accessor].buffer_view)
            .chain(
                self.root
                    .images
                    .iter()
                    .filter_map(|image| image.buffer_view),
            )
            .map(|view| view.value())
            .collect();
        if read.len() == self.root.accessors.len() && views.len() == self.root.buffer_views.len() {
            return;
        }
        let mut bin = Vec::new();
        let mut kept_views = Vec::new();
        let mut view_places: HashMap<usize, u32> = HashMap::new();
        for &index in &views {
            let mut view = self.root.buffer_views[index].clone();
            let start = offset(view.byte_offset);
            while !bin.len().is_multiple_of(4) {
                bin.push(0);
            }
            view.byte_offset = Some(USize64::from(bin.len()));
            bin.extend_from_slice(&self.bin[start..start + view.byte_length.0 as usize]);
            view_places.insert(index, kept_views.len() as u32);
            kept_views.push(view);
        }
        let mut accessor_places: HashMap<usize, u32> = HashMap::new();
        let mut kept = Vec::new();
        for &index in &read {
            accessor_places.insert(index, kept.len() as u32);
            kept.push(self.root.accessors[index].clone());
        }
        let place = |view: &mut json::Index<json::buffer::View>| {
            *view = json::Index::new(view_places[&view.value()]);
        };
        kept.iter_mut()
            .filter_map(|accessor| accessor.buffer_view.as_mut())
            .chain((self.root.images.iter_mut()).filter_map(|image| image.buffer_view.as_mut()))
            .for_each(place);
        self.each_accessor(&mut |accessor| {
            *accessor = json::Index::new(accessor_places[&accessor.value()]);
        });
        self.root.accessors = kept;
        self.root.buffer_views = kept_views;
        self.bin = bin;
    }

    fn each_accessor(&mut self, visit: &mut dyn FnMut(&mut json::Index<json::Accessor>)) {
        for primitive in self
            .root
            .meshes
            .iter_mut()
            .flat_map(|mesh| &mut mesh.primitives)
        {
            primitive.attributes.values_mut().for_each(&mut *visit);
            primitive.indices.iter_mut().for_each(&mut *visit);
            for target in primitive.targets.iter_mut().flatten() {
                let parts = [
                    &mut target.positions,
                    &mut target.normals,
                    &mut target.tangents,
                ];
                parts.into_iter().flatten().for_each(&mut *visit);
            }
        }
        for skin in &mut self.root.skins {
            skin.inverse_bind_matrices.iter_mut().for_each(&mut *visit);
        }
        for sampler in self
            .root
            .animations
            .iter_mut()
            .flat_map(|clip| &mut clip.samplers)
        {
            visit(&mut sampler.input);
            visit(&mut sampler.output);
        }
    }
}

/// What a primitive draws.
struct Shape {
    positions: Vec<Vec3>,
    /// Three a triangle.
    indices: Vec<u32>,
    /// The fourth part of each corner's colour, where it has colours.
    alphas: Option<Vec<f32>>,
}

/// Every place `material` names a texture at.
fn textures_of(material: &mut json::Material) -> Vec<&mut json::Index<json::Texture>> {
    let surface = &mut material.pbr_metallic_roughness;
    let mut textures: Vec<&mut json::Index<json::Texture>> = Vec::new();
    let plain = [
        &mut surface.base_color_texture,
        &mut surface.metallic_roughness_texture,
        &mut material.emissive_texture,
    ];
    textures.extend(plain.into_iter().flatten().map(|info| &mut info.index));
    textures.extend((material.normal_texture.iter_mut()).map(|info| &mut info.index));
    textures.extend((material.occlusion_texture.iter_mut()).map(|info| &mut info.index));
    textures
}

fn matrix_of(node: &json::Node) -> Mat4 {
    let (turn, scale, translation) = parts_of(node);
    node.matrix.as_ref().map_or_else(
        || Mat4::from_scale_rotation_translation(scale, turn, translation),
        Mat4::from_cols_array,
    )
}

fn parts_of(node: &json::Node) -> (Quat, Vec3, Vec3) {
    if let Some(matrix) = &node.matrix {
        let (scale, turn, translation) =
            Mat4::from_cols_array(matrix).to_scale_rotation_translation();
        return (turn, scale, translation);
    }
    let turn = node
        .rotation
        .map_or(Quat::IDENTITY, |turn| Quat::from_array(turn.0));
    (
        turn,
        node.scale.map_or(Vec3::ONE, Vec3::from),
        node.translation.map_or(Vec3::ZERO, Vec3::from),
    )
}

fn offset(offset: Option<USize64>) -> usize {
    offset.map_or(0, |offset| offset.0 as usize)
}

fn le(value: &f32) -> [u8; 4] {
    value.to_le_bytes()
}

fn round(value: f32, digits: i32) -> f32 {
    let by = 10f32.powi(digits);
    (value * by).round() / by + 0.0
}
