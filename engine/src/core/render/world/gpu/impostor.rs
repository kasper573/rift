//! A prop model as the far field draws it: an atlas of its pictures from every way round the
//! upper hemisphere, baked on the GPU by the shaders that draw the model once it is in the slabs,
//! and kept in the derived store so the next start reads it instead. A cell of the atlas looks at the middle of the model's
//! bounding sphere from one direction, orthographically, framed to the sphere, and holds what it
//! sees: the base colour with its coverage, the normal and the depth. The directions lie on a
//! hemi-octahedron, so a direction finds its cell by a fold and a cell its direction by the
//! unfold, and neighbouring cells look neighbouring ways.

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex};

use bevy::asset::{AssetId, UntypedHandle};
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
use bevy::tasks::futures::check_ready;
use bevy::tasks::{AsyncComputeTaskPool, IoTaskPool, Task};
use serde::{Deserialize, Serialize};

use super::arena::{self, InstanceArenas, LevelRange, ModelArena, PartRanges, PlacedModel};
use super::residency::Residency;
use super::upload::UploadBudget;
use crate::core::budget::{Held, Pool, Taken};
use crate::core::derived::{self, DerivedKey};
use crate::core::jobs::Handoff;
use crate::core::render::world::RenderProgress;
use crate::core::render::world::lod::STRAY_PIXELS;
use crate::core::units::Meters;
use crate::core::vfx::shader::PARAMS_BYTES;

pub struct ImpostorPlugin;

impl Plugin for ImpostorPlugin {
    fn build(&self, app: &mut App) {
        let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        let baked = Baked::default();
        render_app
            .insert_resource(baked.clone())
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
        app.insert_resource(ImpostorStore::new(baked))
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

/// How many models' bakes are set going in one frame, each about a millisecond of the GPU's time
/// once its parts' pipelines are built.
const BAKES_PER_FRAME: usize = 4;

/// The impostors of every model the world draws, as far as each has come: its file being read,
/// waiting to be baked, being baked, its texels waiting for room in the frame's upload budget, or
/// on the GPU as they are kept. Held only beside a render world, which takes what it sends.
#[derive(Resource)]
pub struct ImpostorStore {
    atlases: HashMap<AtlasKey, ImpostorState>,
    seen: HashMap<AtlasKey, SeenFromAbove>,
    outgoing: Vec<ImpostorOrder>,
    baked: Baked,
    /// The baked atlases come back whose texels are being spread past their models' edges and
    /// written to their files, off the main thread: a spread walks every texel of an atlas a few
    /// times over.
    spreading: Vec<(AtlasKey, Task<SpreadAtlas>)>,
}

/// A baked atlas with its texels spread, and what it shows from above where its frame was
/// still known when it came back.
struct SpreadAtlas {
    texels: ImpostorTexels,
    seen: Option<SeenFromAbove>,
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

/// What the render world is told of an atlas: its texels as they are kept, to write to its
/// layer, to bake it from its model, or to let it go.
#[derive(Clone)]
pub enum ImpostorOrder {
    Read {
        key: AtlasKey,
        texels: Arc<ImpostorTexels>,
    },
    Bake {
        key: AtlasKey,
        model: AssetId<Gltf>,
        materials: Arc<[UntypedHandle]>,
        overhang: Meters,
    },
    Forget {
        key: AtlasKey,
    },
}

/// Where an atlas is on its way to the GPU, and the model it is baked from.
enum ImpostorState {
    /// Kept by the derived store, its file to be read once fewer than [`READS_AHEAD`] atlases
    /// are read and not yet sent.
    ToRead {
        model: AssetId<Gltf>,
        materials: Arc<[UntypedHandle]>,
        frame: ImpostorFrame,
    },
    Reading {
        model: AssetId<Gltf>,
        materials: Arc<[UntypedHandle]>,
        frame: ImpostorFrame,
        task: Task<Option<(ImpostorTexels, SeenFromAbove)>>,
    },
    Read {
        model: AssetId<Gltf>,
        texels: Arc<ImpostorTexels>,
    },
    ToBake {
        model: AssetId<Gltf>,
        materials: Arc<[UntypedHandle]>,
        frame: ImpostorFrame,
    },
    /// Ordered baked, until its texels have come back and been spread.
    Baking {
        model: AssetId<Gltf>,
        frame: ImpostorFrame,
    },
    Sent {
        model: AssetId<Gltf>,
    },
}

impl ImpostorState {
    fn model(&self) -> AssetId<Gltf> {
        match self {
            ImpostorState::ToRead { model, .. }
            | ImpostorState::Reading { model, .. }
            | ImpostorState::Read { model, .. }
            | ImpostorState::ToBake { model, .. }
            | ImpostorState::Baking { model, .. }
            | ImpostorState::Sent { model, .. } => *model,
        }
    }
}

/// The atlases the render world has baked and read back, for the main world to take.
#[derive(Resource, Clone, Default)]
struct Baked(Arc<Mutex<Vec<BakedAtlas>>>);

/// An atlas come back from its bake: its texels as the GPU drew them, none if it lost them on
/// the way or had no layer left to bake it into.
struct BakedAtlas {
    key: AtlasKey,
    texels: Option<ImpostorTexels>,
}

impl ImpostorStore {
    fn new(baked: Baked) -> ImpostorStore {
        ImpostorStore {
            atlases: HashMap::new(),
            seen: HashMap::new(),
            outgoing: Vec::new(),
            baked,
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
            (None, None | Some(ImpostorState::Sent { .. })) => PlanAsked::Missing,
            (None, Some(_)) => PlanAsked::Coming,
        }
    }

    /// Wants the atlas kept under `key` on the GPU: read as the derived store keeps it, else baked
    /// from `model` by `materials`, the world materials its parts are drawn in, framed as `frame`
    /// says; until the model's asset goes. Two props of one model dressed alike share the atlas,
    /// dressed apart each have their own.
    pub fn want(
        &mut self,
        model: AssetId<Gltf>,
        key: AtlasKey,
        materials: Arc<[UntypedHandle]>,
        frame: ImpostorFrame,
    ) {
        if self.atlases.contains_key(&key) {
            return;
        }
        let state = if derived::store().is_some() {
            ImpostorState::ToRead {
                model,
                materials,
                frame,
            }
        } else {
            ImpostorState::ToBake {
                model,
                materials,
                frame,
            }
        };
        self.atlases.insert(key, state);
    }

    /// How many atlases are still on their way to the GPU.
    pub fn pending(&self) -> usize {
        self.atlases
            .values()
            .filter(|state| !matches!(state, ImpostorState::Sent { .. }))
            .count()
    }
}

/// Moves every model's impostor along: files read taken in, atlases sent to the GPU within the
/// upload budget, bakes ordered, baked atlases spread, sent back to the GPU as they are kept and
/// written to their files, and models whose asset went let go.
fn keep_impostors(
    mut store: ResMut<ImpostorStore>,
    mut events: MessageReader<AssetEvent<Gltf>>,
    mut budget: UploadBudget,
    handoff: Option<Res<Handoff>>,
) {
    let handoff = handoff.as_deref().copied().unwrap_or_default();
    store.outgoing.clear();
    for event in events.read() {
        if let AssetEvent::Removed { id } | AssetEvent::Unused { id } = *event {
            let gone: Vec<AtlasKey> = store
                .atlases
                .iter()
                .filter(|(_, state)| state.model() == id)
                .map(|(key, _)| *key)
                .collect();
            for key in gone {
                store.atlases.remove(&key);
                store.seen.remove(&key);
                store.outgoing.push(ImpostorOrder::Forget { key });
            }
        }
    }
    let ImpostorStore {
        atlases,
        seen,
        outgoing,
        baked,
        spreading,
        ..
    } = &mut *store;
    let mut ahead = atlases
        .values()
        .filter(|state| {
            matches!(
                state,
                ImpostorState::Reading { .. } | ImpostorState::Read { .. }
            )
        })
        .count();
    for (&key, state) in atlases.iter_mut() {
        let model = state.model();
        match state {
            ImpostorState::ToRead {
                materials, frame, ..
            } => {
                if ahead < READS_AHEAD {
                    ahead += 1;
                    let framed = *frame;
                    *state = ImpostorState::Reading {
                        model,
                        materials: materials.clone(),
                        frame: framed,
                        task: IoTaskPool::get().spawn(async move {
                            let texels = ImpostorTexels::from_file(&kept(key)?)?;
                            let seen = SeenFromAbove::of(&texels, framed);
                            Some((texels, seen))
                        }),
                    };
                }
            }
            ImpostorState::Reading {
                materials,
                frame,
                task,
                ..
            } => {
                if let Some(read) = check_ready(task) {
                    *state = match read {
                        Some((texels, from_above)) => {
                            seen.insert(key, from_above);
                            ImpostorState::Read {
                                model,
                                texels: Arc::new(texels),
                            }
                        }
                        None => ImpostorState::ToBake {
                            model,
                            materials: materials.clone(),
                            frame: *frame,
                        },
                    };
                }
            }
            ImpostorState::Read { texels, .. } => {
                if budget.spend(texels.albedo.len() + texels.normal.len() + texels.depth.len()) {
                    outgoing.push(ImpostorOrder::Read {
                        key,
                        texels: texels.clone(),
                    });
                    *state = ImpostorState::Sent { model };
                }
            }
            ImpostorState::ToBake {
                materials, frame, ..
            } => {
                outgoing.push(ImpostorOrder::Bake {
                    key,
                    model,
                    materials: materials.clone(),
                    overhang: frame.overhang,
                });
                *state = ImpostorState::Baking {
                    model,
                    frame: *frame,
                };
            }
            ImpostorState::Baking { .. } | ImpostorState::Sent { .. } => {}
        }
    }
    for BakedAtlas { key, texels } in
        std::mem::take(&mut *baked.0.lock().expect("the baked atlases lock"))
    {
        match texels {
            Some(mut texels) => {
                let framed = match atlases.get(&key) {
                    Some(&ImpostorState::Baking { frame, .. }) => Some(frame),
                    _ => None,
                };
                spreading.push((
                    key,
                    AsyncComputeTaskPool::get().spawn(async move {
                        texels.spread();
                        if let Some(store) = derived::store() {
                            store.write(&derived_key(key), &texels.to_file());
                        }
                        let seen = framed.map(|frame| SeenFromAbove::of(&texels, frame));
                        SpreadAtlas { texels, seen }
                    }),
                ));
            }
            // Nothing of it is kept, so it is baked anew at the next start.
            None => {
                if let Some(state) = atlases.get_mut(&key)
                    && let ImpostorState::Baking { model, .. } = *state
                {
                    *state = ImpostorState::Sent { model };
                }
            }
        }
    }
    for (key, task) in std::mem::take(spreading) {
        let SpreadAtlas {
            texels,
            seen: from_above,
        } = match handoff.take(task) {
            Ok(spread) => spread,
            Err(task) => {
                spreading.push((key, task));
                continue;
            }
        };
        if let Some(state) = atlases.get_mut(&key)
            && let ImpostorState::Baking { model, .. } = *state
            && let Some(from_above) = from_above
        {
            seen.insert(key, from_above);
            *state = ImpostorState::Read {
                model,
                texels: Arc::new(texels),
            };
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
    pub(super) bakes: Vec<BakeJob>,
    pub(super) readbacks: Vec<Readback>,
}

/// An atlas to bake into its layer, from its model where it lies in the slabs, by the world
/// materials the model's parts are drawn in.
pub(super) struct BakeJob {
    pub key: AtlasKey,
    pub layer: u32,
    pub materials: Arc<[UntypedHandle]>,
    pub placed: PlacedModel,
    pub overhang: Meters,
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
/// props draw from, and those on their way, keep their layers, so when more kinds of prop stand
/// dressed than there are layers the atlas grows; past what the device's textures hold, those
/// left without a layer are given up, and their props draw as their models however far off.
/// While anything is left to do the frame is not whole, so a veil holds until every impostor
/// stands.
fn prepare_impostors(
    (device, queue): (Res<RenderDevice>, Res<RenderQueue>),
    baked: Res<Baked>,
    models: Res<ModelArena>,
    arenas: Res<InstanceArenas>,
    atlas: Option<ResMut<ImpostorAtlas>>,
    mut orders: ResMut<ImpostorOrders>,
    progress: Res<RenderProgress>,
) {
    let Some(mut atlas) = atlas else {
        return;
    };
    atlas.layers.next_frame();
    let drawn = arenas
        .0
        .values()
        .flat_map(|arena| arena.dressed.values())
        .filter_map(|dressed| dressed.impostor);
    let on_their_way = orders
        .bakes
        .iter()
        .map(|job| job.key)
        .chain(orders.readbacks.iter().map(|readback| readback.key));
    for key in drawn.chain(on_their_way) {
        atlas.layers.want(key);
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
            }
            ImpostorOrder::Read { key, ref texels } => match atlas.layers.admit(key, ()) {
                Some(admitted) => {
                    debug!(
                        "atlas {key} read into layer {}, {} evicted",
                        admitted.slot,
                        evicted(admitted.evicted)
                    );
                    atlas.write(&queue, admitted.slot, texels);
                    atlas.round += 1;
                }
                None => crowded_out.push(order),
            },
            ImpostorOrder::Bake {
                key,
                model,
                ref materials,
                overhang,
            } => {
                let placed = models.slabs.get(&model);
                let admitted = placed
                    .filter(|_| started < BAKES_PER_FRAME)
                    .map(|_| atlas.layers.admit(key, ()));
                match (placed, admitted) {
                    (Some(placed), Some(Some(admitted))) => {
                        debug!(
                            "atlas {key} baked from {model} into layer {}, {} evicted",
                            admitted.slot,
                            evicted(admitted.evicted)
                        );
                        atlas.round += 1;
                        started += 1;
                        orders.bakes.push(BakeJob {
                            key,
                            layer: admitted.slot,
                            materials: materials.clone(),
                            placed: placed.clone(),
                            overhang,
                        });
                    }
                    (_, Some(None)) => crowded_out.push(order),
                    _ => later.push(order),
                }
            }
        }
    }
    if !crowded_out.is_empty() {
        if atlas.grow(&device, &queue) {
            later.append(&mut crowded_out);
        } else {
            warn!(
                "{} kinds of prop stand without an impostor: the atlas holds {} and the device's textures no more",
                crowded_out.len(),
                atlas.layers.slots()
            );
            baked
                .0
                .lock()
                .expect("the baked atlases lock")
                .extend(crowded_out.iter().filter_map(|order| match order {
                    ImpostorOrder::Bake { key, .. } => Some(BakedAtlas {
                        key: *key,
                        texels: None,
                    }),
                    ImpostorOrder::Read { .. } | ImpostorOrder::Forget { .. } => None,
                }));
        }
    }
    if !later.is_empty() || !orders.bakes.is_empty() {
        progress.left_out();
    }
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

/// What a kept atlas begins with: how it was baked, so a file baked otherwise
/// is read as none. The texels follow the header's line: the albedo with its coverage (four bytes
/// a pixel), then the normal folded as a direction is (two), then the depth (one), each
/// `ATLAS_PIXELS` square, row by row.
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

    /// The bytes the texels after this header take.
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
    /// The file that keeps these texels: the current header's line, then the texels.
    pub fn to_file(&self) -> Vec<u8> {
        let mut file = serde_json::to_vec(&ImpostorHeader::current()).expect("a header serializes");
        file.push(b'\n');
        file.extend_from_slice(&self.albedo);
        file.extend_from_slice(&self.normal);
        file.extend_from_slice(&self.depth);
        file
    }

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

    /// The texels `file` keeps, if it was baked as the current build bakes.
    pub fn from_file(file: &[u8]) -> Option<ImpostorTexels> {
        let line = file.iter().position(|&byte| byte == b'\n')?;
        let header: ImpostorHeader = serde_json::from_slice(&file[..line]).ok()?;
        if header != ImpostorHeader::current() {
            return None;
        }
        let texels = &file[line + 1..];
        if texels.len() != header.texel_bytes() {
            return None;
        }
        let pixels = (ATLAS_PIXELS * ATLAS_PIXELS) as usize;
        let (albedo, rest) = texels.split_at(pixels * ALBEDO_BYTES);
        let (normal, depth) = rest.split_at(pixels * NORMAL_BYTES);
        Some(ImpostorTexels {
            albedo: albedo.to_vec(),
            normal: normal.to_vec(),
            depth: depth.to_vec(),
        })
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
/// holds.
const LAYERS_STEP: u32 = 32;

/// The albedo with its coverage, as the atlas and its files hold it.
pub const ALBEDO_FORMAT: TextureFormat = TextureFormat::Rgba8UnormSrgb;
/// The normal folded onto an octahedron.
pub const NORMAL_FORMAT: TextureFormat = TextureFormat::Rg8Unorm;
/// The depth across the model's bounding sphere, 0 nearest the cell's eye.
pub const DEPTH_FORMAT: TextureFormat = TextureFormat::R8Unorm;
pub(super) const BAKE_DEPTH: TextureFormat = TextureFormat::Depth32Float;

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
    /// Counts each time the atlas grew: what was bound of it before is bound to textures it no
    /// longer draws from.
    pub grown: u64,
    bake_depth: Texture,
    _held: Taken,
}

/// The textures of the impostor atlas.
pub static IMPOSTORS: Pool = Pool::new("impostor atlas", Held::Gpu);

/// The bytes the atlas's three textures take together for a model.
const LAYER_BYTES: u64 = (ATLAS_PIXELS as u64) * (ATLAS_PIXELS as u64) * 7;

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
                usage: TextureUsages::RENDER_ATTACHMENT
                    | TextureUsages::TEXTURE_BINDING
                    | TextureUsages::COPY_SRC
                    | TextureUsages::COPY_DST,
                view_formats: &[],
            })
        };
        let albedo = texture("impostor albedo", ALBEDO_FORMAT);
        let normal = texture("impostor normals", NORMAL_FORMAT);
        let depth = texture("impostor depths", DEPTH_FORMAT);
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
            bake_depth: device.create_texture(&TextureDescriptor {
                label: Some("impostor bake depth"),
                size: Extent3d {
                    width: ATLAS_PIXELS,
                    height: ATLAS_PIXELS,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format: BAKE_DEPTH,
                usage: TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            }),
        }
    }

    /// Grows the room by [`LAYERS_STEP`], as far as the device lets a texture go, every atlas
    /// held staying in its layer. Says whether there is more room now.
    fn grow(&mut self, device: &RenderDevice, queue: &RenderQueue) -> bool {
        let held = self.layers.slots();
        let room = (held + LAYERS_STEP).min(device.limits().max_texture_array_layers);
        if room <= held {
            return false;
        }
        let grown = AtlasTextures::holding(device, room);
        let mut encoder = device.create_command_encoder(&CommandEncoderDescriptor {
            label: Some("impostor atlas grown"),
        });
        for (from, to) in [
            (&self.albedo, &grown.albedo),
            (&self.normal, &grown.normal),
            (&self.depth, &grown.depth),
        ] {
            encoder.copy_texture_to_texture(
                from.as_image_copy(),
                to.as_image_copy(),
                Extent3d {
                    width: ATLAS_PIXELS,
                    height: ATLAS_PIXELS,
                    depth_or_array_layers: held,
                },
            );
        }
        queue.submit([encoder.finish()]);
        debug!("impostor atlas grown from {held} layers to {room}");
        self.albedo = grown.albedo;
        self.normal = grown.normal;
        self.depth = grown.depth;
        self.albedo_view = grown.albedo_view;
        self.normal_view = grown.normal_view;
        self.depth_view = grown.depth_view;
        self.layers.grow(room);
        self._held = IMPOSTORS.hold(u64::from(room) * LAYER_BYTES);
        self.grown += 1;
        true
    }

    /// Writes `texels` into `layer`.
    pub fn write(&self, queue: &RenderQueue, layer: u32, texels: &ImpostorTexels) {
        for (texture, bytes, texel_bytes) in [
            (&self.albedo, &texels.albedo, ALBEDO_BYTES),
            (&self.normal, &texels.normal, NORMAL_BYTES),
            (&self.depth, &texels.depth, DEPTH_BYTES),
        ] {
            queue.write_texture(
                layer_copy(texture, layer),
                bytes,
                TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(ATLAS_PIXELS * texel_bytes as u32),
                    rows_per_image: Some(ATLAS_PIXELS),
                },
                layer_size(),
            );
        }
    }

    /// The attachments a bake into `layer` draws to.
    pub(super) fn bake_targets(&self, layer: u32) -> BakeTargets {
        BakeTargets {
            color: [
                layer_view(&self.albedo, layer),
                layer_view(&self.normal, layer),
                layer_view(&self.depth, layer),
            ],
            depth: layer_view(&self.bake_depth, 0),
        }
    }
}

/// A layer's albedo, normal and depth, and the depth buffer the bake sorts by.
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
/// where its square lies in the layer as an offset and a scale of its clip space.
#[derive(ShaderType, Clone, Copy, Debug)]
pub(super) struct BakeCell {
    clip_from_model: Mat4,
    seen: Vec4,
    right: Vec4,
    up: Vec4,
    place: Vec4,
}

/// Every cell of an atlas framed by `frame`, in the order the bake draws them as instances.
pub(super) fn bake_cells(frame: ImpostorFrame) -> Vec<BakeCell> {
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
                    0.0,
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

/// A layer's texels on their way back from the GPU, to be spread and kept in a file.
pub struct Readback {
    pub key: AtlasKey,
    buffer: Buffer,
    mapped: Option<Arc<Mutex<Option<bool>>>>,
}

impl Readback {
    /// Copies `layer`'s texels into a buffer to read once the GPU has written them.
    pub fn of(
        device: &RenderDevice,
        encoder: &mut CommandEncoder,
        atlas: &ImpostorAtlas,
        layer: u32,
        key: AtlasKey,
    ) -> Readback {
        let buffer = device.create_buffer(&BufferDescriptor {
            label: Some("impostor readback"),
            size: ImpostorHeader::current().texel_bytes() as u64,
            usage: BufferUsages::MAP_READ | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut offset = 0;
        for (texture, texel_bytes) in [
            (&atlas.albedo, ALBEDO_BYTES),
            (&atlas.normal, NORMAL_BYTES),
            (&atlas.depth, DEPTH_BYTES),
        ] {
            encoder.copy_texture_to_buffer(
                layer_copy(texture, layer),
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
        let bytes = self.buffer.slice(..).get_mapped_range().ok()?.to_vec();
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
