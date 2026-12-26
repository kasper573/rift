//! What stands in a world for an area: its ground as coloured meshes of its chunks, the covers
//! its terrains grow, its props on the ground, its point lights, its sun, the sky its sun lights
//! and the air over it, every one a child of one root. The client stands the area the player is
//! in; the editor stands the area it edits, on render layers of its own, and both light it alike
//! for the hour. The ground stands whole, finer the nearer the view, and the covers, props and
//! lights stand within the view's reach alone, a few a frame through `SceneryPlugin` as the view
//! moves, the covers' copies in the GPU's arenas chunk by chunk and the props node by node of a
//! tree over the ground, wider and thinned the farther off the eye, so an area costs what the
//! view takes in, however far it stretches.

mod covers;
pub mod expand;
mod grass;
mod instances;
mod kinds;
mod plan;
mod props;
pub mod tree;

mod lids;
mod liquids;

pub use instances::{CANOPY, PICKING, STANDING_LOTS};
pub use kinds::{PropKindAsked, PropKinds};
pub use plan::{Eyes, Sight};
pub use props::{BuiltShown, ShowsBuilt, ShowsProp, compiled_looks, extent_of, play_effects};

use covers::Covers;
use grass::Grass;
use instances::Instances;
use plan::{Plan, Planner};

use std::collections::{BTreeMap, BTreeSet};
use std::f32::consts::PI;
use std::ops::Bound;
use std::sync::Arc;

use bevy::app::{Propagate, PropagateOver};
use bevy::camera::visibility::RenderLayers;
use bevy::ecs::component::Mutable;
use bevy::ecs::message::MessageCursor;
use bevy::light::atmosphere::ScatteringMedium;
use bevy::light::{FogVolume, SunDisk};
use bevy::platform::collections::{HashMap, HashSet};
use bevy::prelude::*;
use bevy::render::storage::ShaderBuffer;
use bevy::tasks::futures::check_ready;
use bevy::transform::TransformSystems;
use similar::DiffOp;
use similar::algorithms::{Capture, myers};

use super::heavens::{self, Heavens, HeavensBuffer, RainMaterial, SkyMaterial, SkyWeather};
use super::lighting::Grade;
use super::material::MaterialId;
use super::prop::{PropDef, PropLight};
use super::rain::RainField;
use super::shown_weather::{ShownWeather, ShownWeatherPlugin};
use super::terrain::{PieceShape, TerrainId};
use super::{
    Area, AreaLight, LaidFog, LaidModule, PlayedGround, PointLightDef, Weather, WeatherDef, Wind,
    tile_alike,
};
use crate::core::chunk::{Chunk, ChunkSpan};
use crate::core::content::{Content, ContentFile, FileHash, FileHashes, ImageRef};
use crate::core::ground::{Heightfield, HeldTiles, LiquidMap, LiquidSurface, PaintMap};
use crate::core::jobs::Handoff;
use crate::core::math::{Pos, Rect, Rgb, Rng, Size};
use crate::core::render::camera::{ShownStoreys, WorldPicture};
use crate::core::render::origin::{OriginFrame, OriginMoved, RenderOrigin};
use crate::core::render::present::AreaGrade;
use crate::core::render::sample::FrameWork;
use crate::core::render::transition::WorldViewSystems;
use crate::core::render::video::VideoPreferences;
use crate::core::render::world::RenderProgress;
use crate::core::render::world::SIGHT_LENGTHS;
use crate::core::render::world::air::FlatAir;
use crate::core::render::world::backdrop::{BackdropMaterial, backdrop};
use crate::core::render::world::clouds::{self, CLOUD_TILE, CloudCover, CloudDrift, CloudSheet};
use crate::core::render::world::gpu::arena::{Housed, PropArena, PropModels};
use crate::core::render::world::gpu::clearing::{self, Clearing};
use crate::core::render::world::gpu::clipmap::{ClipmapLayout, GroundClipmap, WINDOW_SAMPLES};
use crate::core::render::world::gpu::draw::{GroundDraw, SheetOver};
use crate::core::render::world::haze::{
    Haze, HazeBank, HazeLight, HazeSight, HazeSky, MAX_HAZE_BANKS,
};
use crate::core::render::world::lights::{self, Lamp};
use crate::core::render::world::liquid;
use crate::core::render::world::opacity::Opacity;
use crate::core::render::world::shine::MeshesTagged;
use crate::core::render::world::sky::SkyRest;
use crate::core::render::world::sky::{self, AirLight, Daylight, SkyAir, SkyLights, SunLight};
use crate::core::render::world::sky_picture::{self, Repainted, SkyPicture};
use crate::core::render::world::terrain::{self, GroundLayer};
use crate::core::render::world::{DRAWN_FRAMES_AFTER, frames_drawn};
use crate::core::render::{CameraRig, Look, View, camera};
use crate::core::spatial::SpatialIndex;
use crate::core::units::StoreyPos;
use crate::core::units::{Degrees, MeterSize, Meters};
use crate::core::vfx::board::ShaderBoardImage;
use crate::core::vfx::render as vfx_render;
use crate::core::vfx::shader::ShaderUse;
use crate::core::vfx::uniform::SiteUniform;
use crate::core::work::{self, Work, WorkKind, WorkStep, WorkTask};
use crate::systems::area::sky::SkyCondition;
use crate::systems::area::sky::SkyNow;
use crate::systems::build::Indoors;
use crate::systems::build::{Floor, WallRun};
use crate::systems::liquid::LiquidId;
use crate::systems::way::Way;

/// What a scenery stands for a sight planned.
pub static PLANNING: WorkKind = WorkKind::new("Planning scenery", WorkStep::Standing);
/// A scenery worked out anew after its area changed, keeping what it can of what stands.
pub static RESTANDING: WorkKind = WorkKind::new("Restanding scenery", WorkStep::Standing);
/// The ground's tiles a sight takes in read before its scenery stands on them.
pub static READING_TILES: WorkKind = WorkKind::new("Reading ground tiles", WorkStep::Loading);

/// An area's scenery as it stands in a world: everything hangs under `root`, the terrain mesh is
/// `terrain`, `sun` is the light that casts its shadows when the area has a sun, the sun by day
/// and the full moon by night, as it lands on the ground under the eye, `second` the other of
/// the two, which casts none, `atmosphere` the air over it, `sky` the dome its sky is painted on
/// when the area paints one, `sky_camera` the camera its air is worked out round the eye by under
/// an open sky, `air` the low air the sun's shafts show in, and `rain` and `snow` the shells its
/// rain and its snow fall on when its weather draws them under an open sky.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scenery {
    pub root: Entity,
    pub terrain: Entity,
    pub sun: Option<Entity>,
    pub second: Option<Entity>,
    pub atmosphere: Entity,
    pub sky: Option<Entity>,
    pub sky_camera: Option<SkyCamera>,
    pub air: Option<Entity>,
    pub rain: Option<Entity>,
    pub snow: Option<Entity>,
}

/// The camera an open sky's air is worked out round the eye by, which draws the sky's picture:
/// `sun` and `moon` the lights shining on the air from beyond it, as they stand above the air,
/// and `face` the face the sky is painted on in the picture, when the area paints its sky.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SkyCamera {
    pub camera: Entity,
    pub sun: Entity,
    pub moon: Entity,
    pub face: Option<Entity>,
}

/// Stands scenery as the view moves, a few pieces a frame, so the frames keep coming however much
/// the view takes in at once.
pub struct SceneryPlugin;

impl Plugin for SceneryPlugin {
    fn build(&self, app: &mut App) {
        crate::core::work::WorkPlugin::ensure(app);
        app.init_resource::<crate::core::render::RenderOrigin>();
        app.add_plugins(ShownWeatherPlugin)
            .init_resource::<TakenDown>()
            .init_resource::<Streams>()
            .init_resource::<ShownStoreys>()
            .init_resource::<PropKinds>()
            .add_systems(
                Update,
                (
                    regrow_grass.run_if(resource_changed::<VideoPreferences>),
                    take_in_replaced_models,
                    take_down,
                    resite,
                    stream,
                    kinds::work_out_kinds,
                    light_by_sky.run_if(resource_exists::<SkyNow>),
                    props::play_by_sky.run_if(resource_exists::<SkyNow>),
                )
                    .chain(),
            )
            // A tally tells the frame as it ends, so it counts a scenery any system of the frame
            // put up or turned an eye on.
            .add_systems(PostUpdate, report_standing)
            .add_systems(
                PostUpdate,
                renew_acting
                    .before(WorldViewSystems)
                    .run_if(resource_exists_and_changed::<Content>),
            )
            .add_systems(
                Update,
                (props::show_props, props::show_built).run_if(resource_exists::<Content>),
            )
            .add_systems(Update, props::lift_housed.after(stream))
            .add_systems(
                PostUpdate,
                props::clear_in_the_way
                    .after(clearing::aim_clearing)
                    .after(TransformSystems::Propagate)
                    .before(MeshesTagged)
                    .run_if(resource_exists::<Clearing>),
            );
    }
}

/// Stands `area` in the world on `layers`: its sun, sky and air at once, and its ground, covers,
/// props and lights as the view comes to them, for the sight [`view_from`] gives it.
pub fn spawn(
    world: &mut World,
    content: &Content,
    area: &Arc<Area>,
    layers: RenderLayers,
) -> Scenery {
    let heavens = HeavensBuffer::holding(&Heavens::clear(world.resource::<Look>()));
    let heavens = world.resource_mut::<Assets<ShaderBuffer>>().add(heavens);
    let root = world
        .spawn((
            OriginFrame,
            Transform::default(),
            Visibility::default(),
            Propagate(layers.clone()),
            HeavensBuffer(heavens),
        ))
        .id();
    let sun = area.light.sun.map(|sun| {
        let clouds = world.resource::<CloudSheet>().over_sun();
        world
            .spawn((
                lights::sun(sun.color.color(), 0.0, sun.elevation, sun.azimuth),
                clouds,
                ChildOf(root),
            ))
            .id()
    });
    let second = area.light.sun.map(|sun| {
        let unlit = SunLight {
            elevation: sun.elevation,
            azimuth: sun.azimuth,
            color: sun.color.color(),
            illuminance: 0.0,
        };
        world.spawn((lights::unshadowed(unlit), ChildOf(root))).id()
    });
    let look = *world.resource::<Look>();
    let atmosphere = sky::atmosphere(
        &mut world.resource_mut::<Assets<ScatteringMedium>>(),
        area.light.over(),
        area.light.scattering(0.0),
        &look.sky,
    );
    let atmosphere = world.spawn((atmosphere, ChildOf(root))).id();
    let mut dome = None;
    let mut sky_camera = None;
    let mut air = None;
    let mut rain = None;
    let mut snow = None;
    if area.light.over().is_air() {
        let still = sky::air(
            Rect::zero(),
            Meters(0.0),
            Meters(0.0),
            0.0,
            world.resource::<sky::AirShape>(),
            world.resource::<RenderOrigin>(),
        );
        air = Some(world.spawn((still, ChildOf(root))).id());
        dome = area
            .light
            .dome_drawn()
            .and_then(|look| spawn_dome(world, content, look, root));
        sky_camera = Some(spawn_sky_camera(world, dome, &layers, root));
        let far = world.resource_scope(|world, mut materials: Mut<Assets<BackdropMaterial>>| {
            backdrop(&mut world.resource_mut::<Assets<Mesh>>(), &mut materials)
        });
        world.spawn((far, ChildOf(root)));
        rain = area.weather.rain.as_ref().and_then(|rainfall| {
            spawn_fall(world, content, &rainfall.drawn_by, &rainfall.shells, root)
        });
        snow = area.weather.snow.as_ref().and_then(|snowfall| {
            spawn_fall(world, content, &snowfall.drawn_by, &snowfall.shells, root)
        });
    }
    let terrain = spawn_terrain(world, content, area, &look, root);
    let covers = Covers::new(world, content, area);
    let sky = sky_camera.and_then(|sky_camera| picture_of(world, sky_camera));
    let mut sheets = covers.sheets();
    sheets.extend(liquids::sheets(
        world,
        content,
        area,
        &area.liquids,
        sky.as_ref(),
    ));
    if let Some(mut draw) = world.get_mut::<GroundDraw>(terrain) {
        draw.sheets = sheets.into();
    }
    let grass = Grass::new(world, terrain, covers.grass());
    let work = world.resource::<Work>().clone();
    let planner = planner_of(&work, area);
    world.entity_mut(root).insert(PropArena {
        floor: area.heights.relief().lowest,
    });
    let streaming = Streaming {
        work,
        content: content.clone(),
        area: area.clone(),
        heights: area.heights.clone(),
        paint: area.paint.clone(),
        liquid: area.liquid.clone(),
        liquid_map: area.liquid_map.clone(),
        terrains: area.terrains.clone(),
        liquids: area.liquids.clone(),
        mirrored: sky,
        terrain,
        grass,
        instances: Instances::new(world, content, area, covers.copies()),
        planner,
        sight: None,
        seen: false,
        planning: None,
        plan: None,
        whole: false,
        stood_at: None,
        shown: false,
        shown_at: None,
        view: None,
        stood: Stood::default(),
        shortfalls: Shortfalls::default(),
        loading: HashMap::default(),
        worked_out: HashSet::default(),
        restanding: None,
    };
    world.resource_mut::<Streams>().0.insert(root, streaming);
    Scenery {
        root,
        terrain,
        sun,
        second,
        atmosphere,
        sky: dome,
        sky_camera,
        air,
        rain,
        snow,
    }
}

/// Tells the scenery the sight it stands for: the covers, props and lights within its reach, a
/// cover's pieces only where they span a pixel from the nearest its eyes may come; which props
/// each view shows, and how finely, the GPU works out frame by frame. The ground stands whole,
/// finer the nearer the ground the sight looks at. What stands follows over the frames.
pub fn view_from(world: &mut World, scenery: Scenery, sight: Sight) {
    world.resource_scope(|world, mut streams: Mut<Streams>| {
        let Some(streaming) = streams.bypass_change_detection().0.get_mut(&scenery.root) else {
            return;
        };
        let moved = streaming.sight != Some(sight);
        streaming.sight = Some(sight);
        streaming.seen = true;
        if !moved {
            return;
        }
        let nearest = nearest_ground(&sight, &streaming.heights);
        if let Some(mut clipmap) = world.get_mut::<GroundClipmap>(streaming.terrain) {
            clipmap.follow(sight.at, nearest);
            if ground_shortfall(&clipmap).any() {
                streaming.unsettle();
            }
        }
    });
}

/// Tells `scenery` where the bodies of its area stand, for its doors to swing out of their way.
pub fn bodies_stand(world: &mut World, scenery: Scenery, bodies: &[StoreyPos]) {
    world.resource_scope(|world, mut streams: Mut<Streams>| {
        if let Some(streaming) = streams.bypass_change_detection().0.get_mut(&scenery.root) {
            instances::swing_doors(world, streaming, scenery.root, bodies);
        }
    });
}

/// Tells `scenery` the view its sight is looked through now.
pub fn seen_through(world: &mut World, scenery: Scenery, view: View) {
    let mut streams = world.resource_mut::<Streams>();
    if let Some(streaming) = streams.bypass_change_detection().0.get_mut(&scenery.root) {
        streaming.view = Some(view);
    }
}

/// How near the ground any eye of `sight` may come: as high as they stand over the ground they
/// look at, less as far as the ground between rises over it. Eyes too low for it to matter how
/// the ground lies are as near as they stand high, and read nothing of the ground.
fn nearest_ground(sight: &Sight, heights: &Heightfield) -> Meters {
    let eyes = sight.eyes;
    let layout = ClipmapLayout::of(heights.size(), WINDOW_SAMPLES);
    if eyes.lowest < layout.coarsens_past() {
        return eyes.lowest;
    }
    let reach = eyes.farthest.0.max(eyes.lowest.0);
    let spacing = Meters(reach / f64::from(RISE_STEPS));
    let under = heights.height_at_spacing(sight.at, spacing).0;
    let steps = -RISE_STEPS..=RISE_STEPS;
    let rise = steps
        .clone()
        .flat_map(|row| steps.clone().map(move |column| (column, row)))
        .map(|(column, row)| {
            let at = Pos::new(
                sight.at.x + f64::from(column) * spacing.0,
                sight.at.y + f64::from(row) * spacing.0,
            );
            heights.height_at_spacing(at, spacing).0 - under
        })
        .fold(0.0, f64::max);
    Meters((eyes.lowest.0 - rise).max(0.0))
}

/// How many steps out each way from the ground a sight looks at the rise of the ground round it
/// is read, as far as its eyes may stand off.
const RISE_STEPS: i32 = 2;

/// Reaches the shadows of the scenery's sun as far as `camera` sees its ground as it is drawn,
/// which follows the view over the frames: told every frame the camera shows the scenery, and
/// cheap enough for each.
pub fn reach_shadows(world: &mut World, scenery: Scenery, camera: Entity) {
    let (Some(sun), Some(lens), Some(eye), Some(ground)) = (
        scenery.sun,
        world.get::<Camera>(camera),
        world.get::<GlobalTransform>(camera),
        world.get::<GroundClipmap>(scenery.terrain),
    ) else {
        return;
    };
    let needed = lights::ShadowReach::seen(
        lens.clip_from_view(),
        eye,
        world.resource::<RenderOrigin>(),
        ground.shown(),
    );
    if let Some(mut reach) = world.get_mut::<lights::ShadowReach>(sun) {
        let next = reach.following(needed);
        reach.set_if_neq(next);
    }
}

/// Tells the scenery no eye looks at it until it is viewed again.
pub fn unseen(world: &mut World, scenery: Scenery) {
    if let Some(streaming) = world
        .resource_mut::<Streams>()
        .bypass_change_detection()
        .0
        .get_mut(&scenery.root)
    {
        streaming.seen = false;
    }
}

/// How a scenery asked to stand an area in place of the one it stands comes to: standing it,
/// still working out what both stand alike while it goes on standing the one it stood, or not at
/// all, as only standing anew takes in what the two differ in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Restood {
    Stood,
    Standing,
    Anew,
}

/// Stands `area`, read from `content`, in place of the area `scenery` stands, keeping all both
/// stand alike: the props of every chunk where none moved, came or went, the ground and what
/// grows on it wherever its tiles hold what they held, its liquids, and the lights while none
/// changed. What both stand alike is worked out off the frame, as it reaches over all of the
/// area however little changed: until it is, the scenery stands what it stood. Anew, changing
/// nothing, when the two differ in what only standing anew takes in: the ground's size, the
/// terrains, light or weather, or a file beyond the area both are made from.
pub fn restand(
    world: &mut World,
    scenery: Scenery,
    content: &Content,
    area: &Arc<Area>,
) -> Restood {
    world.resource_scope(|world, mut streams: Mut<Streams>| {
        let Some(streaming) = streams.0.get_mut(&scenery.root) else {
            return Restood::Anew;
        };
        if Arc::ptr_eq(&streaming.area, area) {
            return Restood::Stood;
        }
        let worked_out = match &mut streaming.restanding {
            Some(restanding) if Arc::ptr_eq(&restanding.area, area) => {
                match check_ready(&mut restanding.task) {
                    Some(worked_out) => Some(worked_out),
                    None => return Restood::Standing,
                }
            }
            _ => None,
        };
        let Some(worked_out) = worked_out else {
            streaming.restanding = Some(Restanding::begin(streaming, content, area));
            return Restood::Standing;
        };
        streaming.restanding = None;
        let Some(kept) = worked_out else {
            return Restood::Anew;
        };
        if !kept.holds(streaming) {
            streaming.restanding = Some(Restanding::begin(streaming, content, area));
            return Restood::Standing;
        }
        kept.stand(world, streaming, content, area);
        Restood::Stood
    })
}

/// What a scenery keeps of the area it stands while it comes to stand another, being worked out.
struct Restanding {
    area: Arc<Area>,
    task: WorkTask<Option<Restand>>,
}

impl Restanding {
    fn begin(streaming: &Streaming, content: &Content, area: &Arc<Area>) -> Restanding {
        let earlier = Earlier {
            content: streaming.content.clone(),
            area: streaming.area.clone(),
            heights: streaming.heights.clone(),
            paint: streaming.paint.clone(),
            liquid: streaming.liquid.clone(),
            liquid_map: streaming.liquid_map.clone(),
        };
        let (content, area_now) = (content.clone(), area.clone());
        Restanding {
            area: area.clone(),
            task: (streaming.work).spawn(&RESTANDING, async move {
                Restand::of(earlier, &content, &area_now)
            }),
        }
    }
}

/// What a scenery stood when a restand began, as the restand works out what to keep of it.
struct Earlier {
    content: Content,
    area: Arc<Area>,
    heights: Heightfield,
    paint: PaintMap,
    liquid: LiquidSurface,
    liquid_map: LiquidMap,
}

impl Earlier {
    fn ground(&self) -> ShapedGround<'_> {
        ShapedGround {
            terrains: &self.area.terrains,
            heights: &self.heights,
            paint: &self.paint,
            liquid: &self.liquid,
            liquid_map: &self.liquid_map,
            liquids: &self.area.liquids,
        }
    }
}

/// What a scenery keeps of what it stood to stand another area: the ground as it keeps what it
/// worked out of what reads the same, where the ground changed, and which prop sources changed.
struct Restand {
    earlier: Earlier,
    heights: Heightfield,
    paint: PaintMap,
    liquid: LiquidSurface,
    liquid_map: LiquidMap,
    changed: Vec<Rect<Meters>>,
    /// Where each of the prop sources stood stands among those to stand, where it stands alike.
    moved: Vec<Option<u32>>,
    touched: Vec<Rect<Meters>>,
    /// The ground something else lies over than before, which its covers grow round.
    covered: Vec<Rect<Meters>>,
    liquids_changed: bool,
    lit_alike: bool,
}

impl Restand {
    /// What `earlier` keeps to stand `area` of `content`: none when only standing anew takes in
    /// what the two differ in.
    fn of(earlier: Earlier, content: &Content, area: &Area) -> Option<Restand> {
        let (was, before) = (&earlier.content, &earlier.area);
        let hashes = (
            &was.built::<FileHashes>().0,
            &content.built::<FileHashes>().0,
        );
        let terrains = |content: &Content, area: &Area| -> Vec<String> {
            area.terrains
                .iter()
                .map(|terrain| terrain.path(content).to_owned())
                .collect()
        };
        let liquids = |content: &Content, area: &Area| -> Vec<String> {
            area.liquids
                .iter()
                .map(|liquid| liquid.path(content).to_owned())
                .collect()
        };
        let alike = area.size == before.size
            && area.light == before.light
            && area.weather == before.weather
            && area.rain == before.rain
            && area.warmth == before.warmth
            && area.made_terrains == before.made_terrains
            && same_paths::<PropDef>(was, content)
            && terrains(was, before) == terrains(content, area)
            && Sources::of(was, before).agree(&Sources::of(content, area));
        if !alike {
            return None;
        }
        let heights = area.heights.keeping(&earlier.heights, |key| {
            tile_alike(&earlier.heights, &area.heights, key, hashes)
        });
        let paint = area.paint.keeping(&earlier.paint, |key| {
            tile_alike(&earlier.paint, &area.paint, key, hashes)
        });
        let liquid = area.liquid.keeping(&earlier.liquid, |key| {
            tile_alike(&earlier.liquid, &area.liquid, key, hashes)
        });
        let liquid_map = area.liquid_map.keeping(&earlier.liquid_map, |key| {
            tile_alike(&earlier.liquid_map, &area.liquid_map, key, hashes)
        });
        let changed = ground_changed(
            earlier.ground(),
            ShapedGround {
                terrains: &area.terrains,
                heights: &heights,
                paint: &paint,
                liquid: &liquid,
                liquid_map: &liquid_map,
                liquids: &area.liquids,
            },
        );
        let (moved, touched) = sources_moved(&before.prop_sources, &area.prop_sources);
        let touched: Vec<Rect<Meters>> = touched
            .into_iter()
            .chain(
                area.strew_clearing
                    .changes_from(&before.strew_clearing)
                    .map(|taken| taken.inflate(EDGE_REACH.0, EDGE_REACH.0)),
            )
            .collect();
        let covered = touched
            .iter()
            .copied()
            .chain(area.snap_surfaces.changes_from(&before.snap_surfaces))
            .chain(area.stood_on.changes_from(&before.stood_on))
            .chain(area.built.changes_from(&before.built))
            .collect();
        Some(Restand {
            liquids_changed: liquids(was, before) != liquids(content, area),
            lit_alike: area.lights == before.lights && area.acting == before.acting,
            heights,
            paint,
            liquid,
            liquid_map,
            changed,
            moved,
            touched,
            covered,
            earlier,
        })
    }

    /// Whether `streaming` still stands what this was worked out against.
    fn holds(&self, streaming: &Streaming) -> bool {
        Arc::ptr_eq(&streaming.area, &self.earlier.area)
            && streaming.heights.shares_sources(&self.earlier.heights)
            && streaming.paint.shares_sources(&self.earlier.paint)
            && streaming.liquid.shares_sources(&self.earlier.liquid)
            && streaming
                .liquid_map
                .shares_sources(&self.earlier.liquid_map)
    }

    /// Stands `area` of `content` in `streaming` in place of what it stood.
    fn stand(
        self,
        world: &mut World,
        streaming: &mut Streaming,
        content: &Content,
        area: &Arc<Area>,
    ) {
        if self.liquids_changed {
            lay_liquids(world, streaming, content, &area.liquids);
        }
        streaming.terrains.clone_from(&area.terrains);
        streaming.liquids.clone_from(&area.liquids);
        lay_changed_ground(
            world,
            streaming,
            ShapedGround {
                terrains: &area.terrains,
                heights: &self.heights,
                paint: &self.paint,
                liquid: &self.liquid,
                liquid_map: &self.liquid_map,
                liquids: &area.liquids,
            },
            &self.changed,
        );
        let stood_content = streaming.content.clone();
        let moved = &self.moved;
        streaming
            .instances
            .sources_changed(&stood_content, area, &self.touched, |source| {
                moved.get(source as usize).copied().flatten()
            });
        streaming
            .instances
            .lids_changed(area.size.bounds(), &self.covered);
        streaming.grass.ground_changed(&self.covered);
        if !self.lit_alike {
            for (_, stood) in streaming
                .stood
                .lights
                .drain()
                .chain(streaming.stood.acting.drain())
            {
                world.despawn(stood);
            }
            streaming.planner = planner_of(&streaming.work, area);
            streaming.planning = None;
            streaming.plan = None;
        }
        let replaced = (
            std::mem::replace(&mut streaming.area, area.clone()),
            std::mem::replace(&mut streaming.content, content.clone()),
            self.earlier,
        );
        work::drop_off_thread(replaced);
        streaming.unsettle();
    }
}

/// The files the scenery of an area is made from beyond the area itself, each with what it held
/// when read: its terrains, their covers' shaders, its liquids and their shaders, the props it
/// stands and strews, their models, and the pictures and shaders their materials are drawn with. Scenery stood from equal sources looks alike, so it need
/// not stand again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sources(Vec<(String, FileHash)>);

impl Sources {
    pub fn of(content: &Content, area: &Area) -> Sources {
        let mut files: BTreeSet<&str> = BTreeSet::new();
        let mut props = area.prop_kinds.to_vec();
        for terrain in &area.terrains {
            files.insert(terrain.path(content));
            let Some(litter) = &terrain.get(content).litter else {
                continue;
            };
            files.insert(litter.drawn_by.shader.path(content));
            props.extend(
                litter
                    .pieces()
                    .iter()
                    .filter_map(|piece| match piece.shape {
                        PieceShape::Prop(prop) => Some(prop),
                        PieceShape::Blade(_) => None,
                    }),
            );
        }
        for liquid in &area.liquids {
            files.insert(liquid.path(content));
            files.insert(liquid.get(content).drawn_by.shader.path(content));
        }
        if let Some(dome) = area.light.dome_drawn() {
            files.insert(dome.shader.path(content));
        }
        if let Some(rain) = &area.weather.rain {
            files.insert(rain.drawn_by.shader.path(content));
        }
        if let Some(snow) = &area.weather.snow {
            files.insert(snow.drawn_by.shader.path(content));
        }
        let mut materials: Vec<MaterialId> = Vec::new();
        for prop in props {
            let def = prop.get(content);
            files.insert(prop.path(content));
            files.extend(def.model_file());
            materials.extend(def.materials.values());
        }
        for source in area.prop_sources.iter() {
            if let LaidModule::Building(building) = source {
                let (built_from, drawn_in) = building.files(content);
                files.extend(built_from);
                materials.extend(drawn_in);
            }
        }
        for material in materials {
            files.insert(material.path(content));
            let material = material.get(content);
            let drawn_by = material.drawn_by.as_ref();
            files.extend(drawn_by.map(|drawn_by| drawn_by.shader.path(content)));
            files.extend(material.picture.as_ref().map(ImageRef::as_str));
            files.extend(material.relief.as_ref().map(ImageRef::as_str));
            files.extend(
                material
                    .wear
                    .iter()
                    .flat_map(|wear| [wear.mask.as_str(), wear.mottle.as_str()]),
            );
        }
        let hashes = &content.built::<FileHashes>().0;
        let held: BTreeMap<String, FileHash> = files
            .iter()
            .flat_map(|&file| {
                let end = file_bound(file);
                hashes
                    .range::<str, _>((Bound::Included(file), Bound::Excluded(end.as_str())))
                    .filter(move |(path, _)| {
                        path.strip_prefix(file)
                            .is_some_and(|rest| rest.is_empty() || rest.starts_with(['/', '.']))
                    })
            })
            .map(|(path, hash)| (path.clone(), hash.clone()))
            .collect();
        Sources(held.into_iter().collect())
    }

    /// Whether every file both are made from holds the same in each: what one reads beyond the
    /// other may differ.
    pub fn agree(&self, other: &Sources) -> bool {
        let theirs: BTreeMap<&str, &FileHash> = other
            .0
            .iter()
            .map(|(path, hash)| (path.as_str(), hash))
            .collect();
        self.0.iter().all(|(path, hash)| {
            theirs
                .get(path.as_str())
                .is_none_or(|theirs| *theirs == hash)
        })
    }
}

/// The path just past every part of `file` in path order: after `file` itself, `file.…` beside it
/// and `file/…` inside it comes the next character above the separator.
fn file_bound(file: &str) -> String {
    format!("{file}0")
}

/// Whether every shader `area`'s covers and props draw with is compiled, so the scenery can stand
/// whole: the shaders follow the content into the world a frame behind it.
pub fn shaders_ready(world: &World, content: &Content, area: &Area) -> bool {
    let covers = area.terrains.iter().all(|terrain| {
        terrain.get(content).litter.as_ref().is_none_or(|litter| {
            vfx_render::compiled_shader(world, litter.drawn_by.shader).is_some()
        })
    });
    let sky = area
        .light
        .dome_drawn()
        .is_none_or(|dome| vfx_render::compiled_shader(world, dome.shader).is_some());
    let rain = area
        .weather
        .rain
        .as_ref()
        .is_none_or(|rain| vfx_render::compiled_shader(world, rain.drawn_by.shader).is_some());
    let snow = area
        .weather
        .snow
        .as_ref()
        .is_none_or(|snow| vfx_render::compiled_shader(world, snow.drawn_by.shader).is_some());
    covers
        && sky
        && rain
        && snow
        && area.prop_kinds.iter().all(|prop| {
            prop.get(content).materials.values().all(|material| {
                let drawn_by = material.get(content).drawn_by.as_ref();
                drawn_by.is_none_or(|drawn_by| {
                    vfx_render::compiled_shader(world, drawn_by.shader).is_some()
                })
            })
        })
}

/// Whether any scenery an eye looks at has yet to stand what its sight takes in.
pub fn standing(world: &World) -> bool {
    sceneries_standing(world) > 0
}

pub static RAISING_GROUND: WorkKind = WorkKind::new("Raising the ground", WorkStep::Standing);
pub static BUILDING: WorkKind = WorkKind::new("Building a shape", WorkStep::Standing);
pub static PLACING_PROPS: WorkKind = WorkKind::new("Placing props", WorkStep::Standing);
pub static SCATTERING: WorkKind = WorkKind::new("Scattering details", WorkStep::Standing);
pub static FAR_FIELD: WorkKind = WorkKind::new("Standing the distance", WorkStep::Standing);
pub static GROWING_CANOPY: WorkKind = WorkKind::new("Growing the canopy", WorkStep::Standing);
/// A cell's grass sown.
pub static SOWING_GRASS: WorkKind = WorkKind::new("Sowing grass", WorkStep::Standing);
pub static GROWING_GRASS: WorkKind = WorkKind::new("Growing grass", WorkStep::Standing);
pub static DRAWING_SCENERY: WorkKind = WorkKind::new("Drawing the scenery", WorkStep::Drawing);
pub static SURROUNDINGS: WorkKind = WorkKind::new("Standing the surroundings", WorkStep::Refining);

/// Tells what the sights take in that has yet to stand as work under way. A view waits on all of
/// it but the far field and the canopy beyond what it shows, which stand all round a sight for
/// whichever way its view turns.
fn report_standing(world: &mut World) {
    let short = shortfalls(world);
    let drawn = frames_drawn(world);
    let drawing = world
        .resource::<Streams>()
        .0
        .values()
        .filter(|streaming| streaming.seen && !streaming.shows(drawn))
        .count() as u32;
    let shown = |part: Shortfall| part.missing + part.stale;
    let work = world.resource::<Work>();
    work.report_awaited(&RAISING_GROUND, shown(short.ground) + short.ground.ahead);
    work.report_awaited(&PLACING_PROPS, shown(short.props) + short.props.ahead);
    work.report_awaited(&SCATTERING, shown(short.copies) + short.copies.ahead);
    work.report_awaited(&GROWING_GRASS, shown(short.grass) + short.grass.ahead);
    work.report_awaited(&FAR_FIELD, shown(short.far));
    work.report_awaited(&GROWING_CANOPY, shown(short.canopy));
    work.report(&SURROUNDINGS, short.far.ahead + short.canopy.ahead);
    work.report_awaited(&DRAWING_SCENERY, drawing);
}

/// Whether `scenery` stands all its latest sight's view shows, and the render world has drawn it
/// since.
pub fn shows_view(world: &World, scenery: Scenery) -> bool {
    let drawn = frames_drawn(world);
    world
        .resource::<Streams>()
        .0
        .get(&scenery.root)
        .is_some_and(|streaming| streaming.shows(drawn))
}

/// How many sceneries an eye looks at have yet to stand what their sight takes in.
pub fn sceneries_standing(world: &World) -> u32 {
    let drawn = frames_drawn(world);
    world
        .resource::<Streams>()
        .0
        .values()
        .filter(|streaming| streaming.seen && !streaming.stands(drawn))
        .count() as u32
}

/// How much of each part of what the sights take in has yet to stand as it is now, over every
/// scenery streaming.
pub fn shortfalls(world: &World) -> Shortfalls {
    let mut all = Shortfalls::default();
    for streaming in world.resource::<Streams>().0.values() {
        if streaming.seen {
            all += streaming.shortfalls;
        }
    }
    all
}

/// How much of what a plan takes in has yet to stand as it is now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Shortfall {
    /// Not standing at all, or coarser than wanted, where the sights take it in, and of the far
    /// field where the view a sight is looked through may see it.
    pub missing: u32,
    /// Standing as it did before an edit, its new values on their way.
    pub stale: u32,
    /// Not standing yet, or coarser or older than wanted, beyond what the sights take in: the
    /// plan stands past their edges so that what they move onto stands before they reach it,
    /// and the far field stands all round a sight for whichever way its view turns. Of the
    /// canopy, the kinds whose looks are on their way, left out of it meanwhile.
    pub ahead: u32,
}

impl Shortfall {
    pub fn any(self) -> bool {
        self.missing > 0 || self.stale > 0 || self.ahead > 0
    }

    /// Whether any of it is short where a view shows it.
    pub fn seen(self) -> bool {
        self.missing > 0 || self.stale > 0
    }
}

impl std::ops::AddAssign for Shortfall {
    fn add_assign(&mut self, other: Shortfall) {
        self.missing += other.missing;
        self.stale += other.stale;
        self.ahead += other.ahead;
    }
}

/// How much of each part of what a plan takes in has yet to stand as it is now: the ground's
/// tiles, the leaves of the tree its props stand in, the lots of the covers' copies, the tree's
/// nodes above its leaves (`far`), the canopy over the ground, and the covers' blades.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Shortfalls {
    pub ground: Shortfall,
    pub props: Shortfall,
    pub copies: Shortfall,
    pub far: Shortfall,
    pub canopy: Shortfall,
    pub grass: Shortfall,
}

impl Shortfalls {
    pub fn total(self) -> Shortfall {
        let mut total = Shortfall::default();
        for part in [
            self.ground,
            self.props,
            self.copies,
            self.far,
            self.canopy,
            self.grass,
        ] {
            total += part;
        }
        total
    }
}

impl std::ops::AddAssign for Shortfalls {
    fn add_assign(&mut self, other: Shortfalls) {
        self.ground += other.ground;
        self.props += other.props;
        self.copies += other.copies;
        self.far += other.far;
        self.canopy += other.canopy;
        self.grass += other.grass;
    }
}

/// How many props `scenery` holds in its arena on the GPU.
pub fn arena_props(world: &World, scenery: Scenery) -> u32 {
    world
        .resource::<Streams>()
        .0
        .get(&scenery.root)
        .map_or(0, |streaming| streaming.instances.props())
}

/// Where the module standing the instance at `instance` of `scenery`'s arena was written: the
/// path of the node in the area's scene that is the module or brings it. None for a cover's copy.
pub fn origin_of(world: &World, scenery: Scenery, instance: u32) -> Option<String> {
    let streaming = world.resource::<Streams>().0.get(&scenery.root)?;
    let source = streaming.instances.source_of(instance)?;
    streaming.area.prop_origins.get(source as usize).cloned()
}

/// A number that changes each time the props standing in `scenery`'s arena do, and with it what
/// [`origin_of`] and [`instances_of`] tell.
pub fn props_revision(world: &World, scenery: Scenery) -> Option<u64> {
    let streaming = world.resource::<Streams>().0.get(&scenery.root)?;
    Some(streaming.instances.props_revision())
}

/// Every instance of `scenery`'s arena that a module written at an origin `outlined` takes stands.
pub fn instances_of(world: &World, scenery: Scenery, outlined: impl Fn(&str) -> bool) -> Vec<u32> {
    let Some(streaming) = world.resource::<Streams>().0.get(&scenery.root) else {
        return Vec::new();
    };
    let origins = &streaming.area.prop_origins;
    streaming.instances.standing_for(|source| {
        origins
            .get(source as usize)
            .is_some_and(|origin| outlined(origin))
    })
}

/// How many of the props `scenery` draws, near the view and far off it alike, stand for a module
/// written at an origin `outlined` takes.
pub fn props_standing_for(
    world: &World,
    scenery: Scenery,
    outlined: impl Fn(&str) -> bool,
) -> usize {
    let Some(streaming) = world.resource::<Streams>().0.get(&scenery.root) else {
        return 0;
    };
    let origins = &streaming.area.prop_origins;
    streaming.instances.count_standing_for(|source| {
        origins
            .get(source as usize)
            .is_some_and(|origin| outlined(origin))
    })
}

/// How many copies of its covers' pieces `scenery` holds in its arena on the GPU.
pub fn arena_copies(world: &World, scenery: Scenery) -> u32 {
    world
        .resource::<Streams>()
        .0
        .get(&scenery.root)
        .map_or(0, |streaming| streaming.instances.copies())
}

/// How many blades of its covers' grass `scenery` holds on the GPU.
pub fn grass_blades(world: &World, scenery: Scenery) -> u64 {
    world
        .resource::<Streams>()
        .0
        .get(&scenery.root)
        .map_or(0, |streaming| streaming.grass.blades())
}

/// How many pieces of ground are drawn for the sights.
pub fn stood_chunks(world: &World) -> u32 {
    world
        .resource::<Streams>()
        .0
        .values()
        .filter_map(|streaming| world.get::<GroundClipmap>(streaming.terrain))
        .flat_map(|clipmap| {
            clipmap
                .shown()
                .levels
                .iter()
                .map(|level| level.pieces.iter().count() as u32)
        })
        .sum()
}

/// Whether `scenery` stands all its sight takes in, drawn.
pub fn stood(world: &World, scenery: Scenery) -> bool {
    let drawn = frames_drawn(world);
    world
        .resource::<Streams>()
        .0
        .get(&scenery.root)
        .is_some_and(|streaming| streaming.stands(drawn))
}

/// How many sceneries stand.
pub fn sceneries(world: &World) -> usize {
    world.resource::<Streams>().0.len()
}

/// What every scenery standing stands as its sight moves, by its root.
#[derive(Resource, Default)]
struct Streams(HashMap<Entity, Streaming>);

/// What an area's scenery stands as its sight moves: the area and what it's drawn from, the
/// sight, the plan for it, and what stands now.
struct Streaming {
    /// Where the work standing the scenery is counted.
    work: Work,
    content: Content,
    area: Arc<Area>,
    heights: Heightfield,
    paint: PaintMap,
    liquid: LiquidSurface,
    liquid_map: LiquidMap,
    /// The terrains whose looks the ground reads, by their place in the paint: the area's, and
    /// after them any a stroke lays that it has none of.
    terrains: Vec<TerrainId>,
    /// The liquids whose sheets lie and whose looks the ground reads, by their place in the
    /// liquid map.
    liquids: Vec<LiquidId>,
    /// The picture of the sky the liquids' sheets mirror, where the area has one.
    mirrored: Option<Handle<Image>>,
    terrain: Entity,
    grass: Grass,
    instances: Instances,
    planner: Making<Arc<Planner>>,
    sight: Option<Sight>,
    /// Whether an eye looks at it now: a scenery kept while no view shows it goes on standing
    /// what it can, but its shortfall is no one's wait.
    seen: bool,
    /// The plan being made, for the widened sight it is made for.
    planning: Option<(Sight, WorkTask<Plan>)>,
    plan: Option<Arc<Plan>>,
    /// Whether all the plan takes in stands, so a sight that stays within it costs nothing to
    /// stream.
    whole: bool,
    /// How many frames the render world had drawn when it last came to stand whole.
    stood_at: Option<u64>,
    /// Whether all the sight's view shows stands, and how many frames the render world had
    /// drawn when it last came to.
    shown: bool,
    shown_at: Option<u64>,
    /// The view the sight is looked through now, where someone told it: the far field stands
    /// first where the view may see it.
    view: Option<View>,
    stood: Stood,
    /// How much of each part of what the plan takes in has yet to stand as it is now.
    shortfalls: Shortfalls,
    /// The chunks of ground being worked out for what stands on them.
    loading: HashMap<Chunk, WorkTask<()>>,
    /// The chunks of ground worked out since, the latest of them.
    worked_out: HashSet<Chunk>,
    /// The area it is coming to stand in place of the one it stands, being worked out.
    restanding: Option<Restanding>,
}

impl Streaming {
    /// Whether all the latest sight takes in stands, and the render world, `drawn` frames in, has
    /// drawn it since, so whatever it draws with has been asked of the GPU.
    fn stands(&self, drawn: Option<u64>) -> bool {
        self.stood()
            && drawn
                .zip(self.stood_at)
                .is_none_or(|(drawn, stood)| drawn >= stood + DRAWN_FRAMES_AFTER)
    }

    /// Whether all the latest sight takes in stands.
    fn stood(&self) -> bool {
        self.whole && self.planned()
    }

    /// Whether all the latest sight's view shows stands, and the render world, `drawn` frames
    /// in, has drawn it since.
    fn shows(&self, drawn: Option<u64>) -> bool {
        self.shown
            && self.planned()
            && drawn
                .zip(self.shown_at)
                .is_none_or(|(drawn, shown)| drawn >= shown + DRAWN_FRAMES_AFTER)
    }

    /// Whether the plan is the one for the latest sight.
    fn planned(&self) -> bool {
        self.sight.is_some()
            && self.plan.as_ref().map(|plan| plan.seen.sight) == self.sight.map(Sight::widened)
    }

    /// Has what stands gone over anew, something it stands for having changed.
    fn unsettle(&mut self) {
        self.whole = false;
        self.shown = false;
    }

    /// Whether streaming has nothing to do until the sight moves.
    fn idle(&self) -> bool {
        self.sight.is_none() || self.stood()
    }
}

#[derive(Default)]
struct Stood {
    lights: HashMap<usize, Entity>,
    /// What stands for each prop that acts of its own accord, by its place among those.
    acting: HashMap<usize, Entity>,
}

/// How placements are filed to be found near the view, and the side of the leaves of the
/// quadtree the props stand over.
const PLACEMENT_CELL: Meters = Meters(32.0);
const PARTS_TAKEN_DOWN_PER_FRAME: usize = 2000;

fn stream(world: &mut World) {
    if world.resource::<Streams>().0.values().all(Streaming::idle) {
        return;
    }
    world.resource_scope(|world, mut streams: Mut<Streams>| {
        for (&root, streaming) in streams.bypass_change_detection().0.iter_mut() {
            replan(world, streaming);
            stream_plan(world, root, streaming);
        }
    });
}

/// Plans for the sight anew once it has moved out of the steps the plan was made for, letting go
/// of a plan being made for a sight it has since left, and takes the plan once it is made.
fn replan(world: &mut World, streaming: &mut Streaming) {
    let Some(sight) = streaming.sight.map(Sight::widened) else {
        return;
    };
    let Some(planner) = streaming.planner.made().cloned() else {
        return;
    };
    if let Some((planned, task)) = streaming.planning.take()
        && planned == sight
    {
        match Handoff::of(world).take(task) {
            Ok(plan) => {
                streaming.plan = Some(Arc::new(plan));
                streaming.unsettle();
            }
            Err(task) => streaming.planning = Some((planned, task)),
        }
        return;
    }
    if streaming
        .plan
        .as_ref()
        .is_some_and(|plan| plan.seen.sight == sight)
    {
        return;
    }
    let heights = streaming.heights.clone();
    let task = (streaming.work).spawn(&PLANNING, async move { planner.plan(sight, &heights) });
    streaming.planning = Some((sight, task));
    if let Some(mut work) = world.get_resource_mut::<FrameWork>() {
        work.plans += 1;
    }
}

/// Stands what the plan takes in, as much as a frame's budget allows, and takes down what it
/// left behind once what replaces it stands.
fn stream_plan(world: &mut World, root: Entity, streaming: &mut Streaming) {
    let (Some(_), Some(plan)) = (streaming.planner.made(), streaming.plan.clone()) else {
        return;
    };
    if streaming.whole {
        return;
    }
    if streaming.worked_out.len() > WORKED_OUT_KEPT {
        streaming.worked_out.clear();
    }
    let worked_out = &mut streaming.worked_out;
    streaming.loading.retain(|chunk, task| {
        let done = check_ready(task).is_some();
        if done {
            worked_out.insert(*chunk);
        }
        !done
    });
    let mut shortfalls = instances::stand(world, streaming, &plan, root);
    instances::clear(world, streaming, &plan, root);
    shortfalls.ground = world
        .get::<GroundClipmap>(streaming.terrain)
        .map(ground_shortfall)
        .unwrap_or_default();
    shortfalls.canopy = instances::lay_canopy(world, streaming);
    shortfalls.grass = grass::grow(world, streaming, &plan.seen);
    streaming.shortfalls = shortfalls;
    stream_lights(world, streaming, &plan, root);
    stream_acting(world, streaming, &plan, root);
    streaming.whole = !shortfalls.total().any() && !streaming.instances.outdated();
    if streaming.whole {
        streaming.stood_at = frames_drawn(world);
    }
    let shown = !shortfalls.total().seen();
    if shown && !streaming.shown {
        streaming.shown_at = frames_drawn(world);
    }
    streaming.shown = shown;
}

/// How much of the ground the sight wants has yet to reach the GPU as it is now: a level it
/// holds nothing of stands coarser than wanted, and one on its way to where the sight has gone
/// stands whole behind it.
fn ground_shortfall(clipmap: &GroundClipmap) -> Shortfall {
    let shortfall = clipmap.shortfall();
    Shortfall {
        missing: shortfall.missing,
        stale: shortfall.stale,
        ahead: shortfall.ahead,
    }
}

/// How many chunks of ground the scenery remembers having worked out: past it, it forgets them
/// all and works out anew those it still stands things on, which costs little while they are at
/// hand.
const WORKED_OUT_KEPT: usize = 4096;

/// Whether the finest ground under `bounds` has been worked out, each chunk of it not yet being
/// worked out set to it on a task of its own, so as many are at it at once as the view's threads
/// allow and none works out ground nothing stands on. What stands on the ground waits for it,
/// so the frame that stands it reads ground already at hand.
fn ground_loaded(streaming: &mut Streaming, bounds: Rect<Meters>) -> bool {
    let (heights, paint, liquid) = (&streaming.heights, &streaming.paint, &streaming.liquid);
    let mut ready = true;
    for chunk in ChunkSpan::holding(bounds).chunks() {
        if streaming.worked_out.contains(&chunk) {
            continue;
        }
        ready = false;
        if streaming.loading.contains_key(&chunk) {
            continue;
        }
        let (heights, paint, liquid) = (heights.clone(), paint.clone(), liquid.clone());
        let rect = chunk.rect();
        let task = streaming.work.spawn(&READING_TILES, async move {
            heights.warm(rect);
            paint.warm(rect);
            liquid.warm(rect);
        });
        streaming.loading.insert(chunk, task);
    }
    ready
}

/// How high the ground of `heights` lies in the middle of `bounds`, read no finer than `bounds`
/// are wide, as `heights` reads: at hand on the frame, which makes do with a level above where
/// the one asked for isn't in memory, and in full off it, so that what is worked out there from
/// the ground holds once the ground is read in.
pub(super) fn held_heights(heights: &Heightfield, bounds: Rect<Meters>) -> (Meters, Meters) {
    let spacing = Meters(bounds.size.width.max(bounds.size.height).max(1.0));
    let height = heights.height_at_spacing(bounds.center(), spacing);
    (height, height)
}

/// What a task makes for the scenery, kept once it is made until a frame has room to stand it.
enum Making<T> {
    Task(WorkTask<T>),
    Made(T),
}

impl<T> Making<T> {
    /// What the task made, once it has.
    fn made(&mut self) -> Option<&mut T> {
        if let Making::Task(task) = self
            && let Some(made) = check_ready(task)
        {
            *self = Making::Made(made);
        }
        match self {
            Making::Made(made) => Some(made),
            Making::Task(_) => None,
        }
    }
}

fn distance_to(bounds: Rect<Meters>, at: Pos<Meters>) -> f64 {
    let dx = (bounds.min().x - at.x).max(at.x - bounds.max().x).max(0.0);
    let dy = (bounds.min().y - at.y).max(at.y - bounds.max().y).max(0.0);
    (dx * dx + dy * dy).sqrt()
}

/// Stands the lights `plan` stands, and takes down those it no longer keeps.
fn stream_lights(world: &mut World, streaming: &mut Streaming, plan: &Plan, root: Entity) {
    let lights = &plan.lights;
    let gone: Vec<usize> = streaming
        .stood
        .lights
        .keys()
        .filter(|index| !lights.kept.contains(*index))
        .copied()
        .collect();
    for index in gone {
        if let Some(entity) = streaming.stood.lights.remove(&index) {
            world.despawn(entity);
        }
    }
    let near: Vec<usize> = lights
        .near
        .iter()
        .filter(|index| !streaming.stood.lights.contains_key(*index))
        .copied()
        .collect();
    let mut rng = Rng::fork_of(world);
    for index in near {
        let light = &streaming.area.lights[index];
        let housed = streaming.area.housing_at(light.at, light.height);
        let entity = spawn_light(world, &streaming.heights, (light, housed), &mut rng, root);
        streaming.stood.lights.insert(index, entity);
    }
}

/// Stands something for each prop `plan` stands that acts of its own accord, for its vfx to
/// play on and its ripples to spread from, and takes down those it no longer keeps.
fn stream_acting(world: &mut World, streaming: &mut Streaming, plan: &Plan, root: Entity) {
    let acting = &plan.acting;
    let gone: Vec<usize> = streaming
        .stood
        .acting
        .keys()
        .filter(|index| !acting.kept.contains(*index))
        .copied()
        .collect();
    for index in gone {
        if let Some(entity) = streaming.stood.acting.remove(&index) {
            world.despawn(entity);
        }
    }
    let near: Vec<usize> = acting
        .near
        .iter()
        .filter(|index| !streaming.stood.acting.contains_key(*index))
        .copied()
        .collect();
    for index in near {
        let placed = &streaming.area.acting[index];
        let entity = props::stand_acting(
            world,
            &streaming.content,
            (&streaming.heights, &streaming.liquid),
            &streaming.area.snap_surfaces,
            (placed, streaming.area.housing(placed)),
            root,
        );
        streaming.stood.acting.insert(index, entity);
    }
}

/// Takes down what stands for each prop that acts otherwise in the content now loaded than in
/// the one before it, to be stood anew.
fn renew_acting(world: &mut World) {
    let content = world.resource::<Content>().clone();
    world.resource_scope(|world, mut streams: Mut<Streams>| {
        for streaming in streams.bypass_change_detection().0.values_mut() {
            let gone: Vec<(usize, Entity)> = (streaming.stood.acting.iter())
                .filter(|(_, entity)| {
                    let acts = world.get::<props::Acts>(**entity);
                    acts.is_some_and(|acts| !acts.stands_in(&content))
                })
                .map(|(index, entity)| (*index, *entity))
                .collect();
            for (index, entity) in gone {
                streaming.stood.acting.remove(&index);
                world.despawn(entity);
                streaming.unsettle();
            }
        }
    });
}

/// Takes `scenery` out of the view at once, and out of the world a few parts a frame, so a
/// whole area going doesn't hold up a frame. What its streaming held, which may be the last of
/// a whole area, is let go of off the frame.
pub fn despawn(world: &mut World, scenery: Scenery) {
    if let Some(streaming) = world.resource_mut::<Streams>().0.remove(&scenery.root) {
        instances::drop_arena(world, scenery.root);
        grass::drop_grass(world, streaming.terrain);
        work::drop_off_thread(streaming);
    }
    take_away(world, scenery.root);
}

/// Takes `entity` out of the view at once, and out of the world with everything under it a few
/// parts a frame, so much going at once doesn't hold up a frame.
fn take_away(world: &mut World, entity: Entity) {
    let Ok(mut gone) = world.get_entity_mut(entity) else {
        return;
    };
    gone.insert(Visibility::Hidden);
    world.resource_mut::<TakenDown>().0.push(entity);
}

/// Grows every scenery's grass again as the player's settings ask, once they change.
fn regrow_grass(mut streams: ResMut<Streams>) {
    for streaming in streams.0.values_mut() {
        streaming.unsettle();
    }
}

/// Has every scenery gone over again once the GPU holds a model as its file has changed to: its
/// parts and what they are drawn in may be others than the scenery dressed.
fn take_in_replaced_models(
    models: Option<Res<PropModels>>,
    mut streams: ResMut<Streams>,
    mut taken_in: Local<u64>,
) {
    let replaced = models.map_or(0, |models| models.replaced());
    if *taken_in == replaced {
        return;
    }
    *taken_in = replaced;
    for streaming in streams.bypass_change_detection().0.values_mut() {
        streaming.unsettle();
    }
}

/// What is out of the view, still being taken out of the world.
#[derive(Resource, Default)]
struct TakenDown(Vec<Entity>);

fn take_down(world: &mut World) {
    let mut left = PARTS_TAKEN_DOWN_PER_FRAME;
    while left > 0
        && let Some(&root) = world.resource::<TakenDown>().0.last()
    {
        let part = world
            .get::<Children>(root)
            .and_then(|children| children.last().copied());
        let Some(part) = part else {
            world.resource_mut::<TakenDown>().0.pop();
            if let Ok(root) = world.get_entity_mut(root) {
                root.despawn();
            }
            continue;
        };
        left = left.saturating_sub(parts_of(world, part));
        world.despawn(part);
    }
}

/// How many entities `entity` is, with everything under it.
fn parts_of(world: &World, entity: Entity) -> usize {
    1 + world.get::<Children>(entity).map_or(0, |children| {
        children.iter().map(|child| parts_of(world, child)).sum()
    })
}

/// Lights `area` for the hour under the `weather` where the camera looks: its sun and its moon
/// turned, whichever lights the ground the more strongly casting the shadows, the air as moist as
/// the weather, the eye opened to how strongly they shine, its clouds covering the ground as
/// `cover` says and carried on by its `prevailing` wind, and the ambient light, the haze and the
/// area's sky put on `camera`; cheap enough to do every frame. Only what comes
/// out different is written, so what follows the light sees a change only when there is one.
/// Whether it settled: false while the floor of a fog bank it shows is still being worked out,
/// so lighting again shows the bank once it is.
pub fn light(
    world: &mut World,
    area: &Area,
    (weather, cover): (&Weather, &CloudCover),
    prevailing: Wind,
    daylight: Daylight,
    scenery: Scenery,
    camera: Entity,
) -> bool {
    let mut settled = true;
    // Copied out rather than taken out by `resource_scope`, whose putting back counts as a
    // change to the look and has everything that follows it remade every frame.
    let look = *world.resource::<Look>();
    let look = &look;
    let origin = *world.resource::<RenderOrigin>();
    let (clouds, water) = (weather.clouds, weather.water);
    let moist = humidity(weather, look);
    let scattering = area.light.scattering(sky::stepped_humidity(moist));
    sky::moisten(
        world,
        scenery.atmosphere,
        area.light.over(),
        scattering,
        &look.sky,
    );
    let air = SkyAir::new(area.light.over(), scattering, &look.sky);
    let eye = world
        .get::<GlobalTransform>(camera)
        .map(GlobalTransform::translation);
    let ground = eye.map_or(Meters(0.0), |eye| {
        let under = origin.ground_pos(eye);
        held_heights(&area.heights.at_hand(), Rect::new(under, Size::zero())).0
    });
    let shone = lights_at(area, weather, daylight, look);
    let landed = shone.map(|lights| lights.landed(&air, ground, &look.sky));
    let elevation = shone.map(|lights| lights.sun.elevation);
    let (ambient, grade) = world
        .get_resource::<IndoorLight>()
        .copied()
        .unwrap_or_default()
        .over(&area.light);
    let ambient = AmbientLight {
        color: ambient.color(),
        brightness: look.light.ambient_nits
            * sky::ambient_at(daylight, elevation, clouds, water, look),
        ..default()
    };
    let shining = landed.map(|landed| landed.stronger());
    if let (Some(shone), Some(landed), Some(shining), Some(entity)) =
        (shone, landed, shining, scenery.sun)
    {
        let sun = shone.sun;
        let (caster, other) = landed.caster(landed.sun_stronger());
        shine(world, entity, caster);
        if let Some(second) = scenery.second {
            let other = other.unwrap_or(SunLight {
                illuminance: 0.0,
                ..caster
            });
            shine(world, second, other);
            hold(
                world,
                second,
                lights::shining_from(other.elevation, other.azimuth),
            );
        }
        if let Some(sky_camera) = scenery.sky_camera {
            let moon = shone.moon.unwrap_or(SunLight {
                illuminance: 0.0,
                ..sun
            });
            let (sun_disc, moon_disc) = (
                lights::disc(look.sky.sun_size, true),
                // The sky's dome paints the moon.
                lights::disc(look.sky.moon_size, false),
            );
            for (light, lamp, disc) in [
                (sun, sky_camera.sun, sun_disc),
                (moon, sky_camera.moon, moon_disc),
            ] {
                shine(world, lamp, light);
                hold_by(world, lamp, disc, same_disc);
                hold(
                    world,
                    lamp,
                    lights::shining_from(light.elevation, light.azimuth),
                );
            }
        }
        let now = world.resource::<Time>().elapsed_secs();
        let drift =
            world
                .resource_mut::<CloudDrift>()
                .blown(prevailing.blowing(), now, &look.clouds);
        // The field's finer make repeats every tile over the ground, so the views, told from the
        // origin, see it carried as far less how far into a tile the origin lies.
        let drifted = drift - origin.within(CLOUD_TILE);
        let in_field = clouds::in_field(origin.at(), drift.as_dvec2(), Vec2::ZERO);
        world
            .resource_mut::<CloudSheet>()
            .cover(cover.clone(), drift.as_dvec2());
        // The clouds' shadows reach only so far and repeat past it, so they are laid round the
        // eye, wherever in the area it is.
        let middle = origin.world_point(area.size.bounds().center(), Meters(0.0));
        let over = eye.map_or(middle.xz(), |eye| eye.xz());
        let high = eye.map_or(Meters(0.0), |eye| Meters(f64::from(eye.y) - ground.0));
        let placed = lights::sun_transform(shining.elevation, shining.azimuth, over, high);
        let handoff = Handoff::of(world);
        let work = world.resource::<Work>().clone();
        let cast = world.resource_scope(|world, mut sheet: Mut<CloudSheet>| {
            sheet.lay(
                placed,
                in_field,
                &mut world.resource_mut::<Assets<Image>>(),
                (&work, handoff),
            )
        });
        if let Some(mut transform) = world.get_mut::<Transform>(entity) {
            transform.set_if_neq(cast);
        }
        if scenery.sky.is_some() || scenery.rain.is_some() || scenery.snow.is_some() {
            let full = look.light.sun_lux * sky::clouded(clouds, water, look);
            let on_clouds = air.landed(sun, look.sky.sun_size, look.clouds.height);
            let heavens = Heavens::new(
                (
                    placed.back().as_vec3(),
                    shining.color,
                    shining.illuminance / full,
                ),
                (
                    lights::toward(sun.elevation, sun.azimuth),
                    on_clouds.color,
                    on_clouds.illuminance / full,
                ),
                sky::night(daylight, sun, &look.sky),
                look,
            )
            .turned(
                area.light.sun.map_or(Mat3::IDENTITY, |noon| {
                    sky::sky_turn(daylight, noon.elevation, noon.azimuth)
                }),
                world
                    .get_resource::<VideoPreferences>()
                    .is_none_or(|video| video.twinkling),
            )
            .through(air.crossed_to(eye.map_or(ground, |eye| Meters(f64::from(eye.y)))))
            .covered(
                SkyWeather {
                    cover: cover.clone(),
                    origin,
                    rain_lean: area
                        .weather
                        .rain
                        .as_ref()
                        .map_or(Vec2::ZERO, |rainfall| rainfall.lean(weather.wind.blowing())),
                },
                (drifted, in_field),
            );
            lay_heavens(world, &scenery, &heavens);
        }
    }
    let mut tone = grade.tone();
    if let Some(landed) = landed {
        tone.exposure.0 += sky::adaptation(daylight, landed.all(), look).0;
    }
    let rains = world.get_resource::<CameraRig>().map_or(0.0, |rig| {
        world
            .resource::<RainField>()
            .rain_at(origin.ground_pos(rig.target()))
    });
    if let Some(eye) = eye {
        if let Some(air) = scenery.air {
            match air_round(world, area, origin.ground_pos(eye), moist, rains) {
                Some((volume, placed)) => {
                    hold_by(world, air, volume, same_air);
                    hold(world, air, placed);
                }
                None => settled = false,
            }
        }
        let mut banks: Vec<(&LaidFog, f32)> = area
            .fogs
            .iter()
            .map(|laid| {
                (
                    laid,
                    crate::systems::area::sky::share(world, laid.bank.when.as_ref()),
                )
            })
            .filter(|(_, share)| *share > 0.0)
            .collect();
        let ground = origin.ground_pos(eye);
        banks.sort_by(|(a, _), (b, _)| {
            a.bank
                .distance(ground)
                .0
                .total_cmp(&b.bank.distance(ground).0)
        });
        let sight = sight_of(world, camera, area.heights.relief().lowest);
        // A white face square to the full sun shines at this, which a colour of 1 stands for.
        let white = look.light.sun_lux / PI;
        let handoff = Handoff::of(world);
        let work = world.resource::<Work>().clone();
        // Every bank is asked how it lies before any is found missing, so all of them are worked
        // out at once.
        let seen: Vec<Option<HazeBank>> = banks
            .into_iter()
            .take(MAX_HAZE_BANKS)
            .map(|(laid, share)| {
                let lie = laid.lie(&area.heights, &area.liquid, (&work, handoff));
                lie.map(|lie| laid.seen(lie, moist, rains, share, white, &origin))
            })
            .collect();
        // Until how every bank lies is worked out, the haze held stays, so a bank never blinks
        // out for the frames its ground takes to read.
        let seen: Option<Vec<HazeBank>> = seen.into_iter().collect();
        settled &= seen.is_some();
        if let Some(banks) = seen {
            let banks: Vec<HazeBank> = banks
                .into_iter()
                .filter(|HazeBank { within, .. }| {
                    sight.is_none_or(|sight| sight.crosses(within.low, within.high))
                })
                .collect();
            let picture = scenery
                .sky_camera
                .and_then(|sky_camera| picture_of(world, sky_camera));
            let lights = fog_lights(landed, &banks, eye);
            hold(world, camera, Haze::new(lights, picture.is_some(), banks));
            if let Some(picture) = picture {
                hold(world, camera, HazeSky(picture));
            }
        }
    }
    hold_by(world, camera, ambient, same_ambient);
    if let Some(grade) = world.get::<WorldPicture>(camera).map(|picture| picture.0) {
        hold(world, camera, camera::grading(tone, grade));
    }
    sky::show(world, camera, area.light.over());
    match scenery.sky_camera {
        Some(sky_camera) => {
            sky_picture::follow(world, sky_camera.camera, camera);
            hold(
                world,
                camera,
                FlatAir {
                    from: sky_camera.camera,
                    air: scenery.atmosphere,
                },
            );
        }
        None => {
            if let Ok(mut held) = world.get_entity_mut(camera)
                && held.contains::<FlatAir>()
            {
                held.remove::<FlatAir>();
            }
        }
    }
    settled
}

/// Where `camera`'s rays run over ground lying nowhere lower than `floor`, once it has a lens
/// and a place.
fn sight_of(world: &World, camera: Entity, floor: Meters) -> Option<HazeSight> {
    Some(HazeSight::of(
        world.get::<Camera>(camera)?.clip_from_view(),
        world.get::<GlobalTransform>(camera)?,
        floor.0 as f32,
    ))
}

/// Gives `entity` `value`, unless it holds it already.
fn hold<C: Component<Mutability = Mutable> + PartialEq>(
    world: &mut World,
    entity: Entity,
    value: C,
) {
    hold_by(world, entity, value, C::eq);
}

/// Gives `entity` `value`, unless it holds one `same` takes for it already.
fn hold_by<C: Component<Mutability = Mutable>>(
    world: &mut World,
    entity: Entity,
    value: C,
    same: fn(&C, &C) -> bool,
) {
    let Ok(mut held) = world.get_entity_mut(entity) else {
        return;
    };
    match held.get_mut::<C>() {
        Some(mut current) => {
            if !same(&current, &value) {
                *current = value;
            }
        }
        None => {
            held.insert(value);
        }
    }
}

fn same_ambient(a: &AmbientLight, b: &AmbientLight) -> bool {
    (a.color, a.brightness, a.affects_lightmapped_meshes)
        == (b.color, b.brightness, b.affects_lightmapped_meshes)
}

fn same_air(a: &FogVolume, b: &FogVolume) -> bool {
    (
        a.fog_color,
        a.density_factor,
        &a.density_texture,
        a.density_texture_offset,
        a.absorption,
        a.scattering,
        a.scattering_asymmetry,
        a.light_tint,
        a.light_intensity,
    ) == (
        b.fog_color,
        b.density_factor,
        &b.density_texture,
        b.density_texture_offset,
        b.absorption,
        b.scattering,
        b.scattering_asymmetry,
        b.light_tint,
        b.light_intensity,
    )
}

/// The low air the sun's shafts show in round the eye standing over `at`: in the bank of fog the
/// eye stands in, as thick as the bank lies under the sky now, as far round as the fog leaves what
/// is seen clear and as the eye stands in from the bank's sides, as moist as `moist` while it
/// `rains` round the eye; no air outside every bank lying now, and none at all while how the bank
/// lies is still being worked out.
fn air_round(
    world: &World,
    area: &Area,
    at: Pos<Meters>,
    moist: f32,
    rains: f32,
) -> Option<(FogVolume, Transform)> {
    let shape = world.resource::<sky::AirShape>();
    let origin = world.resource::<RenderOrigin>();
    let clear = || sky::air(Rect::zero(), Meters(0.0), Meters(0.0), 0.0, shape, origin);
    let Some((laid, share)) = area
        .fogs
        .iter()
        .filter(|laid| laid.bank.over.holds(at))
        .map(|laid| {
            (
                laid,
                crate::systems::area::sky::share(world, laid.bank.when.as_ref()),
            )
        })
        .find(|(_, share)| *share > 0.0)
    else {
        return Some(clear());
    };
    let bank = &laid.bank;
    let reach = (bank.sight_in(moist, rains).0 / f64::from(SIGHT_LENGTHS))
        .max(1.0)
        .min(bank.over.inward(at).0);
    let round = Rect::new(at, Size::zero()).inflate(reach, reach);
    let work = world.resource::<Work>().clone();
    let lie = laid.lie(&area.heights, &area.liquid, (&work, Handoff::of(world)))?;
    Some(sky::air(
        round,
        lie.floor,
        bank.depth,
        bank.shafts.air(moist) * share,
        shape,
        origin,
    ))
}

/// The sun and the moon as the fog round `eye` throws their light onward: each as it has
/// `landed`, less what `banks` take of it on its way down to the eye.
fn fog_lights(landed: Option<SkyLights>, banks: &[HazeBank], eye: Vec3) -> [HazeLight; 2] {
    let mut lights = [HazeLight::default(); 2];
    for (slot, light) in lights
        .iter_mut()
        .zip(landed.iter().flat_map(SkyLights::all))
    {
        let toward = lights::toward(light.elevation, light.azimuth);
        let crossed: f32 = banks
            .iter()
            .map(|lying| lying.crossed(eye, eye + toward * BEYOND_FOG.0 as f32))
            .sum();
        *slot = HazeLight {
            toward,
            shed: light.color.to_linear().to_vec3() * light.illuminance * (-crossed).exp(),
        };
    }
    lights
}

/// How far toward a light the fog over a point is followed: past the top of any bank.
const BEYOND_FOG: Meters = Meters(100_000.0);

/// How moist the air is under `weather`.
fn humidity(weather: &Weather, look: &Look) -> f32 {
    sky::humidity(weather.clouds, weather.water, &look.sky)
}

/// The dome the area's sky is painted on, its shader filled with the look's parameters.
fn spawn_dome(
    world: &mut World,
    content: &Content,
    look: &ShaderUse,
    root: Entity,
) -> Option<Entity> {
    let shader = vfx_render::compiled_shader(world, look.shader)?;
    let params = look.uniform(content);
    let material = SkyMaterial {
        site: SiteUniform::default(),
        params,
        weather: world.resource::<ShaderBoardImage>().image.clone(),
        heavens: world.get::<HeavensBuffer>(root)?.0.clone(),
        clouds: world.resource::<CloudSheet>().field(),
        shader,
        picture: false,
    };
    let material = world.resource_mut::<Assets<SkyMaterial>>().add(material);
    let dome = heavens::dome(&mut world.resource_mut::<Assets<Mesh>>(), material);
    Some(world.spawn((dome, ChildOf(root))).id())
}

/// The camera an open sky seen on `seen_on` is worked out round the eye by, under lights of its
/// own shining on the air from beyond it, which the sky's dome `dome`, when the area paints one,
/// is painted into the sky's picture for by the dome's own shader.
fn spawn_sky_camera(
    world: &mut World,
    dome: Option<Entity>,
    seen_on: &RenderLayers,
    root: Entity,
) -> SkyCamera {
    let layers = sky_picture::layers(seen_on);
    let camera = sky_picture::camera(&mut world.resource_mut::<Assets<Image>>(), layers.clone());
    let camera = world.spawn((camera, sky::round_air(), ChildOf(root))).id();
    let mut lamp = || {
        let unlit = SunLight {
            elevation: Degrees(0.0),
            azimuth: Degrees(0.0),
            color: Color::WHITE,
            illuminance: 0.0,
        };
        world
            .spawn((
                lights::unshadowed(unlit),
                AirLight,
                layers.clone(),
                PropagateOver::<RenderLayers>::default(),
                ChildOf(root),
            ))
            .id()
    };
    let (sun, moon) = (lamp(), lamp());
    let face = dome.and_then(|dome| paint_picture(world, dome, layers, root));
    SkyCamera {
        camera,
        sun,
        moon,
        face,
    }
}

/// The face the sky painted on `dome` is drawn into the sky's picture on, on `layers`, by the
/// dome's own shader.
fn paint_picture(
    world: &mut World,
    dome: Entity,
    layers: RenderLayers,
    root: Entity,
) -> Option<Entity> {
    let painted = world.get::<MeshMaterial3d<SkyMaterial>>(dome)?.0.clone();
    let mut materials = world.resource_mut::<Assets<SkyMaterial>>();
    let material = SkyMaterial {
        picture: true,
        ..materials.get(&painted)?.clone()
    };
    let material = materials.add(material);
    let face = sky_picture::face(&mut world.resource_mut::<Assets<Mesh>>(), layers);
    Some(
        world
            .spawn((face, MeshMaterial3d(material), ChildOf(root)))
            .id(),
    )
}

/// The picture of the sky `sky_camera` draws, once it paints the sky into one.
fn picture_of(world: &World, sky_camera: SkyCamera) -> Option<Handle<Image>> {
    sky_camera.face?;
    world
        .get::<SkyPicture>(sky_camera.camera)
        .map(|picture| picture.image.clone())
}

/// The shells what falls is drawn on round the eye, a sphere at each of `shells`, as `drawn_by`
/// has it, hidden until it falls near; none until the shader is compiled.
fn spawn_fall(
    world: &mut World,
    content: &Content,
    drawn_by: &ShaderUse,
    shells: &[Meters],
    root: Entity,
) -> Option<Entity> {
    let compiled = vfx_render::compiled_shader(world, drawn_by.shader)?;
    let params = drawn_by.uniform(content);
    let material = RainMaterial {
        site: SiteUniform::default(),
        params,
        weather: world.resource::<ShaderBoardImage>().image.clone(),
        heavens: world.get::<HeavensBuffer>(root)?.0.clone(),
        clouds: world.resource::<CloudSheet>().field(),
        shader: compiled,
    };
    let material = world.resource_mut::<Assets<RainMaterial>>().add(material);
    let shells = heavens::shells(&mut world.resource_mut::<Assets<Mesh>>(), shells, material);
    Some(
        world
            .spawn((shells, Visibility::Hidden, ChildOf(root)))
            .id(),
    )
}

/// Lays `heavens` in the buffer the sky and the rain of the scenery standing under `root` read.
fn lay_heavens(world: &mut World, scenery: &Scenery, heavens: &Heavens) {
    let Some(HeavensBuffer(buffer)) = world.get::<HeavensBuffer>(scenery.root).cloned() else {
        return;
    };
    if let Some(mut laid) = world
        .resource_mut::<Assets<ShaderBuffer>>()
        .get_mut(&buffer)
    {
        *laid = HeavensBuffer::holding(heavens);
    }
    if let Some(sky_camera) = scenery.sky_camera {
        repaint(world, scenery.root, sky_camera.camera, heavens);
    }
}

/// The heavens a scenery's sky's picture was last painted from, and what it has seen since.
#[derive(Component, Default)]
struct PaintedHeavens(SkyRest<Heavens>);

/// Has the sky's picture `camera` draws be painted anew when `heavens`, which it is painted
/// from, have moved on by as much as a pixel of it shows.
fn repaint(world: &mut World, root: Entity, camera: Entity, heavens: &Heavens) {
    let settled = world
        .get_resource::<RenderProgress>()
        .is_some_and(|progress| progress.settled());
    let Ok(mut held) = world.get_entity_mut(root) else {
        return;
    };
    if !held.contains::<PaintedHeavens>() {
        held.insert(PaintedHeavens::default());
    }
    let Some(mut painted) = held.get_mut::<PaintedHeavens>() else {
        return;
    };
    let due = painted.0.due(heavens.clone(), settled, |a, b| {
        a.far_from(b, sky_picture::PIXEL)
    });
    if due && let Some(mut repainted) = world.get_mut::<Repainted>(camera) {
        repainted.0 = repainted.0.wrapping_add(1);
    }
}

/// Has the light `entity` shine as `light` does.
fn shine(world: &mut World, entity: Entity, light: SunLight) {
    if let Some(mut held) = world.get_mut::<DirectionalLight>(entity)
        && (held.color, held.illuminance) != (light.color, light.illuminance)
    {
        held.color = light.color;
        held.illuminance = light.illuminance;
    }
}

fn same_disc(a: &SunDisk, b: &SunDisk) -> bool {
    (a.angular_size, a.intensity) == (b.angular_size, b.intensity)
}

fn lights_at(area: &Area, weather: &Weather, daylight: Daylight, look: &Look) -> Option<SkyLights> {
    area.light.sun.map(|sun| {
        SkyLights::at(
            daylight,
            sun.elevation,
            sun.azimuth,
            sun.color.color(),
            weather.clouds,
            weather.water,
            look,
        )
    })
}

/// The wind, cloud and rain `weather` makes in an area of `kind` for what the client draws, lightning
/// lighting the world `flash` of the way to a strike close by, and the color its snow covers the
/// ground in.
pub fn shown_weather(kind: &WeatherDef, weather: &Weather, flash: f32) -> ShownWeather {
    ShownWeather {
        wind: weather.wind.blowing(),
        clouds: weather.clouds,
        water: weather.water,
        rain: weather.rain,
        flash,
        snow_cover: kind.snow.as_ref().map_or(Vec3::ONE, |snow| {
            let color = snow.cover.color().to_linear();
            Vec3::new(color.red, color.green, color.blue)
        }),
        ripples: kind.rain.as_ref().and_then(|rain| rain.ripples),
    }
}

pub fn grade(light: &AreaLight) -> AreaGrade {
    tint(light.grade)
}

/// The tint `grade` lays over a picture.
pub fn tint(grade: Grade) -> AreaGrade {
    let color = grade.color.color().to_linear();
    AreaGrade {
        color: Vec3::new(color.red, color.green, color.blue),
        strength: grade.strength,
    }
}

/// The light inside the building a viewer stands in, as far as their view has taken it on: the
/// ambient light and the finish its kind names for its inside, `share` of the
/// way from the area's own. The sun and the sky stay the area's, which the building's roof and
/// walls keep out.
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq)]
pub struct IndoorLight {
    pub taken: Option<Indoors>,
    pub share: f32,
}

impl IndoorLight {
    /// The view a step nearer the light `inside` a building, or the area's own with none,
    /// `step` of the way at the most.
    pub fn nearer(self, inside: Option<Indoors>, step: f32) -> IndoorLight {
        match inside {
            Some(inside) => IndoorLight {
                taken: Some(inside),
                share: (self.share + step).min(1.0),
            },
            None => {
                let share = (self.share - step).max(0.0);
                IndoorLight {
                    taken: self.taken.filter(|_| share > 0.0),
                    share,
                }
            }
        }
    }

    /// The ambient light and the finish a view of an area lit by `light` is drawn in.
    pub fn over(&self, light: &AreaLight) -> (Rgb, Grade) {
        match self.taken {
            Some(Indoors { ambient, grade, .. }) => (
                ambient.map_or(light.ambient, |inside| {
                    light.ambient.toward(inside, self.share)
                }),
                grade.map_or(light.grade, |inside| light.grade.toward(inside, self.share)),
            ),
            None => (light.ambient, light.grade),
        }
    }
}

/// An area's ground as it is shaped: its heights, which of `terrains` is painted where, the
/// surface of its liquid, and which of `liquids` lies where.
#[derive(Clone, Copy)]
pub struct ShapedGround<'a> {
    pub terrains: &'a [TerrainId],
    pub heights: &'a Heightfield,
    pub paint: &'a PaintMap,
    pub liquid: &'a LiquidSurface,
    pub liquid_map: &'a LiquidMap,
    pub liquids: &'a [LiquidId],
}

impl<'a> ShapedGround<'a> {
    pub fn of(area: &'a Area) -> ShapedGround<'a> {
        ShapedGround {
            terrains: &area.terrains,
            heights: &area.heights,
            paint: &area.paint,
            liquid: &area.liquid,
            liquid_map: &area.liquid_map,
            liquids: &area.liquids,
        }
    }

    /// `ground` as the scenery lays it, its terrains and liquids named by `listed`, the ids of
    /// the content the scenery stands.
    pub fn played(
        ground: &'a PlayedGround,
        (terrains, liquids): (&'a [TerrainId], &'a [LiquidId]),
    ) -> ShapedGround<'a> {
        ShapedGround {
            terrains,
            heights: &ground.heights,
            paint: &ground.paint,
            liquid: &ground.liquid,
            liquid_map: &ground.liquid_map,
            liquids,
        }
    }
}

/// Lays every scenery's liquids anew once the origin has moved, so they lie round it.
fn resite(world: &mut World, mut cursor: Local<MessageCursor<OriginMoved>>) {
    let moved = world
        .get_resource::<Messages<OriginMoved>>()
        .is_some_and(|moved| cursor.read(moved).count() > 0);
    if !moved {
        return;
    }
    world.resource_scope(|world, mut streams: Mut<Streams>| {
        for streaming in streams.0.values_mut() {
            let (content, liquids) = (streaming.content.clone(), streaming.liquids.clone());
            lay_liquids(world, streaming, &content, &liquids);
        }
    });
}

/// A ground a scenery has and another to be laid on it, some of what tells the two apart not in
/// memory: for whoever lays it to read off the frame first.
pub struct UnreadGround {
    heights: [Heightfield; 2],
    paint: [PaintMap; 2],
    liquid: [LiquidSurface; 2],
    liquid_map: [LiquidMap; 2],
}

impl UnreadGround {
    /// What tells the two apart: while it is held, [`lay_ground`] reads nothing.
    pub fn read(&self) -> [HeldTiles; 4] {
        let ([was, now], [was_paint, paint]) = (&self.heights, &self.paint);
        let ([was_liquid, liquid], [was_map, map]) = (&self.liquid, &self.liquid_map);
        [
            now.read_differing(was),
            paint.read_differing(was_paint),
            liquid.read_differing(was_liquid),
            map.read_differing(was_map),
        ]
    }
}

/// What must be read before `ground` is laid on `scenery`: none where all of it is in memory.
pub fn unread_ground(
    world: &World,
    scenery: Scenery,
    ground: ShapedGround,
) -> Option<UnreadGround> {
    let was = world.resource::<Streams>().0.get(&scenery.root)?;
    let at_hand = ground.heights.differing_at_hand(&was.heights)
        && ground.paint.differing_at_hand(&was.paint)
        && ground.liquid.differing_at_hand(&was.liquid)
        && ground.liquid_map.differing_at_hand(&was.liquid_map);
    (!at_hand).then(|| UnreadGround {
        heights: [was.heights.clone(), ground.heights.clone()],
        paint: [was.paint.clone(), ground.paint.clone()],
        liquid: [was.liquid.clone(), ground.liquid.clone()],
        liquid_map: [was.liquid_map.clone(), ground.liquid_map.clone()],
    })
}

/// Lays `scenery`'s ground anew as `ground`, as a stroke shapes it.
pub fn lay_ground(world: &mut World, scenery: Scenery, ground: ShapedGround) {
    world.resource_scope(|world, mut streams: Mut<Streams>| {
        if let Some(streaming) = streams.0.get_mut(&scenery.root) {
            let content = streaming.content.clone();
            if ground.terrains != streaming.terrains {
                lay_terrains(world, streaming, &content, ground.terrains);
            }
            if ground.liquids != streaming.liquids {
                lay_liquids(world, streaming, &content, ground.liquids);
            }
            lay_streamed_ground(world, streaming, ground);
        }
    });
}

/// Paints the ground in the looks of `terrains`, read from `content`, in place of those of the
/// terrains it was painted in, once their pictures are stacked: until then it keeps the looks it
/// has. What grows on a terrain and what stands on it grow as the scenery stood them, so a
/// terrain the area has none of grows nothing until the area that lays it stands.
fn lay_terrains(
    world: &mut World,
    streaming: &mut Streaming,
    content: &Content,
    terrains: &[TerrainId],
) {
    let layers = terrain_layers(content, terrains);
    let restacked = terrain::ground_pictures(
        &layers,
        (world.resource::<Work>(), world.resource::<AssetServer>()),
    );
    world.entity_mut(streaming.terrain).insert(restacked);
    streaming.terrains = terrains.to_vec();
}

/// Lays the sheets and the looks of `liquids`, read from `content`, in place of those of the
/// liquids the scenery stood with.
fn lay_liquids(
    world: &mut World,
    streaming: &mut Streaming,
    content: &Content,
    liquids: &[LiquidId],
) {
    let looks = liquid::looks_image(&liquids::looks(content, liquids));
    let looks = world.resource_mut::<Assets<Image>>().add(looks);
    let lying = liquids::sheets(
        world,
        content,
        &streaming.area,
        liquids,
        streaming.mirrored.as_ref(),
    );
    if let Some(mut draw) = world.get_mut::<GroundDraw>(streaming.terrain) {
        draw.paint.liquids = looks;
        draw.sheets = draw
            .sheets
            .iter()
            .filter(|sheet| matches!(sheet.over, SheetOver::Terrain(_)))
            .cloned()
            .chain(lying)
            .collect();
    }
    streaming.liquids = liquids.to_vec();
}

fn lay_streamed_ground(world: &mut World, streaming: &mut Streaming, ground: ShapedGround) {
    let was = ShapedGround {
        terrains: &streaming.terrains,
        heights: &streaming.heights,
        paint: &streaming.paint,
        liquid: &streaming.liquid,
        liquid_map: &streaming.liquid_map,
        liquids: &streaming.liquids,
    };
    let changed = ground_changed(was, ground);
    lay_changed_ground(world, streaming, ground, &changed);
}

/// The ground where `now` reads otherwise than `was`, as wide as what stands on it reads it.
fn ground_changed(was: ShapedGround, now: ShapedGround) -> Vec<Rect<Meters>> {
    now.heights
        .differing(was.heights)
        .into_iter()
        .chain(now.paint.differing(was.paint))
        .chain(now.liquid.differing(was.liquid))
        .chain(now.liquid_map.differing(was.liquid_map))
        .map(|rect| rect.inflate(EDGE_REACH.0, EDGE_REACH.0))
        .collect()
}

/// Lays `ground` as the ground `streaming` stands on, `changed` where it reads otherwise.
fn lay_changed_ground(
    world: &mut World,
    streaming: &mut Streaming,
    ground: ShapedGround,
    changed: &[Rect<Meters>],
) {
    streaming.heights = ground.heights.clone();
    streaming.paint = ground.paint.clone();
    streaming.liquid = ground.liquid.clone();
    streaming.liquid_map = ground.liquid_map.clone();
    if changed.is_empty() {
        return;
    }
    if let Some(mut clipmap) = world.get_mut::<GroundClipmap>(streaming.terrain) {
        clipmap.lay(
            streaming
                .area
                .laid_on(ground.heights, ground.paint, ground.liquid),
            ground.liquid,
            ground.liquid_map,
            WINDOW_SAMPLES,
            changed,
        );
    }
    streaming
        .instances
        .ground_changed(streaming.area.size.bounds(), changed);
    streaming.grass.ground_changed(changed);
    streaming.unsettle();
}

/// How far past a tile of ground what stands on it may read the ground, so a change to the tile
/// changes it too: the samples a slope is read across, and the reach of a copy or a blade over
/// the edge of the cell it is laid out in.
const EDGE_REACH: Meters = Meters(2.0);

/// Stands the terrain of `area` under `root`: its ground drawn in the terrains laid under it, the
/// pictures white until they load, from a clipmap of the area's ground.
fn spawn_terrain(
    world: &mut World,
    content: &Content,
    area: &Area,
    look: &Look,
    root: Entity,
) -> Entity {
    let layers = terrain_layers(content, &area.terrains);
    let liquids = liquids::looks(content, &area.liquids);
    let weather = world.resource::<ShaderBoardImage>().image.clone();
    let origin = *world.resource::<RenderOrigin>();
    let (paint, pictures) = world.resource_scope(|world, mut images: Mut<Assets<Image>>| {
        let loading = (world.resource::<Work>(), world.resource::<AssetServer>());
        terrain::ground_paint(
            &layers,
            &liquids,
            &look.materials,
            weather,
            &origin,
            loading,
            &mut images,
        )
    });
    let mut clipmap = GroundClipmap::default();
    clipmap.lay(
        area.laid(),
        &area.liquid,
        &area.liquid_map,
        WINDOW_SAMPLES,
        &[],
    );
    world
        .spawn((
            GroundDraw {
                paint,
                sheets: Arc::new([]),
            },
            clipmap,
            pictures,
            Transform::default(),
            Visibility::default(),
            ChildOf(root),
        ))
        .id()
}

/// Each of `terrains` as the ground is painted with it.
fn terrain_layers(content: &Content, terrains: &[TerrainId]) -> Vec<GroundLayer> {
    terrains
        .iter()
        .map(|terrain| {
            let def = terrain.get(content);
            GroundLayer {
                color: def.color.color().to_linear(),
                picture: def
                    .picture
                    .as_ref()
                    .map(|picture| (picture.image.path(), picture.tile)),
                mottle: def.mottle,
                wet: def.wet,
                silt: def.silt,
            }
        })
        .collect()
}

fn spawn_light(
    world: &mut World,
    heights: &Heightfield,
    (light, housed): (&PointLightDef, Housed),
    rng: &mut Rng,
    root: Entity,
) -> Entity {
    let ground = heights.height_at(light.at);
    let origin = *world.resource::<RenderOrigin>();
    let lamp = Lamp {
        color: light.color.color(),
        intensity: light.intensity,
        radius: light.radius,
        flicker: light.flicker,
        shadows_from: None,
        aura: None,
    }
    .spawn(world, rng.rand_float() * std::f32::consts::TAU);
    world.entity_mut(lamp).insert((
        Transform::from_translation(origin.world_point(light.at, ground + light.height)),
        ChildOf(root),
    ));
    follow_sky(world, lamp, light.when.as_ref());
    if housed != Housed::NOWHERE {
        world.entity_mut(lamp).insert(housed);
    }
    lamp
}

/// Has `light` shine from the thing `carrier` shows, moving, turning and going with it.
pub(super) fn light_on(world: &mut World, light: &PropLight, carrier: Entity) {
    let phase = Rng::fork_of(world).rand_float() * std::f32::consts::TAU;
    let lamp = Lamp {
        color: light.color.color(),
        intensity: light.brightness,
        radius: light.radius,
        flicker: light.flicker,
        shadows_from: None,
        aura: None,
    }
    .spawn(world, phase);
    world.entity_mut(lamp).insert((
        Transform::from_translation(model_point(light.at, light.height)),
        ChildOf(carrier),
    ));
    follow_sky(world, lamp, light.when.as_ref());
}

/// The point `height` over `at` of a prop's ground, in the space of its model.
fn model_point(at: Pos<Meters>, height: Meters) -> Vec3 {
    Vec3::new(at.x as f32, height.0 as f32, at.y as f32)
}

fn follow_sky(world: &mut World, lamp: Entity, when: Option<&SkyCondition>) {
    if let Some(when) = when {
        world
            .entity_mut(lamp)
            .insert((SkyLit(when.clone()), Opacity(0.0), Visibility::Hidden));
    }
}

/// A stood light that shines as much as its condition of the sky says.
#[derive(Component)]
pub(super) struct SkyLit(SkyCondition);

/// Lets every light that follows the sky shine as much as the sky has it now, and not at all
/// on a storey lifted off the picture. One that shines none is not drawn at all.
fn light_by_sky(
    now: Res<SkyNow>,
    shown: Res<ShownStoreys>,
    mut lights: Query<(&SkyLit, Option<&Housed>, &mut Opacity, &mut Visibility)>,
) {
    let inside = shown.housed();
    for (lit, housed, mut opacity, mut visibility) in &mut lights {
        let lifted = housed.is_some_and(|housed| housed.lifted_from(inside));
        let share = if lifted { 0.0 } else { now.share(Some(&lit.0)) };
        opacity.set_if_neq(Opacity(share));
        let shown = if share > 0.0 {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        };
        visibility.set_if_neq(shown);
    }
}

/// Plans what an area's scenery stands for each sight, its lights filed off the frame.
fn planner_of(work: &Work, area: &Arc<Area>) -> Making<Arc<Planner>> {
    let area = area.clone();
    Making::Task(work.spawn(&PLANNING, async move {
        let mut lights = SpatialIndex::new(PLACEMENT_CELL);
        lights.refile_spots(area.lights.iter().map(|light| light.at));
        let mut acting = SpatialIndex::new(PLACEMENT_CELL);
        acting.refile_spots(area.acting.iter().map(|placed| placed.at));
        Arc::new(Planner {
            lights,
            acting,
            area,
        })
    }))
}

/// Whether two contents name the same files of `Row` by the same ids.
fn same_paths<Row: ContentFile>(a: &Content, b: &Content) -> bool {
    a.table::<Row>().len() == b.table::<Row>().len()
        && a.ids::<Row>().all(|id| id.path(a) == id.path(b))
}

/// Where each of the `old` prop sources stands among the `new` where it stands alike, however
/// the sources before and after it changed, and the ground under every source of either that the
/// other doesn't stand alike.
fn sources_moved(old: &[LaidModule], new: &[LaidModule]) -> (Vec<Option<u32>>, Vec<Rect<Meters>>) {
    let old_keys: Vec<SourceKey> = old.iter().map(SourceKey).collect();
    let new_keys: Vec<SourceKey> = new.iter().map(SourceKey).collect();
    let mut diff = Capture::new();
    let Ok(()) = myers::diff(&mut diff, &old_keys, 0..old.len(), &new_keys, 0..new.len());
    let mut moved = vec![None; old.len()];
    let mut touched = Vec::new();
    for op in diff.ops() {
        match *op {
            DiffOp::Equal {
                old_index,
                new_index,
                len,
            } => {
                for at in 0..len {
                    moved[old_index + at] = Some((new_index + at) as u32);
                }
            }
            _ => touched.extend(
                old[op.old_range()]
                    .iter()
                    .chain(&new[op.new_range()])
                    .filter_map(stretch_of),
            ),
        }
    }
    (moved, touched)
}

/// A prop source as two areas' sources are told apart: equal to another standing alike.
struct SourceKey<'a>(&'a LaidModule);

impl PartialEq for SourceKey<'_> {
    fn eq(&self, other: &Self) -> bool {
        match (self.0, other.0) {
            (LaidModule::Prop(a), LaidModule::Prop(b)) => a == b,
            (LaidModule::Strewn(a), LaidModule::Strewn(b)) => a == b,
            (LaidModule::Building(a), LaidModule::Building(b)) => a == b,
            (LaidModule::Floor(a), LaidModule::Floor(b)) => a == b,
            (LaidModule::Climb(a), LaidModule::Climb(b)) => a == b,
            (LaidModule::Wall(a), LaidModule::Wall(b)) => a == b,
            (LaidModule::Way(a), LaidModule::Way(b)) => a == b,
            _ => false,
        }
    }
}

// Every kind of module an area takes props from stands alike as itself.
impl Eq for SourceKey<'_> {}

// Sources that stand alike are of one kind, which is all the diff hashes them by.
impl std::hash::Hash for SourceKey<'_> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        std::mem::discriminant(self.0).hash(state);
    }
}

/// The ground a prop source stands its props over, a little wider for a prop on a chunk's edge.
fn stretch_of(source: &LaidModule) -> Option<Rect<Meters>> {
    match source {
        LaidModule::Prop(prop) => Some(Rect::new(prop.at, Size::new(0.0, 0.0))),
        LaidModule::Strewn(strewn) => Some(strewn.bounds()),
        LaidModule::Building(building) => Some(building.bounds()),
        LaidModule::Floor(Floor {
            outline: points, ..
        })
        | LaidModule::Wall(WallRun { points, .. })
        | LaidModule::Way(Way { points, .. }) => Some(Rect::from_points(points.iter().copied())),
        _ => None,
    }
    .map(|stretch| stretch.inflate(EDGE_REACH.0, EDGE_REACH.0))
}
