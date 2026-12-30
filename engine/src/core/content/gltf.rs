//! What the loader learns of a glTF binary without a renderer: its bounds, how heavy it draws, its
//! tree of named nodes at rest and the clips it animates with, so a model is held to the style
//! budget, fitted to the rig it shares clips with, and its clips are known at load, on the server as
//! on the client.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use bevy::math::{DVec2, DVec3, Mat4, Quat, Vec2, Vec3, Vec3Swizzles};
use gltf::json;
use gltf::json::validation::{Checked, USize64};
use serde_json::value::RawValue;

use super::files::valid_name;
use super::load::FileHash;
use crate::core::geometry::{height_over, triangles_cross};
use crate::core::math::Pos;
use crate::core::units::{Degrees, Meters, Seconds};

#[derive(Clone, Debug, PartialEq)]
pub struct GltfInfo {
    pub bounds: MeshBounds,
    pub top: Arc<ModelTop>,
    pub triangles: usize,
    /// The name of each material, in the order the file lists them; unnamed ones are empty.
    pub materials: Vec<String>,
    /// The materials, by name, some mesh is drawn in without texture coordinates to lay a
    /// picture by, those without a second set to lay wear by, and those without the tangents a
    /// relief is turned by.
    pub unmapped: Vec<String>,
    pub unworn: Vec<String>,
    pub untangented: Vec<String>,
    /// Whether any mesh is skinned to joints.
    pub skinned: bool,
    /// The nodes the skins bind their meshes to, by index in the tree.
    pub skin_joints: Vec<usize>,
    /// Each node a skin binds, by index in the tree, with the inverse of where the skin binds it:
    /// the first skin's bind where several bind the same node.
    pub binds: Vec<(usize, Mat4)>,
    pub tree: NodeTree,
    pub clips: Vec<GltfClip>,
    /// Every image the model draws with, as the file holds it.
    pub images: Vec<GltfImage>,
    /// Whether it says it was taken in as it is.
    pub signed: bool,
}

/// An image of a glTF binary: kept inside the file, or a file beside it, by its path from the
/// model's folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GltfImage {
    Embedded,
    File(String),
}

/// A glTF binary with the images it kept inside taken out of it, each a PNG file of its own.
pub struct Externalized {
    pub glb: Vec<u8>,
    /// Each image taken out, by its path from the model's folder, as the model now names it.
    pub images: Vec<(String, Vec<u8>)>,
}

/// The glTF binary `bytes` naming, for each image file it names, the file `rename` gives for it
/// in its place: none where it renames none, or `bytes` isn't a glTF binary.
pub fn with_images_renamed(
    bytes: &[u8],
    rename: impl Fn(&str) -> Option<String>,
) -> Option<Vec<u8>> {
    let binary = gltf::binary::Glb::from_slice(bytes).ok()?;
    let mut root = json::Root::from_slice(&binary.json).ok()?;
    let mut renamed = false;
    for image in &mut root.images {
        if let Some(name) = image.uri.as_deref().and_then(&rename) {
            image.uri = Some(name);
            renamed = true;
        }
    }
    renamed.then(|| {
        glb(
            &root,
            binary.bin.map(|bin| bin.into_owned()).unwrap_or_default(),
        )
    })
}

/// What the glTF binary `bytes` names each of its images by, none for one kept inside it.
pub fn image_uris(bytes: &[u8]) -> Vec<Option<String>> {
    let binary = gltf::binary::Glb::from_slice(bytes).ok();
    let root = binary.and_then(|binary| json::Root::from_slice(&binary.json).ok());
    root.map_or_else(Vec::new, |root| {
        root.images.into_iter().map(|image| image.uri).collect()
    })
}

/// Takes every image kept inside `bytes` out into a PNG file of its own, in the folder `folder`
/// beside the model and named after the image, so the model reads them from there; a model keeping
/// none comes back as it is.
pub fn externalize(bytes: &[u8], folder: &str) -> Result<Externalized, String> {
    let gltf = gltf::Gltf::from_slice(bytes).map_err(|error| error.to_string())?;
    let blob = gltf.blob.unwrap_or_default();
    let mut root = gltf.document.into_json();
    let mut taken = Vec::new();
    let mut names: Vec<String> = Vec::new();
    let mut dropped = Vec::new();
    for (index, image) in root.images.iter_mut().enumerate() {
        let Some(view) = image.buffer_view.take() else {
            continue;
        };
        let mime = image.mime_type.as_ref().map_or("", |mime| mime.0.as_str());
        if mime != "image/png" {
            return Err(format!("image {index} is {mime:?}, not a PNG"));
        }
        let (offset, length) = span_of(&root.buffer_views[view.value()]);
        let data = blob
            .get(offset..offset + length)
            .ok_or_else(|| format!("image {index} lies outside the binary"))?;
        let name = image_file_name(image.name.as_deref(), index, &names);
        let path = format!("{folder}/{name}.png");
        names.push(name);
        image.uri = Some(path.clone());
        image.mime_type = None;
        taken.push((path, data.to_vec()));
        dropped.push(view.value());
    }
    if taken.is_empty() {
        return Ok(Externalized {
            glb: bytes.to_vec(),
            images: taken,
        });
    }
    let mut bin = Vec::new();
    let mut kept = Vec::new();
    let mut renumbered: Vec<Option<json::Index<json::buffer::View>>> = Vec::new();
    for (index, view) in root.buffer_views.iter().enumerate() {
        if dropped.contains(&index) {
            renumbered.push(None);
            continue;
        }
        while !bin.len().is_multiple_of(4) {
            bin.push(0);
        }
        let (offset, length) = span_of(view);
        let data = blob
            .get(offset..offset + length)
            .ok_or_else(|| format!("buffer view {index} lies outside the binary"))?;
        renumbered.push(Some(json::Index::new(kept.len() as u32)));
        kept.push(json::buffer::View {
            byte_offset: Some(USize64::from(bin.len())),
            ..view.clone()
        });
        bin.extend_from_slice(data);
    }
    let renumber = |view: &mut json::Index<json::buffer::View>| -> Result<(), String> {
        *view = renumbered[view.value()]
            .ok_or_else(|| "an image's bytes are read as data too".to_owned())?;
        Ok(())
    };
    for accessor in &mut root.accessors {
        if let Some(view) = &mut accessor.buffer_view {
            renumber(view)?;
        }
        if let Some(sparse) = &mut accessor.sparse {
            renumber(&mut sparse.indices.buffer_view)?;
            renumber(&mut sparse.values.buffer_view)?;
        }
    }
    root.buffer_views = kept;
    if let Some(buffer) = root.buffers.first_mut() {
        buffer.byte_length = USize64::from(bin.len());
    }
    Ok(Externalized {
        glb: glb(&root, bin),
        images: taken,
    })
}

/// Every node of a glTF binary by its index there, each with its name, its parent and its rest
/// transform: the joints a clip finds by the path of names from the scene's root down, as the
/// renderer finds them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NodeTree {
    pub nodes: Vec<TreeNode>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TreeNode {
    pub name: String,
    pub parent: Option<usize>,
    pub rest: Rest,
    /// Whether the node draws a mesh: a mesh is skin, not a joint.
    pub mesh: bool,
}

/// A node's transform relative to its parent, as it stands when nothing animates it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rest {
    pub translation: Vec3,
    pub rotation: Quat,
    pub scale: Vec3,
}

impl Rest {
    pub const IDENTITY: Rest = Rest {
        translation: Vec3::ZERO,
        rotation: Quat::IDENTITY,
        scale: Vec3::ONE,
    };

    pub fn matrix(&self) -> Mat4 {
        Mat4::from_scale_rotation_translation(self.scale, self.rotation, self.translation)
    }
}

/// The box every mesh fits in, in the scene's metres, with every node's transform applied.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MeshBounds {
    pub min: Vec3,
    pub max: Vec3,
}

/// A model seen from straight above: how high the highest of it stands over each cell of a grid
/// laid over the ground it covers, [`TOP_SIDE`] cells along its longer side, and nothing where
/// none of it stands; and every face of it, found by the cells it lies over.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ModelTop {
    low: Vec2,
    cell: f32,
    columns: usize,
    heights: Vec<Option<f32>>,
    corners: Vec<Vec3>,
    faces: Vec<ModelFace>,
    /// The faces some of which may lie over every cell, by their place among `faces`, the one
    /// reaching lowest first, a cell's from its place in `filed_from` to the next one's.
    filed: Vec<u32>,
    filed_from: Vec<u32>,
}

/// A face of a model: its corners, by their place among the model's, whether it looks up, and
/// whether its material is cut out where its picture is, as a leaf's card is round the leaf.
#[derive(Clone, Copy, Debug, PartialEq)]
struct ModelFace {
    corners: [u32; 3],
    looks_up: bool,
    cut_out: bool,
}

/// Where a face of a model crosses a line straight up through it: how high in the model, and
/// whether the face looks up, as a floor's does, or down, as a ceiling's does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FaceCrossing {
    pub height: f64,
    pub looks_up: bool,
}

/// How many cells a model's top is told apart by along its longer side.
pub const TOP_SIDE: usize = 24;

impl ModelTop {
    pub fn of(triangles: &[Triangle]) -> ModelTop {
        let corners = || triangles.iter().flat_map(|triangle| triangle.corners);
        let low = corners().map(|corner| corner.xz()).reduce(Vec2::min);
        let high = corners().map(|corner| corner.xz()).reduce(Vec2::max);
        let (Some(low), Some(high)) = (low, high) else {
            return ModelTop::default();
        };
        let cell = ((high - low).max_element() / TOP_SIDE as f32).max(f32::EPSILON);
        let cells = ((high - low) / cell).ceil().max(Vec2::ONE);
        let (columns, rows) = (cells.x as usize, cells.y as usize);
        let mut top = ModelTop {
            low,
            cell,
            columns,
            heights: vec![None; columns * rows],
            ..ModelTop::default()
        };
        let mut places: HashMap<[u32; 3], u32> = HashMap::new();
        let mut filed = vec![Vec::new(); columns * rows];
        for triangle in triangles {
            for corner in triangle.corners {
                top.raise(top.cell_of(corner.xz()), corner.y);
            }
            let [a, b, c] = triangle.corners.map(|corner| corner.xz());
            let from = top.cell_of(a.min(b).min(c));
            let to = top.cell_of(a.max(b).max(c));
            let face = top.faces.len() as u32;
            for row in from.1..=to.1 {
                for column in from.0..=to.0 {
                    let cell_low = low + Vec2::new(column as f32, row as f32) * cell;
                    if lies_over([a, b, c], cell_low, cell) {
                        filed[row * columns + column].push(face);
                    }
                }
            }
            top.faces.push(ModelFace {
                corners: triangle.corners.map(|corner| {
                    *places
                        .entry(corner.to_array().map(f32::to_bits))
                        .or_insert_with(|| {
                            top.corners.push(corner);
                            top.corners.len() as u32 - 1
                        })
                }),
                looks_up: looks_up(triangle),
                cut_out: triangle.cut_out,
            });
            let area = (b - a).perp_dot(c - a);
            if area.abs() < f32::EPSILON {
                continue;
            }
            for row in from.1..=to.1 {
                for column in from.0..=to.0 {
                    let middle = low + (Vec2::new(column as f32, row as f32) + 0.5) * cell;
                    let toward_b = (middle - a).perp_dot(c - a) / area;
                    let toward_c = (b - a).perp_dot(middle - a) / area;
                    if toward_b < 0.0 || toward_c < 0.0 || toward_b + toward_c > 1.0 {
                        continue;
                    }
                    let [at_a, at_b, at_c] = triangle.corners.map(|corner| corner.y);
                    let height = at_a + (at_b - at_a) * toward_b + (at_c - at_a) * toward_c;
                    top.raise((column, row), height);
                }
            }
        }
        // Every model of a game keeps its top for as long as the game is loaded: exactly as
        // much as it tells, with no room to spare.
        top.corners.shrink_to_fit();
        top.faces.shrink_to_fit();
        top.filed.reserve_exact(filed.iter().map(Vec::len).sum());
        top.filed_from.reserve_exact(filed.len() + 1);
        for mut cell in filed {
            cell.sort_by(|&a, &b| top.lowest(a).total_cmp(&top.lowest(b)));
            top.filed_from.push(top.filed.len() as u32);
            top.filed.extend(cell);
        }
        top.filed_from.push(top.filed.len() as u32);
        top
    }

    /// The corners of the ground the model covers, lowest first.
    pub fn extent(&self) -> (Vec2, Vec2) {
        let rows = self.heights.len().checked_div(self.columns).unwrap_or(0);
        let cells = Vec2::new(self.columns as f32, rows as f32);
        (self.low, self.low + cells * self.cell)
    }

    /// How far to any side of its middle the model reaches where it comes up out of the ground, or
    /// where it is lowest when all of it hangs over the ground.
    pub fn foot(&self) -> f32 {
        let lowest = (self.corners.iter().map(|corner| corner.y)).fold(f32::INFINITY, f32::min);
        let ground = lowest.max(0.0);
        let sides = (self.faces.iter()).flat_map(|face| {
            let [a, b, c] = face.corners.map(|corner| self.corners[corner as usize]);
            [(a, b), (b, c), (c, a)]
        });
        sides
            .filter(|(from, to)| from.y.min(to.y) <= ground && from.y.max(to.y) >= ground)
            .flat_map(|(from, to)| {
                if from.y == to.y {
                    [from, to]
                } else {
                    [from.lerp(to, (ground - from.y) / (to.y - from.y)); 2]
                }
            })
            .map(|out| out.xz().abs().max_element())
            .fold(0.0, f32::max)
    }

    /// How high the model's top stands over `at` on its ground, or none where it covers none.
    pub fn over(&self, at: Vec2) -> Option<f32> {
        self.heights[self.index_of(at)?]
    }

    /// Where the model's faces cross the line straight up through `at` on its ground, lowest
    /// first.
    pub fn faces_over(&self, at: DVec2) -> Vec<FaceCrossing> {
        let Some(cell) = self.index_of(at.as_vec2()) else {
            return Vec::new();
        };
        let mut crossed: Vec<FaceCrossing> = (self.filed_at(cell).iter())
            .filter_map(|&face| {
                Some(FaceCrossing {
                    height: height_over(self.corners_of(face), at)?,
                    looks_up: self.faces[face as usize].looks_up,
                })
            })
            .collect();
        crossed.sort_by(|a, b| a.height.total_cmp(&b.height));
        crossed
    }

    /// Whether the triangle `card`, in the model's own space, crosses a face of the model that
    /// isn't cut out: what stands among leaves crosses their cards, and shows between them.
    pub fn crossed_by(&self, card: [DVec3; 3]) -> bool {
        let low = card.into_iter().fold(DVec3::INFINITY, DVec3::min);
        let high = card.into_iter().fold(DVec3::NEG_INFINITY, DVec3::max);
        let (from, to) = self.extent();
        if self.faces.is_empty()
            || high.xz().cmplt(from.as_dvec2()).any()
            || low.xz().cmpgt(to.as_dvec2()).any()
        {
            return false;
        }
        let from = self.cell_of(low.xz().as_vec2());
        let to = self.cell_of(high.xz().as_vec2());
        (from.1..=to.1)
            .flat_map(|row| (from.0..=to.0).map(move |column| row * self.columns + column))
            .any(|cell| {
                (self.filed_at(cell).iter())
                    .take_while(|&&face| f64::from(self.lowest(face)) <= high.y)
                    .filter(|&&face| !self.faces[face as usize].cut_out)
                    .any(|&face| triangles_cross(card, self.corners_of(face)))
            })
    }

    /// The faces filed under the cell at `cell`.
    fn filed_at(&self, cell: usize) -> &[u32] {
        &self.filed[self.filed_from[cell] as usize..self.filed_from[cell + 1] as usize]
    }

    fn corners_of(&self, face: u32) -> [DVec3; 3] {
        (self.faces[face as usize].corners).map(|corner| self.corners[corner as usize].as_dvec3())
    }

    /// How low the face at `face` reaches.
    fn lowest(&self, face: u32) -> f32 {
        (self.faces[face as usize].corners)
            .map(|corner| self.corners[corner as usize].y)
            .into_iter()
            .fold(f32::INFINITY, f32::min)
    }

    /// The middle of every cell some of the model stands over, on its ground.
    pub fn covered(&self) -> impl Iterator<Item = Vec2> + '_ {
        self.heights
            .iter()
            .enumerate()
            .filter(|(_, height)| height.is_some())
            .map(|(index, _)| {
                let cell = Vec2::new((index % self.columns) as f32, (index / self.columns) as f32);
                self.low + (cell + 0.5) * self.cell
            })
    }

    fn index_of(&self, at: Vec2) -> Option<usize> {
        let cell = ((at - self.low) / self.cell).floor();
        let rows = self.heights.len().checked_div(self.columns)?;
        let inside = cell.cmpge(Vec2::ZERO).all()
            && (cell.x as usize) < self.columns
            && (cell.y as usize) < rows;
        inside.then(|| cell.y as usize * self.columns + cell.x as usize)
    }

    fn cell_of(&self, at: Vec2) -> (usize, usize) {
        let rows = self.heights.len() / self.columns;
        let cell = ((at - self.low) / self.cell).floor();
        (
            (cell.x.max(0.0) as usize).min(self.columns - 1),
            (cell.y.max(0.0) as usize).min(rows - 1),
        )
    }

    fn raise(&mut self, (column, row): (usize, usize), height: f32) {
        let top = &mut self.heights[row * self.columns + column];
        *top = Some(top.map_or(height, |top| top.max(height)));
    }
}

/// Whether the triangle of `corners`, whose own box reaches the square cell `side` along at `low`, may
/// lie over some of it: not where the whole cell is past one of its edges.
fn lies_over(corners: [Vec2; 3], low: Vec2, side: f32) -> bool {
    let [a, b, c] = corners;
    let middle = low + side / 2.0;
    // The corners of a cell are worked out anew wherever one is found, each time as nearly.
    let half = side / 2.0 * 1.001;
    [(a, b, c), (b, c, a), (c, a, b)]
        .into_iter()
        .all(|(from, to, inner)| {
            let out = (to - from).perp();
            let [edge, within, at] = [from, inner, middle].map(|point| out.dot(point));
            let reach = out.abs().dot(Vec2::splat(half));
            let slack = f32::EPSILON * 8.0 * (edge.abs() + at.abs() + reach);
            at + reach + slack >= edge.min(within) && at - reach - slack <= edge.max(within)
        })
}

/// Whether `triangle` faces up: by its normals where it has them, else by its winding.
fn looks_up(triangle: &Triangle) -> bool {
    match triangle.normals {
        Some(normals) => normals.iter().map(|normal| normal.y).sum::<f32>() > 0.0,
        None => {
            let [a, b, c] = triangle.corners;
            (b - a).cross(c - a).y > 0.0
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct GltfClip {
    pub name: String,
    pub length: Seconds,
    /// The nodes the clip moves, by their index in the tree.
    pub targets: Vec<usize>,
    /// How the clip turns each node it turns at its first moment, by the node's index in the tree.
    pub opening: Vec<(usize, Quat)>,
}

impl GltfInfo {
    pub fn clip(&self, name: &str) -> Option<&GltfClip> {
        self.clips.iter().find(|clip| clip.name == name)
    }

    /// The joints of the tree: every node that draws no mesh.
    pub fn joints(&self) -> usize {
        self.tree.joints().count()
    }
}

impl NodeTree {
    /// The nodes that draw no mesh, by index: what clips move and hands hang from.
    pub fn joints(&self) -> impl Iterator<Item = usize> + '_ {
        (0..self.nodes.len()).filter(|&index| !self.nodes[index].mesh)
    }

    /// The names from the root down to the node at `index`, its own last.
    pub fn path(&self, index: usize) -> Vec<&str> {
        let mut path = Vec::new();
        let mut at = Some(index);
        while let Some(node) = at {
            path.push(self.nodes[node].name.as_str());
            at = self.nodes[node].parent;
        }
        path.reverse();
        path
    }

    /// The first node named `name`.
    pub fn named(&self, name: &str) -> Option<usize> {
        self.nodes.iter().position(|node| node.name == name)
    }

    /// Whether the node at `descendant` lies under the node at `ancestor`, or is it.
    pub fn descends(&self, descendant: usize, ancestor: usize) -> bool {
        let mut at = Some(descendant);
        while let Some(node) = at {
            if node == ancestor {
                return true;
            }
            at = self.nodes[node].parent;
        }
        false
    }

    /// Where every node rests in the scene, by its index: its rest under each of its parents'.
    pub fn worlds(&self) -> Vec<Mat4> {
        let mut worlds: Vec<Option<Mat4>> = vec![None; self.nodes.len()];
        for index in 0..self.nodes.len() {
            self.world_into(index, &mut worlds);
        }
        worlds.into_iter().map(Option::unwrap_or_default).collect()
    }

    fn world_into(&self, index: usize, worlds: &mut [Option<Mat4>]) -> Mat4 {
        if let Some(world) = worlds[index] {
            return world;
        }
        let node = &self.nodes[index];
        let parent = node
            .parent
            .map_or(Mat4::IDENTITY, |parent| self.world_into(parent, worlds));
        let world = parent * node.rest.matrix();
        worlds[index] = Some(world);
        world
    }

    /// Every node with each of its parents before it.
    pub fn downward(&self) -> Vec<usize> {
        let mut order = Vec::with_capacity(self.nodes.len());
        let mut placed = vec![false; self.nodes.len()];
        for index in 0..self.nodes.len() {
            let mut chain = Vec::new();
            let mut at = Some(index);
            while let Some(node) = at.filter(|&node| !placed[node]) {
                chain.push(node);
                at = self.nodes[node].parent;
            }
            for node in chain.into_iter().rev() {
                placed[node] = true;
                order.push(node);
            }
        }
        order
    }

    pub fn parent_name(&self, index: usize) -> &str {
        self.nodes[index]
            .parent
            .map_or("the root", |parent| self.nodes[parent].name.as_str())
    }
}

/// How far a skin may bind a joint turned from where the rig rests it and still be drawn true.
pub const REST_TURN: Degrees = Degrees(2.0);
/// How far a skin may bind a joint from where the rig rests it and still be drawn true.
pub const REST_SHIFT: Meters = Meters(0.002);

/// How a skin fits a rig: how many of the joints its meshes bind are joints of the rig resting
/// where the skin binds them, and why each other one does not fit.
#[derive(Clone, Debug, PartialEq)]
pub struct Fit {
    pub matched: usize,
    /// How many of the joints the skin binds the rig has.
    pub joints: usize,
    pub misfits: Vec<Misfit>,
    /// The bound joint of the rig resting furthest from where the skin binds it, and how far it turns, fitting
    /// or not.
    pub worst_rest: Option<(String, Degrees)>,
}

/// A joint a skin binds away from where the rig rests it: how far it turns and stands apart.
#[derive(Clone, Debug, PartialEq)]
pub struct Misfit {
    pub joint: String,
    pub turn: Degrees,
    pub shift: Meters,
}

impl Fit {
    pub fn fits(&self) -> bool {
        self.misfits.is_empty()
    }
}

/// How the skins of `skin` fit `rig`: each joint they bind that the rig has, by its name, must rest
/// within `REST_TURN` and `REST_SHIFT` of where the skin binds it, the binds placed where the rig
/// rests the topmost of those joints. Exporters bind in frames of their own (an armature's, the
/// scene's), and a renderer draws a skin from its binds alone, so what fits is the binds' layout
/// against the rig's, wherever the skin's own file places its joints. A joint the rig lacks holds
/// what it binds at rest.
pub fn fit_skin(rig: &NodeTree, skin: &GltfInfo) -> Fit {
    let worlds = rig.worlds();
    let bound: Vec<(usize, usize, &Mat4)> = skin
        .binds
        .iter()
        .filter_map(|(node, inverse_bind)| {
            let name = &skin.tree.nodes[*node].name;
            let joint = rig.joints().find(|&joint| rig.nodes[joint].name == *name)?;
            Some((*node, joint, inverse_bind))
        })
        .collect();
    let order = rig.downward();
    let depth = |joint: usize| order.iter().position(|&at| at == joint);
    let space = bound
        .iter()
        .min_by_key(|(_, joint, _)| depth(*joint))
        .map_or(Mat4::IDENTITY, |(_, joint, inverse_bind)| {
            worlds[*joint] * **inverse_bind
        });
    let mut misfits = Vec::new();
    let mut matched = 0;
    let mut worst: Option<(String, Degrees)> = None;
    for (node, joint, inverse_bind) in bound {
        let name = &skin.tree.nodes[node].name;
        let (_, bound_turn, bound_at) =
            (space * inverse_bind.inverse()).to_scale_rotation_translation();
        let (_, rest_turn, rest_at) = worlds[joint].to_scale_rotation_translation();
        let turn = Degrees(rest_turn.angle_between(bound_turn).to_degrees());
        let shift = Meters(f64::from(rest_at.distance(bound_at)));
        if worst.as_ref().is_none_or(|(_, most)| turn > *most) {
            worst = Some((name.clone(), turn));
        }
        if turn > REST_TURN || shift > REST_SHIFT {
            misfits.push(Misfit {
                joint: name.clone(),
                turn,
                shift,
            });
        } else {
            matched += 1;
        }
    }
    Fit {
        matched,
        joints: matched + misfits.len(),
        misfits,
        worst_rest: worst,
    }
}

/// Where the middle of each triangle of the glTF binary `bytes` lies on the picture it is drawn
/// with, by its first texture coordinates: none for a triangle drawn without them.
pub fn triangle_spots(bytes: &[u8]) -> Result<Vec<Vec2>, String> {
    let gltf = gltf::Gltf::from_slice(bytes).map_err(|error| error.to_string())?;
    let blob = gltf.blob.as_deref();
    let mut spots = Vec::new();
    for primitive in gltf.document.meshes().flat_map(|mesh| mesh.primitives()) {
        if primitive.mode() != gltf::mesh::Mode::Triangles {
            continue;
        }
        let reader = primitive.reader(|buffer| match buffer.source() {
            gltf::buffer::Source::Bin => blob,
            gltf::buffer::Source::Uri(_) => None,
        });
        let Some(mapped) = reader.read_tex_coords(0) else {
            continue;
        };
        let mapped: Vec<Vec2> = mapped.into_f32().map(Vec2::from).collect();
        let indices: Vec<usize> = match reader.read_indices() {
            Some(indices) => indices.into_u32().map(|index| index as usize).collect(),
            None => (0..mapped.len()).collect(),
        };
        spots.extend(indices.as_chunks::<3>().0.iter().filter_map(|face| {
            let corner = |i: usize| mapped.get(face[i]).copied();
            Some((corner(0)? + corner(1)? + corner(2)?) / 3.0)
        }));
    }
    Ok(spots)
}

/// Reads `bytes` as a glTF binary, validated as the renderer would, reading of its buffers only the
/// turn each clip opens on.
pub fn inspect(bytes: &[u8]) -> Result<GltfInfo, String> {
    let gltf = gltf::Gltf::from_slice(bytes).map_err(|error| error.to_string())?;
    let blob = gltf.blob.as_deref();
    let document = gltf.document;
    check_weights(&document, blob)?;
    let mut bounds: Option<MeshBounds> = None;
    let worlds = tree_of(&document).worlds();
    for scene in document.scenes() {
        for node in scene.nodes() {
            gather_bounds(&node, Mat4::IDENTITY, (&worlds, blob), &mut bounds);
        }
    }
    let triangles = document
        .meshes()
        .flat_map(|mesh| mesh.primitives())
        .filter(|primitive| primitive.mode() == gltf::mesh::Mode::Triangles)
        .map(|primitive| {
            let corners = match primitive.indices() {
                Some(indices) => indices.count(),
                None => primitive
                    .get(&gltf::Semantic::Positions)
                    .map_or(0, |positions| positions.count()),
            };
            corners / 3
        })
        .sum();
    let clips = document
        .animations()
        .map(|animation| {
            let mut targets: Vec<usize> = animation
                .channels()
                .map(|channel| channel.target().node().index())
                .collect();
            targets.sort_unstable();
            targets.dedup();
            let opening = animation
                .channels()
                .filter_map(|channel| {
                    let reader = channel.reader(|buffer| match buffer.source() {
                        gltf::buffer::Source::Bin => blob,
                        gltf::buffer::Source::Uri(_) => None,
                    });
                    match reader.read_outputs()? {
                        gltf::animation::util::ReadOutputs::Rotations(turns) => Some((
                            channel.target().node().index(),
                            Quat::from_array(turns.into_f32().next()?),
                        )),
                        _ => None,
                    }
                })
                .collect();
            GltfClip {
                name: animation.name().unwrap_or_default().to_owned(),
                length: Seconds(
                    animation
                        .samplers()
                        .filter_map(|sampler| last_value(sampler.input().max()))
                        .fold(0.0, f32::max),
                ),
                targets,
                opening,
            }
        })
        .collect();
    let mut faces = Vec::new();
    for scene in document.scenes() {
        for node in scene.nodes() {
            gather_triangles(&node, Mat4::IDENTITY, blob, &mut faces);
        }
    }
    Ok(GltfInfo {
        signed: is_signed(bytes),
        bounds: bounds.unwrap_or(MeshBounds {
            min: Vec3::ZERO,
            max: Vec3::ZERO,
        }),
        top: Arc::new(ModelTop::of(&faces)),
        triangles,
        materials: document
            .materials()
            .map(|material| material.name().unwrap_or_default().to_owned())
            .collect(),
        unmapped: drawn_without(&document, gltf::Semantic::TexCoords(0)),
        unworn: drawn_without(&document, gltf::Semantic::TexCoords(1)),
        untangented: drawn_without(&document, gltf::Semantic::Tangents),
        skinned: document.skins().next().is_some(),
        skin_joints: {
            let mut joints: Vec<usize> = document
                .skins()
                .flat_map(|skin| skin.joints().map(|joint| joint.index()))
                .collect();
            joints.sort_unstable();
            joints.dedup();
            joints
        },
        binds: binds_of(&document, blob),
        tree: tree_of(&document),
        clips,
        images: document
            .images()
            .map(|image| match image.source() {
                gltf::image::Source::Uri { uri, .. } if !uri.starts_with("data:") => {
                    GltfImage::File(uri.to_owned())
                }
                gltf::image::Source::Uri { .. } | gltf::image::Source::View { .. } => {
                    GltfImage::Embedded
                }
            })
            .collect(),
    })
}

/// Refuses a mesh with a point that hangs on its joints by weights that aren't numbers, which would
/// be drawn anywhere at all.
fn check_weights(document: &gltf::Document, blob: Option<&[u8]>) -> Result<(), String> {
    for mesh in document.meshes() {
        let broken: usize = mesh
            .primitives()
            .filter_map(|primitive| {
                let reader = primitive.reader(|buffer| match buffer.source() {
                    gltf::buffer::Source::Bin => blob,
                    gltf::buffer::Source::Uri(_) => None,
                });
                let weights = reader.read_weights(0)?.into_f32();
                let broken = |of: &[f32; 4]| of.iter().any(|weight| !weight.is_finite());
                Some(weights.filter(broken).count())
            })
            .sum();
        if broken > 0 {
            let points = if broken == 1 { "point" } else { "points" };
            let have = if broken == 1 { "has" } else { "have" };
            let name = mesh.name().unwrap_or("a mesh without a name");
            return Err(format!(
                "{broken} {points} of `{name}` {have} broken skin weights"
            ));
        }
    }
    Ok(())
}

/// The names of the materials some mesh of `document` is drawn in without `attribute`.
fn drawn_without(document: &gltf::Document, attribute: gltf::Semantic) -> Vec<String> {
    let mut names: Vec<String> = document
        .meshes()
        .flat_map(|mesh| mesh.primitives())
        .filter(|primitive| primitive.get(&attribute).is_none())
        .map(|primitive| primitive.material().name().unwrap_or_default().to_owned())
        .collect();
    names.sort_unstable();
    names.dedup();
    names
}

fn span_of(view: &json::buffer::View) -> (usize, usize) {
    (
        view.byte_offset.map_or(0, |offset| offset.0 as usize),
        view.byte_length.0 as usize,
    )
}

/// A file name for the image at `index` of a model, from the image's own name where it has one
/// and unlike every name in `taken`.
fn image_file_name(name: Option<&str>, index: usize, taken: &[String]) -> String {
    let mut slug = String::new();
    for c in name.unwrap_or_default().to_ascii_lowercase().chars() {
        if c.is_ascii_alphanumeric() || c == '_' {
            slug.push(c);
        } else if !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug: String = slug.trim_matches('-').chars().take(60).collect();
    let base = if valid_name(&slug) {
        slug
    } else {
        format!("image-{}", index + 1)
    };
    let mut candidate = base.clone();
    for n in 2.. {
        if !taken.contains(&candidate) {
            return candidate;
        }
        candidate = format!("{base}-{n}");
    }
    unreachable!("a free name comes up")
}

fn binds_of(document: &gltf::Document, blob: Option<&[u8]>) -> Vec<(usize, Mat4)> {
    let mut binds: Vec<(usize, Mat4)> = Vec::new();
    for skin in document.skins() {
        let reader = skin.reader(|buffer| match buffer.source() {
            gltf::buffer::Source::Bin => blob,
            gltf::buffer::Source::Uri(_) => None,
        });
        let inverses: Vec<Mat4> = reader
            .read_inverse_bind_matrices()
            .map(|matrices| matrices.map(|m| Mat4::from_cols_array_2d(&m)).collect())
            .unwrap_or_default();
        for (at, joint) in skin.joints().enumerate() {
            if binds.iter().any(|(node, _)| *node == joint.index()) {
                continue;
            }
            binds.push((
                joint.index(),
                inverses.get(at).copied().unwrap_or(Mat4::IDENTITY),
            ));
        }
    }
    binds
}

fn tree_of(document: &gltf::Document) -> NodeTree {
    let mut nodes: Vec<TreeNode> = document
        .nodes()
        .map(|node| {
            let (translation, rotation, scale) = node.transform().decomposed();
            TreeNode {
                name: node.name().unwrap_or_default().to_owned(),
                parent: None,
                rest: Rest {
                    translation: Vec3::from(translation),
                    rotation: Quat::from_array(rotation),
                    scale: Vec3::from(scale),
                },
                mesh: node.mesh().is_some(),
            }
        })
        .collect();
    for node in document.nodes() {
        for child in node.children() {
            nodes[child.index()].parent = Some(node.index());
        }
    }
    NodeTree { nodes }
}

/// A clip's keyframes read whole: what it does to each node it moves, by the node's index in the
/// tree.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ClipKeys {
    pub length: Seconds,
    pub tracks: Vec<NodeKeys>,
}

/// How a clip moves one node, by the node's index in the tree: whatever it leaves unkeyed rests.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NodeKeys {
    pub node: usize,
    pub translation: Option<Keys<Vec3>>,
    pub rotation: Option<Keys<Quat>>,
    pub scale: Option<Keys<Vec3>>,
}

/// Values at moments, in seconds from the clip's start, each held until the next when `stepped`
/// and blended toward it otherwise.
#[derive(Clone, Debug, PartialEq)]
pub struct Keys<T> {
    pub times: Vec<f32>,
    pub values: Vec<T>,
    pub stepped: bool,
}

/// A value keys blend between.
pub trait Keyed: Copy {
    fn blend(self, to: Self, t: f32) -> Self;
}

impl Keyed for Vec3 {
    fn blend(self, to: Vec3, t: f32) -> Vec3 {
        self.lerp(to, t)
    }
}

impl Keyed for Quat {
    fn blend(self, to: Quat, t: f32) -> Quat {
        self.slerp(to, t)
    }
}

impl<T: Keyed> Keys<T> {
    /// The value at `time`: the first key's before it, the last key's after.
    pub fn at(&self, time: f32) -> Option<T> {
        let after = self.times.partition_point(|&key| key <= time);
        match after {
            0 => self.values.first().copied(),
            _ if after >= self.times.len() => self.values.last().copied(),
            _ => {
                let (from, to) = (after - 1, after);
                let span = self.times[to] - self.times[from];
                let t = if self.stepped || span <= 0.0 {
                    0.0
                } else {
                    (time - self.times[from]) / span
                };
                Some(self.values[from].blend(self.values[to], t))
            }
        }
    }
}

impl ClipKeys {
    /// Every moment any of the clip's keys stands at, in order, each once.
    pub fn moments(&self) -> Vec<f32> {
        let mut moments: Vec<f32> = self
            .tracks
            .iter()
            .flat_map(|track| {
                let translation = track.translation.iter().flat_map(|keys| &keys.times);
                let rotation = track.rotation.iter().flat_map(|keys| &keys.times);
                let scale = track.scale.iter().flat_map(|keys| &keys.times);
                translation.chain(rotation).chain(scale).copied()
            })
            .collect();
        moments.sort_by(f32::total_cmp);
        moments.dedup_by(|a, b| (*a - *b).abs() < 1.0e-4);
        if moments.is_empty() {
            moments.push(0.0);
        }
        moments
    }

    /// The farthest the clip takes any node of `tree` from where it has it as it begins.
    pub fn travel(&self, tree: &NodeTree) -> Meters {
        let mut posed = tree.clone();
        let mut stands = |time: f32| {
            for (node, rest) in posed.nodes.iter_mut().zip(self.pose(tree, time)) {
                node.rest = rest;
            }
            posed.worlds()
        };
        let begun = stands(0.0);
        let mut farthest = 0.0_f32;
        for moment in self.moments() {
            for (now, was) in stands(moment).iter().zip(&begun) {
                farthest = farthest.max(now.w_axis.distance(was.w_axis));
            }
        }
        Meters(f64::from(farthest))
    }

    /// Where the clip holds every node of `tree` at `time`, relative to its parent: as keyed, or at
    /// rest where it keys nothing.
    pub fn pose(&self, tree: &NodeTree, time: f32) -> Vec<Rest> {
        let mut pose: Vec<Rest> = tree.nodes.iter().map(|node| node.rest).collect();
        for track in &self.tracks {
            let Some(rest) = pose.get_mut(track.node) else {
                continue;
            };
            if let Some(at) = track.translation.as_ref().and_then(|keys| keys.at(time)) {
                rest.translation = at;
            }
            if let Some(turn) = track.rotation.as_ref().and_then(|keys| keys.at(time)) {
                rest.rotation = turn.normalize();
            }
            if let Some(scale) = track.scale.as_ref().and_then(|keys| keys.at(time)) {
                rest.scale = scale;
            }
        }
        pose
    }
}

/// The keyframes of the animation at `index` among those of the glTF binary `bytes`.
pub fn clip_keys(bytes: &[u8], index: usize) -> Result<ClipKeys, String> {
    ClipLibrary::read(bytes)?.keys(index)
}

/// A glTF binary read once, for its tree and the keyframes of each of its clips: a library of many
/// clips is parsed once, not once a clip.
pub struct ClipLibrary {
    gltf: gltf::Gltf,
}

impl ClipLibrary {
    pub fn read(bytes: &[u8]) -> Result<ClipLibrary, String> {
        let gltf = gltf::Gltf::from_slice(bytes).map_err(|error| error.to_string())?;
        Ok(ClipLibrary { gltf })
    }

    pub fn tree(&self) -> NodeTree {
        tree_of(&self.gltf.document)
    }

    pub fn clips(&self) -> usize {
        self.gltf.document.animations().len()
    }

    /// The keyframes of the clip at `index`. A cubic spline is read through its keys, as straight
    /// blends between them.
    pub fn keys(&self, index: usize) -> Result<ClipKeys, String> {
        clip_keys_of(&self.gltf, index)
    }
}

fn clip_keys_of(gltf: &gltf::Gltf, index: usize) -> Result<ClipKeys, String> {
    let blob = gltf.blob.as_deref();
    let animation = gltf
        .document
        .animations()
        .nth(index)
        .ok_or_else(|| format!("no animation {index}"))?;
    let mut tracks: BTreeMap<usize, NodeKeys> = BTreeMap::new();
    let mut length: f32 = 0.0;
    for channel in animation.channels() {
        let reader = channel.reader(|buffer| match buffer.source() {
            gltf::buffer::Source::Bin => blob,
            gltf::buffer::Source::Uri(_) => None,
        });
        let Some(times) = reader.read_inputs() else {
            continue;
        };
        let times: Vec<f32> = times.collect();
        length = times.iter().copied().fold(length, f32::max);
        let interpolation = channel.sampler().interpolation();
        let stepped = interpolation == gltf::animation::Interpolation::Step;
        let cubic = interpolation == gltf::animation::Interpolation::CubicSpline;
        let node = channel.target().node().index();
        let track = tracks.entry(node).or_insert_with(|| NodeKeys {
            node,
            ..NodeKeys::default()
        });
        match reader.read_outputs() {
            Some(gltf::animation::util::ReadOutputs::Translations(values)) => {
                track.translation = Some(keys_of(&times, values.map(Vec3::from), cubic, stepped));
            }
            Some(gltf::animation::util::ReadOutputs::Rotations(values)) => {
                let values = values.into_f32().map(Quat::from_array);
                track.rotation = Some(keys_of(&times, values, cubic, stepped));
            }
            Some(gltf::animation::util::ReadOutputs::Scales(values)) => {
                track.scale = Some(keys_of(&times, values.map(Vec3::from), cubic, stepped));
            }
            Some(gltf::animation::util::ReadOutputs::MorphTargetWeights(_)) | None => {}
        }
    }
    Ok(ClipKeys {
        length: Seconds(length),
        tracks: tracks.into_values().collect(),
    })
}

fn keys_of<T>(
    times: &[f32],
    values: impl Iterator<Item = T>,
    cubic: bool,
    stepped: bool,
) -> Keys<T> {
    Keys {
        times: times.to_vec(),
        values: if cubic {
            values.skip(1).step_by(3).collect()
        } else {
            values.collect()
        },
        stepped,
    }
}

/// A triangle of a model as it stands in the scene, every node's transform applied: its corners,
/// the normals its file gives them when it gives any, and whether its material is cut out where its
/// picture is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Triangle {
    pub corners: [Vec3; 3],
    pub normals: Option<[Vec3; 3]>,
    pub cut_out: bool,
}

/// Every triangle of `bytes`, read from its buffers.
pub fn triangles(bytes: &[u8]) -> Result<Vec<Triangle>, String> {
    let gltf = gltf::Gltf::from_slice(bytes).map_err(|error| error.to_string())?;
    let blob = gltf.blob.as_deref();
    let mut out = Vec::new();
    for scene in gltf.document.scenes() {
        for node in scene.nodes() {
            gather_triangles(&node, Mat4::IDENTITY, blob, &mut out);
        }
    }
    Ok(out)
}

/// Every triangle of the node of `bytes` named `node` and of the nodes under it, read from its
/// buffers, where the model places them.
pub fn triangles_under(bytes: &[u8], node: &str) -> Result<Vec<Triangle>, String> {
    let gltf = gltf::Gltf::from_slice(bytes).map_err(|error| error.to_string())?;
    let blob = gltf.blob.as_deref();
    let mut out = Vec::new();
    for scene in gltf.document.scenes() {
        for root in scene.nodes() {
            gather_triangles_under(&root, Mat4::IDENTITY, node, blob, &mut out);
        }
    }
    Ok(out)
}

/// The ground a model takes from whoever stands `tall`: one convex hull, on the ground plane, for
/// every connected piece of the model that stands within `tall` of its lowest point, each going
/// round counter-clockwise. Pieces join where triangles share a corner a walker meets, and pieces
/// whose hulls overlap become one, so no part overlaps another. What stands higher is passed under,
/// and the opening of an arch is no part of it. Empty for a model with no triangles.
pub fn footing(triangles: &[Triangle], tall: Meters) -> Vec<Vec<Pos<Meters>>> {
    let lowest = triangles
        .iter()
        .flat_map(|triangle| triangle.corners)
        .map(|corner| f64::from(corner.y))
        .fold(f64::INFINITY, f64::min);
    let top = lowest + tall.0;
    let mut corners: HashMap<[i64; 3], usize> = HashMap::new();
    let mut joined: Vec<usize> = Vec::new();
    let mut touched: Vec<(usize, Vec<Pos<Meters>>)> = Vec::new();
    for triangle in triangles {
        let mut points: Vec<Pos<Meters>> = Vec::new();
        let mut met: Option<usize> = None;
        for (index, corner) in triangle.corners.iter().enumerate() {
            if f64::from(corner.y) <= top {
                points.push(Pos::new(f64::from(corner.x), f64::from(corner.z)));
                let key = [corner.x, corner.y, corner.z].map(|axis| (axis * 1.0e4).round() as i64);
                let next_id = joined.len();
                let id = *corners.entry(key).or_insert(next_id);
                if id == next_id {
                    joined.push(id);
                }
                match met {
                    Some(first) => union(&mut joined, first, id),
                    None => met = Some(id),
                }
            }
            let next = triangle.corners[(index + 1) % 3];
            if (f64::from(corner.y) <= top) != (f64::from(next.y) <= top) {
                let share = (top - f64::from(corner.y)) / f64::from(next.y - corner.y);
                points.push(Pos::new(
                    f64::from(corner.x) + f64::from(next.x - corner.x) * share,
                    f64::from(corner.z) + f64::from(next.z - corner.z) * share,
                ));
            }
        }
        if let Some(met) = met {
            touched.push((met, points));
        }
    }
    let mut pieces: Vec<(usize, Vec<Pos<Meters>>)> = Vec::new();
    for (met, points) in touched {
        let root = find(&mut joined, met);
        match pieces.iter_mut().find(|(piece, _)| *piece == root) {
            Some((_, all)) => all.extend(points),
            None => pieces.push((root, points)),
        }
    }
    let mut hulls: Vec<Vec<Pos<Meters>>> = pieces
        .into_iter()
        .map(|(_, points)| convex_hull(points))
        .filter(|hull| hull.len() >= 3)
        .collect();
    while let Some((a, b)) = overlapping(&hulls) {
        let absorbed = hulls.remove(b);
        let mut points = std::mem::take(&mut hulls[a]);
        points.extend(absorbed);
        hulls[a] = convex_hull(points);
    }
    hulls
}

fn find(parents: &mut [usize], mut id: usize) -> usize {
    while parents[id] != id {
        parents[id] = parents[parents[id]];
        id = parents[id];
    }
    id
}

fn union(parents: &mut [usize], a: usize, b: usize) {
    let (a, b) = (find(parents, a), find(parents, b));
    parents[b.max(a)] = b.min(a);
}

fn overlapping(hulls: &[Vec<Pos<Meters>>]) -> Option<(usize, usize)> {
    (0..hulls.len())
        .flat_map(|a| (a + 1..hulls.len()).map(move |b| (a, b)))
        .find(|&(a, b)| !apart(&hulls[a], &hulls[b]))
}

/// Whether a line runs between two convex polygons that touch it at most.
fn apart(a: &[Pos<Meters>], b: &[Pos<Meters>]) -> bool {
    let separates = |of: &[Pos<Meters>], other: &[Pos<Meters>]| {
        (0..of.len()).any(|index| {
            let edge = of[(index + 1) % of.len()] - of[index];
            let side = |point: &Pos<Meters>| edge.x * point.y - edge.y * point.x;
            let (low, high) = of
                .iter()
                .map(side)
                .fold((f64::MAX, f64::MIN), |(low, high), at| {
                    (low.min(at), high.max(at))
                });
            let (other_low, other_high) = other
                .iter()
                .map(side)
                .fold((f64::MAX, f64::MIN), |(low, high), at| {
                    (low.min(at), high.max(at))
                });
            other_low >= high || other_high <= low
        })
    };
    separates(a, b) || separates(b, a)
}

/// The convex hull of `points`, going round counter-clockwise; fewer than three points when they
/// do not span an area.
fn convex_hull(mut points: Vec<Pos<Meters>>) -> Vec<Pos<Meters>> {
    points.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
    points.dedup();
    if points.len() < 3 {
        return points;
    }
    let cross = |o: Pos<Meters>, a: Pos<Meters>, b: Pos<Meters>| {
        (a.x - o.x) * (b.y - o.y) - (a.y - o.y) * (b.x - o.x)
    };
    let mut hull: Vec<Pos<Meters>> = Vec::with_capacity(points.len() * 2);
    for &point in &points {
        while hull.len() >= 2 && cross(hull[hull.len() - 2], hull[hull.len() - 1], point) <= 0.0 {
            hull.pop();
        }
        hull.push(point);
    }
    let lower = hull.len() + 1;
    for &point in points.iter().rev().skip(1) {
        while hull.len() >= lower && cross(hull[hull.len() - 2], hull[hull.len() - 1], point) <= 0.0
        {
            hull.pop();
        }
        hull.push(point);
    }
    hull.pop();
    hull
}

/// A glTF binary of one triangle, flat on the ground, animated by `clips` of the given lengths:
/// what stands in for a prop until a real one is dropped in, drawing nothing anyone would notice
/// and answering every question the loader asks of a glTF.
pub fn placeholder_rig(clips: &[(&str, Seconds)]) -> Vec<u8> {
    placeholder_mesh(clips, 1)
}

/// A glTF binary of `triangles` triangles side by side within a centimetre of the origin, animated
/// by `clips`: a model of any weight in triangles and nothing to look at.
pub fn placeholder_mesh(clips: &[(&str, Seconds)], triangles: usize) -> Vec<u8> {
    placeholder_body(&NodeTree::default(), clips, triangles, None)
}

/// How far a placeholder clip holds the joint it moves above where it rests.
pub const PLACEHOLDER_LIFT: Meters = Meters(0.25);

/// A glTF binary of the joints of `tree` at rest, `triangles` triangles side by side within a
/// centimetre of the origin beside them, skinned to the joints when there are any, and `clips`
/// holding the first joint below the top one (the top one when there is none below it, the mesh
/// when there are no joints) [`PLACEHOLDER_LIFT`] above its rest: a rig, a library of clips or a
/// skin on it, of any weight and nothing to look at. With `mapped`, every corner of the triangles
/// lies there on the picture they are drawn with; without it they carry no texture coordinates.
pub fn placeholder_body(
    tree: &NodeTree,
    clips: &[(&str, Seconds)],
    triangles: usize,
    mapped: Option<Vec2>,
) -> Vec<u8> {
    let mut bin: Vec<u8> = Vec::new();
    let mut root = json::Root::default();
    let joints: Vec<json::Index<json::Node>> = tree
        .nodes
        .iter()
        .map(|node| {
            root.push(json::Node {
                name: Some(node.name.clone()),
                translation: Some(node.rest.translation.to_array()),
                rotation: Some(json::scene::UnitQuaternion(node.rest.rotation.to_array())),
                scale: Some(node.rest.scale.to_array()),
                ..Default::default()
            })
        })
        .collect();
    for (index, node) in tree.nodes.iter().enumerate() {
        if let Some(parent) = node.parent {
            root.nodes[parent]
                .children
                .get_or_insert_with(Vec::new)
                .push(joints[index]);
        }
    }
    let mut roots: Vec<json::Index<json::Node>> = tree
        .nodes
        .iter()
        .enumerate()
        .filter(|(_, node)| node.parent.is_none())
        .map(|(index, _)| joints[index])
        .collect();
    let lifted = tree
        .nodes
        .iter()
        .position(|node| node.parent.is_some())
        .or((!tree.nodes.is_empty()).then_some(0));
    let mut animated = lifted.map(|index| joints[index]);
    let held = lifted.map_or(Vec3::ZERO, |index| tree.nodes[index].rest.translation)
        + Vec3::Y * PLACEHOLDER_LIFT.0 as f32;
    if triangles > 0 {
        let skinned = tree.nodes.iter().any(|node| node.parent.is_some());
        let mesh = push_mesh(&mut root, &mut bin, triangles, skinned, mapped);
        let skin = skinned.then(|| push_skin(&mut root, &mut bin, tree, &joints));
        let node = root.push(json::Node {
            mesh: Some(mesh),
            skin,
            ..Default::default()
        });
        roots.push(node);
        animated.get_or_insert(node);
    }
    let scene = root.push(json::Scene {
        extensions: None,
        extras: Default::default(),
        name: None,
        nodes: roots,
    });
    root.scene = Some(scene);
    for &(name, length) in clips {
        let Some(node) = animated else {
            break;
        };
        let times = [0.0f32, length.0];
        let input = push_accessor(
            &mut root,
            &mut bin,
            &times
                .iter()
                .flat_map(|value| value.to_le_bytes())
                .collect::<Vec<u8>>(),
            2,
            json::accessor::Type::Scalar,
            Some((&[0.0], &[length.0])),
        );
        let output = push_accessor(
            &mut root,
            &mut bin,
            &[held, held]
                .iter()
                .flat_map(|at| at.to_array())
                .flat_map(|value| value.to_le_bytes())
                .collect::<Vec<u8>>(),
            2,
            json::accessor::Type::Vec3,
            None,
        );
        let sampler = json::animation::Sampler {
            extensions: None,
            extras: Default::default(),
            input,
            interpolation: Checked::Valid(json::animation::Interpolation::Linear),
            output,
        };
        let channel = json::animation::Channel {
            extensions: None,
            extras: Default::default(),
            sampler: json::Index::new(0),
            target: json::animation::Target {
                extensions: None,
                extras: Default::default(),
                node,
                path: Checked::Valid(json::animation::Property::Translation),
            },
        };
        root.push(json::Animation {
            extensions: None,
            extras: Default::default(),
            channels: vec![channel],
            name: Some(name.to_owned()),
            samplers: vec![sampler],
        });
    }
    root.push(json::Buffer {
        byte_length: USize64::from(bin.len()),
        extensions: None,
        extras: Default::default(),
        name: None,
        uri: None,
    });
    glb(&root, bin)
}

/// A glTF binary of the joints of `tree` at rest and one clip, `name`, `length` long, holding each
/// joint `turns` names at its turn throughout: a held pose, such as fingers closed on a handle,
/// made without an artist.
pub fn posed_body(tree: &NodeTree, name: &str, length: Seconds, turns: &[(&str, Quat)]) -> Vec<u8> {
    let mut bin: Vec<u8> = Vec::new();
    let mut root = json::Root::default();
    let joints: Vec<json::Index<json::Node>> = tree
        .nodes
        .iter()
        .map(|node| {
            root.push(json::Node {
                name: Some(node.name.clone()),
                translation: Some(node.rest.translation.to_array()),
                rotation: Some(json::scene::UnitQuaternion(node.rest.rotation.to_array())),
                scale: Some(node.rest.scale.to_array()),
                ..Default::default()
            })
        })
        .collect();
    for (index, node) in tree.nodes.iter().enumerate() {
        if let Some(parent) = node.parent {
            root.nodes[parent]
                .children
                .get_or_insert_with(Vec::new)
                .push(joints[index]);
        }
    }
    let roots = tree
        .nodes
        .iter()
        .enumerate()
        .filter(|(_, node)| node.parent.is_none())
        .map(|(index, _)| joints[index])
        .collect();
    let scene = root.push(json::Scene {
        extensions: None,
        extras: Default::default(),
        name: None,
        nodes: roots,
    });
    root.scene = Some(scene);
    let input = push_accessor(
        &mut root,
        &mut bin,
        &[0.0f32, length.0]
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect::<Vec<u8>>(),
        2,
        json::accessor::Type::Scalar,
        Some((&[0.0], &[length.0])),
    );
    let mut samplers = Vec::new();
    let mut channels = Vec::new();
    for (joint, turn) in turns {
        let Some(node) = tree.named(joint) else {
            continue;
        };
        let output = push_accessor(
            &mut root,
            &mut bin,
            &[*turn, *turn]
                .iter()
                .flat_map(|turn| turn.to_array())
                .flat_map(|value| value.to_le_bytes())
                .collect::<Vec<u8>>(),
            2,
            json::accessor::Type::Vec4,
            None,
        );
        channels.push(json::animation::Channel {
            extensions: None,
            extras: Default::default(),
            sampler: json::Index::new(samplers.len() as u32),
            target: json::animation::Target {
                extensions: None,
                extras: Default::default(),
                node: joints[node],
                path: Checked::Valid(json::animation::Property::Rotation),
            },
        });
        samplers.push(json::animation::Sampler {
            extensions: None,
            extras: Default::default(),
            input,
            interpolation: Checked::Valid(json::animation::Interpolation::Linear),
            output,
        });
    }
    root.push(json::Animation {
        extensions: None,
        extras: Default::default(),
        channels,
        name: Some(name.to_owned()),
        samplers,
    });
    root.push(json::Buffer {
        byte_length: USize64::from(bin.len()),
        extensions: None,
        extras: Default::default(),
        name: None,
        uri: None,
    });
    glb(&root, bin)
}

/// A skin binding `joints`, the nodes of `tree` in order, at their rest.
/// A skin binding every node of `tree` that hangs under another, as an exporter binds the joints
/// under an armature: each at its rest, in the frame of the top it hangs under.
fn push_skin(
    root: &mut json::Root,
    bin: &mut Vec<u8>,
    tree: &NodeTree,
    joints: &[json::Index<json::Node>],
) -> json::Index<json::Skin> {
    let mut placed: Vec<Mat4> = Vec::with_capacity(tree.nodes.len());
    for node in &tree.nodes {
        placed.push(match node.parent {
            None => Mat4::IDENTITY,
            Some(parent) => placed[parent] * node.rest.matrix(),
        });
    }
    let bound: Vec<usize> = (0..tree.nodes.len())
        .filter(|&node| tree.nodes[node].parent.is_some())
        .collect();
    let inverse: Vec<u8> = bound
        .iter()
        .flat_map(|&node| placed[node].inverse().to_cols_array())
        .flat_map(|value| value.to_le_bytes())
        .collect();
    let inverse_bind_matrices = push_accessor(
        root,
        bin,
        &inverse,
        bound.len(),
        json::accessor::Type::Mat4,
        None,
    );
    root.push(json::Skin {
        extensions: None,
        extras: Default::default(),
        inverse_bind_matrices: Some(inverse_bind_matrices),
        joints: bound.iter().map(|&node| joints[node]).collect(),
        name: None,
        skeleton: None,
    })
}

fn push_mesh(
    root: &mut json::Root,
    bin: &mut Vec<u8>,
    triangles: usize,
    skinned: bool,
    mapped: Option<Vec2>,
) -> json::Index<json::Mesh> {
    let side = (triangles as f32).sqrt().ceil() as usize;
    let half = 0.01 / side as f32;
    let positions: Vec<u8> = (0..triangles)
        .flat_map(|index| {
            let x = -0.01 + (2 * (index % side) + 1) as f32 * half;
            let z = -0.01 + (2 * (index / side) + 1) as f32 * half;
            [
                [x - half, 0.0, z - half],
                [x + half, 0.0, z - half],
                [x, 0.0, z + half],
            ]
        })
        .flatten()
        .flat_map(|value: f32| value.to_le_bytes())
        .collect();
    let position_accessor = push_accessor(
        root,
        bin,
        &positions,
        triangles * 3,
        json::accessor::Type::Vec3,
        Some((&[-0.01, 0.0, -0.01], &[0.01, 0.0, 0.01])),
    );
    let corners = triangles * 3;
    let mut attributes = BTreeMap::from([(
        Checked::Valid(json::mesh::Semantic::Positions),
        position_accessor,
    )]);
    if let Some(mapped) = mapped {
        let spots: Vec<u8> = (0..corners)
            .flat_map(|_| mapped.to_array())
            .flat_map(|value| value.to_le_bytes())
            .collect();
        let spots = push_accessor(root, bin, &spots, corners, json::accessor::Type::Vec2, None);
        attributes.insert(Checked::Valid(json::mesh::Semantic::TexCoords(0)), spots);
    }
    if skinned {
        let joints = push_accessor(
            root,
            bin,
            &vec![0u8; corners * 4 * 2],
            corners,
            json::accessor::Type::Vec4,
            None,
        );
        root.accessors[joints.value()].component_type = Checked::Valid(
            json::accessor::GenericComponentType(json::accessor::ComponentType::U16),
        );
        let weights: Vec<u8> = (0..corners)
            .flat_map(|_| [1.0f32, 0.0, 0.0, 0.0])
            .flat_map(|value| value.to_le_bytes())
            .collect();
        let weights = push_accessor(
            root,
            bin,
            &weights,
            corners,
            json::accessor::Type::Vec4,
            None,
        );
        attributes.insert(Checked::Valid(json::mesh::Semantic::Joints(0)), joints);
        attributes.insert(Checked::Valid(json::mesh::Semantic::Weights(0)), weights);
    }
    root.push(json::Mesh {
        extensions: None,
        extras: Default::default(),
        name: None,
        primitives: vec![json::mesh::Primitive {
            attributes,
            extensions: None,
            extras: Default::default(),
            indices: None,
            material: None,
            mode: Checked::Valid(json::mesh::Mode::Triangles),
            targets: None,
        }],
        weights: None,
    })
}

fn gather_triangles(node: &gltf::Node, parent: Mat4, blob: Option<&[u8]>, out: &mut Vec<Triangle>) {
    let world = parent * Mat4::from_cols_array_2d(&node.transform().matrix());
    if let Some(mesh) = node.mesh() {
        for primitive in mesh.primitives() {
            if primitive.mode() != gltf::mesh::Mode::Triangles {
                continue;
            }
            let reader = primitive.reader(|buffer| match buffer.source() {
                gltf::buffer::Source::Bin => blob,
                gltf::buffer::Source::Uri(_) => None,
            });
            let Some(positions) = reader.read_positions() else {
                continue;
            };
            let positions: Vec<Vec3> = positions
                .map(|position| world.transform_point3(Vec3::from(position)))
                .collect();
            let normals: Option<Vec<Vec3>> = reader.read_normals().map(|normals| {
                normals
                    .map(|normal| {
                        world
                            .transform_vector3(Vec3::from(normal))
                            .normalize_or_zero()
                    })
                    .collect()
            });
            let indices: Vec<usize> = match reader.read_indices() {
                Some(indices) => indices.into_u32().map(|index| index as usize).collect(),
                None => (0..positions.len()).collect(),
            };
            let cut_out = primitive.material().alpha_mode() != gltf::material::AlphaMode::Opaque;
            for face in indices.as_chunks::<3>().0 {
                let corner = |i: usize| positions.get(face[i]).copied();
                let (Some(a), Some(b), Some(c)) = (corner(0), corner(1), corner(2)) else {
                    continue;
                };
                let normals = normals.as_ref().and_then(|normals| {
                    Some([
                        *normals.get(face[0])?,
                        *normals.get(face[1])?,
                        *normals.get(face[2])?,
                    ])
                });
                out.push(Triangle {
                    corners: [a, b, c],
                    normals,
                    cut_out,
                });
            }
        }
    }
    for child in node.children() {
        gather_triangles(&child, world, blob, out);
    }
}

fn gather_triangles_under(
    node: &gltf::Node,
    parent: Mat4,
    named: &str,
    blob: Option<&[u8]>,
    out: &mut Vec<Triangle>,
) {
    if node.name() == Some(named) {
        gather_triangles(node, parent, blob, out);
        return;
    }
    let world = parent * Mat4::from_cols_array_2d(&node.transform().matrix());
    for child in node.children() {
        gather_triangles_under(&child, world, named, blob, out);
    }
}

/// Takes in the box of what is drawn under `node`: a mesh where its node has it, and a skin where
/// the joints at rest have it, whose places among all are `worlds`.
fn gather_bounds(
    node: &gltf::Node,
    parent: Mat4,
    (worlds, blob): (&[Mat4], Option<&[u8]>),
    bounds: &mut Option<MeshBounds>,
) {
    let mut take = |placed: Vec3| {
        *bounds = Some(match *bounds {
            None => MeshBounds {
                min: placed,
                max: placed,
            },
            Some(known) => MeshBounds {
                min: known.min.min(placed),
                max: known.max.max(placed),
            },
        });
    };
    let world = parent * Mat4::from_cols_array_2d(&node.transform().matrix());
    let bends = node.skin().map(|skin| bends_at_rest(&skin, worlds, blob));
    for primitive in node.mesh().iter().flat_map(|mesh| mesh.primitives()) {
        if let Some(bends) = &bends
            && let Some(skinned) = skinned_at_rest(&primitive, bends, blob)
        {
            skinned.into_iter().for_each(&mut take);
            continue;
        }
        let Some(positions) = primitive.get(&gltf::Semantic::Positions) else {
            continue;
        };
        let (Some(min), Some(max)) = (vec3_of(positions.min()), vec3_of(positions.max())) else {
            continue;
        };
        for corner in 0..8 {
            let local = Vec3::new(
                if corner & 1 == 0 { min.x } else { max.x },
                if corner & 2 == 0 { min.y } else { max.y },
                if corner & 4 == 0 { min.z } else { max.z },
            );
            take(world.transform_point3(local));
        }
    }
    for child in node.children() {
        gather_bounds(&child, world, (worlds, blob), bounds);
    }
}

/// Where each joint of `skin` at rest has what it was bound to, by its place in the skin.
fn bends_at_rest(skin: &gltf::Skin, worlds: &[Mat4], blob: Option<&[u8]>) -> Vec<Mat4> {
    let reader = skin.reader(|buffer| match buffer.source() {
        gltf::buffer::Source::Bin => blob,
        gltf::buffer::Source::Uri(_) => None,
    });
    let binds = reader.read_inverse_bind_matrices().into_iter().flatten();
    let binds = binds.map(|bind| Mat4::from_cols_array_2d(&bind));
    let binds = binds.chain(std::iter::repeat(Mat4::IDENTITY));
    let joints = skin.joints().map(|joint| worlds[joint.index()]);
    joints
        .zip(binds)
        .map(|(world, bind)| world * bind)
        .collect()
}

/// Where the points of `primitive` lie as `bends` have them, none where it is bound to no joint.
fn skinned_at_rest(
    primitive: &gltf::Primitive,
    bends: &[Mat4],
    blob: Option<&[u8]>,
) -> Option<Vec<Vec3>> {
    let reader = primitive.reader(|buffer| match buffer.source() {
        gltf::buffer::Source::Bin => blob,
        gltf::buffer::Source::Uri(_) => None,
    });
    let joints = reader.read_joints(0)?.into_u16();
    let weights = reader.read_weights(0)?.into_f32();
    let points = reader.read_positions()?.zip(joints.zip(weights));
    let placed = points.map(|(point, (joints, weights))| {
        let point = Vec3::from(point);
        let held = joints.into_iter().zip(weights);
        held.filter(|(_, weight)| *weight > 0.0)
            .filter_map(|(joint, weight)| {
                Some(bends.get(usize::from(joint))?.transform_point3(point) * weight)
            })
            .sum()
    });
    Some(placed.collect())
}

fn vec3_of(value: Option<serde_json::Value>) -> Option<Vec3> {
    let values = value?;
    let values = values.as_array()?;
    let mut out = [0.0; 3];
    for (slot, value) in out.iter_mut().zip(values) {
        *slot = value.as_f64()? as f32;
    }
    Some(Vec3::from(out))
}

fn last_value(value: Option<serde_json::Value>) -> Option<f32> {
    value?
        .as_array()?
        .last()
        .and_then(serde_json::Value::as_f64)
        .map(|value| value as f32)
}

/// An accessor of `count` floats of `kind`, `bytes` appended to `bin` as its view.
pub fn push_accessor(
    root: &mut json::Root,
    bin: &mut Vec<u8>,
    bytes: &[u8],
    count: usize,
    kind: json::accessor::Type,
    bounds: Option<(&[f32], &[f32])>,
) -> json::Index<json::Accessor> {
    let offset = bin.len();
    bin.extend_from_slice(bytes);
    while !bin.len().is_multiple_of(4) {
        bin.push(0);
    }
    let view = root.push(json::buffer::View {
        buffer: json::Index::new(0),
        byte_length: USize64::from(bytes.len()),
        byte_offset: Some(USize64::from(offset)),
        byte_stride: None,
        extensions: None,
        extras: Default::default(),
        name: None,
        target: None,
    });
    let floats = |values: &[f32]| {
        serde_json::Value::Array(
            values
                .iter()
                .map(|value| serde_json::Value::from(f64::from(*value)))
                .collect(),
        )
    };
    root.push(json::Accessor {
        buffer_view: Some(view),
        byte_offset: Some(USize64(0)),
        count: USize64::from(count),
        component_type: Checked::Valid(json::accessor::GenericComponentType(
            json::accessor::ComponentType::F32,
        )),
        extensions: None,
        extras: Default::default(),
        type_: Checked::Valid(kind),
        min: bounds.map(|(min, _)| floats(min)),
        max: bounds.map(|(_, max)| floats(max)),
        name: None,
        normalized: false,
        sparse: None,
    })
}

/// The word before the hash in the field of a model that says it was taken in.
const TAKEN_IN: &str = "taken-in";

/// The glTF binary `bytes` signed as taken in as it is: its field `asset.generator` holds a hash of
/// everything else in it. None where `bytes` isn't a glTF binary.
pub fn sign(bytes: &[u8]) -> Option<Vec<u8>> {
    let unsigned = Unsigned::of(bytes)?;
    let generator = format!("\"{}\"", unsigned.signature());
    let mut document = unsigned.around(&generator).into_bytes();
    while !document.len().is_multiple_of(4) {
        document.push(b' ');
    }
    let total = GLB_HEADER + CHUNK_HEADER + document.len() + unsigned.after.len();
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(&bytes[..8]);
    out.extend_from_slice(&u32::try_from(total).ok()?.to_le_bytes());
    out.extend_from_slice(&u32::try_from(document.len()).ok()?.to_le_bytes());
    out.extend_from_slice(b"JSON");
    out.extend_from_slice(&document);
    out.extend_from_slice(unsigned.after);
    Some(out)
}

/// The signature `bytes` would carry as they are: what [`sign`] writes into them. None where they
/// aren't a glTF binary.
pub fn signature(bytes: &[u8]) -> Option<String> {
    Unsigned::of(bytes).map(|unsigned| unsigned.signature())
}

/// Whether the glTF binary `bytes` says it was taken in as it is here.
pub fn is_signed(bytes: &[u8]) -> bool {
    Unsigned::of(bytes).is_some_and(|unsigned| {
        let stated = unsigned.stated.as_deref();
        stated.is_some_and(|stated| stated == unsigned.signature())
    })
}

const GLB_HEADER: usize = 12;
const CHUNK_HEADER: usize = 8;

/// A glTF binary with the value of its `asset.generator` cut out. It is cut out of the bytes as
/// they are rather than out of a document written anew, which another version of the writer could
/// order or print otherwise.
struct Unsigned<'b> {
    before: &'b str,
    /// What stands round the value where the file names no generator at all.
    key: (&'static str, &'static str),
    stated: Option<String>,
    rest: &'b str,
    /// The chunks after the document.
    after: &'b [u8],
}

#[derive(serde::Deserialize)]
struct DocumentAsset<'b> {
    #[serde(borrow)]
    asset: &'b RawValue,
}

#[derive(serde::Deserialize)]
struct AssetGenerator<'b> {
    #[serde(borrow)]
    generator: Option<&'b RawValue>,
}

impl Unsigned<'_> {
    fn of(bytes: &[u8]) -> Option<Unsigned<'_>> {
        if bytes.get(..4)? != b"glTF" || bytes.get(16..20)? != b"JSON" {
            return None;
        }
        let length = u32::from_le_bytes(bytes.get(12..16)?.try_into().ok()?) as usize;
        let start = GLB_HEADER + CHUNK_HEADER;
        let end = start.checked_add(length)?;
        let document = std::str::from_utf8(bytes.get(start..end)?).ok()?.trim_end();
        let asset = serde_json::from_str::<DocumentAsset>(document).ok()?.asset;
        let generator = serde_json::from_str::<AssetGenerator>(asset.get())
            .ok()?
            .generator;
        let offset = |part: &str| part.as_ptr() as usize - document.as_ptr() as usize;
        let (cut, key) = match generator {
            Some(value) => {
                let at = offset(value.get());
                (at..at + value.get().len(), ("", ""))
            }
            None => {
                let at = offset(asset.get()) + 1;
                (at..at, ("\"generator\":", ","))
            }
        };
        Some(Unsigned {
            before: &document[..cut.start],
            key,
            stated: generator.and_then(|value| serde_json::from_str(value.get()).ok()),
            rest: &document[cut.end..],
            after: &bytes[end..],
        })
    }

    fn around(&self, generator: &str) -> String {
        let (before, after) = self.key;
        [self.before, before, generator, after, self.rest].concat()
    }

    fn signature(&self) -> String {
        let mut covered = self.around("\"\"").into_bytes();
        covered.extend_from_slice(self.after);
        format!("{TAKEN_IN} {}", FileHash::of(&covered).hash)
    }
}

/// The glTF binary of `root` over the buffer `bin`.
pub fn glb(root: &json::Root, bin: Vec<u8>) -> Vec<u8> {
    let mut root = root.clone();
    for material in &mut root.materials {
        let extensions = material.extensions.as_mut();
        if let Some(volume) = extensions.and_then(|extensions| extensions.volume.as_mut()) {
            // A distance a file leaves out is endless, which JSON has no number for: it would be
            // written as null, and the file refused by whatever reads it next.
            let distance = &mut volume.attenuation_distance.0;
            *distance = distance.min(f32::MAX);
        }
    }
    let mut document = root.to_string().expect("a glTF document").into_bytes();
    while !document.len().is_multiple_of(4) {
        document.push(b' ');
    }
    let total = 12 + 8 + document.len() + 8 + bin.len();
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(document.len() as u32).to_le_bytes());
    out.extend_from_slice(b"JSON");
    out.extend_from_slice(&document);
    out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    out.extend_from_slice(b"BIN\0");
    out.extend_from_slice(&bin);
    out
}
