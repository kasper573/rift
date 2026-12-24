//! A prop model as the far field draws it: an atlas of its pictures from every way round the
//! upper hemisphere, baked on the GPU by the shaders that draw the model once it is in the slabs,
//! and kept in the derived store so the next start reads it instead. A cell of the atlas looks at the middle of the model's
//! bounding sphere from one direction, orthographically, framed to the sphere, and holds what it
//! sees: the base colour with its coverage, the normal and the depth. A model with anything marked
//! as glowing has a second atlas, whose coverage is of what glows alone. The directions lie on a
//! hemi-octahedron, so a direction finds its cell by a fold and a cell its direction by the
//! unfold, and neighbouring cells look neighbouring ways.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::{Arc, Mutex};

use bevy::asset::UntypedHandle;
use bevy::camera::primitives::Aabb;
use bevy::gltf::Gltf;
use bevy::math::{Mat4, UVec2, Vec2, Vec3, Vec4, proj};
use bevy::prelude::*;
use bevy::render::render_resource::{
    Buffer, BufferDescriptor, BufferUsages, CommandEncoder, CommandEncoderDescriptor, Extent3d,
    FilterMode, LoadOp, MapMode, Operations, Origin3d, RenderPassColorAttachment,
    RenderPassDepthStencilAttachment, RenderPassDescriptor, Sampler, SamplerDescriptor, ShaderType,
    StoreOp, TexelCopyBufferInfo, TexelCopyBufferLayout, TexelCopyTextureInfo, Texture,
    TextureAspect, TextureDescriptor, TextureDimension, TextureFormat, TextureUsages, TextureView,
    TextureViewDescriptor, TextureViewDimension,
};
use bevy::render::renderer::{RenderDevice, RenderQueue};
use bevy::render::{Extract, ExtractSchedule, Render, RenderApp, RenderStartup, RenderSystems};
use bevy::tasks::Task;
use bevy::tasks::futures::check_ready;
use serde::{Deserialize, Serialize};

use super::arena::{
    self, InstanceArenas, LevelRange, ModelArena, ModelKey, PartRanges, PlacedModel, PropModels,
};
use super::residency::Residency;
use super::upload::{UploadBudget, UploadPlugin};
use crate::core::budget::{Held, Pool, Taken};
use crate::core::derived::{self, DerivedKey};
use crate::core::jobs::Handoff;
use crate::core::render::world::RenderProgress;
use crate::core::render::world::lod::STRAY_PIXELS;
use crate::core::units::Meters;
use crate::core::vfx::shader::PARAMS_BYTES;
use crate::core::work::{Work, WorkKind, WorkStep};

/// Impostors kept from an earlier run read back: props draw as their models meanwhile.
pub static READING: WorkKind = WorkKind::new("Reading impostors", WorkStep::Refining);
/// Impostors baked, spread and kept for the next run.
pub static KEEPING: WorkKind = WorkKind::new("Keeping impostors", WorkStep::Refining);

pub struct ImpostorPlugin;

impl Plugin for ImpostorPlugin {
    fn build(&self, app: &mut App) {
        let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        let baked = Baked::default();
        let missed = Missed::default();
        render_app
            .insert_resource(baked.clone())
            .insert_resource(missed.clone())
            .init_resource::<ImpostorOrders>()
            .add_systems(RenderStartup, start)
            .add_systems(ExtractSchedule, extract_impostors)
            .add_systems(
                Render,
                (
                    prepare_impostors
                        .in_set(ImpostorsPrepared)
                        .after(arena::write_models)
                        .before(RenderSystems::Queue),
                    read_bakes.in_set(RenderSystems::Cleanup),
                ),
            );
        UploadPlugin::ensure(app);
        app.insert_resource(ImpostorStore::new(baked, missed))
            .add_systems(Last, keep_impostors.after(arena::send_models));
    }
}

/// The frame's impostors given their layers and bakes, after which the atlas's layers stand for
/// the frame.
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct ImpostorsPrepared;

/// How many atlases are read from their files ahead of the upload budget at most: enough to
/// fill a covered frame's budget, while what waits to be sent stays a few frames' worth.
const READS_AHEAD: usize = 12;

/// How many models' bakes are set going in one frame, and how many drawn in one, each about a
/// millisecond of the GPU's time once its parts' pipelines are built.
pub const BAKES_PER_FRAME: usize = 4;

/// The impostors of every model the world draws, as far as each has come: its file being read,
/// waiting to be baked, being baked, its blocks waiting for room in the frame's upload budget, or
/// sent to the GPU as they are kept. Held only beside a render world, which takes what it sends.
#[derive(Resource)]
pub struct ImpostorStore {
    atlases: HashMap<AtlasKey, WantedAtlas>,
    seen: HashMap<AtlasKey, SeenFromAbove>,
    outgoing: Vec<ImpostorOrder>,
    baked: Baked,
    missed: Missed,
    /// The baked atlases come back whose texels are being spread past their models' edges and
    /// written to their files, off the main thread: a spread walks every texel of an atlas a few
    /// times over.
    spreading: Vec<(AtlasKey, Task<SpreadAtlas>)>,
}

/// A baked atlas with its texels spread and put in blocks, and what it shows from above.
struct SpreadAtlas {
    blocks: ImpostorBlocks,
    seen: SeenFromAbove,
}

/// What an atlas shows from straight above, worked out from its texels while they are in hand:
/// once they are on the GPU nothing here holds them, and the derived store may not either.
#[derive(Clone)]
struct SeenFromAbove {
    look: LookFromAbove,
    plan: Arc<PlanFromAbove>,
}

impl SeenFromAbove {
    fn of(texels: &ImpostorTexels, frame: ImpostorFrame) -> SeenFromAbove {
        SeenFromAbove {
            look: LookFromAbove::of(texels),
            plan: Arc::new(PlanFromAbove::of(texels, frame)),
        }
    }
}

/// What a model looks like from straight above, as its atlas's cells nearest that way show it:
/// the mean colour of what they see, how much of a cell it fills, and how much of a light from
/// straight above it turns back beside a flat face of that colour, by how far its normals face
/// up. A cell frames the model's bounding sphere, so the cover times the sphere's diameter
/// squared is the ground the model hides from above.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LookFromAbove {
    pub color: LinearRgba,
    pub cover: f32,
    pub lit: f32,
}

/// The plan of a model seen from straight above, as its atlas's cells nearest that way show it,
/// in the model's own metres: how much of each texel of the square its cells frame the model in
/// the model covers, and the mean colour of what covers it.
#[derive(Clone, Debug, PartialEq)]
pub struct PlanFromAbove {
    /// The middle of the square, across the model's x and z.
    pub middle: Vec2,
    /// Half the square's side.
    pub reach: Meters,
    /// How much of each of the square's `PLAN_PIXELS` × `PLAN_PIXELS` texels the model covers, 0
    /// to 1, row by row from its least z, each from its least x.
    pub cover: Vec<f32>,
    pub color: LinearRgba,
}

/// How far a plan from above that was asked for has come.
pub enum PlanAsked {
    Coming,
    Come(Arc<PlanFromAbove>),
    /// Nothing wants its atlas, or the atlas's bake lost its texels, so it has no plan.
    Missing,
}

/// How many texels a plan from above is across.
pub const PLAN_PIXELS: u32 = CELL_PIXELS;

/// How an atlas frames its model: the box the model fills, and how far past it the model's
/// shaders draw.
#[derive(Clone, Copy, Debug)]
pub struct ImpostorFrame {
    pub bounds: Aabb,
    pub overhang: Meters,
}

/// What the render world is told of an atlas: its blocks as they are kept, to write to a
/// layer, to bake it from its model, or to let it go.
#[derive(Clone)]
pub enum ImpostorOrder {
    Read {
        key: AtlasKey,
        blocks: Arc<ImpostorBlocks>,
    },
    Bake {
        key: AtlasKey,
        model: ModelKey,
        materials: Arc<[UntypedHandle]>,
        overhang: Meters,
        covers: Covers,
    },
    Forget {
        key: AtlasKey,
    },
}

/// What of its model an atlas's coverage is of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Covers {
    All,
    /// What its vertices mark as glowing, where nothing else of it is before that.
    Glowing,
}

/// An atlas something wants on the GPU: the model it is baked from, by which materials, framed
/// how and covering what of it, kept for as long as the model's asset so it can be sent again, and how far it
/// has come.
struct WantedAtlas {
    model: ModelKey,
    materials: Arc<[UntypedHandle]>,
    frame: ImpostorFrame,
    covers: Covers,
    stage: AtlasStage,
}

/// Where an atlas is on its way to the GPU.
enum AtlasStage {
    /// Kept by the derived store, its file to be read once fewer than [`READS_AHEAD`] atlases
    /// are read and not yet sent.
    ToRead,
    Reading(Task<Option<(ImpostorBlocks, SeenFromAbove)>>),
    Read(Arc<ImpostorBlocks>),
    ToBake,
    /// Ordered baked, until its texels have come back, been spread and put in blocks.
    Baking,
    /// Sent, or given up when its bake lost its texels. The GPU may let its layer go for
    /// another's: it says so when the atlas is drawn again, and the atlas starts over.
    Sent,
}

impl AtlasStage {
    /// Where an atlas starts: read where a derived store may keep it, else baked.
    fn first() -> AtlasStage {
        if derived::store().is_some() {
            AtlasStage::ToRead
        } else {
            AtlasStage::ToBake
        }
    }

    fn before_its_bake(&self) -> bool {
        matches!(
            self,
            AtlasStage::ToRead | AtlasStage::Reading(_) | AtlasStage::ToBake
        )
    }
}

/// The atlases the render world has baked and read back, for the main world to take.
#[derive(Resource, Clone, Default)]
struct Baked(Arc<Mutex<Vec<BakedAtlas>>>);

/// The atlases the render world found drawn while they held no layer, for the main world to send
/// again.
#[derive(Resource, Clone, Default)]
struct Missed(Arc<Mutex<Vec<AtlasKey>>>);

/// An atlas come back from its bake, framed as it was baked: its texels as the GPU drew them,
/// none if it lost them on the way.
struct BakedAtlas {
    key: AtlasKey,
    frame: ImpostorFrame,
    texels: Option<ImpostorTexels>,
}

impl ImpostorStore {
    fn new(baked: Baked, missed: Missed) -> ImpostorStore {
        ImpostorStore {
            atlases: HashMap::new(),
            seen: HashMap::new(),
            outgoing: Vec::new(),
            baked,
            missed,
            spreading: Vec::new(),
        }
    }

    /// What the atlas kept under `key` shows from above, once it has been read or baked.
    pub fn look_from_above(&self, key: AtlasKey) -> Option<LookFromAbove> {
        self.seen.get(&key).map(|seen| seen.look)
    }

    /// The plan the atlas kept under `key` shows from above, once it has been read or baked.
    pub fn plan_from_above(&self, key: AtlasKey) -> PlanAsked {
        match (self.seen.get(&key), self.atlases.get(&key)) {
            (Some(seen), _) => PlanAsked::Come(seen.plan.clone()),
            (None, Some(wanted)) if !matches!(wanted.stage, AtlasStage::Sent) => PlanAsked::Coming,
            (None, _) => PlanAsked::Missing,
        }
    }

    /// Wants the atlases kept under `keys` on the GPU: read as the derived store keeps it, else baked
    /// from `model` by `materials`, the world materials its parts are drawn in, framed as `frame`
    /// says; until the model's asset goes. Two props of one model dressed alike share the atlas,
    /// dressed apart each have their own.
    pub fn want(
        &mut self,
        model: ModelKey,
        keys: ImpostorKeys,
        materials: Arc<[UntypedHandle]>,
        frame: ImpostorFrame,
    ) {
        let ImpostorKeys { whole, glow } = keys;
        for (key, covers) in [(Some(whole), Covers::All), (glow, Covers::Glowing)] {
            let Some(key) = key else {
                continue;
            };
            self.atlases.entry(key).or_insert_with(|| WantedAtlas {
                model,
                materials: materials.clone(),
                frame,
                covers,
                stage: AtlasStage::first(),
            });
        }
    }

    /// How many atlases are still on their way to the GPU.
    pub fn pending(&self) -> usize {
        self.atlases
            .values()
            .filter(|wanted| !matches!(wanted.stage, AtlasStage::Sent))
            .count()
    }
}

/// Moves every model's impostor along: files read taken in, atlases sent to the GPU within the
/// upload budget, bakes ordered, baked atlases spread, sent back to the GPU as they are kept and
/// written to their files, atlases the GPU let go of and draws again started over, and models
/// whose asset went let go.
fn keep_impostors(
    work: Res<Work>,
    mut store: ResMut<ImpostorStore>,
    mut events: MessageReader<AssetEvent<Gltf>>,
    models: Res<PropModels>,
    mut budget: UploadBudget,
    handoff: Option<Res<Handoff>>,
) {
    let handoff = handoff.as_deref().copied().unwrap_or_default();
    store.outgoing.clear();
    let forget = |store: &mut ImpostorStore, gone: &dyn Fn(&WantedAtlas) -> bool| {
        let gone: Vec<AtlasKey> = store
            .atlases
            .iter()
            .filter(|(_, wanted)| gone(wanted))
            .map(|(key, _)| *key)
            .collect();
        for key in gone {
            store.atlases.remove(&key);
            store.seen.remove(&key);
            store.outgoing.push(ImpostorOrder::Forget { key });
        }
    };
    for event in events.read() {
        if let AssetEvent::Removed { id } | AssetEvent::Unused { id } = *event {
            forget(&mut store, &|wanted| wanted.model.base() == Some(id));
        }
        // One not yet baked would be baked of what the model's file holds now, and kept as made of
        // what it held before.
        if let AssetEvent::Modified { id } = *event {
            forget(&mut store, &|wanted| {
                wanted.model.base() == Some(id) && wanted.stage.before_its_bake()
            });
        }
    }
    forget(&mut store, &|wanted| {
        matches!(wanted.model, ModelKey::Made(_)) && !models.holds(wanted.model)
    });
    let ImpostorStore {
        atlases,
        seen,
        outgoing,
        baked,
        missed,
        spreading,
    } = &mut *store;
    for key in std::mem::take(&mut *missed.0.lock().expect("the missed atlases lock")) {
        if let Some(wanted) = atlases.get_mut(&key)
            && matches!(wanted.stage, AtlasStage::Sent)
        {
            wanted.stage = AtlasStage::first();
        }
    }
    let mut ahead = atlases
        .values()
        .filter(|wanted| matches!(wanted.stage, AtlasStage::Reading(_) | AtlasStage::Read(_)))
        .count();
    for (&key, wanted) in atlases.iter_mut() {
        match &mut wanted.stage {
            AtlasStage::ToRead => {
                if ahead < READS_AHEAD {
                    ahead += 1;
                    wanted.stage = AtlasStage::Reading(
                        work.spawn_io(&READING, async move { KeptAtlas::read(&kept(key)?) }),
                    );
                }
            }
            AtlasStage::Reading(task) => {
                if let Some(read) = check_ready(task) {
                    wanted.stage = match read {
                        Some((blocks, from_above)) => {
                            seen.insert(key, from_above);
                            AtlasStage::Read(Arc::new(blocks))
                        }
                        None => AtlasStage::ToBake,
                    };
                }
            }
            AtlasStage::Read(blocks) => {
                if budget.spend(blocks.bytes()) {
                    outgoing.push(ImpostorOrder::Read {
                        key,
                        blocks: blocks.clone(),
                    });
                    wanted.stage = AtlasStage::Sent;
                }
            }
            AtlasStage::ToBake => {
                outgoing.push(ImpostorOrder::Bake {
                    key,
                    model: wanted.model,
                    materials: wanted.materials.clone(),
                    overhang: wanted.frame.overhang,
                    covers: wanted.covers,
                });
                wanted.stage = AtlasStage::Baking;
            }
            AtlasStage::Baking | AtlasStage::Sent => {}
        }
    }
    for BakedAtlas { key, frame, texels } in
        std::mem::take(&mut *baked.0.lock().expect("the baked atlases lock"))
    {
        match texels {
            Some(mut texels) => {
                spreading.push((
                    key,
                    work.refine(&KEEPING, async move {
                        texels.spread();
                        let seen = SeenFromAbove::of(&texels, frame);
                        let blocks = ImpostorBlocks::of(&texels);
                        if let Some(store) = derived::store() {
                            store.write(&derived_key(key), &KeptAtlas::file(&blocks, &seen));
                        }
                        SpreadAtlas { blocks, seen }
                    }),
                ));
            }
            // Nothing of it is kept, so it is baked anew at the next start.
            None => {
                if let Some(wanted) = atlases.get_mut(&key)
                    && matches!(wanted.stage, AtlasStage::Baking)
                {
                    wanted.stage = AtlasStage::Sent;
                }
            }
        }
    }
    for (key, task) in std::mem::take(spreading) {
        let SpreadAtlas {
            blocks,
            seen: from_above,
        } = match handoff.take(task) {
            Ok(spread) => spread,
            Err(task) => {
                spreading.push((key, task));
                continue;
            }
        };
        if let Some(wanted) = atlases.get_mut(&key)
            && matches!(wanted.stage, AtlasStage::Baking)
        {
            seen.insert(key, from_above);
            wanted.stage = AtlasStage::Read(Arc::new(blocks));
        }
    }
}

/// The atlas kept under `key`, as the derived store holds it.
fn kept(key: AtlasKey) -> Option<Vec<u8>> {
    derived::store()?.read(&derived_key(key))
}

/// What names the atlas of `key` in the derived store.
fn derived_key(key: AtlasKey) -> DerivedKey {
    DerivedKey::of("impostor atlas", [key.0.as_slice()])
}

/// What the render world has been told and not yet done: orders waiting for their model to be in
/// the slabs or for a layer, bakes waiting for their parts' pipelines, and bakes whose texels are
/// on their way back.
#[derive(Resource, Default)]
pub(super) struct ImpostorOrders {
    incoming: Vec<ImpostorOrder>,
    pending: Vec<ImpostorOrder>,
    /// The atlases told missed whose blocks haven't come since: each is told once.
    asked: HashSet<AtlasKey>,
    /// Whether the atlas was last found too small for what is drawn, so that is said once.
    crowded: bool,
    pub(super) bakes: Vec<BakeJob>,
    pub(super) readbacks: Vec<Readback>,
}

/// An atlas to bake, from its model where it lies in the slabs, by the world materials the
/// model's parts are drawn in.
pub(super) struct BakeJob {
    pub key: AtlasKey,
    pub materials: Arc<[UntypedHandle]>,
    pub placed: PlacedModel,
    pub overhang: Meters,
    pub covers: Covers,
}

impl BakeJob {
    pub fn frame(&self) -> ImpostorFrame {
        ImpostorFrame {
            bounds: self.placed.bounds,
            overhang: self.overhang,
        }
    }
}

fn start(mut commands: Commands, device: Res<RenderDevice>) {
    commands.insert_resource(ImpostorAtlas::new(&device));
}

fn extract_impostors(store: Extract<Res<ImpostorStore>>, mut orders: ResMut<ImpostorOrders>) {
    orders.incoming.extend(store.outgoing.iter().cloned());
}

/// Gives every atlas read its layer, sets going the bakes of a few of those ordered whose model
/// is in the slabs, and lets go of the layers of atlases let go. The atlases the arenas' dressed
/// props draw from keep their layers, and one nothing draws keeps its own until another needs
/// it. When more are drawn than there are layers the atlas grows, as far as its pool may hold;
/// past that the newcomers wait for a layer, their props drawn as their models however far off.
/// An atlas drawn that holds no layer and has no blocks waiting is told missed, for the main
/// world to send again. While anything is on its way to a layer it can have the frame is not
/// whole, so a veil holds until every impostor stands.
fn prepare_impostors(
    (device, queue): (Res<RenderDevice>, Res<RenderQueue>),
    models: Res<ModelArena>,
    arenas: Res<InstanceArenas>,
    atlas: Option<ResMut<ImpostorAtlas>>,
    mut orders: ResMut<ImpostorOrders>,
    missed: Res<Missed>,
    progress: Res<RenderProgress>,
) {
    let Some(mut atlas) = atlas else {
        return;
    };
    let orders = &mut *orders;
    atlas.fit(&device, &queue);
    atlas.layers.next_frame();
    let drawn = arenas
        .0
        .values()
        .flat_map(|arena| arena.dressed.values())
        .filter_map(|dressed| dressed.impostor)
        .flat_map(|keys| std::iter::once(keys.whole).chain(keys.glow));
    let mut without_layer = HashSet::new();
    for key in drawn {
        if atlas.layers.want(key).is_none() {
            without_layer.insert(key);
        }
    }
    let waiting: Vec<ImpostorOrder> = std::mem::take(&mut orders.pending)
        .into_iter()
        .chain(std::mem::take(&mut orders.incoming))
        .collect();
    let mut later = Vec::new();
    let mut crowded_out = Vec::new();
    let mut started = 0;
    for order in waiting {
        match order {
            ImpostorOrder::Forget { key } => {
                debug!("atlas {key} let go");
                atlas.layers.release(key);
                atlas.round += 1;
                orders.bakes.retain(|job| job.key != key);
                orders.asked.remove(&key);
            }
            ImpostorOrder::Read { key, ref blocks } => match atlas.layers.admit(key, ()) {
                Some(admitted) => {
                    debug!(
                        "atlas {key} read into layer {}, {} evicted",
                        admitted.slot,
                        evicted(admitted.evicted)
                    );
                    atlas.write(&queue, admitted.slot, blocks);
                    atlas.round += 1;
                    orders.asked.remove(&key);
                    without_layer.remove(&key);
                }
                None if without_layer.remove(&key) => crowded_out.push(order),
                // Nothing draws it, so it is told missed when something does.
                None => {
                    orders.asked.remove(&key);
                }
            },
            ImpostorOrder::Bake {
                key,
                model,
                ref materials,
                overhang,
                covers,
            } => match models.slabs.get(&model) {
                Some(placed) if started < BAKES_PER_FRAME => {
                    debug!("atlas {key} baked from {model:?}");
                    started += 1;
                    orders.bakes.push(BakeJob {
                        key,
                        materials: materials.clone(),
                        placed: placed.clone(),
                        overhang,
                        covers,
                    });
                }
                _ => later.push(order),
            },
        }
    }
    let missing: Vec<AtlasKey> = without_layer
        .into_iter()
        .filter(|key| orders.asked.insert(*key))
        .collect();
    if !missing.is_empty() {
        missed
            .0
            .lock()
            .expect("the missed atlases lock")
            .extend(missing);
    }
    let grown = !crowded_out.is_empty() && atlas.grow(&device, &queue);
    if !crowded_out.is_empty() && !grown && !orders.crowded {
        warn!(
            "{} kinds of prop stand without an impostor: the atlas holds {} and may hold no more",
            crowded_out.len(),
            atlas.layers.slots()
        );
    }
    orders.crowded = !crowded_out.is_empty() && !grown;
    // A kind waiting for its bake draws as its model meanwhile, so only an atlas laid out anew
    // leaves a draw out.
    if grown {
        progress.left_out();
    }
    later.append(&mut crowded_out);
    orders.pending = later;
}

fn evicted(key: Option<AtlasKey>) -> String {
    key.map_or_else(|| "none".to_owned(), |key| key.to_string())
}

/// Hands every baked atlas that has come back to the main world, which spreads its texels, sends
/// them back as they are kept and writes its file.
fn read_bakes(mut orders: ResMut<ImpostorOrders>, baked: Res<Baked>) {
    orders.readbacks.retain_mut(|readback| {
        let Some(read) = readback.poll() else {
            return true;
        };
        baked
            .0
            .lock()
            .expect("the baked atlases lock")
            .push(BakedAtlas {
                key: readback.key,
                frame: readback.frame,
                texels: read.ok(),
            });
        false
    });
}

/// How many cells the atlas has along each side: a direction every `1 / (CELLS - 1)` of the
/// hemi-octahedron's unfolded square, its corners the horizon.
pub const CELLS: u32 = 8;

/// How many pixels a cell is across.
pub const CELL_PIXELS: u32 = 64;

/// How many pixels a model's atlas is across.
pub const ATLAS_PIXELS: u32 = CELLS * CELL_PIXELS;

/// The way a cell of the atlas looks from: toward the model's middle from `direction`, up the
/// model's y unless it looks straight down it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CellView {
    pub cell: UVec2,
    pub direction: Vec3,
}

impl CellView {
    /// Every cell of the atlas with the direction it looks from, row by row.
    pub fn all() -> impl Iterator<Item = CellView> {
        (0..CELLS).flat_map(|row| {
            (0..CELLS).map(move |column| {
                let cell = UVec2::new(column, row);
                CellView {
                    cell,
                    direction: direction_of(cell),
                }
            })
        })
    }
}

/// The direction the cell at `cell` looks from: the hemi-octahedron unfolded over the atlas,
/// `(0, 0)` the horizon along -x, the middle cell straight up.
pub fn direction_of(cell: UVec2) -> Vec3 {
    let unit = cell.as_vec2() / (CELLS - 1) as f32;
    unfold(unit)
}

/// Where on the atlas's unfolded square a view from `direction` lies, in cells, for the
/// direction's picture to be read between the four cells around it. A direction below the
/// horizon reads as the horizon's.
pub fn cell_of(direction: Vec3) -> Vec2 {
    fold(direction) * (CELLS - 1) as f32
}

/// The direction the unfolded square's point `unit` (each coordinate in `0..=1`) stands for.
pub fn unfold(unit: Vec2) -> Vec3 {
    let folded = unit * 2.0 - Vec2::ONE;
    let x = (folded.x + folded.y) * 0.5;
    let z = (folded.x - folded.y) * 0.5;
    let y = 1.0 - x.abs() - z.abs();
    Vec3::new(x, y, z).normalize()
}

/// Where on the unfolded square (each coordinate in `0..=1`) `direction` lies.
pub fn fold(direction: Vec3) -> Vec2 {
    let above = Vec3::new(direction.x, direction.y.max(0.0), direction.z);
    let scaled = above / (above.x.abs() + above.y + above.z.abs()).max(1e-6);
    let folded = Vec2::new(scaled.x + scaled.z, scaled.x - scaled.z);
    ((folded + Vec2::ONE) * 0.5).clamp(Vec2::ZERO, Vec2::ONE)
}

/// The normal `texels` keep at `texel`, unfolded from the whole octahedron the bake folds it on.
fn normal_at(texels: &ImpostorTexels, texel: usize) -> Vec3 {
    let folded = Vec2::new(
        f32::from(texels.normal[texel * NORMAL_BYTES]),
        f32::from(texels.normal[texel * NORMAL_BYTES + 1]),
    ) / f32::from(u8::MAX)
        * 2.0
        - Vec2::ONE;
    let up = 1.0 - folded.x.abs() - folded.y.abs();
    let under = (-up).max(0.0);
    Vec3::new(
        folded.x - under.copysign(folded.x),
        up,
        folded.y - under.copysign(folded.y),
    )
    .normalize_or_zero()
}

impl LookFromAbove {
    /// How `texels` look from straight above: the four cells round the way up, each texel's
    /// colour and normal weighed by its coverage.
    fn of(texels: &ImpostorTexels) -> LookFromAbove {
        let up = cell_of(Vec3::Y);
        let first = up.floor().as_uvec2().min(UVec2::splat(CELLS - 2));
        let mut color = LinearRgba::NONE;
        let mut lit = 0.0;
        let mut covered = 0.0;
        let mut pixels = 0.0f32;
        for cell in [
            first,
            first + UVec2::X,
            first + UVec2::Y,
            first + UVec2::ONE,
        ] {
            for row in cell.y * CELL_PIXELS..(cell.y + 1) * CELL_PIXELS {
                for column in cell.x * CELL_PIXELS..(cell.x + 1) * CELL_PIXELS {
                    let texel = (row * ATLAS_PIXELS + column) as usize;
                    let at = texel * ALBEDO_BYTES;
                    let [r, g, b, a]: [u8; ALBEDO_BYTES] = texels.albedo[at..at + ALBEDO_BYTES]
                        .try_into()
                        .expect("four bytes an albedo texel");
                    let cover = f32::from(a) / 255.0;
                    color += LinearRgba::from(Srgba::rgb_u8(r, g, b)) * cover;
                    lit += normal_at(texels, texel).y.max(0.0) * cover;
                    covered += cover;
                    pixels += 1.0;
                }
            }
        }
        LookFromAbove {
            color: if covered > 0.0 {
                (color / covered).with_alpha(1.0)
            } else {
                LinearRgba::BLACK
            },
            cover: covered / pixels.max(1.0),
            lit: if covered > 0.0 { lit / covered } else { 0.0 },
        }
    }
}

impl PlanFromAbove {
    /// The plan `texels` show from straight above, as they frame their model by `frame`: every
    /// texel of the four cells round the way up the model covers carried back to where on the
    /// model it lies, and down onto the model's plan.
    fn of(texels: &ImpostorTexels, frame: ImpostorFrame) -> PlanFromAbove {
        let middle = Vec3::from(frame.bounds.center);
        let reach = frame.radius();
        let side = PLAN_PIXELS as usize;
        let up = cell_of(Vec3::Y);
        let first = up.floor().as_uvec2().min(UVec2::splat(CELLS - 2));
        let cells = [
            first,
            first + UVec2::X,
            first + UVec2::Y,
            first + UVec2::ONE,
        ];
        let mut cover = vec![0.0f32; side * side];
        let mut color = LinearRgba::NONE;
        let mut covered = 0.0;
        for cell in cells {
            let model_from_clip = clip_from_model(frame, direction_of(cell)).inverse();
            let mut seen = vec![false; side * side];
            for row in 0..CELL_PIXELS {
                for column in 0..CELL_PIXELS {
                    let texel = ((cell.y * CELL_PIXELS + row) * ATLAS_PIXELS
                        + cell.x * CELL_PIXELS
                        + column) as usize;
                    let [r, g, b, a]: [u8; ALBEDO_BYTES] = texels.albedo
                        [texel * ALBEDO_BYTES..(texel + 1) * ALBEDO_BYTES]
                        .try_into()
                        .expect("four bytes an albedo texel");
                    if a < u8::MAX / 2 {
                        continue;
                    }
                    let clip = Vec3::new(
                        (column as f32 + 0.5) / CELL_PIXELS as f32 * 2.0 - 1.0,
                        1.0 - (row as f32 + 0.5) / CELL_PIXELS as f32 * 2.0,
                        f32::from(texels.depth[texel * DEPTH_BYTES]) / f32::from(u8::MAX),
                    );
                    let on = model_from_clip.project_point3(clip);
                    let plan = (Vec2::new(on.x - middle.x, on.z - middle.z) / (2.0 * reach)
                        + Vec2::splat(0.5))
                        * PLAN_PIXELS as f32;
                    if plan.cmplt(Vec2::ZERO).any() || plan.cmpge(Vec2::splat(side as f32)).any() {
                        continue;
                    }
                    seen[plan.y as usize * side + plan.x as usize] = true;
                    color += LinearRgba::from(Srgba::rgb_u8(r, g, b));
                    covered += 1.0;
                }
            }
            for (cover, seen) in cover.iter_mut().zip(seen) {
                *cover += f32::from(u8::from(seen)) / cells.len() as f32;
            }
        }
        PlanFromAbove {
            middle: Vec2::new(middle.x, middle.z),
            reach: Meters(f64::from(reach)),
            cover,
            color: if covered > 0.0 {
                (color / covered).with_alpha(1.0)
            } else {
                LinearRgba::BLACK
            },
        }
    }
}

impl ImpostorFrame {
    /// The radius of the sphere a cell frames: the model's bounding sphere grown by the overhang.
    fn radius(self) -> f32 {
        (Vec3::from(self.bounds.half_extents).length() + self.overhang.0 as f32).max(1e-3)
    }
}

/// How an atlas was baked: its cells, and the build that baked it. A bake's texels are the
/// albedo with its coverage (four bytes a pixel), the normal folded as a direction is (two) and
/// the depth (one), each `ATLAS_PIXELS` square, row by row.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct ImpostorHeader {
    pub cells: u32,
    pub cell_pixels: u32,
    pub build: String,
}

impl ImpostorHeader {
    pub fn current() -> ImpostorHeader {
        ImpostorHeader {
            cells: CELLS,
            cell_pixels: CELL_PIXELS,
            build: crate::core::content::version::build().to_owned(),
        }
    }

    /// The bytes a bake's texels take.
    pub fn texel_bytes(&self) -> usize {
        let pixels = (self.cells * self.cell_pixels).pow(2) as usize;
        pixels * (ALBEDO_BYTES + NORMAL_BYTES + DEPTH_BYTES)
    }
}

pub const ALBEDO_BYTES: usize = 4;
pub const NORMAL_BYTES: usize = 2;
pub const DEPTH_BYTES: usize = 1;

/// How many texels out a model's edges are spread, see `ImpostorTexels::spread`: past the one a
/// read blends in, so a read at the edge's far side still finds the model's own values.
const SPREAD_TEXELS: usize = 2;

/// The eight texels round `(x, y)`, within an atlas `side` texels across.
fn neighbours(x: usize, y: usize, side: usize) -> impl Iterator<Item = (usize, usize)> {
    (y.saturating_sub(1)..=(y + 1).min(side - 1))
        .flat_map(move |ny| (x.saturating_sub(1)..=(x + 1).min(side - 1)).map(move |nx| (nx, ny)))
        .filter(move |&(nx, ny)| (nx, ny) != (x, y))
}

/// The texels of a model's atlas as they are baked, read and kept.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImpostorTexels {
    pub albedo: Vec<u8>,
    pub normal: Vec<u8>,
    pub depth: Vec<u8>,
}

impl ImpostorTexels {
    /// Spreads what the model's edge texels show into the uncovered texels beside them, a few
    /// texels out within each cell, with the coverage left as it is: a read of the atlas blends
    /// between neighbouring texels, so at the model's edges it would otherwise take in the
    /// clearing's black, flat normal and near depth for part of every pixel, and a model of thin
    /// parts, a tuft of grass or a bare branch, which is edges all over, would draw dark and sunken.
    pub fn spread(&mut self) {
        let side = ATLAS_PIXELS as usize;
        let cell = CELL_PIXELS as usize;
        let mut filled: Vec<bool> = (0..side * side)
            .map(|at| self.albedo[at * ALBEDO_BYTES + 3] > 0)
            .collect();
        for _ in 0..SPREAD_TEXELS {
            let was = filled.clone();
            for y in 0..side {
                for x in 0..side {
                    let at = y * side + x;
                    if was[at] {
                        continue;
                    }
                    let mut albedo = [0u32; 3];
                    let mut normal = [0u32; NORMAL_BYTES];
                    let mut depth = 0u32;
                    let mut found = 0u32;
                    for (nx, ny) in neighbours(x, y, side) {
                        let near = ny * side + nx;
                        if nx / cell != x / cell || ny / cell != y / cell || !was[near] {
                            continue;
                        }
                        for (sum, byte) in
                            albedo.iter_mut().zip(&self.albedo[near * ALBEDO_BYTES..])
                        {
                            *sum += u32::from(*byte);
                        }
                        for (sum, byte) in
                            normal.iter_mut().zip(&self.normal[near * NORMAL_BYTES..])
                        {
                            *sum += u32::from(*byte);
                        }
                        depth += u32::from(self.depth[near]);
                        found += 1;
                    }
                    if found == 0 {
                        continue;
                    }
                    for (byte, sum) in self.albedo[at * ALBEDO_BYTES..].iter_mut().zip(albedo) {
                        *byte = (sum / found) as u8;
                    }
                    for (byte, sum) in self.normal[at * NORMAL_BYTES..].iter_mut().zip(normal) {
                        *byte = (sum / found) as u8;
                    }
                    self.depth[at] = (depth / found) as u8;
                    filled[at] = true;
                }
            }
        }
    }
}

/// The texels of a model's atlas in blocks of four by four, as the GPU reads them and the
/// derived store keeps them: sixteen bytes a block of the albedo with its coverage, sixteen of
/// the normal and eight of the depth, two and a half bytes a texel where a bake's are seven.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImpostorBlocks {
    albedo: Vec<u8>,
    normal: Vec<u8>,
    depth: Vec<u8>,
}

impl ImpostorBlocks {
    /// `texels` put in blocks. Walks every block of the atlas fitting its colours: call it off
    /// the frame.
    fn of(texels: &ImpostorTexels) -> ImpostorBlocks {
        let side = ATLAS_PIXELS as usize;
        let widened = |bytes: &[u8], each: usize| -> Vec<u8> {
            bytes
                .chunks_exact(each)
                .flat_map(|texel| {
                    std::array::from_fn::<u8, 4, _>(|at| *texel.get(at).unwrap_or(&0))
                })
                .collect()
        };
        // An impostor stands in for a prop far off, a few pixels across, where the fitting's
        // finer colours show no difference; the finer fit took thirty times as long an atlas.
        let params = texpresso::Params {
            algorithm: texpresso::Algorithm::RangeFit,
            ..texpresso::Params::default()
        };
        let blocks = |format: texpresso::Format, rgba: &[u8]| {
            let mut blocks = vec![0; format.compressed_size(side, side)];
            format.compress(rgba, side, side, params, &mut blocks);
            blocks
        };
        ImpostorBlocks {
            albedo: blocks(texpresso::Format::Bc3, &texels.albedo),
            normal: blocks(
                texpresso::Format::Bc5,
                &widened(&texels.normal, NORMAL_BYTES),
            ),
            depth: blocks(texpresso::Format::Bc4, &widened(&texels.depth, DEPTH_BYTES)),
        }
    }

    /// The texels the blocks show, as the GPU reads them: near what was baked, never quite it.
    pub fn texels(&self) -> ImpostorTexels {
        let side = ATLAS_PIXELS as usize;
        let shown = |format: texpresso::Format, blocks: &[u8], each: usize| -> Vec<u8> {
            let mut rgba = vec![0; side * side * 4];
            format.decompress(blocks, side, side, &mut rgba);
            rgba.as_chunks::<4>()
                .0
                .iter()
                .flat_map(|texel| texel[..each].to_vec())
                .collect()
        };
        ImpostorTexels {
            albedo: shown(texpresso::Format::Bc3, &self.albedo, ALBEDO_BYTES),
            normal: shown(texpresso::Format::Bc5, &self.normal, NORMAL_BYTES),
            depth: shown(texpresso::Format::Bc4, &self.depth, DEPTH_BYTES),
        }
    }

    /// The blocks `file` keeps, if it was baked as the current build bakes.
    pub fn from_file(file: &[u8]) -> Option<ImpostorBlocks> {
        KeptAtlas::read(file).map(|(blocks, _)| blocks)
    }

    fn bytes(&self) -> usize {
        self.albedo.len() + self.normal.len() + self.depth.len()
    }
}

/// An atlas as the derived store keeps it: how it was baked, so a file baked otherwise is read
/// as none, its blocks, and what it shows from above, which the blocks no longer tell exactly.
#[derive(Serialize, Deserialize)]
struct KeptAtlas {
    header: ImpostorHeader,
    blocks: ImpostorBlocks,
    look_color: [f32; 4],
    look_cover: f32,
    look_lit: f32,
    plan_middle: [f32; 2],
    plan_reach: Meters,
    plan_cover: Vec<f32>,
    plan_color: [f32; 4],
}

impl KeptAtlas {
    /// The file that keeps `blocks` with what they show from above.
    fn file(blocks: &ImpostorBlocks, seen: &SeenFromAbove) -> Vec<u8> {
        let kept = KeptAtlas {
            header: ImpostorHeader::current(),
            blocks: blocks.clone(),
            look_color: seen.look.color.to_f32_array(),
            look_cover: seen.look.cover,
            look_lit: seen.look.lit,
            plan_middle: seen.plan.middle.to_array(),
            plan_reach: seen.plan.reach,
            plan_cover: seen.plan.cover.clone(),
            plan_color: seen.plan.color.to_f32_array(),
        };
        postcard::to_allocvec(&kept).expect("an atlas serializes")
    }

    /// What `file` keeps, if it was baked as the current build bakes.
    fn read(file: &[u8]) -> Option<(ImpostorBlocks, SeenFromAbove)> {
        let kept: KeptAtlas = postcard::from_bytes(file).ok()?;
        if kept.header != ImpostorHeader::current() {
            return None;
        }
        let seen = SeenFromAbove {
            look: LookFromAbove {
                color: LinearRgba::from_f32_array(kept.look_color),
                cover: kept.look_cover,
                lit: kept.look_lit,
            },
            plan: Arc::new(PlanFromAbove {
                middle: Vec2::from_array(kept.plan_middle),
                reach: kept.plan_reach,
                cover: kept.plan_cover,
                color: LinearRgba::from_f32_array(kept.plan_color),
            }),
        };
        Some((kept.blocks, seen))
    }
}

/// The name an atlas is kept under: a hash of what its model is made of, how far past it its
/// shaders draw and how it is baked, so a model changed, dressed otherwise or baked by another
/// build bakes anew, and two props of one model dressed alike share one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AtlasKey([u8; blake3::OUT_LEN]);

impl AtlasKey {
    /// The key `bytes` spell, as [`AtlasKey::as_bytes`] told them.
    pub fn from_bytes(bytes: [u8; blake3::OUT_LEN]) -> AtlasKey {
        AtlasKey(bytes)
    }

    pub fn as_bytes(&self) -> &[u8; blake3::OUT_LEN] {
        &self.0
    }

    /// The key of the atlas of what glows of the model this one is the key of.
    fn of_its_glow(self) -> AtlasKey {
        let mut hasher = blake3::Hasher::new();
        hasher.update(&self.0);
        hasher.update(b"glow");
        AtlasKey(*hasher.finalize().as_bytes())
    }
}

/// The atlases a prop is drawn from afar by: that of all its model, and that of what glows of it
/// where anything does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImpostorKeys {
    pub whole: AtlasKey,
    pub glow: Option<AtlasKey>,
}

impl ImpostorKeys {
    pub fn of(whole: AtlasKey, glows: bool) -> ImpostorKeys {
        ImpostorKeys {
            whole,
            glow: glows.then(|| whole.of_its_glow()),
        }
    }
}

impl fmt::Display for AtlasKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", blake3::Hash::from(self.0).to_hex())
    }
}

/// The key of the atlas of a model `model_hash` names, framed `overhang` past it, its parts in
/// `materials`.
pub fn atlas_key(model_hash: &str, overhang: Meters, materials: &[BakeMaterialKey]) -> AtlasKey {
    let mut hasher = blake3::Hasher::new();
    hasher.update(model_hash.as_bytes());
    hasher.update(&overhang.0.to_le_bytes());
    for material in materials {
        hasher.update(&material.color.map(f32::to_le_bytes).concat());
        hasher.update(material.texture.as_deref().unwrap_or("").as_bytes());
        hasher.update(&material.cutoff.to_le_bytes());
        if let Some(look) = &material.look {
            look.hash_into(&mut hasher);
        }
    }
    let header = ImpostorHeader::current();
    hasher.update(&header.cells.to_le_bytes());
    hasher.update(&header.cell_pixels.to_le_bytes());
    hasher.update(header.build.as_bytes());
    AtlasKey(*hasher.finalize().as_bytes())
}

/// What of a part's material the bake shows, as the key tells it apart: the base colour, the
/// path of its texture, the coverage below which a pixel is bare, and the look a shader of the
/// game's gives it.
#[derive(Clone, Debug, PartialEq)]
pub struct BakeMaterialKey {
    pub color: [f32; 4],
    pub texture: Option<String>,
    pub cutoff: f32,
    pub look: Option<LookBakeKey>,
}

/// What of a look the bake shows: what the pictures it draws in hold, the shader as it is
/// compiled, the parameters it is filled with, how translucent it is, and its wear: what its
/// pictures hold and its colours.
#[derive(Clone, Debug, PartialEq)]
pub struct LookBakeKey {
    pub color: Option<String>,
    pub normal: Option<String>,
    pub shader: Option<String>,
    pub params: [u32; PARAMS_BYTES / 4],
    pub translucency: f32,
    pub wear: Option<WearBakeKey>,
}

impl LookBakeKey {
    /// A hash of all the bake shows of the look.
    pub fn hashed(&self) -> [u8; blake3::OUT_LEN] {
        let mut hasher = blake3::Hasher::new();
        self.hash_into(&mut hasher);
        *hasher.finalize().as_bytes()
    }

    fn hash_into(&self, hasher: &mut blake3::Hasher) {
        for part in [&self.color, &self.normal, &self.shader] {
            hasher.update(part.as_deref().unwrap_or("").as_bytes());
            hasher.update(&[0]);
        }
        hasher.update(&self.params.map(u32::to_le_bytes).concat());
        hasher.update(&self.translucency.to_le_bytes());
        if let Some(wear) = &self.wear {
            for picture in [&wear.mask, &wear.mottle] {
                hasher.update(picture.as_deref().unwrap_or("").as_bytes());
                hasher.update(&[0]);
            }
            hasher.update(&[wear.from, wear.to].concat());
        }
    }
}

/// What of a look's wear the bake shows: what its mask and mottle hold, and the colours it runs
/// between.
#[derive(Clone, Debug, PartialEq)]
pub struct WearBakeKey {
    pub mask: Option<String>,
    pub mottle: Option<String>,
    pub from: [u8; 3],
    pub to: [u8; 3],
}

/// How many models' atlases the GPU makes room for at a time. Every kind of prop dressed wants
/// its atlas every frame, so the room grows by this whenever the views dress more kinds than it
/// holds, as far as the atlas's pool may hold.
const LAYERS_STEP: u32 = 32;

/// The albedo with its coverage, as a bake draws it.
pub const ALBEDO_FORMAT: TextureFormat = TextureFormat::Rgba8UnormSrgb;
/// The normal folded onto an octahedron, as a bake draws it.
pub const NORMAL_FORMAT: TextureFormat = TextureFormat::Rg8Unorm;
/// The depth across the model's bounding sphere, 0 nearest the cell's eye, as a bake draws it.
pub const DEPTH_FORMAT: TextureFormat = TextureFormat::R8Unorm;
pub(super) const BAKE_DEPTH: TextureFormat = TextureFormat::Depth32Float;

/// The three as the atlas holds them, in blocks of four texels by four: the albedo's colour and
/// its coverage, the normal's two parts, and the depth.
const ALBEDO_BLOCKS: TextureFormat = TextureFormat::Bc3RgbaUnormSrgb;
const NORMAL_BLOCKS: TextureFormat = TextureFormat::Bc5RgUnorm;
const DEPTH_BLOCKS: TextureFormat = TextureFormat::Bc4RUnorm;

/// The atlases the GPU holds, a layer of each texture an atlas, and which atlas holds which
/// layer.
#[derive(Resource)]
pub struct ImpostorAtlas {
    pub albedo: Texture,
    pub normal: Texture,
    pub depth: Texture,
    /// The three textures whole, as the impostor stages read them, and how they are sampled.
    pub albedo_view: TextureView,
    pub normal_view: TextureView,
    pub depth_view: TextureView,
    pub sampler: Sampler,
    pub layers: Residency<AtlasKey, ()>,
    /// Counts each time a layer is given or taken, for what tells the kernel which props have
    /// one.
    pub round: u64,
    /// Counts each time the atlas was resized: what was bound of it before is bound to textures
    /// it no longer draws from.
    pub grown: u64,
    /// What a bake draws into, one after the other: blocks can't be drawn into, so a bake's
    /// texels are read back from here and reach their layer once they are put in blocks.
    baking: [Texture; 3],
    bake_depth: Texture,
    _held: Taken,
}

/// The textures of the impostor atlas.
pub static IMPOSTORS: Pool = Pool::new("impostor atlas", Held::Gpu);

/// The bytes the atlas's three textures take together for a model: a block of sixteen texels
/// takes sixteen bytes of the albedo, sixteen of the normal and eight of the depth.
const LAYER_BYTES: u64 = (ATLAS_PIXELS as u64 / 4) * (ATLAS_PIXELS as u64 / 4) * 40;

/// The three textures of an atlas with room for some number of models, and each seen whole.
struct AtlasTextures {
    albedo: Texture,
    normal: Texture,
    depth: Texture,
    albedo_view: TextureView,
    normal_view: TextureView,
    depth_view: TextureView,
}

impl AtlasTextures {
    fn holding(device: &RenderDevice, layers: u32) -> AtlasTextures {
        let texture = |label, format| {
            device.create_texture(&TextureDescriptor {
                label: Some(label),
                size: Extent3d {
                    width: ATLAS_PIXELS,
                    height: ATLAS_PIXELS,
                    depth_or_array_layers: layers,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format,
                usage: TextureUsages::TEXTURE_BINDING
                    | TextureUsages::COPY_SRC
                    | TextureUsages::COPY_DST,
                view_formats: &[],
            })
        };
        let albedo = texture("impostor albedo", ALBEDO_BLOCKS);
        let normal = texture("impostor normals", NORMAL_BLOCKS);
        let depth = texture("impostor depths", DEPTH_BLOCKS);
        let whole = |texture: &Texture| {
            texture.create_view(&TextureViewDescriptor {
                label: Some("impostor atlas"),
                dimension: Some(TextureViewDimension::D2Array),
                ..default()
            })
        };
        AtlasTextures {
            albedo_view: whole(&albedo),
            normal_view: whole(&normal),
            depth_view: whole(&depth),
            albedo,
            normal,
            depth,
        }
    }
}

impl ImpostorAtlas {
    pub fn new(device: &RenderDevice) -> ImpostorAtlas {
        let AtlasTextures {
            albedo,
            normal,
            depth,
            albedo_view,
            normal_view,
            depth_view,
        } = AtlasTextures::holding(device, LAYERS_STEP);
        ImpostorAtlas {
            albedo_view,
            normal_view,
            depth_view,
            albedo,
            normal,
            depth,
            sampler: device.create_sampler(&SamplerDescriptor {
                label: Some("impostor atlas"),
                mag_filter: FilterMode::Linear,
                min_filter: FilterMode::Linear,
                ..default()
            }),
            layers: Residency::new(LAYERS_STEP),
            _held: IMPOSTORS.hold(u64::from(LAYERS_STEP) * LAYER_BYTES),
            round: 0,
            grown: 0,
            baking: [ALBEDO_FORMAT, NORMAL_FORMAT, DEPTH_FORMAT].map(|format| {
                bake_target(
                    device,
                    format,
                    TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
                )
            }),
            bake_depth: bake_target(device, BAKE_DEPTH, TextureUsages::RENDER_ATTACHMENT),
        }
    }

    /// Grows the room by [`LAYERS_STEP`], as far as it may go, every atlas held staying in its
    /// layer. Says whether there is more room now.
    fn grow(&mut self, device: &RenderDevice, queue: &RenderQueue) -> bool {
        let held = self.layers.slots();
        let room = (held + LAYERS_STEP).min(most_layers(device));
        if room <= held {
            return false;
        }
        self.resize(device, queue, room);
        true
    }

    /// Keeps the room within what the pool may hold now: the atlases in the layers past it lose
    /// theirs.
    fn fit(&mut self, device: &RenderDevice, queue: &RenderQueue) {
        let most = most_layers(device);
        if self.layers.slots() > most {
            self.resize(device, queue, most);
            self.round += 1;
        }
    }

    /// Makes room for `room` atlases, each held in a layer that is still there staying in it.
    fn resize(&mut self, device: &RenderDevice, queue: &RenderQueue, room: u32) {
        let held = self.layers.slots();
        let resized = AtlasTextures::holding(device, room);
        let mut encoder = device.create_command_encoder(&CommandEncoderDescriptor {
            label: Some("impostor atlas resized"),
        });
        for (from, to) in [
            (&self.albedo, &resized.albedo),
            (&self.normal, &resized.normal),
            (&self.depth, &resized.depth),
        ] {
            encoder.copy_texture_to_texture(
                from.as_image_copy(),
                to.as_image_copy(),
                Extent3d {
                    width: ATLAS_PIXELS,
                    height: ATLAS_PIXELS,
                    depth_or_array_layers: held.min(room),
                },
            );
        }
        queue.submit([encoder.finish()]);
        debug!("impostor atlas resized from {held} layers to {room}");
        self.albedo = resized.albedo;
        self.normal = resized.normal;
        self.depth = resized.depth;
        self.albedo_view = resized.albedo_view;
        self.normal_view = resized.normal_view;
        self.depth_view = resized.depth_view;
        self.layers.resize(room);
        self._held = IMPOSTORS.hold(u64::from(room) * LAYER_BYTES);
        self.grown += 1;
    }

    /// Writes `blocks` into `layer`.
    pub fn write(&self, queue: &RenderQueue, layer: u32, blocks: &ImpostorBlocks) {
        for (texture, bytes, block_bytes) in [
            (&self.albedo, &blocks.albedo, 16),
            (&self.normal, &blocks.normal, 16),
            (&self.depth, &blocks.depth, 8),
        ] {
            queue.write_texture(
                layer_copy(texture, layer),
                bytes,
                TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(ATLAS_PIXELS / 4 * block_bytes),
                    rows_per_image: Some(ATLAS_PIXELS / 4),
                },
                layer_size(),
            );
        }
    }

    /// The attachments a bake draws to.
    pub(super) fn bake_targets(&self) -> BakeTargets {
        let [albedo, normal, depth] = &self.baking;
        BakeTargets {
            color: [
                layer_view(albedo, 0),
                layer_view(normal, 0),
                layer_view(depth, 0),
            ],
            depth: layer_view(&self.bake_depth, 0),
        }
    }
}

/// The most layers the atlas may have: what its pool may hold, and what the device lets a
/// texture have.
fn most_layers(device: &RenderDevice) -> u32 {
    let device_most = device.limits().max_texture_array_layers;
    IMPOSTORS.most().map_or(device_most, |most| {
        device_most.min((most.0 / LAYER_BYTES).max(1) as u32)
    })
}

/// A texture as wide as an atlas for a bake to draw into.
fn bake_target(device: &RenderDevice, format: TextureFormat, usage: TextureUsages) -> Texture {
    device.create_texture(&TextureDescriptor {
        label: Some("impostor bake"),
        size: layer_size(),
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
    })
}

/// A bake's albedo, normal and depth, and the depth buffer the bake sorts by.
pub(super) struct BakeTargets {
    color: [TextureView; 3],
    depth: TextureView,
}

impl BakeTargets {
    /// A pass drawing into the targets, each cleared first.
    pub(super) fn begin<'a>(&'a self, encoder: &'a mut CommandEncoder) -> wgpu::RenderPass<'a> {
        let attachments: Vec<_> = self
            .color
            .iter()
            .map(|view| {
                Some(RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: Operations {
                        load: LoadOp::Clear(default()),
                        store: StoreOp::Store,
                    },
                })
            })
            .collect();
        encoder.begin_render_pass(&RenderPassDescriptor {
            label: Some("impostor bake"),
            color_attachments: &attachments,
            depth_stencil_attachment: Some(RenderPassDepthStencilAttachment {
                view: &self.depth,
                depth_ops: Some(Operations {
                    load: LoadOp::Clear(1.0),
                    store: StoreOp::Discard,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        })
    }
}

fn layer_view(texture: &Texture, layer: u32) -> TextureView {
    texture.create_view(&TextureViewDescriptor {
        label: Some("impostor layer"),
        dimension: Some(TextureViewDimension::D2),
        base_array_layer: layer,
        array_layer_count: Some(1),
        ..default()
    })
}

/// A cell of the atlas as the bake draws it: the clip space of its view from the model's own
/// metres, the way it looks from, the ways its picture's right and up run in the model, and
/// where its square lies in the layer as an offset and a scale of its clip space, with whether
/// its coverage is of what glows alone last.
#[derive(ShaderType, Clone, Copy, Debug)]
pub(super) struct BakeCell {
    clip_from_model: Mat4,
    seen: Vec4,
    right: Vec4,
    up: Vec4,
    place: Vec4,
}

/// Every cell of the atlas `job` bakes, in the order the bake draws them as instances.
pub(super) fn bake_cells(job: &BakeJob) -> Vec<BakeCell> {
    let frame = job.frame();
    let glowing = f32::from(u8::from(job.covers == Covers::Glowing));
    let cells = CELLS as f32;
    CellView::all()
        .map(|view| {
            let seen = view.direction;
            let up_hint = if seen.y.abs() > 0.999 {
                Vec3::NEG_Z
            } else {
                Vec3::Y
            };
            let right = up_hint.cross(seen).normalize();
            let up = seen.cross(right);
            let cell = view.cell.as_vec2();
            BakeCell {
                clip_from_model: clip_from_model(frame, seen),
                seen: seen.extend(0.0),
                right: right.extend(0.0),
                up: up.extend(0.0),
                place: Vec4::new(
                    (1.0 + 2.0 * cell.x) / cells - 1.0,
                    (-1.0 - 2.0 * cell.y) / cells + 1.0,
                    1.0 / cells,
                    glowing,
                ),
            }
        })
        .collect()
}

/// The level of `part` the bake draws: the coarsest that still lands within half a pixel of a
/// cell framed by `frame`, or none for a part with nothing to draw.
pub(super) fn bake_level(frame: ImpostorFrame, part: &PartRanges) -> Option<&LevelRange> {
    let allowed = cell_stray(frame.radius());
    part.levels
        .iter()
        .rev()
        .find(|level| level.strays <= allowed)
        .or(part.levels.first())
}

/// A bake's texels on their way back from the GPU, to be spread, put in blocks and kept in a
/// file.
pub struct Readback {
    pub key: AtlasKey,
    frame: ImpostorFrame,
    buffer: Buffer,
    mapped: Option<Arc<Mutex<Option<bool>>>>,
}

impl Readback {
    /// Copies the texels of the bake just drawn, of the atlas `key` framed by `frame`, into a
    /// buffer to read once the GPU has written them.
    pub fn of(
        device: &RenderDevice,
        encoder: &mut CommandEncoder,
        atlas: &ImpostorAtlas,
        key: AtlasKey,
        frame: ImpostorFrame,
    ) -> Readback {
        let buffer = device.create_buffer(&BufferDescriptor {
            label: Some("impostor readback"),
            size: ImpostorHeader::current().texel_bytes() as u64,
            usage: BufferUsages::MAP_READ | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut offset = 0;
        for (texture, texel_bytes) in
            atlas
                .baking
                .iter()
                .zip([ALBEDO_BYTES, NORMAL_BYTES, DEPTH_BYTES])
        {
            encoder.copy_texture_to_buffer(
                layer_copy(texture, 0),
                TexelCopyBufferInfo {
                    buffer: &buffer,
                    layout: TexelCopyBufferLayout {
                        offset,
                        bytes_per_row: Some(ATLAS_PIXELS * texel_bytes as u32),
                        rows_per_image: Some(ATLAS_PIXELS),
                    },
                },
                layer_size(),
            );
            offset += (ATLAS_PIXELS * ATLAS_PIXELS) as u64 * texel_bytes as u64;
        }
        Readback {
            key,
            frame,
            buffer,
            mapped: None,
        }
    }

    /// Asks for the texels the first time, then whether they have come back: the texels once
    /// they have, none while they are on their way, and an error if the GPU lost them.
    pub fn poll(&mut self) -> Option<Result<ImpostorTexels, ()>> {
        let Some(mapped) = &self.mapped else {
            let mapped = Arc::new(Mutex::new(None));
            let answer = mapped.clone();
            self.buffer
                .slice(..)
                .map_async(MapMode::Read, move |result| {
                    *answer.lock().expect("the readback's answer lock") = Some(result.is_ok());
                });
            self.mapped = Some(mapped);
            return None;
        };
        let ok = (*mapped.lock().expect("the readback's answer lock"))?;
        if !ok {
            return Some(Err(()));
        }
        let bytes = self.buffer.slice(..).get_mapped_range().ok()?;
        let pixels = (ATLAS_PIXELS * ATLAS_PIXELS) as usize;
        let (albedo, rest) = bytes.split_at(pixels * ALBEDO_BYTES);
        let (normal, depth) = rest.split_at(pixels * NORMAL_BYTES);
        Some(Ok(ImpostorTexels {
            albedo: albedo.to_vec(),
            normal: normal.to_vec(),
            depth: depth.to_vec(),
        }))
    }
}

/// How far a level of a model may stray from its full mesh and still land within half a pixel
/// of a cell, which frames the model's sphere of `radius` across `CELL_PIXELS`.
fn cell_stray(radius: f32) -> f32 {
    STRAY_PIXELS * 2.0 * radius / CELL_PIXELS as f32
}

/// The orthographic view from `direction` of a model framed by `frame`: the eye a radius out from
/// the framed sphere's middle, the near plane there and the far one a diameter in.
pub fn clip_from_model(frame: ImpostorFrame, direction: Vec3) -> Mat4 {
    let middle = Vec3::from(frame.bounds.center);
    let radius = frame.radius();
    let up = if direction.y.abs() > 0.999 {
        Vec3::NEG_Z
    } else {
        Vec3::Y
    };
    let view_from_model = Transform::from_translation(middle + direction * radius)
        .looking_at(middle, up)
        .to_matrix()
        .inverse();
    let clip_from_view = proj::orthographic(-radius, radius, -radius, radius, 0.0, 2.0 * radius);
    clip_from_view * view_from_model
}

fn layer_copy(texture: &Texture, layer: u32) -> TexelCopyTextureInfo<'_> {
    TexelCopyTextureInfo {
        texture,
        mip_level: 0,
        origin: Origin3d {
            x: 0,
            y: 0,
            z: layer,
        },
        aspect: TextureAspect::All,
    }
}

fn layer_size() -> Extent3d {
    Extent3d {
        width: ATLAS_PIXELS,
        height: ATLAS_PIXELS,
        depth_or_array_layers: 1,
    }
}
