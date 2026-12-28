//! What stands in a world for an area: its ground as coloured meshes of its chunks, the covers
//! its terrains grow, its props on the ground, its point lights, its sun, the sky its sun lights
//! and the air over it, every one a child of one root. The client stands the area the player is
//! in; the editor stands the area it edits, on render layers of its own, and both light it alike
//! for the hour. The ground stands whole, finer the nearer the view, and the covers, props and
//! lights stand within the view's reach alone, a few a frame through `SceneryPlugin` as the view
//! moves, the covers' copies in the GPU's arenas chunk by chunk and the props node by node of a
//! tree over the ground, wider and thinned the farther off the eye, so an area costs what the
//! view takes in, however far it stretches.

mod alone;
mod covers;
pub mod expand;
mod grass;
mod instances;
mod kinds;
mod made_from;
mod plan;
mod props;
mod resting;
mod told;
pub mod tree;

mod lids;
mod liquids;
mod looks;

pub use instances::{CANOPY, PICKING, STANDING_LOTS};
pub use kinds::{PropKindAsked, PropKinds};
pub use plan::{Eyes, Sight};
pub use told::told;

pub use props::{BuiltShown, ShowsBuilt, ShowsProp, compiled_looks, extent_of, play_effects};

use alone::{LightStands, Near, StoodAlone};
use covers::Covers;
use grass::Grass;
use instances::{Instances, Made, Outlasting};
use looks::GroundLooks;
use made_from::{MadeOtherwise, SceneryParts, Sources};
use plan::{Plan, Planner};
use props::Acts;
use resting::Resting;

use std::f32::consts::PI;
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

use super::carve::CutModel;
use super::heavens::{self, Heavens, HeavensBuffer, RainMaterial, SkyMaterial, SkyWeather};
use super::lighting::Grade;
use super::material::MaterialDef;
use super::prop::{PropDef, PropId, PropLight};
use super::rain::RainField;
use super::shown_weather::{ShownWeather, ShownWeatherPlugin};
use super::stand::GrownLately;
use super::terrain::TerrainId;
use super::{
    Area, AreaLight, LaidFog, LaidModule, PlayedGround, Weather, WeatherDef, Wind, tile_alike,
};
use crate::core::aged::AgedHold;
use crate::core::chunk::{Chunk, ChunkSpan};
use crate::core::content::{Content, ContentFile, FileHashes};
use crate::core::ground::{
    HeightReads, Heightfield, HeldTiles, LiquidMap, LiquidSurface, PaintMap,
};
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
use crate::core::render::world::gpu::clipmap::{
    ClipmapLayout, GroundClipmap, KnownAs, WINDOW_SAMPLES,
};
use crate::core::render::world::gpu::draw::{GroundDraw, GroundSheet, SheetOver};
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
use crate::core::render::world::terrain::{self, GroundLayer, PictureFile};
use crate::core::render::world::{DRAWN_FRAMES_AFTER, frames_drawn};
use crate::core::render::{CameraRig, Look, View, camera};
use crate::core::spatial::SpatialIndex;
use crate::core::units::StoreyPos;
use crate::core::units::{Degrees, MeterSize, Meters};
use crate::core::vfx::board::ShaderBoardImage;
use crate::core::vfx::render as vfx_render;
use crate::core::vfx::shader::ShaderUse;
use crate::core::vfx::uniform::SiteUniform;
use crate::core::work::{self, OffFrame, Work, WorkKind, WorkStep, WorkTask, off_frame};
use crate::systems::area::sky::SkyCondition;
use crate::systems::area::sky::SkyNow;
use crate::systems::build::Indoors;
use crate::systems::build::{DoorLeaf, Floor, WallRun};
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
/// an open sky, `air` the low air the sun's shafts show in, `far` the land past the world's edge
/// under one, and `rain` and `snow` the shells its rain and its snow fall on when its weather draws
/// them under an open sky.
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
    pub far: Option<Entity>,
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
    vfx_render::hold_shaders(world, content);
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
    let looks = GroundLooks::default().following(content, &area.terrains);
    let terrain = spawn_terrain(world, content, (area, &looks), root);
    let scenery = hang_sky(world, content, area, (root, terrain), &layers);
    let covers = Covers::new(
        world,
        content,
        area,
        &looks.rows_of(content, &area.terrains),
    );
    let sky = (scenery.sky_camera).and_then(|sky_camera| picture_of(world, sky_camera));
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
    lay_floor(world, root, area);
    let streaming = Streaming {
        work,
        content: content.clone(),
        area: area.clone(),
        heights: area.heights.clone(),
        paint: area.paint.clone(),
        liquid: area.liquid.clone(),
        liquid_map: area.liquid_map.clone(),
        laid_over: None,
        aside: Aside::default(),
        grown: area.grown_lately.clone(),
        terrains: area.terrains.clone(),
        looks,
        places: None,
        liquids: area.liquids.clone(),
        mirrored: sky,
        terrain,
        grass,
        instances: Instances::new(world, content, area, covers.copies()),
        resting: Resting::of(content, area),
        covers,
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
        reading_missed: None,
        restanding: None,
    };
    world.resource_mut::<Streams>().0.insert(root, streaming);
    scenery
}

/// Tells the arena of the props under `root` how low the ground of `area` may lie.
fn lay_floor(world: &mut World, root: Entity, area: &Area) {
    world.entity_mut(root).insert(PropArena {
        floor: area.heights.relief().lowest,
    });
}

/// Hangs what is over `area` under `root`, on `layers`: its sun and sky, the air, and what falls
/// out of it, over the ground `terrain`.
fn hang_sky(
    world: &mut World,
    content: &Content,
    area: &Area,
    (root, terrain): (Entity, Entity),
    layers: &RenderLayers,
) -> Scenery {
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
    let mut far = None;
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
        sky_camera = Some(spawn_sky_camera(world, dome, layers, root));
        let edge = world.resource_scope(|world, mut materials: Mut<Assets<BackdropMaterial>>| {
            backdrop(&mut world.resource_mut::<Assets<Mesh>>(), &mut materials)
        });
        far = Some(world.spawn((edge, ChildOf(root))).id());
        rain = spawn_rain(world, content, area, root);
        snow = spawn_snow(world, content, area, root);
    }
    Scenery {
        root,
        terrain,
        sun,
        second,
        atmosphere,
        sky: dome,
        sky_camera,
        air,
        far,
        rain,
        snow,
    }
}

/// What hangs over the ground of `scenery`, as [`hang_sky`] hung it.
fn hung(scenery: &Scenery) -> impl Iterator<Item = Entity> {
    let sky_camera = scenery.sky_camera.into_iter();
    let sky_camera = sky_camera.flat_map(|hung| {
        [hung.camera, hung.sun, hung.moon]
            .into_iter()
            .chain(hung.face)
    });
    let over = [scenery.sun, scenery.second, scenery.sky, scenery.air];
    let falls = [scenery.far, scenery.rain, scenery.snow];
    (over.into_iter().chain(falls).flatten())
        .chain([scenery.atmosphere])
        .chain(sky_camera)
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
        follow_sight(world, streaming);
    });
}

/// Has the ground follow the sight, by how near the eyes come to it as far as is at hand.
fn follow_sight(world: &mut World, streaming: &mut Streaming) {
    let Some(sight) = streaming.sight else {
        return;
    };
    let nearest = nearest_ground(&sight, streaming.heights.at_hand());
    if let Some(mut clipmap) = world.get_mut::<GroundClipmap>(streaming.terrain) {
        clipmap.follow(sight.at, nearest);
        if ground_shortfall(&clipmap).any() {
            streaming.unsettle();
        }
    }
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
fn nearest_ground(sight: &Sight, heights: HeightReads<'_>) -> Meters {
    let eyes = sight.eyes;
    let layout = ClipmapLayout::of(heights.grid().size(), WINDOW_SAMPLES);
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

/// How a scenery asked to stand an area in place of the one it stands comes to: standing it, an
/// area asked for before it having come to stand while it is worked out in turn, still working one
/// out while it goes on standing the one it stood, or not at all, as only standing anew takes in
/// what the two differ in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Restood {
    Stood,
    Between,
    Standing,
    Anew,
}

/// Draws nothing `scenery` stands for the nodes of its area's scene at the paths `nodes`, from this
/// frame on, and all it stands for any other: what one who edits a node shows in its place needs
/// no room made for it. A thing whose node is moved or removed by what the scenery comes to stand
/// stays undrawn where it stood, whether its node is named still or not.
pub fn set_aside(world: &mut World, scenery: Scenery, nodes: &std::collections::HashSet<String>) {
    world.resource_scope(|world, mut streams: Mut<Streams>| {
        let Some(streaming) = streams.0.get_mut(&scenery.root) else {
            return;
        };
        if streaming.aside.0 == *nodes {
            return;
        }
        streaming.aside.0.clone_from(nodes);
        instances::settle_aside(world, streaming, scenery.root);
        take_in_alone(world, streaming, scenery.root);
    });
}

/// The nodes of an area's scene a scenery draws nothing of, by their paths.
#[derive(Default)]
struct Aside(std::collections::HashSet<String>);

impl Aside {
    fn holds(&self, origin: &str) -> bool {
        !self.0.is_empty() && self.0.contains(origin)
    }

    /// Whether the thing at a place among those written at `origins` is of one of the nodes.
    fn among(&self, origins: &[String]) -> impl Fn(u32) -> bool + use<> {
        let at: Vec<bool> = if self.0.is_empty() {
            Vec::new()
        } else {
            origins.iter().map(|origin| self.holds(origin)).collect()
        };
        move |place| at.get(place as usize).copied().unwrap_or_default()
    }
}

/// Stands `area`, read from `content`, in place of the area `scenery` stands, keeping all both
/// stand alike: the props of every chunk where none moved, came or went, the ground and what
/// grows on it wherever its tiles hold what they held, its liquids, and the lights while none
/// changed. What both stand alike is worked out off the frame, and until it is, the scenery stands
/// what it stood. An area being
/// worked out comes to stand whatever is asked for meanwhile, and the one asked for by then is
/// worked out next: however fast they follow one another, the scenery goes on after them. A ground
/// laid over the area's stays until another is laid. What is made of a thing beyond the area that
/// says otherwise now is made again of it. Anew, changing nothing, when the two differ in what only
/// standing anew takes in: the ground's size, or what the props and the materials go by.
pub fn restand(
    world: &mut World,
    scenery: &mut Scenery,
    content: &Content,
    area: &Arc<Area>,
) -> Restood {
    world.resource_scope(|world, mut streams: Mut<Streams>| {
        let Some(streaming) = streams.0.get_mut(&scenery.root) else {
            return Restood::Anew;
        };
        if Arc::ptr_eq(&streaming.area, area) {
            streaming.restanding = None;
            return Restood::Stood;
        }
        let Some(mut restanding) = streaming.restanding.take() else {
            streaming.restanding = Some(Restanding::begin(world, streaming, content, area));
            return Restood::Standing;
        };
        let latest = Arc::ptr_eq(&restanding.area, area);
        match restanding.making.made() {
            None => {
                streaming.restanding = Some(restanding);
                return Restood::Standing;
            }
            Some(None) => return Restood::Anew,
            Some(Some(_)) => {}
        }
        let Restanding {
            content: of,
            area: comes,
            making: Making::Made(Some(worked_out)),
        } = restanding
        else {
            return Restood::Anew;
        };
        if !looks_in_hand(world, streaming, &of, &comes.terrains) {
            streaming.restanding = Some(Restanding {
                content: of,
                area: comes,
                making: Making::Made(Some(worked_out)),
            });
            return Restood::Standing;
        }
        worked_out.stand(world, (scenery, streaming), &of, &comes);
        if latest {
            return Restood::Stood;
        }
        streaming.restanding = Some(Restanding::begin(world, streaming, content, area));
        Restood::Between
    })
}

/// Readies `scenery`'s ground to be painted with `terrains`, read from `content`: whether all it
/// draws them with is in hand, so ground laid in them is never drawn in a terrain's bare colour
/// first.
pub fn ready_looks(
    world: &mut World,
    scenery: Scenery,
    content: &Content,
    terrains: &[TerrainId],
) -> bool {
    world.resource_scope(|world, mut streams: Mut<Streams>| {
        (streams.bypass_change_detection().0.get_mut(&scenery.root))
            .is_none_or(|streaming| looks_in_hand(world, streaming, content, terrains))
    })
}

fn looks_in_hand(
    world: &mut World,
    streaming: &mut Streaming,
    content: &Content,
    terrains: &[TerrainId],
) -> bool {
    let was = streaming.looks.clone();
    if streaming.looks.ready(content, terrains) {
        let looks = &streaming.looks;
        terrain::repaint(world, streaming.terrain, &looks.layers(), |row| {
            looks.keeps(&was, row)
        });
    }
    terrain::pictured(world, streaming.terrain)
}

/// The area `scenery` stands.
pub fn standing_of(world: &World, scenery: Scenery) -> Option<&Arc<Area>> {
    let streaming = world.resource::<Streams>().0.get(&scenery.root)?;
    Some(&streaming.area)
}

/// An area a scenery is coming to stand in place of the one it stands, being worked out.
struct Restanding {
    content: Content,
    area: Arc<Area>,
    making: Making<Option<Restand>>,
}

impl Restanding {
    fn begin(
        world: &mut World,
        streaming: &Streaming,
        content: &Content,
        area: &Arc<Area>,
    ) -> Restanding {
        vfx_render::hold_shaders(world, content);
        let earlier = Earlier::of(streaming);
        let (of, comes) = (content.clone(), area.clone());
        let working_out = off_frame(move |off| Restand::of(earlier, &of, &comes, off));
        Restanding {
            content: content.clone(),
            area: area.clone(),
            making: Making::Task((streaming.work).spawn(&RESTANDING, working_out)),
        }
    }
}

/// The grids the ground of an area is made of.
#[derive(Clone)]
struct Grids {
    heights: Heightfield,
    paint: PaintMap,
    liquid: LiquidSurface,
    liquid_map: LiquidMap,
}

impl Grids {
    /// Whether `ground` reads the very files and edits these do.
    fn are_of(&self, ground: ShapedGround) -> bool {
        self.heights.shares_sources(ground.heights)
            && self.paint.shares_sources(ground.paint)
            && self.liquid.shares_sources(ground.liquid)
            && self.liquid_map.shares_sources(ground.liquid_map)
    }
}

/// A ground laid over the one of the area a scenery stands, as a stroke shapes it.
struct LaidOver {
    /// The area's own.
    own: Grids,
    /// Where the two may read otherwise.
    apart: Vec<Rect<Meters>>,
}

impl LaidOver {
    fn reaching(mut self, further: &[Rect<Meters>]) -> LaidOver {
        let all = self.apart.iter().chain(further).copied();
        self.apart = all.reduce(|a, b| a.union(&b)).into_iter().collect();
        self
    }
}

/// What a scenery stood when a restand began, as the restand works out what to keep of it.
struct Earlier {
    content: Content,
    area: Arc<Area>,
    /// The area's own ground, whatever is laid over it.
    ground: Grids,
    instances: Outlasting,
    sight: Option<Sight>,
}

impl Earlier {
    fn of(streaming: &Streaming) -> Earlier {
        let own = streaming.laid_over.as_ref().map(|laid| laid.own.clone());
        Earlier {
            content: streaming.content.clone(),
            area: streaming.area.clone(),
            ground: own.unwrap_or_else(|| streaming.grids()),
            instances: streaming.instances.outlasting(),
            sight: streaming.sight,
        }
    }
}

/// What a scenery keeps of what it stood to stand another area: the ground as it keeps what it
/// worked out of what reads the same, where the ground changed, and which prop sources changed.
struct Restand {
    earlier: Earlier,
    ground: Grids,
    changed: Vec<Rect<Meters>>,
    /// What the instances are stood by.
    made: Made,
    /// The ground under all that stands by itself near the view, which is stood on it on the frame.
    under_alone: AgedHold,
    /// Where each of the prop sources stood stands among those to stand, where it stands alike.
    moved: Vec<Option<u32>>,
    touched: Vec<Rect<Meters>>,
    /// The ground something else lies over than before, which its covers grow round.
    covered: Vec<Rect<Meters>>,
    resting: Resting,
    otherwise: MadeOtherwise,
    /// Whether the lights and the props that act are as they were, so a plan of them holds.
    planned_alike: bool,
}

impl Restand {
    /// What `earlier` keeps to stand `area` of `content`: none when only standing anew takes in
    /// what the two differ in.
    fn of(earlier: Earlier, content: &Content, area: &Area, _: &OffFrame) -> Option<Restand> {
        let was = &earlier.content;
        let hashes = (
            &was.built::<FileHashes>().0,
            &content.built::<FileHashes>().0,
        );
        let (before, now) = (SceneryParts::of(&earlier.area), SceneryParts::of(area));
        let SceneryParts {
            size,
            terrains,
            heights,
            paint,
            made_terrains,
            liquid,
            liquid_map,
            warmth,
            stands,
            strew_clearing,
            snap_surfaces,
            sources,
            built,
            lights,
            acting,
            stood_on,
            // What they are otherwise is told among what the two are made from.
            liquids: _,
            light: _,
            weather: _,
            prop_kinds: _,
        } = now;
        let alike = size == before.size
            && same_paths::<PropDef>(was, content)
            && same_paths::<MaterialDef>(was, content);
        if !alike {
            return None;
        }
        let otherwise = MadeOtherwise::between(
            (was, &before),
            (content, &now),
            &earlier.instances.held(was),
        );
        let stood = &earlier.ground;
        let (heights, raised) = heights.keeping(&stood.heights, |key| {
            tile_alike(&stood.heights, heights, key, hashes)
        });
        let (paint, painted) = paint.keeping(&stood.paint, |key| {
            tile_alike(&stood.paint, paint, key, hashes)
        });
        let (liquid, flooded) = liquid.keeping(&stood.liquid, |key| {
            tile_alike(&stood.liquid, liquid, key, hashes)
        });
        let (liquid_map, filled) = liquid_map.keeping(&stood.liquid_map, |key| {
            tile_alike(&stood.liquid_map, liquid_map, key, hashes)
        });
        let named = before.terrains.iter().map(|terrain| terrain.path(was));
        let renumbered = (named.zip(terrains)).any(|(was, now)| was != now.path(content));
        let laid_otherwise =
            renumbered || warmth != before.warmth || made_terrains != before.made_terrains;
        let relaid = laid_otherwise.then(|| size.bounds());
        let changed = [raised, painted, flooded, filled].into_iter().flatten();
        let changed = changed.chain(relaid).map(as_wide_as_read).collect();
        let props = &otherwise.props;
        let (moved, sourced) = sources_moved(before.sources, sources, props);
        // What grows on a terrain only one of the two has grows where the paint says otherwise.
        let both = before.terrains.len().min(terrains.len());
        let grows_otherwise = !stands.alike_on(both, before.stands)
            || stands.kinds().any(|prop| props.contains(&prop));
        let grown = grows_otherwise.then(|| size.bounds());
        let resting = Resting::of(content, area);
        let decks = stood_on.changes_from(before.stood_on);
        let floors = snap_surfaces.changes_from(before.snap_surfaces);
        let mut touched = sourced;
        touched.extend(built.changes_from(before.built));
        touched.extend(
            strew_clearing
                .changes_from(before.strew_clearing)
                .map(as_wide_as_read),
        );
        touched.extend(grown);
        let over: Vec<Rect<Meters>> = touched
            .iter()
            .chain(&floors)
            .chain(&decks)
            .copied()
            .collect();
        touched.extend(resting.on_props(&floors));
        touched.extend(resting.on_ground(area, &decks));
        let under_alone = earlier.sight.map(|sight| {
            let sight = sight.widened();
            let near = alone_in(area).filter(|at| sight.keeps(*at));
            resting.hold_under(near, (&heights, &liquid))
        });
        Some(Restand {
            under_alone: under_alone.unwrap_or_default(),
            planned_alike: lights == before.lights && acting == before.acting,
            covered: resting.lying_over(area, &over),
            resting,
            otherwise,
            made: Made::of(content, area, &earlier.instances),
            ground: Grids {
                heights,
                paint,
                liquid,
                liquid_map,
            },
            changed,
            moved,
            touched,
            earlier,
        })
    }

    /// Stands `area` of `content` in `streaming` in place of what it stood, on the ground laid over
    /// the area's where one is: whoever laid it lays the area's again once it is done with.
    fn stand(
        self,
        world: &mut World,
        (scenery, streaming): (&mut Scenery, &mut Streaming),
        content: &Content,
        area: &Arc<Area>,
    ) {
        let laid_over = streaming.laid_over.take();
        let laid_with = laid_over
            .as_ref()
            .and_then(|_| streaming.laid_with(content));
        let stays = laid_with.is_some();
        let (terrains, liquids) =
            laid_with.unwrap_or_else(|| (area.terrains.clone(), area.liquids.clone()));
        let mirrored = streaming.mirrored.clone();
        rehang_sky(
            world,
            content,
            (&streaming.area, area),
            scenery,
            &self.otherwise,
        );
        streaming.mirrored =
            (scenery.sky_camera).and_then(|sky_camera| picture_of(world, sky_camera));
        lay_terrains(world, streaming, content, (area, &terrains));
        if !self.otherwise.covers.is_empty() {
            lay_covers(world, streaming, content, area, &self.otherwise.covers);
        }
        if self.otherwise.liquids || streaming.mirrored != mirrored {
            lay_liquids(world, streaming, content, &liquids);
        }
        streaming.liquids = liquids;
        let grown = match laid_over {
            Some(laid_over) if stays => {
                let laid_over = laid_over.reaching(&self.changed);
                let grown = GrownLately::default();
                grown.take_in(&area.grown_lately, area.size.bounds(), &laid_over.apart);
                streaming.laid_over = Some(LaidOver {
                    own: self.ground,
                    ..laid_over
                });
                Arc::new(grown)
            }
            laid_over => {
                let mut changed = self.changed;
                changed.extend(laid_over.into_iter().flat_map(|laid_over| laid_over.apart));
                let Grids {
                    heights,
                    paint,
                    liquid,
                    liquid_map,
                } = &self.ground;
                let ground = ShapedGround {
                    terrains: &area.terrains,
                    heights,
                    paint,
                    liquid,
                    liquid_map,
                    liquids: &area.liquids,
                };
                lay_changed_ground(world, streaming, (area, ground), &changed);
                area.grown_lately.clone()
            }
        };
        let moved = &self.moved;
        streaming.instances.sources_changed(
            area.size.bounds(),
            self.made,
            &self.touched,
            &self.otherwise,
            |source| moved.get(source as usize).copied().flatten(),
        );
        streaming
            .instances
            .lids_changed(area.size.bounds(), &self.covered);
        streaming.grass.ground_changed(&self.covered);
        if !self.planned_alike {
            streaming.planner = planner_of(&streaming.work, area);
            streaming.planning = None;
            streaming.plan = None;
        }
        streaming.resting = self.resting;
        lay_floor(world, scenery.root, area);
        let replaced = (
            std::mem::replace(&mut streaming.area, area.clone()),
            std::mem::replace(&mut streaming.content, content.clone()),
            self.earlier,
        );
        streaming.grown = grown;
        take_in_alone(world, streaming, scenery.root);
        work::drop_off_thread((replaced, self.under_alone));
        streaming.unsettle();
    }
}

/// Whether any scenery an eye looks at has yet to stand what its sight takes in.
pub fn standing(world: &World) -> bool {
    sceneries_standing(world) > 0
}

pub static LACKING_GROUND: WorkKind = WorkKind::new("Lacking ground read", WorkStep::Loading);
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
    let streams = world.resource::<Streams>().0.values();
    let lacking = streams.filter(|streaming| streaming.seen && streaming.lacks_reads());
    let work = world.resource::<Work>();
    work.report_awaited(&LACKING_GROUND, lacking.count() as u32);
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
    /// The ground above, where it isn't the area's own.
    laid_over: Option<LaidOver>,
    /// The nodes whose things it draws nothing of.
    aside: Aside,
    /// What the area's stands grow on that ground in the chunks asked about lately.
    grown: Arc<GrownLately>,
    /// The terrains of the ground it stands on, by their number in the paint: the area's, or those
    /// of a stroke laid over it.
    terrains: Vec<TerrainId>,
    looks: GroundLooks,
    /// The place of each of those terrains among the area's, by which all that grows on them is
    /// known, where a stroke numbers any of the area's otherwise.
    places: Option<Arc<[u8]>>,
    /// The liquids whose sheets lie and whose looks the ground reads, by their place in the
    /// liquid map.
    liquids: Vec<LiquidId>,
    /// The picture of the sky the liquids' sheets mirror, where the area has one.
    mirrored: Option<Handle<Image>>,
    terrain: Entity,
    covers: Covers,
    grass: Grass,
    instances: Instances,
    /// How far what stands on the area's ground reads it.
    resting: Resting,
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
    /// The ground reads at hand found missing, being worked out.
    reading_missed: Option<WorkTask<()>>,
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

    /// The ground it stands on.
    fn grids(&self) -> Grids {
        Grids {
            heights: self.heights.clone(),
            paint: self.paint.clone(),
            liquid: self.liquid.clone(),
            liquid_map: self.liquid_map.clone(),
        }
    }

    /// The terrains and the liquids of the ground it stands on as `content` has them: none where
    /// it lacks any of them.
    fn laid_with(&self, content: &Content) -> Option<(Vec<TerrainId>, Vec<LiquidId>)> {
        let terrains = self.terrains.iter();
        let terrains = terrains.map(|terrain| content.by_path(terrain.path(&self.content)));
        let liquids = self.liquids.iter();
        let liquids = liquids.map(|liquid| content.by_path(liquid.path(&self.content)));
        Some((
            terrains.collect::<Option<_>>()?,
            liquids.collect::<Option<_>>()?,
        ))
    }

    /// How the prop at `index` of those that act does, as `content`, the one the world holds,
    /// tells it, on as much of its ground as is at hand.
    fn acts(&self, content: &Content, index: usize) -> Acts {
        let ground = (self.heights.at_hand(), self.liquid.at_hand());
        Acts::of(content, (&self.content, &self.area), ground, index)
    }

    /// How the light at `index` stands, on as much of its ground as is at hand.
    fn light(&self, index: usize) -> LightStands {
        LightStands::of(&self.area, self.heights.at_hand(), index)
    }

    /// Whether a read of its ground at hand made do with less than there is, and what it lacked has
    /// yet to be worked out.
    fn lacks_reads(&self) -> bool {
        self.reading_missed.is_some()
            || self.heights.missed_any()
            || self.liquid.missed_any()
            || self.area.missed_any()
    }

    /// Whether streaming has nothing to do until the sight moves.
    fn idle(&self) -> bool {
        self.sight.is_none() || self.stood()
    }
}

#[derive(Default)]
struct Stood {
    lights: StoodAlone<LightStands>,
    /// What stands for each prop that acts of its own accord, by its place among those.
    acting: StoodAlone<Acts>,
}

/// How placements are filed to be found near the view, and the side of the leaves of the
/// quadtree the props stand over.
const PLACEMENT_CELL: Meters = Meters(32.0);
const PARTS_TAKEN_DOWN_PER_FRAME: usize = 2000;

fn stream(world: &mut World) {
    world.resource_scope(|world, mut streams: Mut<Streams>| {
        for (&root, streaming) in streams.bypass_change_detection().0.iter_mut() {
            read_missed(world, streaming);
            if !streaming.idle() {
                replan(world, streaming);
                stream_plan(world, root, streaming);
            }
        }
    });
}

/// Has the ground that reads at hand found missing worked out off the frame, whoever read it, and
/// what the scenery told by it told again once it is.
fn read_missed(world: &mut World, streaming: &mut Streaming) {
    if let Some(task) = streaming.reading_missed.take() {
        if let Err(task) = Handoff::of(world).take(task) {
            streaming.reading_missed = Some(task);
            return;
        }
        follow_sight(world, streaming);
    }
    if streaming.lacks_reads() {
        let (heights, liquid) = (streaming.heights.clone(), streaming.liquid.clone());
        let area = streaming.area.clone();
        streaming.reading_missed = Some(streaming.work.spawn(&READING_TILES, async move {
            heights.work_out_missed();
            liquid.work_out_missed();
            area.work_out_missed();
        }));
    }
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
    let task = (streaming.work).spawn(
        &PLANNING,
        off_frame(move |off| planner.plan(sight, heights.whole(off))),
    );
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
    shortfalls.canopy = instances::lay_canopy(world, streaming);
    // The ground has yet to read a canopy laid in this very frame.
    shortfalls.ground = world
        .get::<GroundClipmap>(streaming.terrain)
        .map(ground_shortfall)
        .unwrap_or_default();
    shortfalls.grass = grass::grow(world, streaming, &plan.seen);
    shortfalls.props += stream_lights(world, streaming, &plan, root);
    shortfalls.props += stream_acting(world, streaming, &plan, root);
    streaming.shortfalls = shortfalls;
    streaming.whole = !shortfalls.total().any() && !streaming.instances.outdated();
    if streaming.whole {
        drop_past(world, streaming);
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
pub(super) fn held_heights(heights: HeightReads<'_>, bounds: Rect<Meters>) -> (Meters, Meters) {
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

/// Stands the lights `plan` stands, takes down those it no longer keeps, and has those whose
/// ground changed stand as it lies now: what of that waits for the ground to be read.
fn stream_lights(
    world: &mut World,
    streaming: &mut Streaming,
    plan: &Plan,
    root: Entity,
) -> Shortfall {
    let mut rng = Rng::fork_of(world);
    let mut light = |world: &mut World, light: &LightStands| light.stand(world, root, &mut rng);
    streaming.stood.lights.keep(world, &plan.lights.kept);
    let mut waiting = Shortfall::default();
    for index in streaming.stood.lights.outdated() {
        if footing_at_hand(streaming, streaming.area.lights[index].at) {
            let stands = streaming.light(index);
            streaming
                .stood
                .lights
                .stand(world, (index, stands), &mut light);
        } else {
            waiting.stale += 1;
        }
    }
    for &index in &plan.lights.near {
        let aside = streaming.aside.holds(&streaming.area.light_origins[index]);
        if aside || streaming.stood.lights.holds(index) {
            continue;
        }
        if footing_at_hand(streaming, streaming.area.lights[index].at) {
            let stands = streaming.light(index);
            streaming
                .stood
                .lights
                .stand(world, (index, stands), &mut light);
        } else {
            waiting.missing += 1;
        }
    }
    waiting
}

/// Stands something for each prop `plan` stands that acts of its own accord, for its vfx to
/// play on and its ripples to spread from, as [`stream_lights`] stands the lights.
fn stream_acting(
    world: &mut World,
    streaming: &mut Streaming,
    plan: &Plan,
    root: Entity,
) -> Shortfall {
    let content = world.resource::<Content>().clone();
    let stand = |world: &mut World, acts: &Acts| acts.stand(world, root);
    streaming.stood.acting.keep(world, &plan.acting.kept);
    let mut waiting = Shortfall::default();
    for index in streaming.stood.acting.outdated() {
        if footing_at_hand(streaming, streaming.area.acting[index].at) {
            let stands = streaming.acts(&content, index);
            streaming.stood.acting.stand(world, (index, stands), stand);
        } else {
            waiting.stale += 1;
        }
    }
    for &index in &plan.acting.near {
        let aside = streaming.aside.holds(&streaming.area.acting_origins[index]);
        if aside || streaming.stood.acting.holds(index) {
            continue;
        }
        if footing_at_hand(streaming, streaming.area.acting[index].at) {
            let stands = streaming.acts(&content, index);
            streaming.stood.acting.stand(world, (index, stands), stand);
        } else {
            waiting.missing += 1;
        }
    }
    waiting
}

/// Whether the ground that what stands by itself at `at` reads is in memory, so standing it works
/// nothing out on the frame: where it isn't, it is read off it.
fn footing_at_hand(streaming: &mut Streaming, at: Pos<Meters>) -> bool {
    let under = streaming.resting.under(at);
    if streaming.heights.is_warm(under) && streaming.liquid.is_warm(under) {
        return true;
    }
    // Read once and let go of since, or read before the ground changed.
    for chunk in ChunkSpan::holding(under).chunks() {
        streaming.worked_out.remove(&chunk);
    }
    ground_loaded(streaming, under);
    false
}

/// Has every prop that acts do so as the content now loaded tells it.
fn renew_acting(world: &mut World) {
    let content = world.resource::<Content>().clone();
    world.resource_scope(|world, mut streams: Mut<Streams>| {
        for (&root, streaming) in streams.bypass_change_detection().0.iter_mut() {
            let stand = |world: &mut World, acts: &Acts| acts.stand(world, root);
            for index in streaming.stood.acting.places() {
                let stands = streaming.acts(&content, index);
                streaming.stood.acting.stand(world, (index, stands), stand);
            }
            outdate_unread(streaming);
        }
    });
}

/// Has the lights and the props that act stand again once the ground under them is read, where
/// they were stood by as much of it as was at hand.
fn outdate_unread(streaming: &mut Streaming) {
    let area = streaming.area.clone();
    let (lights, acting) = (
        streaming.stood.lights.places(),
        streaming.stood.acting.places(),
    );
    let mut unread = |at: Pos<Meters>| !footing_at_hand(streaming, at);
    let lights: HashSet<usize> = (lights.into_iter())
        .filter(|index| unread(area.lights[*index].at))
        .collect();
    let acting: HashSet<usize> = (acting.into_iter())
        .filter(|index| unread(area.acting[*index].at))
        .collect();
    if lights.is_empty() && acting.is_empty() {
        return;
    }
    streaming
        .stood
        .lights
        .outdate(|index| lights.contains(&index));
    streaming
        .stood
        .acting
        .outdate(|index| acting.contains(&index));
    streaming.unsettle();
}

/// Has the lights and the props that act on the ground in `changed` stand as it lies now, once it
/// is read.
fn raise_alone(streaming: &mut Streaming, changed: &[Rect<Meters>]) {
    let moved = |at: Pos<Meters>| changed.iter().any(|stretch| stretch.contains(at));
    let Streaming { stood, area, .. } = streaming;
    stood.lights.outdate(|index| moved(area.lights[index].at));
    stood.acting.outdate(|index| moved(area.acting[index].at));
}

/// Where all of `area` that stands by itself does: its lights and the props that act.
fn alone_in(area: &Area) -> impl Iterator<Item = Pos<Meters>> {
    let lights = area.lights.iter().map(|light| light.at);
    lights.chain(area.acting.iter().map(|placed| placed.at))
}

/// Has the lights and the props that act stand as the area the scenery has come to stand has
/// them, at once: a plan for them is made off the frame, and none may go out until it is.
fn take_in_alone(world: &mut World, streaming: &mut Streaming, root: Entity) {
    let Some(sight) = streaming.sight.map(Sight::widened) else {
        return;
    };
    let near = |at: Pos<Meters>| {
        sight
            .keeps(at)
            .then(|| at.distance_to(sight.at) <= sight.reach.0)
    };
    let area = streaming.area.clone();
    let lights = (area.lights.iter().enumerate()).filter_map(|(index, light)| {
        let begins = near(light.at)?;
        if streaming.aside.holds(&area.light_origins[index]) {
            return None;
        }
        let stands = streaming.light(index);
        Some(Near {
            index,
            stands,
            begins,
        })
    });
    let lights = lights.collect();
    let mut rng = Rng::fork_of(world);
    let light = |world: &mut World, light: &LightStands| light.stand(world, root, &mut rng);
    streaming.stood.lights.take_in(world, lights, light);
    let content = world.resource::<Content>().clone();
    let acting = (area.acting.iter().enumerate()).filter_map(|(index, placed)| {
        let begins = near(placed.at)?;
        if streaming.aside.holds(&area.acting_origins[index]) {
            return None;
        }
        let stands = streaming.acts(&content, index);
        Some(Near {
            index,
            stands,
            begins,
        })
    });
    let acting = acting.collect();
    let stand = |world: &mut World, acts: &Acts| acts.stand(world, root);
    streaming.stood.acting.take_in(world, acting, stand);
    outdate_unread(streaming);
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
        held_heights(area.heights.at_hand(), Rect::new(under, Size::zero())).0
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
        let cast = world.resource_mut::<CloudSheet>().lay(placed, in_field);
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
            match picture {
                Some(picture) => hold(world, camera, HazeSky(picture)),
                None => let_go::<HazeSky>(world, camera),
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
        None => let_go::<FlatAir>(world, camera),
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

/// Takes its `C` from `entity`, if it holds one.
fn let_go<C: Component>(world: &mut World, entity: Entity) {
    if let Ok(mut held) = world.get_entity_mut(entity)
        && held.contains::<C>()
    {
        held.remove::<C>();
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

/// Has what hangs over `area` be as `content` says in place of how it hung over the area before
/// it: what is told each frame by the light goes on hanging, a sky painted otherwise is painted so
/// on the dome that hangs, and what falls otherwise is hung again, as all of it is where the light
/// comes to be of other parts.
fn rehang_sky(
    world: &mut World,
    content: &Content,
    (before, area): (&Area, &Area),
    scenery: &mut Scenery,
    otherwise: &MadeOtherwise,
) {
    let (was, now) = (&before.light, &area.light);
    let of_the_same_parts = was.sun.is_some() == now.sun.is_some()
        && was.over() == now.over()
        && was.dome_drawn().is_some() == now.dome_drawn().is_some();
    let root = scenery.root;
    if !of_the_same_parts {
        let layers = (world.get::<Propagate<RenderLayers>>(root))
            .map_or_else(RenderLayers::default, |layers| layers.0.clone());
        for hanging in hung(scenery) {
            world.despawn(hanging);
        }
        *scenery = hang_sky(world, content, area, (root, scenery.terrain), &layers);
        forget_painted(world, root);
        return;
    }
    if otherwise.dome
        && let Some(look) = now.dome_drawn()
    {
        repaint_dome(world, content, look, scenery);
    }
    if !now.over().is_air() {
        return;
    }
    type Hang = fn(&mut World, &Content, &Area, Entity) -> Option<Entity>;
    let falls: [(bool, &mut Option<Entity>, Hang); 2] = [
        (otherwise.rain, &mut scenery.rain, spawn_rain),
        (otherwise.snow, &mut scenery.snow, spawn_snow),
    ];
    for (otherwise, hanging, hang) in falls {
        if otherwise {
            if let Some(gone) = hanging.take() {
                world.despawn(gone);
            }
            *hanging = hang(world, content, area, root);
        }
    }
}

/// Paints the sky that hangs over `scenery` as `look` says, on its dome and in its picture alike.
fn repaint_dome(world: &mut World, content: &Content, look: &ShaderUse, scenery: &Scenery) {
    let Some(shader) = vfx_render::compiled_shader(world, content, look.shader) else {
        return;
    };
    let params = look.uniform(content);
    let face = scenery.sky_camera.and_then(|sky_camera| sky_camera.face);
    for painted in scenery.sky.into_iter().chain(face) {
        let material = world.get::<MeshMaterial3d<SkyMaterial>>(painted);
        let Some(material) = material.map(|material| material.0.id()) else {
            continue;
        };
        let mut materials = world.resource_mut::<Assets<SkyMaterial>>();
        if let Some(mut material) = materials.get_mut(material) {
            material.params = params;
            material.shader = shader.clone();
        }
    }
    forget_painted(world, scenery.root);
}

/// Has the picture of the sky under `root` painted again, however still the heavens hang.
fn forget_painted(world: &mut World, root: Entity) {
    if let Some(mut painted) = world.get_mut::<PaintedHeavens>(root) {
        painted.0.forget();
    }
}

/// The dome the area's sky is painted on, its shader filled with the look's parameters.
fn spawn_dome(
    world: &mut World,
    content: &Content,
    look: &ShaderUse,
    root: Entity,
) -> Option<Entity> {
    let shader = vfx_render::compiled_shader(world, content, look.shader)?;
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

/// The shells `area`'s rain is drawn on, where its weather brings any.
fn spawn_rain(world: &mut World, content: &Content, area: &Area, root: Entity) -> Option<Entity> {
    let rain = area.weather.rain.as_ref()?;
    spawn_fall(world, content, &rain.drawn_by, &rain.shells, root)
}

/// The shells `area`'s snow is drawn on, where its weather brings any.
fn spawn_snow(world: &mut World, content: &Content, area: &Area, root: Entity) -> Option<Entity> {
    let snow = area.weather.snow.as_ref()?;
    spawn_fall(world, content, &snow.drawn_by, &snow.shells, root)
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
    let compiled = vfx_render::compiled_shader(world, content, drawn_by.shader)?;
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
    (!ground_at_hand(was, ground)).then(|| UnreadGround {
        heights: [was.heights.clone(), ground.heights.clone()],
        paint: [was.paint.clone(), ground.paint.clone()],
        liquid: [was.liquid.clone(), ground.liquid.clone()],
        liquid_map: [was.liquid_map.clone(), ground.liquid_map.clone()],
    })
}

/// Whether all that tells `ground` apart from what `streaming` stands on is in memory.
fn ground_at_hand(streaming: &Streaming, ground: ShapedGround) -> bool {
    ground.heights.differing_at_hand(&streaming.heights)
        && ground.paint.differing_at_hand(&streaming.paint)
        && ground.liquid.differing_at_hand(&streaming.liquid)
        && ground.liquid_map.differing_at_hand(&streaming.liquid_map)
}

/// Lays `scenery`'s ground anew as `ground`, as a stroke shapes it, which stays whatever area comes
/// to stand on it until another is laid.
pub fn lay_ground(world: &mut World, scenery: Scenery, ground: ShapedGround) {
    world.resource_scope(|world, mut streams: Mut<Streams>| {
        if let Some(streaming) = streams.0.get_mut(&scenery.root) {
            let content = streaming.content.clone();
            let renumbered =
                (streaming.terrains.iter().zip(ground.terrains)).any(|(was, now)| was != now);
            let area = streaming.area.clone();
            lay_terrains(world, streaming, &content, (&area, ground.terrains));
            if ground.liquids != streaming.liquids {
                lay_liquids(world, streaming, &content, ground.liquids);
            }
            let laid_over = streaming.laid_over.take().unwrap_or_else(|| LaidOver {
                own: streaming.grids(),
                apart: Vec::new(),
            });
            let changed = lay_streamed_ground(world, streaming, ground, renumbered);
            streaming.laid_over =
                (!laid_over.own.are_of(ground)).then(|| laid_over.reaching(&changed));
        }
    });
}

/// Paints the ground in the looks of `terrains`, read from `content`, in place of those of the
/// terrains it was painted in, whose looks stay until none of it is drawn in them. What grows on a
/// terrain and what stands on it grow as `area`, the one standing on it, has them.
fn lay_terrains(
    world: &mut World,
    streaming: &mut Streaming,
    content: &Content,
    (area, terrains): (&Area, &[TerrainId]),
) {
    let looks = streaming.looks.following(content, terrains);
    let places = looks.places_among(content, &area.terrains);
    let layers = looks.layers();
    if streaming.looks.layers() != layers {
        let was = &streaming.looks;
        terrain::repaint(world, streaming.terrain, &layers, |row| {
            looks.keeps(was, row)
        });
    }
    if let Some(mut clipmap) = world.get_mut::<GroundClipmap>(streaming.terrain) {
        clipmap.read_by(KnownAs {
            looks: looks.rows().clone(),
            grown: places.clone().unwrap_or_default(),
        });
    }
    streaming.places = places;
    streaming.looks = looks;
    streaming.terrains = terrains.to_vec();
}

/// Lets go of the looks, the sheets and the grass of the terrains no longer painted, once none of
/// the ground is drawn in them.
fn drop_past(world: &mut World, streaming: &mut Streaming) {
    let terrain = streaming.terrain;
    streaming.looks.drop_past();
    streaming.grass.drop_past(world, terrain);
    let sheets = streaming.covers.sheets();
    if let Some(mut draw) = world.get_mut::<GroundDraw>(terrain) {
        let past = |sheet: &GroundSheet| {
            matches!(sheet.over, SheetOver::Terrain(_))
                && !sheets.iter().any(|laid| laid.over == sheet.over)
        };
        if draw.sheets.iter().any(past) {
            let kept = draw.sheets.iter().filter(|sheet| !past(sheet)).cloned();
            draw.sheets = kept.collect();
        }
    }
}

/// Has the covers of the terrains at `slots` among `area`'s grow as `content` tells in place of how
/// they grew, what they grew standing until what replaces it does.
fn lay_covers(
    world: &mut World,
    streaming: &mut Streaming,
    content: &Content,
    area: &Area,
    slots: &HashSet<usize>,
) {
    let both = streaming.area.terrains.len().min(area.terrains.len());
    let otherwise = slots.iter().any(|slot| *slot < both);
    let looks = streaming.looks.rows_of(content, &area.terrains);
    let covers = (streaming.covers).following(world, content, (area, &looks), slots);
    if let Some(mut draw) = world.get_mut::<GroundDraw>(streaming.terrain) {
        let kept = (draw.sheets.iter()).filter(|sheet| match sheet.over {
            SheetOver::Terrain(look) => !streaming.looks.rows().contains(&look),
            _ => true,
        });
        draw.sheets = covers.sheets().into_iter().chain(kept.cloned()).collect();
    }
    (streaming.instances).copies_changed(covers.copies(), otherwise);
    let terrain = streaming.terrain;
    streaming.grass.follow(world, terrain, covers.grass());
    streaming.covers = covers;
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

/// Lays `ground` as the ground `streaming` stands on: where the two read otherwise, which is all
/// over the tiles painted anew once a number in the paint names another terrain (`renumbered`),
/// since what they say alike means another then.
fn lay_streamed_ground(
    world: &mut World,
    streaming: &mut Streaming,
    ground: ShapedGround,
    renumbered: bool,
) -> Vec<Rect<Meters>> {
    let was = ShapedGround {
        terrains: &streaming.terrains,
        heights: &streaming.heights,
        paint: &streaming.paint,
        liquid: &streaming.liquid,
        liquid_map: &streaming.liquid_map,
        liquids: &streaming.liquids,
    };
    let mut changed = ground_changed(was, ground);
    if renumbered {
        let retiled = ground.paint.retiled(was.paint).into_iter();
        changed.extend(retiled.map(as_wide_as_read));
    }
    let area = streaming.area.clone();
    lay_changed_ground(world, streaming, (&area, ground), &changed);
    if !changed.is_empty() {
        let raised = streaming.resting.on_ground(&streaming.area, &changed);
        raise_alone(streaming, &raised);
    }
    changed
}

/// The ground where `now` reads otherwise than `was`, as wide as what stands on it reads it.
fn ground_changed(was: ShapedGround, now: ShapedGround) -> Vec<Rect<Meters>> {
    now.heights
        .differing(was.heights)
        .into_iter()
        .chain(now.paint.differing(was.paint))
        .chain(now.liquid.differing(was.liquid))
        .chain(now.liquid_map.differing(was.liquid_map))
        .map(as_wide_as_read)
        .collect()
}

/// The ground that reads what lies in `rect`, itself among it.
pub(in crate::systems::area) fn as_wide_as_read(rect: Rect<Meters>) -> Rect<Meters> {
    rect.inflate(EDGE_REACH.0, EDGE_REACH.0)
}

/// Lays `ground`, shaped of `area`'s, as the ground `streaming` stands on, `changed` where it reads
/// otherwise.
fn lay_changed_ground(
    world: &mut World,
    streaming: &mut Streaming,
    (area, ground): (&Area, ShapedGround),
    changed: &[Rect<Meters>],
) {
    streaming.heights = ground.heights.clone();
    streaming.paint = ground.paint.clone();
    streaming.liquid = ground.liquid.clone();
    streaming.liquid_map = ground.liquid_map.clone();
    if changed.is_empty() {
        return;
    }
    // Work under way goes on reading what grew on the ground it was set out on.
    let grown = GrownLately::default();
    grown.take_in(&streaming.grown, streaming.area.size.bounds(), changed);
    streaming.grown = Arc::new(grown);
    if let Some(mut clipmap) = world.get_mut::<GroundClipmap>(streaming.terrain) {
        clipmap.lay(
            area.laid_on(ground.heights, ground.paint, ground.liquid),
            ground.liquid,
            ground.liquid_map,
            WINDOW_SAMPLES,
            changed,
        );
    }
    let bounds = streaming.area.size.bounds();
    let props = streaming.resting.on_ground(&streaming.area, changed);
    let covered = streaming.resting.lying_over(&streaming.area, changed);
    streaming.instances.ground_changed(bounds, &props);
    streaming.instances.lids_changed(bounds, &covered);
    streaming.grass.ground_changed(&covered);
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
    (area, looks): (&Area, &GroundLooks),
    root: Entity,
) -> Entity {
    let mut clipmap = GroundClipmap::default();
    clipmap.read_by(KnownAs {
        looks: looks.rows().clone(),
        grown: Arc::default(),
    });
    clipmap.lay(
        area.laid(),
        &area.liquid,
        &area.liquid_map,
        WINDOW_SAMPLES,
        &[],
    );
    let standing = (Transform::default(), Visibility::default());
    let terrain = world.spawn((clipmap, standing, ChildOf(root))).id();
    let layers = looks.layers();
    let liquids = liquids::looks(content, &area.liquids);
    let finish = world.resource::<Look>().materials;
    let board = world.resource::<ShaderBoardImage>().image.clone();
    terrain::paint(world, terrain, &layers, &liquids, &finish, board);
    terrain
}

/// Each of `terrains` as the ground is painted with it.
fn terrain_layers(content: &Content, terrains: &[TerrainId]) -> Vec<GroundLayer> {
    let hashes = content.built::<FileHashes>();
    terrains
        .iter()
        .map(|terrain| {
            let def = terrain.get(content);
            GroundLayer {
                color: def.color.color().to_linear(),
                picture: def.picture.as_ref().and_then(|picture| {
                    let path = picture.image.path();
                    let holds = hashes.0.get(&path)?.clone();
                    Some((PictureFile { path, holds }, picture.tile))
                }),
                mottle: def.mottle,
                wet: def.wet,
                silt: def.silt,
            }
        })
        .collect()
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

/// Whether every id of `Row` that both contents have names the same file in both: what only one
/// has, nothing made of the other names.
pub(in crate::systems::area) fn same_paths<Row: ContentFile>(a: &Content, b: &Content) -> bool {
    let both = a.table::<Row>().len().min(b.table::<Row>().len());
    (a.ids::<Row>().filter(|id| id.index() < both)).all(|id| id.path(a) == id.path(b))
}

/// Where each of the `old` prop sources stands among the `new` where it stands alike, however
/// the sources before and after it changed, and the ground under every source of either that the
/// other doesn't stand alike, as it doesn't one that stands any of the props `otherwise`.
fn sources_moved(
    old: Sources,
    new: Sources,
    otherwise: &HashSet<PropId>,
) -> (Vec<Option<u32>>, Vec<Rect<Meters>>) {
    fn keys<'a>(
        sources: Sources<'a>,
        otherwise: &HashSet<PropId>,
        time: InTime,
    ) -> Vec<SourceKey<'a>> {
        (0..sources.modules.len())
            .map(|source| SourceKey::of(sources, source, otherwise, time))
            .collect()
    }
    let (old_keys, new_keys) = (
        keys(old, otherwise, InTime::Earlier),
        keys(new, otherwise, InTime::Later),
    );
    let (old, new) = (old.modules, new.modules);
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
struct SourceKey<'a> {
    module: &'a LaidModule,
    /// The part of a building it stands in, the door it is, and how the gates standing in it cut
    /// it, none of which it says itself.
    housed: Housed,
    door: Option<&'a DoorLeaf>,
    cut: Option<&'a CutModel>,
    /// Which of the two areas' it is, where the props it stands stand otherwise in one than in the
    /// other.
    only_in: Option<InTime>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum InTime {
    Earlier,
    Later,
}

impl<'a> SourceKey<'a> {
    fn of(
        sources: Sources<'a>,
        source: usize,
        otherwise: &HashSet<PropId>,
        time: InTime,
    ) -> SourceKey<'a> {
        let Sources {
            modules,
            housing,
            door_leaves,
            carvings,
        } = sources;
        let module = &modules[source];
        let changed = match module {
            LaidModule::Prop(prop) => otherwise.contains(&prop.prop),
            LaidModule::Strewn(strewn) => {
                (strewn.scatter.props.iter()).any(|prop| otherwise.contains(prop))
            }
            // What is built is told apart by its shapes, and the rest stand no props.
            LaidModule::Building(_)
            | LaidModule::Floor(_)
            | LaidModule::Wall(_)
            | LaidModule::Way(_)
            | LaidModule::Climb(_) => false,
            LaidModule::Object(_)
            | LaidModule::Light(_)
            | LaidModule::Fog(_)
            | LaidModule::Spawner(_)
            | LaidModule::Population(_)
            | LaidModule::Resident(_)
            | LaidModule::Does(_)
            | LaidModule::Rounds(_)
            | LaidModule::Region(_)
            | LaidModule::Safe(_)
            | LaidModule::Heard(_) => false,
        };
        let place = source as u32;
        SourceKey {
            module,
            housed: housing.get(source).copied().unwrap_or(Housed::NOWHERE),
            door: door_leaves.get(&place),
            cut: carvings.cut_of(place).map(|cut| &carvings.cuts[cut]),
            only_in: changed.then_some(time),
        }
    }
}

impl PartialEq for SourceKey<'_> {
    fn eq(&self, other: &Self) -> bool {
        let SourceKey {
            module,
            housed,
            door,
            cut,
            only_in,
        } = self;
        *only_in == other.only_in
            && *housed == other.housed
            && *door == other.door
            && *cut == other.cut
            && same_module(module, other.module)
    }
}

// Every kind of module an area takes props from stands alike as itself.
impl Eq for SourceKey<'_> {}

// Sources that stand alike are of one kind, which is all the diff hashes them by.
impl std::hash::Hash for SourceKey<'_> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        std::mem::discriminant(self.module).hash(state);
    }
}

fn same_module(a: &LaidModule, b: &LaidModule) -> bool {
    match a {
        LaidModule::Prop(a) => matches!(b, LaidModule::Prop(b) if a == b),
        LaidModule::Strewn(a) => matches!(b, LaidModule::Strewn(b) if a == b),
        LaidModule::Building(a) => matches!(b, LaidModule::Building(b) if a == b),
        LaidModule::Floor(a) => matches!(b, LaidModule::Floor(b) if a == b),
        LaidModule::Wall(a) => matches!(b, LaidModule::Wall(b) if a == b),
        LaidModule::Way(a) => matches!(b, LaidModule::Way(b) if a == b),
        LaidModule::Climb(a) => matches!(b, LaidModule::Climb(b) if a == b),
        LaidModule::Object(_)
        | LaidModule::Light(_)
        | LaidModule::Fog(_)
        | LaidModule::Spawner(_)
        | LaidModule::Population(_)
        | LaidModule::Resident(_)
        | LaidModule::Does(_)
        | LaidModule::Rounds(_)
        | LaidModule::Region(_)
        | LaidModule::Safe(_)
        | LaidModule::Heard(_) => false,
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
        LaidModule::Climb(climb) => {
            let aside = climb.width.0 / 2.0;
            Some(Rect::from_points([climb.foot, climb.top]).inflate(aside, aside))
        }
        LaidModule::Object(_)
        | LaidModule::Light(_)
        | LaidModule::Fog(_)
        | LaidModule::Spawner(_)
        | LaidModule::Population(_)
        | LaidModule::Resident(_)
        | LaidModule::Does(_)
        | LaidModule::Rounds(_)
        | LaidModule::Region(_)
        | LaidModule::Safe(_)
        | LaidModule::Heard(_) => None,
    }
    .map(as_wide_as_read)
}
