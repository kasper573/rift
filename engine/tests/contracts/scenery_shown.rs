//! What a scenery shows, told from what it hands the world to draw: the props, copies and blades
//! it sends the GPU, each with the materials it is dressed in, the ground and the sheets over it,
//! and all that stands under its root. Two sceneries of one world that show alike are told alike,
//! however either came to stand.

use std::any::TypeId;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Debug;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use bevy::anti_alias::smaa::Smaa;
use bevy::anti_alias::taa::TemporalAntiAliasing;
use bevy::app::Propagate;
use bevy::camera::visibility::RenderLayers;
use bevy::camera::{CameraMainTextureUsages, RenderTarget};
use bevy::core_pipeline::tonemapping::{DebandDither, Tonemapping};
use bevy::gltf::{Gltf, GltfMaterialName, GltfMesh};
use bevy::light::atmosphere::{Atmosphere, ScatteringMedium};
use bevy::light::{
    CascadeShadowConfig, DirectionalLightTexture, FogVolume, ShadowFilteringMethod, SunDisk,
    VolumetricFog, VolumetricLight,
};
use bevy::pbr::{AtmosphereSettings, ScreenSpaceAmbientOcclusion, ScreenSpaceTransmission};
use bevy::post_process::bloom::Bloom;
use bevy::prelude::*;
use bevy::render::camera::MipBias;
use bevy::render::view::ColorGrading;
use bevy::shader::Shader;
use bevy::world_serialization::WorldAssetRoot;
use engine::core::ground::{HousedIn, PaintNames};
use engine::core::math::Pos;
use engine::core::render::camera::WorldPicture;
use engine::core::render::world::air::FlatAir;
use engine::core::render::world::backdrop::BackdropMaterial;
use engine::core::render::world::cover::CoverMaterial;
use engine::core::render::world::gpu::arena::{
    ChunkContents, DressedProp, Housed, InstanceChange, InstanceChanges, InstanceRecord, ModelKey,
    PropArena, PropInChunk, SlabRecord,
};
use engine::core::render::world::gpu::clipmap::{
    ClipmapLayout, ClipmapShown, ClipmapTexture, ClipmapWrite, GroundClipmap, PieceTold,
    ShownLevel, TexelWrite, WINDOW_PIECES,
};
use engine::core::render::world::gpu::draw::{GroundDraw, SheetOver};
use engine::core::render::world::gpu::grass::{
    GrassCell, GrassChange, GrassChanges, GrassPiece, GrassPieceKey, GrassPieces, SownCell,
};
use engine::core::render::world::haze::{Haze, HazeSky};
use engine::core::render::world::lights::Shine;
use engine::core::render::world::liquid::LiquidMaterial;
use engine::core::render::world::material::{self, MaterialLook, SceneLooks, WorldMaterial};
use engine::core::render::world::opacity::Opacity;
use engine::core::render::world::sky_picture::SkyPicture;

use engine::core::vfx::render::SiteExtent;
use engine::core::vfx::standing::StandingVfx;
use engine::systems::area::Area;
use engine::systems::area::heavens::{RainMaterial, SkyMaterial};
use engine::systems::area::scenery::{self, Scenery, ShowsProp};
use engine::systems::liquid::ripples::RippleSpot;

/// What a scenery shows, each thing as it is told, with how many are told so.
#[derive(Clone, PartialEq, Eq)]
pub struct Shown(BTreeMap<String, usize>);

impl Shown {
    /// What only one of the two shows, or shows more of: nothing where they show alike.
    pub fn apart(&self, other: &Shown) -> Vec<String> {
        let more = |of: &Shown, than: &Shown, whose: &str| -> Vec<String> {
            (of.0.iter())
                .filter_map(|(told, many)| {
                    let more = many.saturating_sub(than.0.get(told).copied().unwrap_or_default());
                    (more > 0).then(|| format!("{whose} ×{more}: {told}"))
                })
                .take(MOST_TOLD)
                .collect()
        };
        let mut apart = more(self, other, "only here");
        apart.extend(more(other, self, "only there"));
        apart
    }
}

impl Shown {
    /// Whether a prop is drawn standing at `east` and `south`.
    pub fn stands_at(&self, east: f64, south: f64) -> bool {
        let at = format!(" at {east}, {south} up ");
        self.0.keys().any(|told| told.contains(&at))
    }
}

const MOST_TOLD: usize = 6;

/// What the sceneries of a world have handed the GPU so far, as the render world would hold it.
#[derive(Default)]
pub struct HandedOver {
    arenas: HashMap<Entity, Arena>,
    grass: HashMap<Entity, Grass>,
    grounds: HashMap<Entity, Ground>,
}

/// A piece of the ground: its level, and its place in it.
pub type GroundPiece = (u8, (i64, i64));

/// Which byte of a texel of the ground's surface names the look it is drawn in.
const LOOK_BYTE: usize = 6;

/// The layers of the ground's textures, each row by row of texels.
#[derive(Default)]
struct Ground(HashMap<(ClipmapTexture, u32), Vec<u8>>);

#[derive(Default)]
struct Arena {
    slab: Vec<u8>,
    chunks: HashMap<u64, Chunk>,
    dressed: HashMap<u32, Arc<DressedProp>>,
}

struct Chunk {
    offset: u64,
    instances: u32,
    contents: Arc<ChunkContents>,
    shown: bool,
}

#[derive(Default)]
struct Grass {
    pieces: Arc<GrassPieces>,
    cells: HashMap<(GrassPieceKey, GrassCell), Arc<SownCell>>,
}

/// The area a scenery stands, which tells its buildings apart whatever they go by.
#[derive(Resource)]
struct StandingArea(Arc<Area>);

impl HandedOver {
    /// Has the sceneries `app` comes to stand hand what they draw over, with no render world there
    /// to take it.
    pub fn of(app: &mut App) -> HandedOver {
        app.init_resource::<InstanceChanges>()
            .init_resource::<GrassChanges>();
        HandedOver::default()
    }

    /// What each piece of `stood`'s ground is drawn in now: the look of each of its samples.
    pub fn painted(&mut self, app: &mut App, stood: Scenery) -> BTreeMap<GroundPiece, u64> {
        self.take(app);
        let world = app.world();
        let ground = self.grounds.get(&stood.terrain);
        let drawn = (world.get(stood.terrain)).zip(world.get(stood.terrain));
        ground
            .zip(drawn)
            .map_or_else(BTreeMap::new, |(ground, (clipmap, draw))| {
                ground.painted(clipmap, &looks(world, draw))
            })
    }

    /// What each piece of `stood`'s ground holds now of the canopy over it.
    pub fn canopy(&mut self, app: &mut App, stood: Scenery) -> BTreeMap<GroundPiece, u64> {
        self.take(app);
        let ground = self.grounds.get(&stood.terrain).expect("ground laid");
        let clipmap = app
            .world()
            .get(stood.terrain)
            .expect("the ground's clipmap");
        ground.told_of(clipmap, |texture, texels| match texture {
            ClipmapTexture::Canopy | ClipmapTexture::CanopyProps => Some(hashed(texels)),
            ClipmapTexture::Heights | ClipmapTexture::Surface => None,
        })
    }

    /// What `stood` shows now, and what `camera`, lit by it, does.
    pub fn shown(&mut self, app: &mut App, stood: Scenery, camera: Entity) -> Shown {
        self.take(app);
        let area = scenery::standing_of(app.world(), stood).expect("an area it stands");
        let area = StandingArea(area.clone());
        app.insert_resource(area);
        let world = app.world();
        let mut told = Vec::new();
        if let Some(arena) = self.arenas.get(&stood.root) {
            arena.tell(world, stood, &mut told);
        }
        if let Some(grass) = self.grass.get(&stood.terrain) {
            let draw = world.get(stood.terrain).expect("the ground's draw");
            grass.tell(world, &looks(world, draw), &mut told);
        }
        if let (Some(ground), Some(clipmap)) = (
            self.grounds.get(&stood.terrain),
            world.get::<GroundClipmap>(stood.terrain),
        ) {
            let draw = world.get(stood.terrain).expect("the ground's draw");
            ground.tell(clipmap, &looks(world, draw), &mut told);
        }
        told.extend(scenery::told(world, stood, testkit::off()));
        told.push(entity(world, stood.root));
        told.push(entity(world, camera));
        let mut counted = BTreeMap::new();
        for told in told {
            *counted.entry(told).or_default() += 1;
        }
        Shown(counted)
    }

    fn take(&mut self, app: &mut App) {
        let world = app.world_mut();
        for (scenery, change) in std::mem::take(&mut world.resource_mut::<InstanceChanges>().0) {
            self.arenas.entry(scenery).or_default().take(change);
        }
        for (terrain, change) in std::mem::take(&mut world.resource_mut::<GrassChanges>().0) {
            self.grass.entry(terrain).or_default().take(change);
        }
        let mut clipmaps = world.query::<(Entity, &mut GroundClipmap)>();
        for (terrain, mut clipmap) in clipmaps.iter_mut(world) {
            let layout = clipmap.layout();
            for write in clipmap.bypass_change_detection().take_writes() {
                let ground = self.grounds.entry(terrain).or_default();
                ground.write(layout.expect("the ground laid"), write);
            }
        }
    }
}

impl Ground {
    fn write(&mut self, layout: ClipmapLayout, write: ClipmapWrite) {
        let TexelWrite {
            texture,
            layer,
            origin,
            size,
            bytes,
        } = match write {
            ClipmapWrite::Lay(_) => return self.0.clear(),
            ClipmapWrite::Texels(write) => write,
        };
        let (side, texel) = (texture.side(layout) as usize, texture.texel_bytes());
        let held = (self.0.entry((texture, layer))).or_insert_with(|| vec![0; side * side * texel]);
        let across = size.0 as usize * texel;
        for (row, bytes) in bytes.chunks(across).enumerate() {
            let at = ((origin.1 as usize + row) * side + origin.0 as usize) * texel;
            held[at..at + across].copy_from_slice(bytes);
        }
    }

    /// The look of each sample of each piece drawn of the ground.
    fn painted(&self, clipmap: &GroundClipmap, looks: &[u64]) -> BTreeMap<GroundPiece, u64> {
        self.told_of(clipmap, |texture, texels| {
            let look = |texel: &&[u8]| look_of(texel, looks);
            (texture == ClipmapTexture::Surface)
                .then(|| hashed(&texels.iter().map(look).collect::<Vec<u64>>()))
        })
    }

    /// Each piece drawn of the ground, by what `tells` of the texels each layer holds of it.
    fn told_of(
        &self,
        clipmap: &GroundClipmap,
        tells: impl Fn(ClipmapTexture, &[&[u8]]) -> Option<u64>,
    ) -> BTreeMap<GroundPiece, u64> {
        let layout = clipmap.shown().layout.expect("the ground laid");
        let mut told_of = BTreeMap::new();
        for shown in &clipmap.shown().levels {
            for (at, _) in shown.pieces.iter() {
                let mut told: Vec<(u32, u64)> = self
                    .texels(layout, shown.level, at)
                    .filter_map(|(texture, layer, texels)| Some((layer, tells(texture, &texels)?)))
                    .collect();
                told.sort_unstable();
                told_of.insert((shown.level, at), hashed(&told));
            }
        }
        told_of
    }

    /// The texels each layer of `level` holds of its piece at `column`, `row`.
    fn texels(
        &self,
        layout: ClipmapLayout,
        level: u8,
        (column, row): (i64, i64),
    ) -> impl Iterator<Item = (ClipmapTexture, u32, Vec<&[u8]>)> {
        let of_level = move |texture: ClipmapTexture, layer: u32| {
            layer / (texture.layers(layout) / u32::from(layout.levels)).max(1) == u32::from(level)
        };
        (self.0.iter())
            .filter(move |((texture, layer), _)| of_level(*texture, *layer))
            .map(move |((texture, layer), texels)| {
                let side = texture.side(layout) as i64;
                let wide = side / i64::from(WINDOW_PIECES);
                let texel = texture.texel_bytes();
                let (left, top) = (
                    (column * wide).rem_euclid(side),
                    (row * wide).rem_euclid(side),
                );
                let rows = (top..top + wide).flat_map(|row| {
                    let at = (row * side + left) as usize * texel;
                    texels[at..at + wide as usize * texel].chunks(texel)
                });
                (*texture, *layer, rows.collect())
            })
    }

    /// Tells what is drawn of the ground piece by piece, each by all its layers hold of it.
    fn tell(&self, clipmap: &GroundClipmap, looks: &[u64], told: &mut Vec<String>) {
        let ClipmapShown {
            layout,
            levels,
            highest,
        } = &**clipmap.shown();
        let layout = layout.expect("the ground laid");
        told.push(format!("ground of {layout:?} no higher than {highest}"));
        for shown in levels {
            let ShownLevel {
                level,
                morphs,
                drawn,
                held,
                pieces,
            } = shown;
            told.push(format!(
                "ground {level}: {drawn:?} of {held:?} to {morphs:?}"
            ));
            for ((column, row), piece) in pieces.iter() {
                let drawn_in = |names: &PaintNames| -> BTreeSet<u64> {
                    let rows = (0u8..).zip(looks);
                    let named = rows.filter(|(row, _)| names.contains(*row));
                    named.map(|(_, look)| *look).collect()
                };
                let PieceTold {
                    low,
                    high,
                    looks: painted_in,
                    liquids,
                    // Which readings of the ground it is of tells of when it was read.
                    read: _,
                    morphs_onto: _,
                } = piece;
                let mut layers: Vec<String> = self
                    .texels(layout, *level, (column, row))
                    .map(|(texture, layer, texels)| {
                        let holds: Vec<(Vec<u8>, Option<u64>)> = (texels.iter())
                            .map(|texel| match texture {
                                ClipmapTexture::Surface => {
                                    let mut laid = texel.to_vec();
                                    laid.remove(LOOK_BYTE);
                                    (laid, Some(look_of(texel, looks)))
                                }
                                _ => (texel.to_vec(), None),
                            })
                            .collect();
                        format!("{texture:?} {layer} {:x}", hashed(&holds))
                    })
                    .collect();
                layers.sort_unstable();
                told.push(format!(
                    "ground {level} at {column}, {row}: {low} to {high} of {:x?} under \
                     {liquids:?}: {layers:?}",
                    drawn_in(painted_in)
                ));
            }
        }
    }
}

impl Arena {
    fn take(&mut self, change: InstanceChange) {
        match change {
            InstanceChange::Placed {
                chunk,
                offset,
                bytes,
                instances,
                contents,
                shown,
                ..
            } => {
                self.write(offset, &bytes);
                let placed = Chunk {
                    offset,
                    instances,
                    contents,
                    shown,
                };
                self.chunks.insert(chunk, placed);
            }
            InstanceChange::Shown { chunk } => {
                // One that holds nothing was never placed.
                if let Some(chunk) = self.chunks.get_mut(&chunk) {
                    chunk.shown = true;
                }
            }
            InstanceChange::Moved { offset, bytes, .. } => self.write(offset, &bytes),
            InstanceChange::Removed { chunk } => {
                self.chunks.remove(&chunk);
            }
            InstanceChange::Dressed { prop, dressed } => {
                self.dressed.insert(prop, dressed);
            }
            InstanceChange::Undressed { prop } => {
                self.dressed.remove(&prop);
            }
            InstanceChange::Dropped => *self = Arena::default(),
        }
    }

    fn write(&mut self, offset: u64, bytes: &[u8]) {
        let (from, to) = (offset as usize, offset as usize + bytes.len());
        if self.slab.len() < to {
            self.slab.resize(to, 0);
        }
        self.slab[from..to].copy_from_slice(bytes);
    }

    fn tell(&self, world: &World, stood: Scenery, told: &mut Vec<String>) {
        let area = &world.resource::<StandingArea>().0;
        let arena: &PropArena = world.get(stood.root).expect("its arena");
        let parts: HashMap<u32, String> = (area.pieces())
            .map(|piece| {
                let part = format!("{:?}", area.told_housed(piece.housed));
                (arena.numbers.housed(piece.housed).bits(), part)
            })
            .chain([(Housed::NOWHERE.bits(), "nowhere".to_owned())])
            .collect();
        for chunk in self.chunks.values().filter(|chunk| chunk.shown) {
            let drawn: HashMap<u32, u64> = (chunk.contents.props.iter())
                .map(|&PropInChunk { prop, model, .. }| {
                    let dress = self.dressed.get(&prop);
                    let dress = dress.map_or("bare".to_owned(), |dress| dressed(world, dress));
                    let drawn = format!("drawn as {} in {dress}", model_of(world, model));
                    let hash = hashed(&drawn);
                    told.push(format!("{hash:x}: {drawn}"));
                    (prop, hash)
                })
                .collect();
            let first = (chunk.offset / InstanceRecord::BYTES) as u32;
            for instance in first..first + chunk.instances {
                let at = u64::from(instance) * InstanceRecord::BYTES;
                let bytes = &self.slab[at as usize..(at + InstanceRecord::BYTES) as usize];
                let record: SlabRecord = bytemuck::pod_read_unaligned(bytes);
                if record.scale == 0.0 {
                    continue;
                }
                let [east, up, south] = record.position;
                let corner = chunk.contents.anchor;
                let at = Pos::<engine::core::units::Meters>::new(
                    corner.x + f64::from(east),
                    corner.y + f64::from(south),
                );
                told.push(format!(
                    "{:x} at {}, {} up {up} turned {} sized {} leaning {:x} seeded {:x} housed \
                     in {} for {:?}",
                    drawn[&record.prop],
                    at.x,
                    at.y,
                    record.yaw,
                    record.scale,
                    record.lean,
                    record.seed,
                    parts[&record.housed],
                    scenery::origin_of(world, stood, instance),
                ));
            }
        }
        // Every chunk drawing a thing tells how it is drawn: once is enough.
        told.sort_unstable();
        told.dedup_by(|a, b| a == b && a.contains(": drawn as "));
    }
}

impl Grass {
    fn take(&mut self, change: GrassChange) {
        match change {
            GrassChange::Pieces(pieces) => {
                self.cells
                    .retain(|(piece, _), _| pieces.contains_key(piece));
                self.pieces = pieces;
            }
            GrassChange::Grown { piece, sown, .. } => {
                self.cells.insert((piece, sown.ground.cell), sown);
            }
            GrassChange::Cut { piece, cell } => {
                self.cells.remove(&(piece, cell));
            }
            GrassChange::Thinned(_) => {}
            GrassChange::Dropped => *self = Grass::default(),
        }
    }

    fn tell(&self, world: &World, looks: &[u64], told: &mut Vec<String>) {
        let of = |key: &GrassPieceKey| (looks[usize::from(key.look)], key.nth);
        for piece in self.pieces.values() {
            let GrassPiece {
                key,
                terrain,
                piece,
                seed,
                per_square_meter,
                size,
                color,
                shape,
                material,
            } = piece;
            told.push(format!(
                "blades {:x?} on {terrain}: {piece} {seed} {per_square_meter} {size:?} {color:?} \
                 {shape:?} in {}",
                of(key),
                cover_material(world, material)
            ));
        }
        for ((piece, cell), sown) in &self.cells {
            let sown = (sown.blades, hashed(&format!("{sown:?}")));
            told.push(format!("blades {:x?} over {cell:?}: {sown:x?}", of(piece)));
        }
    }
}

/// What stands at `entity`, with all that hangs under it: whatever it holds, told by what
/// [`teller_of`] tells of it, or by name where that says all there is.
fn entity(world: &World, entity: Entity) -> String {
    let held = world.inspect_entity(entity).into_iter().flatten();
    let mut told: Vec<String> = held
        .filter_map(|(_, held)| {
            let name = held.name().shortname().to_string();
            if WORKED_OUT.contains(&&*name) {
                return None;
            }
            let told = match held.type_id().and_then(teller_of) {
                Some(tell) => tell(world, entity).unwrap_or_default(),
                None => {
                    assert_eq!(held.layout().size(), 0, "nothing tells what a {name} holds");
                    String::new()
                }
            };
            Some(format!("{name} {told}"))
        })
        .collect();
    told.sort_unstable();
    let mut under: Vec<String> = (world.get::<Children>(entity).into_iter().flatten())
        .map(|child| self::entity(world, *child))
        .collect();
    under.sort_unstable();
    format!("{} [{}]", told.join(" | "), under.join(", "))
}

/// What the world works out each frame from the rest an entity holds and where the eye is, and what
/// is told otherwise.
const WORKED_OUT: &[&str] = &[
    "Aabb",
    "Cascades",
    "CascadeGrids",
    "CascadesFrusta",
    "CascadesVisibleEntities",
    "ChildOf",
    "Children",
    "CubemapFrusta",
    "CubemapVisibleEntities",
    "Frustum",
    "GlobalTransform",
    "Inherited<RenderLayers>",
    "InheritedVisibility",
    "PreviousGlobalTransform",
    "PreviousViewData",
    "ShadowReach",
    "TemporalJitter",
    "TransformTreeChanged",
    "ViewVisibility",
    "VisibilityClass",
    "VisibleEntities",
    "WorldInstance",
    // Told by what the layers of the ground hold.
    "GroundClipmap",
    "PicturePlaces",
    // How far what follows the sky has come after it.
    "HeavensBuffer",
    "Moistened",
    "PaintedHeavens",
    "Repainted",
    "SkyCameraRest",
    // What the sky's light is worked out with, whose strength the light itself tells.
    "AtmosphereEnvironmentMap",
    "AtmosphereEnvironmentMapLight",
    "GeneratedEnvironmentMapLight",
    "SkyLight",
    // Told among what the scenery holds.
    "SkyEffects",
    "SkyLit",
];

type Teller = fn(&World, Entity) -> Option<String>;

fn teller_of(component: TypeId) -> Option<Teller> {
    fn debug<C: Component + Debug>(world: &World, entity: Entity) -> Option<String> {
        Some(format!("{:?}", world.get::<C>(entity)?))
    }
    fn debugs<C: Component + Debug>() -> (TypeId, Teller) {
        (TypeId::of::<C>(), debug::<C>)
    }
    fn told<C: Component>(tell: Teller) -> (TypeId, Teller) {
        (TypeId::of::<C>(), tell)
    }
    /// By what the engine it comes with reflects of it.
    fn reflected<C: Component + PartialReflect>(world: &World, entity: Entity) -> Option<String> {
        let held: &dyn PartialReflect = world.get::<C>(entity)?;
        Some(format!("{held:?}"))
    }
    fn reflects<C: Component + PartialReflect>() -> (TypeId, Teller) {
        (TypeId::of::<C>(), reflected::<C>)
    }
    fn picture<C: Component>(
        world: &World,
        entity: Entity,
        of: impl Fn(&C) -> &Handle<Image>,
    ) -> Option<String> {
        Some(image(world, of(world.get(entity)?)))
    }
    let tellers = [
        debugs::<RenderLayers>(),
        debugs::<Opacity>(),
        reflects::<GltfMaterialName>(),
        told::<SceneLooks>(|world, entity| {
            let SceneLooks(looks) = world.get(entity)?;
            let looks: Vec<String> = looks.iter().map(|look| looked(world, look)).collect();
            Some(format!("{looks:?}"))
        }),
        told::<WorldAssetRoot>(|world, entity| {
            let WorldAssetRoot(model) = world.get(entity)?;
            Some(format!(
                "{:?}",
                world.resource::<AssetServer>().get_path(model)
            ))
        }),
        told::<MeshMaterial3d<WorldMaterial>>(|world, entity| {
            let material: &MeshMaterial3d<WorldMaterial> = world.get(entity)?;
            Some(untyped_material(world, &material.0.clone().untyped()))
        }),
        debugs::<CascadeShadowConfig>(),
        told::<Atmosphere>(|world, entity| {
            let Atmosphere {
                inner_radius,
                outer_radius,
                ground_albedo,
                medium,
            } = world.get(entity)?;
            let medium = world.resource::<Assets<ScatteringMedium>>().get(medium)?;
            let terms: Vec<(Vec3, Vec3)> = (medium.terms.iter())
                .map(|term| (term.absorption, term.scattering))
                .collect();
            Some(format!(
                "{inner_radius} {outer_radius} {ground_albedo} of {terms:?}"
            ))
        }),
        reflects::<AtmosphereSettings>(),
        reflects::<Camera>(),
        reflects::<Camera3d>(),
        reflects::<CameraMainTextureUsages>(),
        reflects::<Bloom>(),
        reflects::<ColorGrading>(),
        reflects::<MipBias>(),
        reflects::<ScreenSpaceAmbientOcclusion>(),
        reflects::<ShadowFilteringMethod>(),
        reflects::<Smaa>(),
        reflects::<TemporalAntiAliasing>(),
        reflects::<VolumetricFog>(),
        told::<WorldPicture>(|world, entity| {
            let WorldPicture(grade) = world.get(entity)?;
            Some(format!("{grade:?}"))
        }),
        reflects::<DebandDither>(),
        reflects::<Msaa>(),
        reflects::<Projection>(),
        reflects::<ScreenSpaceTransmission>(),
        told::<SunDisk>(|world, entity| {
            let SunDisk {
                angular_size,
                intensity,
            } = world.get(entity)?;
            Some(format!("{angular_size} {intensity}"))
        }),
        reflects::<Tonemapping>(),
        reflects::<VolumetricLight>(),
        told::<Propagate<RenderLayers>>(|world, entity| {
            let Propagate(layers) = world.get::<Propagate<RenderLayers>>(entity)?;
            Some(format!("{layers:?}"))
        }),
        told::<FogVolume>(|world, entity| {
            let fog = FogVolume {
                density_texture: None,
                ..world.get::<FogVolume>(entity)?.clone()
            };
            let fog: &dyn PartialReflect = &fog;
            Some(format!("{fog:?}"))
        }),
        told::<DirectionalLightTexture>(|world, entity| {
            picture::<DirectionalLightTexture>(world, entity, |light| &light.image)
        }),
        told::<SkyPicture>(|world, entity| picture::<SkyPicture>(world, entity, |sky| &sky.image)),
        told::<RenderTarget>(|world, entity| {
            let target = world.get::<RenderTarget>(entity)?;
            Some(image(world, &target.as_image()?.clone()))
        }),
        told::<MeshMaterial3d<BackdropMaterial>>(|_, _| Some("the backdrop".to_owned())),
        told::<AmbientLight>(|world, entity| {
            let light = world.get::<AmbientLight>(entity)?;
            Some(format!("{:?} {}", light.color, light.brightness))
        }),
        told::<EnvironmentMapLight>(|world, entity| {
            Some(
                world
                    .get::<EnvironmentMapLight>(entity)?
                    .intensity
                    .to_string(),
            )
        }),
        told::<FlatAir>(|world, entity| {
            let FlatAir { from, air } = world.get(entity)?;
            let stand =
                world.get::<Camera>(*from).is_some() && world.get::<Atmosphere>(*air).is_some();
            Some(format!("of a sky that stands: {stand}"))
        }),
        debugs::<Haze>(),
        told::<HazeSky>(|world, entity| {
            let HazeSky(picture) = world.get(entity)?;
            Some(image(world, picture))
        }),
        debugs::<Name>(),
        debugs::<Transform>(),
        debugs::<Visibility>(),
        debugs::<SiteExtent>(),
        told::<HousedIn>(|world, entity| {
            let housed: &HousedIn = world.get(entity)?;
            let area = &world.resource::<StandingArea>().0;
            Some(format!("{:?}", area.told_housed(Some(*housed))))
        }),
        debugs::<RippleSpot>(),
        debugs::<ShowsProp>(),
        debugs::<StandingVfx>(),
        debugs::<DirectionalLight>(),
        told::<GroundDraw>(|world, entity| Some(ground(world, world.get(entity)?))),
        told::<PropArena>(|world, entity| {
            // Its buildings' numbers are told by what is housed in them.
            let PropArena { floor, numbers: _ } = world.get(entity)?;
            Some(format!("props over ground no lower than {floor:?}"))
        }),
        told::<Shine>(|world, entity| {
            // Each lamp flickers from a moment of its own.
            let shine = Shine {
                phase: 0.0,
                ..*world.get(entity)?
            };
            Some(format!("{shine:?}"))
        }),
        told::<PointLight>(|world, entity| {
            // How bright it is now is as it flickers.
            let light: &PointLight = world.get(entity)?;
            Some(format!("{:?} {}", light.color, light.range))
        }),
        told::<Mesh3d>(|world, entity| {
            let mesh: &Mesh3d = world.get(entity)?;
            let mesh = world.resource::<Assets<Mesh>>().get(&mesh.0)?;
            Some(format!(
                "{} {:x}",
                mesh.count_vertices(),
                hashed(&vertices(mesh))
            ))
        }),
        told::<MeshMaterial3d<SkyMaterial>>(|world, entity| {
            let sky: &MeshMaterial3d<SkyMaterial> = world.get(entity)?;
            let sky = world.resource::<Assets<SkyMaterial>>().get(&sky.0)?;
            let shader = shader(world, &sky.shader);
            Some(format!("{:?} {shader} {}", sky.params, sky.picture))
        }),
        told::<MeshMaterial3d<RainMaterial>>(|world, entity| {
            let fall: &MeshMaterial3d<RainMaterial> = world.get(entity)?;
            let fall = world.resource::<Assets<RainMaterial>>().get(&fall.0)?;
            Some(format!("{:?} {}", fall.params, shader(world, &fall.shader)))
        }),
    ];
    tellers
        .into_iter()
        .find(|(of, _)| *of == component)
        .map(|(_, tell)| tell)
}

fn ground(world: &World, ground: &GroundDraw) -> String {
    let paint = &ground.paint;
    let looks = looks(world, ground);
    let mut sheets: Vec<String> = (ground.sheets.iter())
        .map(|sheet| {
            let over = match &sheet.over {
                SheetOver::Terrain(look) => format!("look {:x}", looks[usize::from(*look)]),
                SheetOver::Liquid { liquid, sky } => {
                    format!("liquid {liquid} mirroring {}", sky.is_some())
                }
            };
            let material = untyped_material(world, &sheet.material);
            format!("sheet over {over} {:?} in {material}", sheet.color)
        })
        .collect();
    sheets.sort_unstable();
    format!(
        "ground under {} {} {} under {sheets:?}",
        image(world, &paint.liquids),
        paint.roughness,
        paint.reflectance
    )
}

/// The look a texel of the ground's surface is drawn in.
fn look_of(texel: &[u8], looks: &[u64]) -> u64 {
    looks[usize::from(texel[LOOK_BYTE])]
}

/// Each look the ground is drawn in, by its row: what is told of it, its picture by what that
/// shows rather than where it lies among those stacked with it, as grounds share a stack.
fn looks(world: &World, ground: &GroundDraw) -> Vec<u64> {
    let images = world.resource::<Assets<Image>>();
    let held = |picture: &Handle<Image>| images.get(picture).expect("the ground's picture");
    let (stack, told) = (held(&ground.paint.pictures), held(&ground.paint.layers));
    let stacked = stack.data.as_ref().expect("the pictures' pixels");
    let side = stacked.len() / stack.texture_descriptor.size.depth_or_array_layers as usize;
    let told: Vec<[f32; 4]> =
        bytemuck::pod_collect_to_vec(told.data.as_ref().expect("what is told of the terrains"));
    let rows = held(&ground.paint.layers).width() as usize;
    (0..rows)
        .map(|row| {
            let mut look: Vec<[f32; 4]> = told.iter().skip(row).step_by(rows).copied().collect();
            let picture = match std::mem::take(&mut look[1][0]) as usize {
                0 => None,
                place => Some(hashed(&stacked[place * side..(place + 1) * side])),
            };
            hashed(&format!("{look:?} showing {picture:x?}"))
        })
        .collect()
}

fn dressed(world: &World, dressed: &DressedProp) -> String {
    let DressedProp {
        materials,
        shadows,
        fades,
        overhang,
        moves,
        translucency,
        impostor,
        variety,
    } = dressed;
    let materials: Vec<String> = (materials.iter())
        .map(|material| untyped_material(world, material))
        .collect();
    format!(
        "{materials:?} {shadows:?} {fades} {overhang:?} {moves} {translucency} {impostor:?} {variety:?}"
    )
}

fn untyped_material(world: &World, handle: &UntypedHandle) -> String {
    if let Ok(cover) = handle.clone().try_typed::<CoverMaterial>() {
        return cover_material(world, &cover);
    }
    if let Ok(liquid) = handle.clone().try_typed::<LiquidMaterial>() {
        let liquid = world.resource::<Assets<LiquidMaterial>>().get(&liquid);
        let liquid = liquid.expect("the liquid's material");
        let look = &liquid.extension;
        return format!(
            "{} {:?} {:?} {}",
            standard(world, &liquid.base),
            look.site,
            look.params,
            shader(world, &look.shader)
        );
    }
    let looked = handle.clone().typed::<WorldMaterial>();
    let looked = world.resource::<Assets<WorldMaterial>>().get(&looked);
    let looked = looked.expect("the prop's material");
    let look = &looked.extension;
    let wear = [&look.wear_mask, &look.wear_mottle]
        .map(|picture| picture.as_ref().map(|picture| image(world, picture)));
    format!(
        "{} {:?} {:?} {wear:?} {:?} {:?}",
        standard(world, &looked.base),
        look.params,
        look.site,
        look.wear,
        look.shader.as_ref().map(|drawn_by| shader(world, drawn_by))
    )
}

fn looked(world: &World, look: &MaterialLook) -> String {
    let MaterialLook {
        material,
        color,
        normal,
        wear,
        shader,
        params,
        translucency,
        shadow,
    } = look;
    let picture = |of: &Handle<Image>| image(world, of);
    let [color, normal] = [color, normal].map(|of| of.as_ref().map(picture));
    let wear =
        (wear.as_ref()).map(|wear| (picture(&wear.mask), picture(&wear.mottle), wear.colors));
    let shader = shader
        .as_ref()
        .map(|drawn_by| self::shader(world, drawn_by));
    format!(
        "{material} {color:?} {normal:?} {wear:?} {shader:?} {params:?} {translucency} {shadow}"
    )
}

fn cover_material(world: &World, handle: &Handle<CoverMaterial>) -> String {
    let cover = world.resource::<Assets<CoverMaterial>>().get(handle);
    let cover = cover.expect("the cover's material");
    let look = &cover.extension;
    format!(
        "{} {:?} {:?} {:?} {}",
        standard(world, &cover.base),
        look.site,
        look.params,
        look.strewn,
        shader(world, &look.shader)
    )
}

fn standard(world: &World, base: &StandardMaterial) -> String {
    let pictures: Vec<String> = (material::textures(base))
        .map(|picture| image(world, picture))
        .collect();
    let plain = StandardMaterial {
        base_color_texture: None,
        emissive_texture: None,
        metallic_roughness_texture: None,
        normal_map_texture: None,
        occlusion_texture: None,
        ..base.clone()
    };
    format!("{:x} {pictures:?}", hashed(&format!("{plain:?}")))
}

fn image(world: &World, handle: &Handle<Image>) -> String {
    let image = world.resource::<Assets<Image>>().get(handle);
    image.map_or("no picture".to_owned(), |image| {
        let holds = image.data.as_ref().map(hashed);
        format!("{}×{} {holds:x?}", image.width(), image.height())
    })
}

fn shader(world: &World, handle: &Handle<Shader>) -> String {
    let shader = world.resource::<Assets<Shader>>().get(handle);
    let shader = shader.expect("the shader compiled");
    format!("shader {:x}", hashed(shader.source.as_str()))
}

fn model_of(world: &World, model: ModelKey) -> String {
    let file = |gltf: AssetId<Gltf>| {
        let path = world.resource::<AssetServer>().get_path(gltf);
        (path, shape_of(world, gltf))
    };
    match model {
        ModelKey::Whole(gltf) => format!("{:?}", file(gltf)),
        ModelKey::Cut(gltf, openings) => format!("{:?} cut {openings:x}", file(gltf)),
        ModelKey::Part(gltf, leaf, part) => format!("{part:?} by {leaf:?} of {:?}", file(gltf)),
        ModelKey::Made(made) => format!("built {made:x}"),
    }
}

/// The shape the file `gltf` was read from holds, once it is read.
fn shape_of(world: &World, gltf: AssetId<Gltf>) -> Option<u64> {
    let gltf = world.resource::<Assets<Gltf>>().get(gltf)?;
    let meshes = (gltf.meshes.iter())
        .map(|mesh| world.resource::<Assets<GltfMesh>>().get(mesh))
        .collect::<Option<Vec<_>>>()?;
    let pieces = meshes.iter().flat_map(|mesh| &mesh.primitives);
    let shapes = pieces
        .map(|piece| {
            world
                .resource::<Assets<Mesh>>()
                .get(&piece.mesh)
                .map(vertices)
        })
        .collect::<Option<Vec<_>>>()?;
    Some(hashed(&shapes))
}

fn vertices(mesh: &Mesh) -> Vec<u8> {
    let positions = mesh.attribute(Mesh::ATTRIBUTE_POSITION);
    positions.map_or_else(Vec::new, |positions| positions.get_bytes().to_vec())
}

fn hashed<T: Hash + ?Sized>(of: &T) -> u64 {
    let mut hasher = DefaultHasher::new();
    of.hash(&mut hasher);
    hasher.finish()
}
