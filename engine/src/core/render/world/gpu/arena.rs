//! The world's props as the GPU holds them. Every prop model's meshes lie in one vertex slab and
//! one index slab, a part for each material the model is drawn in, each at levels from its full
//! mesh down to coarser stand-ins over the same vertices. A model is prepared off the frame once
//! it is wanted and loaded, sent to the GPU within the frame's upload budget, and let go when its
//! asset goes. Each scenery's prop instances lie in an arena of its own, chunk by chunk, each
//! chunk's in a block of the arena's slab that it keeps while it stands, sent within the same
//! budget, in room the prop instances' pool fixes. A chunk's instances are told from an anchor of their own, a corner of the ground near
//! them, and the GPU is told each frame where every anchor lies from the views' origin, so the
//! instances keep their precision however far out on the ground they stand, and the origin moves
//! without a single instance being written again.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use bevy::camera::primitives::Aabb;
use bevy::camera::visibility::RenderLayers;
use bevy::ecs::query::QueryItem;
use bevy::gltf::{Gltf, GltfMaterial, GltfMesh, GltfNode};
use bevy::math::DVec3;
use bevy::prelude::*;
use bevy::render::extract_component::{ExtractComponent, ExtractComponentPlugin};
use bevy::render::render_resource::BufferUsages;
use bevy::render::renderer::{RenderDevice, RenderQueue};
use bevy::render::settings::WgpuLimits;
use bevy::render::sync_component::SyncComponent;
use bevy::render::{Extract, ExtractSchedule, MainWorld, Render, RenderApp, RenderSystems};
use bevy::tasks::futures::check_ready;
use offset_allocator::{Allocation, Allocator};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::impostor::ImpostorKeys;
use super::slab::{SLABS, Slab, SlabBlock, SlabSpace};
use super::upload::{UploadBudget, UploadPlugin};
use crate::core::budget::{self, Pool};
use crate::core::carve::{self, Opening};
use crate::core::content::SchemaMark;
use crate::core::ground::{BuildingKey, HousedIn};
use crate::core::math::Pos;
use crate::core::render::world::lod::{self, Surface};
use crate::core::render::world::model::{self, Piece};
use crate::core::units::{Degrees, Meters};
use crate::core::work::{Work, WorkKind, WorkStep, WorkTask};

/// Models read into the arenas' buffers, whole or cut.
pub static PREPARING: WorkKind = WorkKind::new("Preparing models", WorkStep::Preparing);

pub struct ModelArenaPlugin;

impl Plugin for ModelArenaPlugin {
    fn build(&self, app: &mut App) {
        UploadPlugin::ensure(app);
        app.add_plugins(ExtractComponentPlugin::<PropArena>::default())
            .init_resource::<PropModels>()
            .add_systems(Last, (forget_models, prepare_models, send_models).chain());
        if app.get_sub_app(RenderApp).is_some() {
            app.init_resource::<InstanceChanges>();
            app.sub_app_mut(RenderApp)
                .init_resource::<ModelArena>()
                .init_resource::<InstanceArenas>()
                .add_systems(ExtractSchedule, (extract_models, extract_instances))
                .add_systems(
                    Render,
                    (write_models, write_instances)
                        .after(RenderSystems::PrepareViews)
                        .before(RenderSystems::Queue),
                );
        }
    }
}

/// A scenery whose props are drawn from its arena, on its root, over ground no lower than
/// `floor`, its buildings known to the shaders by `numbers`.
#[derive(Component, Clone, Debug)]
pub struct PropArena {
    pub floor: Meters,
    pub numbers: Arc<BuildingNumbers>,
}

/// How far off a view's eye what is strewn over a scenery's ground has thinned out to nothing.
#[derive(Component, Clone, Copy, Debug, PartialEq)]
pub struct CoverReach(pub Meters);

/// A scenery's arena as the render world draws it: on the layers the scenery shows on, over
/// ground no lower than `floor`, its covers as far off the eye as they are `covered`.
#[derive(Component, Clone, Debug)]
pub struct ExtractedPropArena {
    pub layers: RenderLayers,
    pub floor: Meters,
    pub covered: Option<Meters>,
    pub numbers: Arc<BuildingNumbers>,
}

impl SyncComponent<RenderApp> for PropArena {
    type Target = ExtractedPropArena;
}

impl ExtractComponent<RenderApp> for PropArena {
    type QueryData = (
        &'static PropArena,
        Option<&'static CoverReach>,
        Option<&'static RenderLayers>,
        &'static InheritedVisibility,
    );
    type QueryFilter = ();
    type Out = ExtractedPropArena;

    fn extract_component(
        (arena, covered, layers, visible): QueryItem<'_, '_, Self::QueryData>,
    ) -> Option<ExtractedPropArena> {
        visible.get().then(|| ExtractedPropArena {
            layers: layers.cloned().unwrap_or_default(),
            floor: arena.floor,
            covered: covered.map(|covered| covered.0),
            numbers: arena.numbers.clone(),
        })
    }
}

/// A model the arena holds: the one a glTF file holds, one cut from it by openings, told apart
/// by the openings' hash, a part of a door it holds, told apart by which of its nodes is the
/// leaf, or one made in code, told apart by a hash of what it is made from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ModelKey {
    Whole(AssetId<Gltf>),
    Cut(AssetId<Gltf>, u64),
    Part(AssetId<Gltf>, LeafHash, DoorPart),
    Made(u128),
}

impl ModelKey {
    /// The glTF the model is, or is taken from, none for a model made in code.
    pub fn base(self) -> Option<AssetId<Gltf>> {
        match self {
            ModelKey::Whole(gltf) | ModelKey::Cut(gltf, _) | ModelKey::Part(gltf, ..) => Some(gltf),
            ModelKey::Made(_) => None,
        }
    }
}

/// The name of the node of a model that is a door's leaf, hashed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LeafHash(pub u64);

impl LeafHash {
    pub fn of(leaf: &str) -> LeafHash {
        let mut hasher = DefaultHasher::new();
        leaf.hash(&mut hasher);
        LeafHash(hasher.finish())
    }
}

/// A part of a door whose model names its leaf: the leaf, which turns as bodies go through, or
/// the rest of the model, which stands round it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DoorPart {
    Leaf,
    Frame,
}

/// The material a part of a model is drawn in: one of its glTF's, none where the file gives the
/// part none, or of a model made in code, one its maker tells by a number of its own.
#[derive(Clone, Debug, PartialEq)]
pub enum PartMaterial {
    Gltf(Option<Handle<GltfMaterial>>),
    Made(u32),
}

impl PartMaterial {
    /// The glTF material the part is drawn in, if it is drawn in one.
    pub fn gltf(&self) -> Option<&Handle<GltfMaterial>> {
        match self {
            PartMaterial::Gltf(material) => material.as_ref(),
            PartMaterial::Made(_) => None,
        }
    }
}

/// A model made in code the arena is wanted to hold, for as long as this is held.
#[derive(Clone, Debug)]
pub struct MadeModel {
    pub key: ModelKey,
    _held: Arc<()>,
}

/// A vertex of a model as the slab holds it: where it stands in the model, the way it faces, its
/// two sets of texture coordinates, the second naught where the model gives none, and its colour,
/// white where the model gives none.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct ModelVertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
    pub uv_b: [f32; 2],
    pub color: [f32; 4],
}

impl ModelVertex {
    pub const BYTES: u64 = std::mem::size_of::<ModelVertex>() as u64;

    /// Whether its colour marks it as glowing, as the world's shaders tell it.
    fn glows(&self) -> bool {
        self.color[3] < GLOWING
    }
}

/// A vertex colour's alpha under this marks what glows with its own colour rather than being lit.
const GLOWING: f32 = 0.5;

/// The bytes an index takes in the index slab.
pub const INDEX_BYTES: u64 = 4;

/// A model ready for the slabs: a part for each material it is drawn in, and the box it fills.
pub struct PreparedModel {
    pub parts: Vec<PreparedPart>,
    pub bounds: Aabb,
}

/// The pieces of a model drawn in one material, as one mesh, with its levels: the full mesh first,
/// then coarser and coarser over the same vertices, each with how far its shape strays from the
/// full one, in the model's own units.
#[derive(Clone)]
pub struct PreparedPart {
    pub material: PartMaterial,
    pub vertices: Vec<ModelVertex>,
    pub levels: Vec<PreparedLevel>,
    /// The leaves of doors it is of, each by its node's name.
    pub leaves: BTreeSet<Arc<str>>,
}

impl PreparedPart {
    /// The part of `vertices` and `indices` drawn in `material`, with its coarser levels.
    pub fn of(material: PartMaterial, vertices: Vec<ModelVertex>, indices: &[u32]) -> PreparedPart {
        let positions: Vec<[f32; 3]> = vertices.iter().map(|vertex| vertex.position).collect();
        let normals: Vec<[f32; 3]> = vertices.iter().map(|vertex| vertex.normal).collect();
        let uvs: Vec<[f32; 2]> = vertices.iter().map(|vertex| vertex.uv).collect();
        let surface = Surface {
            uvs: Some(&uvs),
            normals: Some(&normals),
        };
        let levels = lod::levels(indices, &positions, surface)
            .into_iter()
            .map(|(indices, strays)| PreparedLevel { indices, strays })
            .collect();
        PreparedPart {
            material,
            vertices,
            levels,
            leaves: BTreeSet::new(),
        }
    }
}

#[derive(Clone)]
pub struct PreparedLevel {
    pub indices: Vec<u32>,
    pub strays: f32,
}

impl PreparedModel {
    /// Whether anything of it glows.
    fn glows(&self) -> bool {
        (self.parts.iter()).any(|part| part.vertices.iter().any(ModelVertex::glows))
    }

    /// The model of `pieces`, each carried through its transform, simplified level by level as
    /// [`lod`] simplifies every mesh of the world: worked out off the main thread. None when no
    /// piece holds a vertex.
    pub fn of(pieces: &[Piece]) -> Option<PreparedModel> {
        let drawn = model::by_material(pieces);
        let positions = drawn
            .iter()
            .flat_map(|drawn| drawn.vertices.positions.iter().copied());
        let bounds = Aabb::enclosing(positions)?;
        let parts = drawn
            .into_iter()
            .map(
                |model::DrawnIn {
                     material,
                     leaves,
                     vertices,
                 }| {
                    let model_vertices = (0..vertices.positions.len())
                        .map(|vertex| ModelVertex {
                            position: vertices.positions[vertex].to_array(),
                            normal: vertices.normals[vertex].to_array(),
                            uv: vertices.uvs[vertex],
                            uv_b: vertices.uvs_b.as_ref().map_or([0.0; 2], |uvs| uvs[vertex]),
                            color: vertices
                                .colors
                                .as_ref()
                                .map_or([1.0; 4], |colors| colors[vertex]),
                        })
                        .collect();
                    PreparedPart {
                        leaves,
                        ..PreparedPart::of(
                            PartMaterial::Gltf(material),
                            model_vertices,
                            &vertices.indices,
                        )
                    }
                },
            )
            .collect();
        Some(PreparedModel { parts, bounds })
    }

    /// The model's parts of the `part` of a door whose leaf is the node named `leaf`, in the box
    /// they fill. None when the model holds nothing of it.
    pub fn door_part(&self, leaf: &str, part: DoorPart) -> Option<PreparedModel> {
        let parts: Vec<PreparedPart> = self
            .parts
            .iter()
            .filter(|kept| kept.leaves.contains(leaf) == (part == DoorPart::Leaf))
            .cloned()
            .collect();
        let bounds = Aabb::enclosing(
            parts
                .iter()
                .flat_map(|kept| &kept.vertices)
                .map(|vertex| Vec3::from_array(vertex.position)),
        )?;
        Some(PreparedModel { parts, bounds })
    }

    /// The model less `openings`, part by part, each simplified level by level again. A part
    /// that isn't a closed surface the cut can be made in stays whole.
    pub fn cut(&self, openings: &[Opening]) -> PreparedModel {
        let parts = self
            .parts
            .iter()
            .map(|part| {
                let full = &part.levels[0].indices;
                match carve::carve(&part.vertices, full, openings) {
                    Some((vertices, indices)) => PreparedPart {
                        leaves: part.leaves.clone(),
                        ..PreparedPart::of(part.material.clone(), vertices, &indices)
                    },
                    None => {
                        warn!("an opening a gate cuts in a model doesn't go round a plane");
                        part.clone()
                    }
                }
            })
            .collect();
        PreparedModel {
            parts,
            bounds: self.bounds,
        }
    }

    /// The bytes the model takes on the GPU.
    pub fn bytes(&self) -> u64 {
        self.parts
            .iter()
            .map(|part| {
                part.vertices.len() as u64 * ModelVertex::BYTES
                    + part
                        .levels
                        .iter()
                        .map(|level| level.indices.len() as u64 * INDEX_BYTES)
                        .sum::<u64>()
            })
            .sum()
    }
}

/// Where a model lies in the slabs, part by part, and the box it fills.
#[derive(Clone, Debug)]
pub struct PlacedModel {
    pub parts: Vec<PartRanges>,
    pub bounds: Aabb,
}

/// Where a part lies in the slabs: its first vertex among the vertex slab's and how many it has,
/// which its indices count from, and each of its levels' indices among the index slab's.
#[derive(Clone, Debug, PartialEq)]
pub struct PartRanges {
    pub material: PartMaterial,
    pub first_vertex: u32,
    pub vertices: u32,
    pub levels: Vec<LevelRange>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LevelRange {
    pub first_index: u32,
    pub indices: u32,
    pub strays: f32,
}

/// What the slabs' buffers take in for a model just placed: the bytes of each part's vertices,
/// and of each of its levels' indices, each at its offset.
#[derive(Default)]
pub struct SlabWrites<'a> {
    pub vertices: Vec<(u64, &'a [u8])>,
    pub indices: Vec<(u64, &'a [u8])>,
}

/// Where the models lie in a vertex slab and an index slab, each model by its `K`: a part's
/// vertices in a block of their own, and its levels' indices one after another in another, every
/// block kept where it is for as long as its model is.
pub struct ModelSlabs<K> {
    vertices: SlabSpace,
    indices: SlabSpace,
    models: HashMap<K, Held>,
}

struct Held {
    placed: PlacedModel,
    blocks: Vec<(SlabBlock, SlabBlock)>,
}

impl<K: Eq + Hash> Default for ModelSlabs<K> {
    fn default() -> ModelSlabs<K> {
        let mut indices = SlabSpace::new(INDEX_BYTES);
        let shapes = indices.alloc(SHAPES.len() as u64 * INDEX_BYTES);
        debug_assert_eq!(indices.range(shapes).map(|range| range.start), Some(0));
        ModelSlabs {
            vertices: SlabSpace::new(ModelVertex::BYTES),
            indices,
            models: HashMap::new(),
        }
    }
}

/// The indices of the shapes the impostor stages pull their vertices by, at the start of the
/// index slab: a quad of two triangles over four corners, then a box of six faces over four
/// corners each.
pub const SHAPES: [u32; 42] = [
    0, 1, 2, 2, 1, 3, //
    0, 1, 2, 2, 1, 3, 4, 5, 6, 6, 5, 7, 8, 9, 10, 10, 9, 11, //
    12, 13, 14, 14, 13, 15, 16, 17, 18, 18, 17, 19, 20, 21, 22, 22, 21, 23,
];

/// Where the shapes' indices lie among [`SHAPES`]: the quad's, then the box's.
pub const QUAD_INDICES: std::ops::Range<u32> = 0..6;
pub const BOX_INDICES: std::ops::Range<u32> = 6..42;

impl<K: Eq + Hash> ModelSlabs<K> {
    /// Places `model` as `key`, in place of the model `key` held before: the bytes to write for it.
    pub fn insert<'a>(&mut self, key: K, model: &'a PreparedModel) -> SlabWrites<'a> {
        self.remove(&key);
        let mut writes = SlabWrites::default();
        let mut parts = Vec::new();
        let mut blocks = Vec::new();
        for part in &model.parts {
            let vertex_bytes: &[u8] = bytemuck::cast_slice(&part.vertices);
            let vertex_block = self.vertices.alloc(vertex_bytes.len() as u64);
            let index_count: usize = part.levels.iter().map(|level| level.indices.len()).sum();
            let index_block = self.indices.alloc(index_count as u64 * INDEX_BYTES);
            let (Some(vertex_range), Some(index_range)) = (
                self.vertices.range(vertex_block),
                self.indices.range(index_block),
            ) else {
                unreachable!("a block just given out has its range");
            };
            let mut first_index = (index_range.start / INDEX_BYTES) as u32;
            let levels = part
                .levels
                .iter()
                .map(|level| {
                    writes.indices.push((
                        u64::from(first_index) * INDEX_BYTES,
                        bytemuck::cast_slice(&level.indices),
                    ));
                    let range = LevelRange {
                        first_index,
                        indices: level.indices.len() as u32,
                        strays: level.strays,
                    };
                    first_index += range.indices;
                    range
                })
                .collect();
            parts.push(PartRanges {
                material: part.material.clone(),
                first_vertex: (vertex_range.start / ModelVertex::BYTES) as u32,
                vertices: part.vertices.len() as u32,
                levels,
            });
            writes.vertices.push((vertex_range.start, vertex_bytes));
            blocks.push((vertex_block, index_block));
        }
        let placed = PlacedModel {
            parts,
            bounds: model.bounds,
        };
        self.models.insert(key, Held { placed, blocks });
        writes
    }

    /// Lets go of the model `key` holds, its room given out again: false if it holds none.
    pub fn remove(&mut self, key: &K) -> bool {
        let Some(held) = self.models.remove(key) else {
            return false;
        };
        for (vertex_block, index_block) in held.blocks {
            self.vertices.free(vertex_block);
            self.indices.free(index_block);
        }
        true
    }

    pub fn get(&self, key: &K) -> Option<&PlacedModel> {
        self.models.get(key).map(|held| &held.placed)
    }

    /// The bytes the vertex slab's buffer must hold, and the index slab's, for every model to fit.
    pub fn capacity(&self) -> (u64, u64) {
        (self.vertices.capacity(), self.indices.capacity())
    }
}

/// The part of a building something is or stands in, as the shaders read it: the number the
/// scenery's [`BuildingNumbers`] give the building and one in the upper bits, none for no
/// building, and the storey in the lowest eight.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Housed(u32);

impl Housed {
    /// What no view lifts off: all that stands under the open sky.
    pub const NOWHERE: Housed = Housed(0);

    pub fn on(number: u32, storey: u8) -> Housed {
        Housed((number + 1) << 8 | u32::from(storey))
    }

    pub fn bits(self) -> u32 {
        self.0
    }
}

/// The number the shaders know each building of a scenery by. One once given is never another
/// building's, since what is drawn of a building is drawn on for a while after it is gone.
#[derive(Clone, Debug, Default)]
pub struct BuildingNumbers(HashMap<BuildingKey, u32>);

impl BuildingNumbers {
    /// Gives each of `buildings` a number, but those that have one.
    pub fn number(&mut self, buildings: impl IntoIterator<Item = BuildingKey>) {
        for building in buildings {
            let next = self.0.len() as u32;
            self.0.entry(building).or_insert(next);
        }
    }

    pub fn housed(&self, part: Option<HousedIn>) -> Housed {
        let numbered = part.and_then(|part| Some((*self.0.get(&part.building)?, part.storey)));
        numbered.map_or(Housed::NOWHERE, |(number, storey)| {
            Housed::on(number, storey.0)
        })
    }
}

/// A prop standing in the world as the arenas hold it: where it stands, east and south of its
/// chunk's anchor and at its height, its turn about the up axis and its size, the prop it is by
/// its place among the content's props, a seed of its own, how far its up axis leans east and
/// south once turned, as a prop lying along a slope does, and the part of a building it is or
/// stands in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InstanceRecord {
    pub position: [f32; 3],
    pub yaw: f32,
    pub scale: f32,
    pub prop: u32,
    pub seed: u32,
    pub lean: [f32; 2],
    pub housed: Housed,
}

impl InstanceRecord {
    pub const BYTES: u64 = std::mem::size_of::<SlabRecord>() as u64;

    /// The record as the slab holds it, of the chunk whose anchor is the arena's `anchor`th.
    pub fn in_slab(&self, anchor: u32) -> SlabRecord {
        let lean = self
            .lean
            .map(|way| (way.clamp(-1.0, 1.0) * i16::MAX as f32).round() as i16 as u16 as u32);
        SlabRecord {
            position: self.position,
            yaw: self.yaw,
            scale: self.scale,
            prop: self.prop,
            seed: self.seed,
            anchor,
            lean: lean[0] | lean[1] << 16,
            housed: self.housed.bits(),
        }
    }
}

/// An [`InstanceRecord`] laid out as the slab and its shaders read it, each lean packed in 16 bits.
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct SlabRecord {
    pub position: [f32; 3],
    pub yaw: f32,
    pub scale: f32,
    pub prop: u32,
    pub seed: u32,
    pub anchor: u32,
    pub lean: u32,
    pub housed: u32,
}

/// Where one scenery's prop instances lie in its arena's slab, chunk by chunk, each chunk by a key
/// of the scenery's own: a chunk's instances in a block of their own, kept where it is for as long
/// as the chunk stands, with how many there are and the place of its anchor among the arena's,
/// and none for a chunk standing with no props. The slab's room is fixed when the arena is made,
/// and the blocks are fitted close to their records' size, so the GPU holds the same however much
/// stands.
pub struct InstanceArena {
    space: Allocator,
    room: u32,
    chunks: HashMap<u64, Option<(Allocation, u32, u32)>>,
    /// The places among the anchors no chunk holds, and how many places there are.
    free_anchors: Vec<u32>,
    anchors: u32,
}

/// A change to a scenery's arena the render world takes in: a chunk's instances written at an
/// offset, with the bytes the slab must hold for them, drawn from then on or held unseen; a
/// chunk held unseen drawn from then on; one instance of a chunk standing otherwise; a chunk let
/// go; a prop dressed or its dress let go; or the whole arena gone. The changes of a frame are taken in together, so what one chunk gives
/// over to others changes hands between two frames.
#[derive(Clone)]
pub enum InstanceChange {
    Placed {
        chunk: u64,
        /// The place of the chunk's anchor among the arena's.
        anchor: u32,
        offset: u64,
        bytes: Arc<[u8]>,
        instances: u32,
        capacity: u64,
        contents: Arc<ChunkContents>,
        shown: bool,
    },
    Shown {
        chunk: u64,
    },
    Moved {
        chunk: u64,
        /// The instance as it stood and as it stands now, told from the chunk's anchor.
        stood: InstanceRecord,
        record: InstanceRecord,
        offset: u64,
        bytes: Arc<[u8]>,
    },
    Removed {
        chunk: u64,
    },
    /// A prop dressed: each part of its model in its world material, and whether it casts a
    /// shadow.
    Dressed {
        prop: u32,
        dressed: Arc<DressedProp>,
    },
    /// A prop no chunk stands any more, its dress let go.
    Undressed {
        prop: u32,
    },
    Dropped,
}

/// How a scenery draws a prop: each part of its model in its material, of whatever kind draws it,
/// whether each part casts a shadow, and whether it clears away where it hides the camera's
/// subject.
#[derive(Clone, Debug)]
pub struct DressedProp {
    pub materials: Vec<UntypedHandle>,
    pub shadows: Vec<bool>,
    pub fades: bool,
    /// How far its shaders draw past its model at most, in the model's metres.
    pub overhang: Meters,
    /// Whether any of its shaders moves it from moment to moment.
    pub moves: bool,
    /// How translucent its materials are at most.
    pub translucency: f32,
    /// The atlas it is drawn from afar as a picture of, none for a cover's copy.
    pub impostor: Option<ImpostorKeys>,
    /// How far its instances vary in colour from one to the next.
    pub variety: ColorVariety,
}

/// How far the instances of a prop vary in colour from its own, each by a draw of its own seed
/// either way: its brightness by up to `brightness` of itself, its hue by up to `hue` round the
/// colour wheel.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct ColorVariety {
    /// How far one copy may be lighter or darker than another, from 0 to 1.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub brightness: f32,
    /// How far one copy's hue may turn from another's.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub hue: Degrees,
}

/// How a chunk's instances are placed: told from `anchor`, drawn from now on if `shown` and held
/// unseen otherwise, and whether they are `strewn` over the ground as a cover.
#[derive(Clone, Copy, Debug)]
pub struct ChunkPlaced {
    pub anchor: Pos<Meters>,
    pub shown: bool,
    pub strewn: bool,
}

/// What a chunk's instances are, as culling reads them: the box their places fill from its
/// anchor, the largest scale among them, and each prop among them.
#[derive(Clone, Debug, PartialEq)]
pub struct ChunkContents {
    pub low: Vec3,
    pub high: Vec3,
    pub largest_scale: f32,
    pub props: Vec<PropInChunk>,
    /// The corner of the ground the chunk's instances are told from.
    pub anchor: Pos<Meters>,
    /// Whether they are strewn over the ground as a cover, which thins out as it lies farther off.
    pub strewn: bool,
}

/// A prop among a chunk's instances: its model, how many instances it has there, the box their
/// places fill from the chunk's anchor, and the largest scale among them.
#[derive(Clone, Debug, PartialEq)]
pub struct PropInChunk {
    pub prop: u32,
    pub model: ModelKey,
    pub instances: u32,
    pub low: Vec3,
    pub high: Vec3,
    pub largest_scale: f32,
}

impl ChunkContents {
    /// What `records`, told from `anchor`, are, each prop's model by `model_of`.
    pub fn of(
        records: &[InstanceRecord],
        model_of: impl Fn(u32) -> ModelKey,
        (anchor, strewn): (Pos<Meters>, bool),
    ) -> ChunkContents {
        let mut props: Vec<PropInChunk> = Vec::new();
        let mut place_of: HashMap<u32, usize> = HashMap::new();
        let mut low = Vec3::INFINITY;
        let mut high = Vec3::NEG_INFINITY;
        let mut largest_scale = 0.0f32;
        for record in records {
            let at = Vec3::from_array(record.position);
            low = low.min(at);
            high = high.max(at);
            largest_scale = largest_scale.max(record.scale);
            let place = *place_of.entry(record.prop).or_insert_with(|| {
                props.push(PropInChunk {
                    prop: record.prop,
                    model: model_of(record.prop),
                    instances: 0,
                    low: at,
                    high: at,
                    largest_scale: 0.0,
                });
                props.len() - 1
            });
            let held = &mut props[place];
            held.instances += 1;
            held.low = held.low.min(at);
            held.high = held.high.max(at);
            held.largest_scale = held.largest_scale.max(record.scale);
        }
        ChunkContents {
            low,
            high,
            largest_scale,
            props,
            anchor,
            strewn,
        }
    }

    /// Where each prop stands in the chunk.
    fn stands(&self) -> impl Iterator<Item = Restood> + '_ {
        self.props.iter().map(|held| Restood {
            prop: held.prop,
            anchor: self.anchor,
            low: held.low,
            high: held.high,
            largest_scale: held.largest_scale,
        })
    }

    /// Whether the boxes hold where `record` stands, told from the anchor.
    fn reach_round(&self, record: &InstanceRecord) -> bool {
        let at = Vec3::from_array(record.position);
        (self.props.iter())
            .filter(|held| held.prop == record.prop)
            .all(|held| at.clamp(held.low, held.high) == at)
    }

    /// Grows the boxes to hold where `record` stands too.
    fn grow_round(&mut self, record: &InstanceRecord) {
        let at = Vec3::from_array(record.position);
        (self.low, self.high) = (self.low.min(at), self.high.max(at));
        for held in (self.props.iter_mut()).filter(|held| held.prop == record.prop) {
            (held.low, held.high) = (held.low.min(at), held.high.max(at));
        }
    }
}

impl InstanceArena {
    /// An empty arena with room for `room` records, on the GPU from its first lot.
    pub fn new(room: u32) -> InstanceArena {
        InstanceArena {
            space: Allocator::with_max_allocs(room, MOST_BLOCKS),
            room,
            chunks: HashMap::new(),
            free_anchors: Vec::new(),
            anchors: 0,
        }
    }

    /// The room the prop instances' pool gives an arena drawn on `device`: as many records, with
    /// the share shown of each, as the pool may hold, and never more than one buffer of the
    /// device binds, since the records are bound whole. Where nothing draws, as one buffer binds
    /// on every device.
    pub fn pooled_room(device: Option<&RenderDevice>) -> u32 {
        let binds = device.map_or_else(
            || WgpuLimits::default().max_storage_buffer_binding_size,
            |device| device.limits().max_storage_buffer_binding_size,
        );
        let pooled = PROP_INSTANCES.most().map_or(binds, |most| most.0)
            / (InstanceRecord::BYTES + SHOWN_BYTES);
        let bound = binds / InstanceRecord::BYTES;
        pooled.min(bound).min(u64::from(u32::MAX)) as u32
    }

    /// The records it has room for.
    pub fn room(&self) -> u32 {
        self.room
    }

    /// Places `records` as `chunk`'s instances, where and how `placed` says, in place of those it held, each prop's model by `model_of`:
    /// the change that writes them, none when there are none to write. Where the arena has no
    /// room for them beside what else it holds, nothing changes.
    pub fn insert(
        &mut self,
        chunk: u64,
        records: &[InstanceRecord],
        model_of: impl Fn(u32) -> ModelKey,
        placed: ChunkPlaced,
    ) -> Result<Option<InstanceChange>, NoRoom> {
        if records.is_empty() {
            let removed = self.remove(chunk);
            self.chunks.insert(chunk, None);
            return Ok(removed);
        }
        let block = self.space.allocate(records.len() as u32).ok_or(NoRoom)?;
        self.remove(chunk);
        let slot = self.free_anchors.pop().unwrap_or_else(|| {
            self.anchors += 1;
            self.anchors - 1
        });
        let laid: Vec<SlabRecord> = records.iter().map(|record| record.in_slab(slot)).collect();
        self.chunks
            .insert(chunk, Some((block, records.len() as u32, slot)));
        Ok(Some(InstanceChange::Placed {
            chunk,
            anchor: slot,
            offset: u64::from(block.offset) * InstanceRecord::BYTES,
            bytes: bytemuck::cast_slice(&laid).into(),
            instances: records.len() as u32,
            capacity: u64::from(self.room) * InstanceRecord::BYTES,
            contents: Arc::new(ChunkContents::of(
                records,
                model_of,
                (placed.anchor, placed.strewn),
            )),
            shown: placed.shown,
        }))
    }

    /// Stands the `instance`th of `chunk`'s instances, which stood as `stood` has it, as `record`
    /// does, shown as far as it was: the change that writes it, none for an instance the chunk
    /// doesn't hold.
    pub fn moved(
        &self,
        chunk: u64,
        instance: u32,
        [stood, record]: [&InstanceRecord; 2],
    ) -> Option<InstanceChange> {
        let (block, count, slot) = self.chunks.get(&chunk)?.as_ref()?;
        (instance < *count).then(|| InstanceChange::Moved {
            chunk,
            stood: *stood,
            record: *record,
            offset: u64::from(block.offset + instance) * InstanceRecord::BYTES,
            bytes: bytemuck::bytes_of(&record.in_slab(*slot)).into(),
        })
    }

    /// Whether it has room for `records` more beside what it holds.
    pub fn has_room_for(&mut self, records: usize) -> bool {
        let Ok(records) = u32::try_from(records) else {
            return false;
        };
        if records == 0 {
            return true;
        }
        self.space
            .allocate(records)
            .map(|block| self.space.free(block))
            .is_some()
    }

    /// Lets go of `chunk`'s instances: the change that lets them go, none when it held none.
    pub fn remove(&mut self, chunk: u64) -> Option<InstanceChange> {
        let (block, _, slot) = self.chunks.remove(&chunk)??;
        self.space.free(block);
        self.free_anchors.push(slot);
        Some(InstanceChange::Removed { chunk })
    }

    /// Where `chunk`'s first instance lies among the arena's, if it holds any.
    pub fn first_of(&self, chunk: u64) -> Option<u32> {
        let (block, ..) = self.chunks.get(&chunk)?.as_ref()?;
        Some(block.offset)
    }

    /// The chunk the instance at `instance` among the arena's belongs to, and its place among the
    /// chunk's instances.
    pub fn chunk_of(&self, instance: u32) -> Option<(u64, u32)> {
        self.chunks.iter().find_map(|(&chunk, held)| {
            let (block, count, _) = held.as_ref()?;
            (block.offset..block.offset + count)
                .contains(&instance)
                .then(|| (chunk, instance - block.offset))
        })
    }
}

/// An arena has no room for a lot beside what it holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NoRoom;

/// What the GPU holds of the sceneries' prop instances: their records and the share shown of each.
pub static PROP_INSTANCES: Pool = Pool::new("prop instances", budget::Held::Gpu);

/// The most chunks an arena holds at once, with the free room between them: far more than the
/// most nodes a view stands, so an arena runs out of room long before it runs out of blocks.
const MOST_BLOCKS: u32 = 16 * 1024;

/// The bytes of the share shown of one instance.
const SHOWN_BYTES: u64 = 4;

/// The changes the sceneries made to their arenas since the render world last took them, each by
/// the scenery it belongs to, in order. Held only where a render world takes them.
#[derive(Resource, Default)]
pub struct InstanceChanges(pub Vec<(Entity, InstanceChange)>);

/// Each scenery's arena as the GPU holds it, by the scenery: its slab, each chunk's instances in
/// it, and how many times its chunks have changed.
#[derive(Resource, Default)]
pub struct InstanceArenas(pub HashMap<Entity, GpuInstances>);

pub struct GpuInstances {
    pub slab: Slab,
    /// How far each instance in the slab shows, by its place there: 1 whole, 0 cleared away
    /// where it hides the camera's subject. An instance placed starts whole.
    pub shown: Slab,
    pub chunks: HashMap<u64, GpuChunk>,
    /// How many instances of each prop the chunks hold, with its model.
    pub props: BTreeMap<u32, HeldProp>,
    pub dressed: HashMap<u32, Arc<DressedProp>>,
    pub changes: u64,
    /// How many times what the arena draws has changed: a prop come or gone, its model or its
    /// dressing. Chunks coming and going among props already held leave it.
    pub drawn_changes: u64,
    /// Where instances came into the views, went out of them or moved this frame.
    pub restood: Vec<Restood>,
    /// The props that draw another model or are dressed otherwise since this frame.
    pub redressed: HashSet<u32>,
    pending: Vec<SlabWrite>,
    capacity: u64,
}

/// Bytes the slab takes at an offset: instances placed, which start shown whole, or ones
/// standing otherwise, which show as far as they did.
struct SlabWrite {
    offset: u64,
    bytes: Arc<[u8]>,
    placed: bool,
}

/// Where instances of a prop stand otherwise than the frame before: the box their places fill from
/// the anchor they are told from, and the largest scale among them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Restood {
    pub prop: u32,
    pub anchor: Pos<Meters>,
    pub low: Vec3,
    pub high: Vec3,
    pub largest_scale: f32,
}

impl Restood {
    fn at(record: &InstanceRecord, anchor: Pos<Meters>) -> Restood {
        let at = Vec3::from_array(record.position);
        Restood {
            prop: record.prop,
            anchor,
            low: at,
            high: at,
            largest_scale: record.scale,
        }
    }
}

/// How many instances of a prop an arena's chunks hold, and the model they draw.
pub struct HeldProp {
    pub model: ModelKey,
    pub instances: u32,
}

impl GpuInstances {
    fn hold(&mut self, contents: &ChunkContents) {
        for &PropInChunk {
            prop,
            model,
            instances,
            ..
        } in &contents.props
        {
            match self.props.entry(prop) {
                std::collections::btree_map::Entry::Vacant(vacant) => {
                    vacant.insert(HeldProp { model, instances });
                    self.drawn_changes += 1;
                    self.redressed.insert(prop);
                }
                std::collections::btree_map::Entry::Occupied(mut occupied) => {
                    let held = occupied.get_mut();
                    held.instances += instances;
                    if held.model != model {
                        held.model = model;
                        self.drawn_changes += 1;
                        self.redressed.insert(prop);
                    }
                }
            }
        }
    }

    fn let_go(&mut self, contents: &ChunkContents) {
        for gone in &contents.props {
            let Some(held) = self.props.get_mut(&gone.prop) else {
                continue;
            };
            held.instances = held.instances.saturating_sub(gone.instances);
            if held.instances == 0 {
                self.props.remove(&gone.prop);
                self.drawn_changes += 1;
            }
        }
    }
}

/// Where a chunk's instances lie in its arena's slab, in bytes, how many there are, the place of
/// their anchor among the arena's, what they are, and whether the views draw them.
pub struct GpuChunk {
    pub offset: u64,
    pub instances: u32,
    pub anchor: u32,
    pub contents: Arc<ChunkContents>,
    pub shown: bool,
}

impl Default for GpuInstances {
    fn default() -> GpuInstances {
        GpuInstances {
            slab: Slab::new(
                "prop instances",
                BufferUsages::STORAGE | BufferUsages::VERTEX,
                &PROP_INSTANCES,
            ),
            shown: Slab::new(
                "prop instances shown",
                BufferUsages::STORAGE,
                &PROP_INSTANCES,
            ),
            chunks: HashMap::new(),
            props: BTreeMap::new(),
            dressed: HashMap::new(),
            changes: 0,
            drawn_changes: 0,
            restood: Vec::new(),
            redressed: HashSet::new(),
            pending: Vec::new(),
            capacity: 0,
        }
    }
}

/// The prop models the world wants on the GPU, each by its asset, as taken from one or as made
/// in code, as far as each has come: waiting for its asset to load or the model it is taken from
/// to be prepared, being prepared, waiting for room in a frame's upload budget, or sent. A model
/// that may be cut, or whose door parts are drawn apart, is kept prepared for the models taken
/// from it later.
#[derive(Resource, Default)]
pub struct PropModels {
    models: HashMap<ModelKey, ModelState>,
    /// The models others are taken from, and of those prepared, the prepared model: a model once
    /// sent is gone from memory, and a cut is made from it whenever a gate comes to stand.
    taken_from: HashSet<AssetId<Gltf>>,
    kept: HashMap<AssetId<Gltf>, Arc<PreparedModel>>,
    /// The nodes of each model that doors drawn by it name their leaf, of those that hold one.
    leaves: HashMap<AssetId<Gltf>, BTreeSet<Arc<str>>>,
    /// The models made in code, each held for as long as anything else holds it too.
    made: HashMap<u128, Arc<()>>,
    /// The models to read from their files anew: each was sent, and so let go from memory,
    /// before anything said it may be cut.
    anew: Vec<Handle<Gltf>>,
    /// What each model taken from another is taken as, so it is taken again when that one is read
    /// from its file again.
    taken: HashMap<ModelKey, Taken>,
    /// The models read again whose old selves are still drawn, and how many have been sent since
    /// the start: what is drawn of one was dressed for its old self.
    replacing: HashSet<ModelKey>,
    replaced: u64,
    /// What the render world takes in this frame: models sent, and models let go.
    outgoing: Vec<(ModelKey, Option<Arc<PreparedModel>>)>,
}

impl PropModels {
    /// Wants `gltf`'s model on the GPU, from when it has loaded for as long as a handle to it is
    /// held, its node `leaf` the leaf of a door when it names one, and kept in memory too if it
    /// is `carvable` or names a leaf, for the cuts gates make in it and the door's parts. One made
    /// before anything said so is read from its file anew, since a model once sent is gone from
    /// memory, meshes and all, and one made tells no leaf nobody had named.
    pub fn want(&mut self, gltf: &Handle<Gltf>, carvable: bool, leaf: Option<&str>) -> ModelKey {
        use std::collections::hash_map::Entry;
        let key = ModelKey::Whole(gltf.id());
        let named = leaf.is_some_and(|leaf| {
            let leaves = self.leaves.entry(gltf.id()).or_default();
            leaves.insert(leaf.into())
        });
        let made = |state: &ModelState| {
            !matches!(state, ModelState::Loading(_) | ModelState::Rereading { .. })
        };
        if named && self.models.get(&key).is_some_and(made) {
            self.renew(gltf, ModelState::Loading);
            self.anew.push(gltf.clone());
        }
        let newly_taken_from = (carvable || leaf.is_some()) && self.taken_from.insert(gltf.id());
        match self.models.entry(key) {
            Entry::Occupied(mut held) => {
                if newly_taken_from && matches!(held.get(), ModelState::Sent { .. }) {
                    self.anew.push(gltf.clone());
                    held.insert(ModelState::Loading(gltf.clone()));
                }
            }
            Entry::Vacant(free) => {
                free.insert(ModelState::Loading(gltf.clone()));
            }
        }
        key
    }

    /// Wants `gltf`'s model cut by `openings` on the GPU, for as long as a handle to `gltf` is
    /// held.
    pub fn want_cut(&mut self, gltf: &Handle<Gltf>, openings: Arc<[Opening]>) -> ModelKey {
        self.want(gltf, true, None);
        let key = ModelKey::Cut(gltf.id(), openings_hash(&openings));
        self.take(key, gltf, Taken::Cut(openings))
    }

    /// Wants the `part` of the door in `gltf`'s model whose leaf is the node named `leaf` on the GPU,
    /// for as long as a handle to `gltf` is held: the model must have been wanted naming that leaf.
    pub fn want_part(&mut self, gltf: &Handle<Gltf>, leaf: &Arc<str>, part: DoorPart) -> ModelKey {
        let key = ModelKey::Part(gltf.id(), LeafHash::of(leaf), part);
        self.take(key, gltf, Taken::Part(leaf.clone(), part))
    }

    fn take(&mut self, key: ModelKey, gltf: &Handle<Gltf>, taken: Taken) -> ModelKey {
        self.models.entry(key).or_insert_with(|| {
            self.taken.insert(key, taken);
            ModelState::Taking(gltf.clone())
        });
        key
    }

    /// Holds back the model of `gltf`, whose file has changed and is being read again, and every
    /// model taken from it, until they are made of what the file holds now: the GPU draws them as
    /// they were until then, and nothing new is dressed for what they no longer are.
    pub fn read_again(&mut self, gltf: &Handle<Gltf>) {
        self.renew(gltf, |asset| ModelState::Rereading { _asset: asset });
    }

    /// Starts the model of `gltf` over as `whole`, and has every model taken from it taken again.
    fn renew(&mut self, gltf: &Handle<Gltf>, whole: fn(Handle<Gltf>) -> ModelState) {
        self.kept.remove(&gltf.id());
        for (&key, state) in &mut self.models {
            if key.base() != Some(gltf.id()) {
                continue;
            }
            if matches!(state, ModelState::Sent { .. }) {
                self.replacing.insert(key);
            }
            *state = if key == ModelKey::Whole(gltf.id()) {
                whole(gltf.clone())
            } else {
                ModelState::Taking(gltf.clone())
            };
        }
    }

    /// How many models have been sent in place of what their files held before.
    pub fn replaced(&self) -> u64 {
        self.replaced
    }

    /// Wants the model `make` makes on the GPU, for as long as what this gives is held: `hash`
    /// tells it from every other model made in code, so one wanted twice is made once.
    pub fn want_made(
        &mut self,
        work: &Work,
        hash: u128,
        make: impl FnOnce() -> PreparedModel + Send + 'static,
    ) -> MadeModel {
        let key = ModelKey::Made(hash);
        let held = self.made.entry(hash).or_default().clone();
        self.models.entry(key).or_insert_with(|| {
            ModelState::Preparing(None, work.spawn(&PREPARING, async move { Some(make()) }))
        });
        MadeModel { key, _held: held }
    }

    /// Whether `model` is still wanted.
    pub fn holds(&self, model: ModelKey) -> bool {
        self.models.contains_key(&model)
    }

    /// The box `model` fills, once it is prepared.
    pub fn bounds(&self, model: ModelKey) -> Option<Aabb> {
        match self.models.get(&model)? {
            ModelState::Prepared { model, .. } => Some(model.bounds),
            ModelState::Sent { bounds, .. } => Some(*bounds),
            _ => None,
        }
    }

    /// The material of each part of `model`, once the model is on the GPU or on its way there
    /// this frame.
    pub fn parts(&self, model: ModelKey) -> Option<&[PartMaterial]> {
        match self.models.get(&model)? {
            ModelState::Sent { parts, .. } => Some(parts),
            _ => None,
        }
    }

    /// Whether anything of `model` is marked as glowing, once the model is on the GPU or on its
    /// way there this frame.
    pub fn glows(&self, model: ModelKey) -> bool {
        matches!(
            self.models.get(&model),
            Some(ModelState::Sent { glows: true, .. })
        )
    }
}

/// A hash telling sets of openings apart, each corner to a tenth of a millimetre.
fn openings_hash(openings: &[Opening]) -> u64 {
    let mut hasher = DefaultHasher::new();
    for opening in openings {
        for at in opening
            .corners
            .iter()
            .chain([&opening.through, &DVec3::splat(opening.deep)])
        {
            (*at * 10_000.0)
                .round()
                .as_i64vec3()
                .to_array()
                .hash(&mut hasher);
        }
    }
    hasher.finish()
}

/// How big a prop model is: how wide across its widest side, how tall it stands, and the radius
/// of the sphere its impostor is framed to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ModelSize {
    pub extent: Meters,
    pub tall: Meters,
    pub radius: Meters,
}

impl ModelSize {
    /// The size of a model filling the box from `low` to `high`.
    pub fn filling(low: Vec3, high: Vec3) -> ModelSize {
        let half = (high - low) / 2.0;
        ModelSize {
            extent: Meters(f64::from(2.0 * half.max_element())),
            tall: Meters(f64::from(2.0 * half.y)),
            radius: Meters(f64::from(half.length())),
        }
    }

    /// The size grown `by` on every side, as a prop's shaders draw past its model.
    pub fn grown(self, by: Meters) -> ModelSize {
        ModelSize {
            extent: Meters(self.extent.0 + 2.0 * by.0),
            tall: Meters(self.tall.0 + 2.0 * by.0),
            radius: Meters(self.radius.0 + by.0),
        }
    }
}

/// The models the GPU holds, as [`ModelSlabs`] places them, the slabs' buffers, and how many
/// times the models held have changed.
#[derive(Resource)]
pub struct ModelArena {
    pub slabs: ModelSlabs<ModelKey>,
    pub vertices: Slab,
    pub indices: Slab,
    pub changes: u64,
    /// The models come, gone or made anew since this frame.
    pub remade: HashSet<ModelKey>,
    incoming: Vec<(ModelKey, Option<Arc<PreparedModel>>)>,
}

impl Default for ModelArena {
    fn default() -> ModelArena {
        ModelArena {
            slabs: ModelSlabs::default(),
            vertices: Slab::new(
                "model vertices",
                BufferUsages::VERTEX | BufferUsages::STORAGE,
                &SLABS,
            ),
            indices: Slab::new(
                "model indices",
                BufferUsages::INDEX | BufferUsages::STORAGE,
                &SLABS,
            ),
            changes: 0,
            remade: HashSet::new(),
            incoming: Vec::new(),
        }
    }
}

// Each state before `Sent` holds the asset's handle, so the asset stays loaded until its model is
// sent.
enum ModelState {
    Loading(Handle<Gltf>),
    /// Loaded before its file changed, and being read from it again.
    Rereading {
        _asset: Handle<Gltf>,
    },
    /// Taken from the model of the asset once that is prepared.
    Taking(Handle<Gltf>),
    Preparing(Option<Handle<Gltf>>, WorkTask<Option<PreparedModel>>),
    Prepared {
        model: Arc<PreparedModel>,
        _asset: Option<Handle<Gltf>>,
    },
    /// On the GPU, with the material of each of its parts, its bounds and whether any of it glows.
    Sent {
        parts: Arc<[PartMaterial]>,
        bounds: Aabb,
        glows: bool,
    },
}

/// What a model is taken from the whole model of its asset as: cut by openings, or a part of a
/// door.
#[derive(Clone)]
enum Taken {
    Cut(Arc<[Opening]>),
    Part(Arc<str>, DoorPart),
}

impl Taken {
    /// The model taken from `whole`, none when it holds nothing.
    fn from(&self, whole: &PreparedModel) -> Option<PreparedModel> {
        match self {
            Taken::Cut(openings) => Some(whole.cut(openings)),
            Taken::Part(leaf, part) => whole.door_part(leaf, *part),
        }
    }
}

/// Lets go of the models whose asset is gone, those taken from them, and those made in code that
/// nothing holds any more, on the GPU as well. A model whose asset has been read again is made
/// anew.
fn forget_models(
    mut events: MessageReader<AssetEvent<Gltf>>,
    mut models: ResMut<PropModels>,
    assets: Res<AssetServer>,
) {
    let events: Vec<AssetEvent<Gltf>> = events.read().copied().collect();
    for event in &events {
        if let AssetEvent::Modified { id } = *event
            && let Some(gltf) = assets.get_id_handle(id)
        {
            models.renew(&gltf, ModelState::Loading);
        }
    }
    let PropModels {
        models,
        taken_from,
        kept,
        leaves,
        made,
        taken,
        replacing,
        outgoing,
        ..
    } = &mut *models;
    outgoing.clear();
    let mut forget = |models: &mut HashMap<ModelKey, ModelState>,
                      gone: &dyn Fn(ModelKey) -> bool| {
        models.retain(|key, state| {
            if !gone(*key) {
                return true;
            }
            if replacing.remove(key) || matches!(state, ModelState::Sent { .. }) {
                outgoing.push((*key, None));
            }
            taken.remove(key);
            false
        });
    };
    for event in &events {
        if let AssetEvent::Removed { id } | AssetEvent::Unused { id } = *event {
            taken_from.remove(&id);
            kept.remove(&id);
            leaves.remove(&id);
            forget(models, &|key| key.base() == Some(id));
        }
    }
    let unheld: HashSet<u128> = made
        .extract_if(|_, held| Arc::strong_count(held) == 1)
        .map(|(hash, _)| hash)
        .collect();
    if !unheld.is_empty() {
        forget(
            models,
            &|key| matches!(key, ModelKey::Made(hash) if unheld.contains(&hash)),
        );
    }
}

/// Starts preparing every wanted model whose asset has loaded, or whose model it is cut from is
/// prepared, and takes in those prepared.
fn prepare_models(
    work: Res<Work>,
    mut models: ResMut<PropModels>,
    assets: Res<AssetServer>,
    gltfs: Res<Assets<Gltf>>,
    nodes: Res<Assets<GltfNode>>,
    gltf_meshes: Res<Assets<GltfMesh>>,
    mut meshes: ResMut<Assets<Mesh>>,
) {
    let PropModels {
        models,
        taken_from,
        kept,
        leaves,
        anew,
        taken,
        replacing,
        replaced,
        outgoing,
        ..
    } = &mut *models;
    for gltf in anew.drain(..) {
        if let Some(path) = gltf.path() {
            assets.reload(path.clone());
        }
    }
    let takeable: Vec<(ModelKey, Arc<PreparedModel>)> = models
        .iter()
        .filter_map(|(key, state)| {
            let ModelState::Taking(gltf) = state else {
                return None;
            };
            let base = kept.get(&gltf.id()).cloned().or_else(|| {
                match models.get(&ModelKey::Whole(gltf.id())) {
                    Some(ModelState::Prepared { model, .. }) => Some(model.clone()),
                    _ => None,
                }
            })?;
            Some((*key, base))
        })
        .collect();
    for (key, base) in takeable {
        if let Some(ModelState::Taking(gltf)) = models.get(&key)
            && let Some(taken) = taken.get(&key)
        {
            let (gltf, taken) = (gltf.clone(), taken.clone());
            kept.insert(gltf.id(), base.clone());
            let task = work.spawn(&PREPARING, async move { taken.from(&base) });
            models.insert(key, ModelState::Preparing(Some(gltf), task));
        }
    }
    let no_leaves = BTreeSet::new();
    for (key, state) in models.iter_mut() {
        match state {
            ModelState::Loading(gltf) if assets.is_loaded_with_dependencies(gltf.id()) => {
                let leaves = leaves.get(&gltf.id()).unwrap_or(&no_leaves);
                let Some(pieces) = gltfs.get(gltf.id()).and_then(|loaded| {
                    model::pieces_of(loaded, &nodes, &gltf_meshes, &mut meshes, leaves)
                }) else {
                    continue;
                };
                let task = work.spawn(&PREPARING, async move { PreparedModel::of(&pieces) });
                *state = ModelState::Preparing(Some(gltf.clone()), task);
            }
            ModelState::Preparing(gltf, task) => {
                if let Some(prepared) = check_ready(task) {
                    *state = match prepared {
                        Some(prepared) => {
                            let prepared = Arc::new(prepared);
                            if let Some(gltf) = gltf
                                && *key == ModelKey::Whole(gltf.id())
                                && taken_from.contains(&gltf.id())
                            {
                                kept.insert(gltf.id(), prepared.clone());
                            }
                            ModelState::Prepared {
                                model: prepared,
                                _asset: gltf.clone(),
                            }
                        }
                        None => {
                            if replacing.remove(key) {
                                *replaced += 1;
                                outgoing.push((*key, None));
                            }
                            ModelState::Sent {
                                parts: Arc::new([]),
                                bounds: Aabb::default(),
                                glows: false,
                            }
                        }
                    };
                }
            }
            _ => {}
        }
    }
}

/// Sends the prepared models to the GPU, as many as what is left of the frame's budget holds.
pub(super) fn send_models(mut models: ResMut<PropModels>, mut budget: UploadBudget) {
    let PropModels {
        models,
        outgoing,
        replacing,
        replaced,
        ..
    } = &mut *models;
    for (&id, state) in models.iter_mut() {
        let ModelState::Prepared {
            model: prepared, ..
        } = state
        else {
            continue;
        };
        if !budget.spend(prepared.bytes() as usize) {
            break;
        }
        outgoing.push((id, Some(prepared.clone())));
        if replacing.remove(&id) {
            *replaced += 1;
        }
        *state = ModelState::Sent {
            parts: prepared
                .parts
                .iter()
                .map(|part| part.material.clone())
                .collect(),
            bounds: prepared.bounds,
            glows: prepared.glows(),
        };
    }
}

fn extract_models(models: Extract<Res<PropModels>>, mut arena: ResMut<ModelArena>) {
    arena.incoming.extend(models.outgoing.iter().cloned());
}

/// Writes the models sent this frame into the slabs, and lets go of those let go.
pub(super) fn write_models(
    mut arena: ResMut<ModelArena>,
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
) {
    if !arena.remade.is_empty() {
        arena.remade.clear();
    }
    if arena.incoming.is_empty() {
        return;
    }
    arena.changes += 1;
    let ModelArena {
        slabs,
        vertices,
        indices,
        incoming,
        remade,
        ..
    } = &mut *arena;
    let incoming = std::mem::take(incoming);
    remade.extend(incoming.iter().map(|(id, _)| *id));
    let mut writes = Vec::new();
    for (id, model) in &incoming {
        match model {
            Some(model) => writes.push(slabs.insert(*id, model)),
            None => {
                slabs.remove(id);
            }
        }
    }
    if writes.is_empty() {
        return;
    }
    let (vertex_bytes, index_bytes) = slabs.capacity();
    vertices.fit(&device, &queue, vertex_bytes);
    let first = indices.buffer().is_none();
    indices.fit(&device, &queue, index_bytes);
    if first {
        let shapes: Vec<u8> = SHAPES
            .iter()
            .flat_map(|index| index.to_le_bytes())
            .collect();
        indices.write(&queue, 0, &shapes);
    }
    for written in writes {
        for (offset, bytes) in written.vertices {
            vertices.write(&queue, offset, bytes);
        }
        for (offset, bytes) in written.indices {
            indices.write(&queue, offset, bytes);
        }
    }
}

/// Takes the changes the sceneries made since the last frame was extracted, whenever they were
/// made.
fn extract_instances(mut main: ResMut<MainWorld>, mut arenas: ResMut<InstanceArenas>) {
    let changes = std::mem::take(
        &mut main
            .resource_mut::<InstanceChanges>()
            .bypass_change_detection()
            .0,
    );
    for arena in arenas.0.values_mut() {
        arena.restood.clear();
        arena.redressed.clear();
    }
    for (scenery, change) in changes {
        match change {
            InstanceChange::Placed {
                chunk,
                anchor,
                offset,
                bytes,
                instances,
                capacity,
                contents,
                shown,
            } => {
                let arena = arenas.0.entry(scenery).or_default();
                arena.hold(&contents);
                if shown {
                    arena.restood.extend(contents.stands());
                }
                let replaced = arena.chunks.insert(
                    chunk,
                    GpuChunk {
                        offset,
                        instances,
                        anchor,
                        contents,
                        shown,
                    },
                );
                if let Some(replaced) = replaced {
                    if replaced.shown {
                        arena.restood.extend(replaced.contents.stands());
                    }
                    arena.let_go(&replaced.contents);
                }
                arena.changes += 1;
                arena.pending.push(SlabWrite {
                    offset,
                    bytes,
                    placed: true,
                });
                arena.capacity = arena.capacity.max(capacity);
            }
            InstanceChange::Moved {
                chunk,
                stood,
                record,
                offset,
                bytes,
            } => {
                if let Some(arena) = arenas.0.get_mut(&scenery) {
                    if let Some(held) = arena.chunks.get_mut(&chunk) {
                        let anchor = held.contents.anchor;
                        if held.shown {
                            arena
                                .restood
                                .extend([stood, record].map(|at| Restood::at(&at, anchor)));
                        }
                        if !held.contents.reach_round(&record) {
                            Arc::make_mut(&mut held.contents).grow_round(&record);
                            arena.changes += 1;
                        }
                    }
                    arena.pending.push(SlabWrite {
                        offset,
                        bytes,
                        placed: false,
                    });
                }
            }
            InstanceChange::Shown { chunk } => {
                if let Some(arena) = arenas.0.get_mut(&scenery)
                    && let Some(held) = arena.chunks.get_mut(&chunk)
                {
                    held.shown = true;
                    arena.restood.extend(held.contents.stands());
                    arena.changes += 1;
                }
            }
            InstanceChange::Removed { chunk } => {
                if let Some(arena) = arenas.0.get_mut(&scenery)
                    && let Some(removed) = arena.chunks.remove(&chunk)
                {
                    if removed.shown {
                        arena.restood.extend(removed.contents.stands());
                    }
                    arena.let_go(&removed.contents);
                    arena.changes += 1;
                }
            }
            InstanceChange::Dressed { prop, dressed } => {
                let arena = arenas.0.entry(scenery).or_default();
                arena.dressed.insert(prop, dressed);
                arena.redressed.insert(prop);
                arena.changes += 1;
                arena.drawn_changes += 1;
            }
            InstanceChange::Undressed { prop } => {
                if let Some(arena) = arenas.0.get_mut(&scenery) {
                    arena.dressed.remove(&prop);
                    arena.redressed.insert(prop);
                    arena.changes += 1;
                    arena.drawn_changes += 1;
                }
            }
            InstanceChange::Dropped => {
                arenas.0.remove(&scenery);
            }
        }
    }
}

/// Writes the instances placed this frame into each arena's slab, grown first to hold them.
pub(super) fn write_instances(
    mut arenas: ResMut<InstanceArenas>,
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
) {
    for arena in arenas.0.values_mut() {
        if arena.pending.is_empty() {
            continue;
        }
        arena.slab.fit(&device, &queue, arena.capacity);
        arena
            .shown
            .fit(&device, &queue, shown_bytes(arena.capacity));
        for written in arena.pending.drain(..) {
            arena.slab.write(&queue, written.offset, &written.bytes);
            if !written.placed {
                continue;
            }
            let whole = 1.0f32.to_le_bytes();
            let shown: Vec<u8> = whole.repeat(written.bytes.len() / InstanceRecord::BYTES as usize);
            arena
                .shown
                .write(&queue, shown_bytes(written.offset), &shown);
        }
    }
}

/// Where the share shown of the instance `bytes` into the slab lies among the shares.
fn shown_bytes(bytes: u64) -> u64 {
    bytes / InstanceRecord::BYTES * SHOWN_BYTES
}
