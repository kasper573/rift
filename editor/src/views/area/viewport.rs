//! The viewport of an area: the game's own renderer drawing the edited area into a picture the
//! view shows, from the view's orbit camera, on render layers of its own so several viewports can
//! stand in one world. The view asks for what it wants drawn each frame; the viewport stands the
//! scenery when the picture changes, swaps the terrain while a brush stroke shapes it, and keeps
//! the ghost of what is being placed and the cast of residents under the pointer.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Weak};

use bevy::camera::visibility::RenderLayers;
use bevy::camera::{CameraOutputMode, ClearColorConfig, RenderTarget};
use bevy::ecs::entity::{EntityMapper, MapEntities};
use bevy::image::ImageSampler;
use bevy::math::DVec3;
use bevy::prelude::*;
use bevy::render::render_resource::{BlendState, TextureFormat, TextureUsages};
use bevy_egui::{EguiTextureHandle, EguiUserTextures};
use engine::core::audio::playback::{self, PlaySfx, SfxId, SfxPlace};
use engine::core::content::Content;
use engine::core::geometry::PlacedShape;
use engine::core::ground::HousedIn;
use engine::core::math::{Pos, Rect, Size};
use engine::core::render::origin::{self, OriginFrame};
use engine::core::render::video::VideoPreferences;
use engine::core::render::world::body::{self, Body, Figure};
use engine::core::render::world::clouds::CloudDrift;
use engine::core::render::world::gpu::pick::Picking;
use engine::core::render::world::layers::Layered;
use engine::core::render::world::mannequin::Mannequin;
use engine::core::render::world::mannequin::mannequin;
use engine::core::render::world::plumb::Plumb;
use engine::core::render::world::rig_clip::{self, PendingClips};
use engine::core::render::world::sky::Daylight;
use engine::core::render::world::{DRAWN_FRAMES_AFTER, frames_drawn};
use engine::core::render::{CameraFocus, GroundHeights, Look, RenderOrigin, WorldPlace, camera};
use engine::core::time::{ServerClock, UnixMillis, server_now};
use engine::core::units::{Degrees, HourOfDay, Meters, Seconds, Storey, StoreyPos};
use engine::core::vfx::render::{DrawnOver, SiteExtent, VfxPreview, screen_piece};
use engine::core::vfx::standing::StandingVfx;
use engine::core::vfx::{PathStop, VfxId, VfxInstance, VfxParams, VfxPart, VfxSite};
use engine::core::work::{Work, WorkKind, WorkStep, WorkTask, WorkUnderWay};
use engine::systems::actor::layering::{self, HandHold, Layering};
use engine::systems::actor::render;
use engine::systems::actor::rigging::BodyRig;
use engine::systems::actor::skeleton::Cue;
use engine::systems::actor::stance::{HandIndex, StanceId};
use engine::systems::actor::{Action, ActorModel, BodyId, Hitbox, Pose, foot_height, mirror};
use engine::systems::area::prop::{PropDef, PropEffect, PropId};
use engine::systems::area::rain::{self, RainField};
use engine::systems::area::render::view_reach;
use engine::systems::area::scenery::{
    self, CloudShade, Eyes, ShapedGround, ShowsProp, Sight, UntoldGround,
};
use engine::systems::area::sky;
use engine::systems::area::sky::Sky;
use engine::systems::area::{Area, Picture, PlayedGround, Weather};
use engine::systems::area::{TerrainDef, TerrainId};
use engine::systems::build::Indoors;
use engine::systems::item::PropHold;
use engine::systems::liquid::ripples::RippledGround;
use engine::systems::liquid::shown::ShownLiquids;
use engine::systems::liquid::{LiquidDef, LiquidId};
use engine::systems::movement::RenderPosition;
use engine::systems::notification::pop::{PopFrom, Pops, leaves_at};
use serde::{Deserialize, Serialize};
use ui::egui;

use super::brush::DabNumber;
use super::camera::{OrbitCamera, view_from};
use super::in_hand::{AskedInHand, StandingInHand};
use super::overlays::{GroundLines, OutlineSet};
use super::render_sync::{StagePick, StandingScene, Stands};
use crate::app::Editor;
use crate::doc::{HeldNode, Unplaced};
use crate::project::{FilesStep, Project, SceneVersion};
use crate::stage::live::{LivePop, LiveShown};
use crate::tabs::EditorPage;
use crate::views::area::camera::LENS;
use engine::core::render::world::gpu::clearing::{Clearing, ClearingAim};

const FIRST_LAYER: usize = 400;
/// How many layers past its own the overlay of a view is drawn on, and after which cameras.
const OVERLAY_LAYERS: usize = 400;
const OVERLAY_ORDER: isize = -39;
/// How tall a plate stands over a head, in points.
const PLATE: f32 = 20.0;
const AWAITING_GROUND: &str = "Loading the ground";
const AWAITING_BODIES: &str = "Loading the model";
/// How many frames after one is drawn the work it set going is told of.
const TOLD_AFTER: u64 = 1;
/// The moment the clock effects are played by starts from: far enough on for any of them to have
/// started before it.
const LONG_AGO: UnixMillis = UnixMillis(1_000_000_000);

static READING_TOPS: WorkKind = WorkKind::new("Reading the stroked ground", WorkStep::Loading);
static READING_CHANGES: WorkKind = WorkKind::new("Reading the changed ground", WorkStep::Loading);

/// How the clouds of a view's weather come over it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewClouds {
    /// As they drift.
    AsTheyDrift,
    /// Drifted on to some that rain, where its weather does.
    Sought,
    /// None shade or rain on it: a picture that must look alike whatever is shown beside it.
    LeftOut,
}

/// What a view asks its viewport to show this frame.
pub struct Request {
    pub key: String,
    pub size: [u32; 2],
    pub pixels_per_point: f32,
    pub camera: OrbitCamera,
    /// Where the camera stands, tilted clear of the ground as the view worked it out.
    pub transform: Transform,
    /// What the view shows: a new picture stands the scenery again.
    pub picture: Arc<Picture>,
    /// What of the project's files the picture is of, and the change that wrote the stroke: none
    /// where the view follows no files, or the stroke is not written yet.
    pub pictured_of: Option<PicturedOf>,
    pub stroke_step: Option<FilesStep>,
    /// Whether the terrain is shown as a stroke still shapes it, or until its files are written.
    pub stroking: bool,
    /// The last dab a brush made of a stroke the picture doesn't hold yet.
    pub dabbed: Option<DabNumber>,
    /// The weather the area is shown under, and the hour of the game's day: none in the light
    /// it is authored in.
    pub weather: Weather,
    pub hour: Option<HourOfDay>,
    /// How hard the rain fell that the ground lies as left by, wet from it or under its snow.
    pub rained: f32,
    /// How the clouds of its weather come over it.
    pub clouds: ViewClouds,
    pub content: Content,
    /// The terrain as a brush stroke is shaping it, shown in place of the picture's.
    pub stroke: Option<StrokeTerrain>,
    /// The terrain in hand to paint with, readied before a stroke lays any.
    pub paints: Option<TerrainId>,
    pub ghost: Option<Ghost>,
    /// What the card in hand would build.
    pub in_hand: AskedInHand,
    pub cast: Arc<[StandingActor]>,
    pub silent: bool,
    /// The effect played on the cast or the ground, of a view that shows one.
    pub effect: Option<PlayedEffect>,
    /// What a live world shows there.
    pub live: Option<LiveShown>,
    /// The models standing beside the scenery: the resources of a spawner's preview.
    pub stood: Arc<[Ghost]>,
    /// The sets of outlines drawn, each laid apart from the other.
    pub outlines: [OutlineSet; 2],
    /// The shapes of the modules marked though nothing asks for them.
    pub shapes: GroundLines,
    /// The pixel of the picture the pointer is over, none while it is off it.
    pub pointer: Option<UVec2>,
    /// The storey of a building the view is inside of: what lies over it is lifted off the
    /// picture.
    pub lifted: Option<HousedIn>,
    /// What the inside of that building is, where its kind says.
    pub indoors: Option<Indoors>,
}

/// The area or the saved group a picture is of, as of which change of the files, and which version of
/// its scene it shows where that is known.
#[derive(Clone)]
pub struct PicturedOf {
    pub bundle: String,
    pub step: FilesStep,
    pub scene: Option<SceneVersion>,
}

/// An effect a stage plays over and over: what it is drawn as, on what, and where in its run.
#[derive(Clone, PartialEq)]
pub struct PlayedEffect {
    pub on: PlayedOn,
    pub vfx: VfxId,
    pub params: VfxParams,
    pub preview: VfxPreview,
    /// The effect played on each of the cast besides, as an area's plays on everyone inside it.
    pub inside: Option<VfxId>,
    /// How big each of the cast is, and the model beside it.
    pub sizes: Vec<SiteExtent>,
    pub ghost: Option<SiteExtent>,
    pub at: Seconds,
    pub round: Option<EffectRound>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EffectRound {
    pub number: u64,
    pub ends: Seconds,
}

/// An effect as a viewport plays it, on the ground of the area it was begun over.
struct PlayingEffect {
    effect: PlayedEffect,
    over: Arc<Area>,
    instances: Vec<Entity>,
}

/// What an effect plays on.
#[derive(Clone, Debug, PartialEq)]
pub enum PlayedOn {
    /// One of the cast, by its place.
    Cast(usize),
    /// The model standing beside the cast.
    Ghost,
    Area(PlacedShape),
    /// From one of the cast to another.
    Between(usize, usize),
}

/// The ground a stroke shapes as it is played, numbered so it is laid again only when the stroke
/// moves on.
#[derive(Clone)]
pub struct StrokeTerrain {
    pub revision: u64,
    /// The last dab of the brush laid on it.
    pub dab: Option<DabNumber>,
    pub ground: Arc<PlayedGround>,
    /// The files of the terrains the paint names, by their place in it.
    pub terrains: Vec<String>,
    /// The files of the liquids the liquid map names, by their place in it.
    pub liquids: Vec<String>,
}

/// A model shown where nothing of the scene stands: a prop following the pointer before it is
/// placed, or a resource of a spawner's preview.
#[derive(Clone, PartialEq)]
pub struct Ghost {
    pub prop: PropId,
    pub place: WorldPlace,
}

/// A rig standing in the area as the view shows it: a resident or one of a spawner's preview,
/// looping its clip, or a model held at one moment of a clip on a turntable.
#[derive(Clone, PartialEq)]
pub struct StandingActor {
    pub body: Figure,
    pub clip: Option<StageClip>,
    pub place: WorldPlace,
    pub held: Option<Seconds>,
    /// The cues of its clip it crossed since the last frame, which it sounds where it stands as a
    /// body in the game does.
    pub crossed: Vec<Cue>,
    pub props: Vec<StandingProp>,
    /// The layers of its body the rig runs over its clip, when a stage asks for them.
    pub layers: Option<StageLayers>,
    pub shows: AlwaysShows,
}

/// The vfx a body has on it all the time, and how big the body they play on is.
#[derive(Bundle, Clone, PartialEq)]
pub struct AlwaysShows {
    effects: StandingVfx,
    extent: SiteExtent,
}

impl AlwaysShows {
    pub fn of(model: &ActorModel) -> AlwaysShows {
        let hitbox = model.hitbox();
        AlwaysShows {
            effects: StandingVfx::playing(model.def().effects.clone()),
            extent: SiteExtent {
                footprint: Vec2::splat(hitbox.radius.0 as f32 * 2.0),
                height: hitbox.height.0 as f32,
            },
        }
    }
}

/// A clip a stage plays on a rig: the animation at `animation` of the glTF file at `file`, played
/// through `pairs` of our joints and his when it was made on others.
#[derive(Clone, Debug, PartialEq)]
pub struct StageClip {
    pub file: String,
    pub animation: usize,
    pub pairs: Option<Vec<(String, String)>>,
}

impl StageClip {
    /// The clip at `played` among `rig`'s, as the game plays it.
    pub fn played(rig: &BodyRig, played: usize) -> StageClip {
        let clip = &rig.clips[played];
        StageClip {
            file: clip.file.as_str().to_owned(),
            animation: clip.animation,
            pairs: clip.source.map(|source| rig.joint_pairs(source)),
        }
    }
}

/// What a stood rig's layers are told each frame, as the game tells a puppet's: the body that
/// has them, the action shown, the stance it is shown in, and whether a foot came down.
#[derive(Clone, Copy, PartialEq)]
pub struct StageLayers {
    pub body: BodyId,
    pub action: Action,
    pub stance: Option<StanceId>,
    pub stepped: bool,
}

/// The layers a stood rig was asked to run, and whether they have been put on its joints.
#[derive(Component)]
struct StageLayering {
    asked: StageLayers,
    put: bool,
}

/// A prop a standing rig holds in `hand`, as `hold` has the hand carry it: the scene of `prop` under
/// the rig's joint `joint`, placed there by `transform`, hanging plumb from there by `plumb` if it
/// does.
#[derive(Clone, PartialEq)]
pub struct StandingProp {
    pub hand: HandIndex,
    pub joint: String,
    pub prop: PropId,
    pub transform: Transform,
    pub plumb: Option<Plumb>,
    pub hold: Option<PropHold>,
}

/// The props a stood rig holds, and those hung so far.
#[derive(Component)]
struct StageProps {
    props: Vec<StandingProp>,
    hung: Vec<Entity>,
}

impl StandingActor {
    /// Whether the same rig in the same clip stands here, however it is dressed, placed or held.
    fn same_rig(&self, other: &StandingActor) -> bool {
        self.body.rig == other.body.rig && self.clip == other.clip
    }
}

/// The picture a viewport last drew, for the view to show and draw over.
#[derive(Clone, Copy)]
pub struct DrawnViewport {
    pub texture: egui::TextureId,
    pub size: [u32; 2],
    /// The camera the picture was drawn from, which the overlays project through so they agree
    /// with it.
    pub camera: OrbitCamera,
}

#[derive(Default)]
pub struct Viewports {
    shown: HashMap<String, RenderedView>,
    /// What the world last found under the pointer in the picture of each view.
    picked: HashMap<String, StagePick>,
    requests: Vec<Request>,
    layers: Vec<usize>,
    /// The area whose liquids the world ripples.
    rippled: Option<Arc<Area>>,
    /// The load of the project what stands was last looked over for.
    generation: Option<u64>,
    /// How far the clouds over what stands have drifted.
    clouds: Vec2,
}

impl Viewports {
    pub(crate) fn clouds(&self) -> Vec2 {
        self.clouds
    }

    /// The ground the scenery of the view `key` was last drawn over, once it has been drawn.
    pub(super) fn drawn_over(&self, key: &str) -> Option<Rect<Meters>> {
        self.shown.get(key)?.drawn_over
    }
}

/// What a view's picture holds of the changes made to the files.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq)]
pub struct ShownStep {
    /// The change its scene stands as of.
    pub scene: Option<FilesStep>,
    /// The change that wrote the stroke whose ground it shows.
    pub stroke: Option<FilesStep>,
    /// Whether it shows other ground than its scene's.
    pub stroked: bool,
    /// Whether that is the ground of a stroke not written yet, with all that was laid by hand on it.
    pub stroking: bool,
    /// The last dab a brush made of a stroke its scene doesn't stand yet, and the last on the
    /// ground it shows.
    pub dabbed: Option<DabNumber>,
    pub dab: Option<DabNumber>,
}

/// A ground whose changes are being read before it is laid.
struct ReadingChanges {
    /// The stroke whose ground it is: none where it is the scene's own.
    stroke: Option<StrokeTerrain>,
    reading: WorkTask<()>,
}

struct RenderedView {
    layer: usize,
    root: Entity,
    camera: Entity,
    image: Handle<Image>,
    texture: egui::TextureId,
    size: [u32; 2],
    rendered: OrbitCamera,
    scene: StandingScene,
    /// The stroke whose terrain is laid, and the last dab on it.
    shaped: Option<u64>,
    dab: Option<DabNumber>,
    /// The stroke whose terrain's top tiles are being read before it is laid.
    reading_tops: Option<(StrokeTerrain, WorkTask<()>)>,
    reading_changes: Option<ReadingChanges>,
    ghost: Option<(PropId, Entity)>,
    in_hand: StandingInHand,
    stood: Option<(Arc<[Ghost]>, Vec<Entity>)>,
    cast: Option<(Arc<[StandingActor]>, Vec<Entity>)>,
    effect: Option<PlayingEffect>,
    live: LiveDrawn,
    /// Whether all it is of has been seen since it was first asked for, and what it waited on last
    /// until then.
    whole: bool,
    awaited: &'static str,
    /// How many frames had been drawn when all it is of first stood in it.
    stood_at: Option<u64>,
    /// The pictures asked for from the one that stands on, each with what it is of.
    asked: VecDeque<(Weak<Area>, PicturedOf)>,
    /// The ground its scenery was last drawn over.
    drawn_over: Option<Rect<Meters>>,
    shows: ShownStep,
    /// From the frame of the joint that holds the first prop of what stands there to the picture.
    holding: Option<Mat4>,
}

impl Viewports {
    /// Asks for `request` to be drawn for the next frame.
    pub fn request(&mut self, request: Request) {
        self.requests.push(request);
    }

    /// What the views have asked to be drawn since the world last drew them, in the order they
    /// asked.
    pub fn asked(&self) -> &[Request] {
        &self.requests
    }

    /// Whether any view shows the world this frame.
    pub fn showing(&self) -> bool {
        !self.shown.is_empty()
    }

    /// What the picture of the view `key` holds of the changes made to the files.
    pub fn shown_step(&self, key: &str) -> Option<ShownStep> {
        Some(self.shown.get(key)?.shows)
    }

    /// Whether every view drawn this frame shows all its scenery's sight does.
    pub fn show_whole(&self, world: &World) -> bool {
        self.shown
            .values()
            .filter(|view| {
                world
                    .get::<Camera>(view.camera)
                    .is_some_and(|camera| camera.is_active)
            })
            .all(|view| view.scene.shows(world))
    }

    /// What the world last found under the pointer in the view `key`'s picture.
    pub fn picked(&self, key: &str) -> Option<&StagePick> {
        self.picked.get(key)
    }

    /// Takes in what the world finds under the pointer in the view `key`'s picture.
    pub fn found(&mut self, key: &str, pick: Option<StagePick>) {
        match pick {
            Some(pick) => drop(self.picked.insert(key.to_owned(), pick)),
            None => drop(self.picked.remove(key)),
        }
    }

    /// Whether every view asked for this frame tells positions from where `camera` does.
    pub(crate) fn asked_beside(&self, camera: &OrbitCamera) -> bool {
        let origins = self.requests.iter().map(|request| request.camera.origin());
        origins.into_iter().all(|origin| origin == camera.origin())
    }

    /// The image the view `key` is drawn into, once all it shows stands there.
    pub(crate) fn drawn_whole(&self, world: &World, key: &str) -> Option<Handle<Image>> {
        let view = self.shown.get(key)?;
        view.scene.shows(world).then(|| view.image.clone())
    }

    /// What takes a point of the frame of the joint that holds the first prop in the view `key` to
    /// where it is in the picture last drawn, in clip space.
    pub fn holding(&self, key: &str) -> Option<Mat4> {
        self.shown.get(key)?.holding
    }

    /// The picture last drawn for the view `key` once it has shown all it is of, or what it waits
    /// on until then.
    pub fn whole(&self, key: &str) -> Result<DrawnViewport, &'static str> {
        let view = self.shown.get(key);
        match view.zip(self.shown(key)) {
            Some((view, shown)) if view.whole => Ok(shown),
            _ => Err(view.map_or(AWAITING_GROUND, |view| view.awaited)),
        }
    }

    /// The picture last drawn for the view `key`.
    pub fn shown(&self, key: &str) -> Option<DrawnViewport> {
        let viewport = self.shown.get(key)?;
        Some(DrawnViewport {
            texture: viewport.texture,
            size: viewport.size,
            camera: viewport.rendered,
        })
    }
}

/// The clock the views play their effects by, where no server tells one.
pub fn clock() -> ServerClock {
    let mut clock = ServerClock::default();
    clock.record(LONG_AGO, Seconds(0.0));
    clock
}

/// Draws every viewport asked for this frame, keeps standing but undrawn those whose bundle's tab
/// stays open behind another, so coming back to the tab shows the scene as it stood, and lets go
/// of the rest.
pub fn sync(editor: &mut Editor, world: &mut World) {
    let requests = std::mem::take(&mut editor.views.area.viewports.requests);
    let requested: HashSet<&str> = requests
        .iter()
        .map(|request| request.key.as_str())
        .collect();
    let open: HashSet<String> = editor
        .tabs
        .pages()
        .filter_map(EditorPage::scene)
        .map(super::view_key)
        .collect();
    let viewports = &mut editor.views.area.viewports;
    let loaded = editor
        .project
        .as_ref()
        .and_then(|project| Some((project.content.clone()?, project.content_generation)));
    let gone: Vec<String> = viewports
        .shown
        .keys()
        .filter(|key| loaded.is_none() || !requested.contains(key.as_str()) && !open.contains(*key))
        .cloned()
        .collect();
    for key in gone {
        if let Some(viewport) = viewports.shown.remove(&key) {
            viewports.layers.retain(|layer| *layer != viewport.layer);
            viewports.picked.remove(&key);
            viewport.despawn(world);
        }
    }
    if loaded.is_none() {
        return;
    }
    for (key, viewport) in &viewports.shown {
        if !requested.contains(key.as_str()) {
            viewport.set_active(world, false);
            viewport.scene.unsee(world);
        }
    }
    let generation = loaded.map(|(_, generation)| generation);
    if viewports.generation != generation {
        viewports.generation = generation;
        for (key, viewport) in &mut viewports.shown {
            viewport.renew(world, requested.contains(key.as_str()));
        }
    }
    // The rain, the snow, the ripples and the clouds' shadows are the world's own, one field of
    // each: they fall and spread over the last view drawn that shows rain or the ground it left,
    // or the last drawn, and the shadows over every view under the same weather.
    let under_clouds = || {
        let requests = requests.iter().rev();
        requests.filter(|request| request.clouds != ViewClouds::LeftOut)
    };
    let weathered = under_clouds()
        .find(|request| request.weather.rain > 0.0 || request.rained > 0.0)
        .or(under_clouds().next())
        .map(|request| (request.key.clone(), request.weather));
    if weathered.is_none() {
        world.remove_resource::<RippledGround>();
        viewports.rippled = None;
    }
    let mut lifting = None;
    for request in requests {
        let made = !viewports.shown.contains_key(&request.key);
        let viewport = viewports
            .shown
            .entry(request.key.clone())
            .or_insert_with(|| {
                let layer = (FIRST_LAYER..)
                    .find(|layer| !viewports.layers.contains(layer))
                    .unwrap_or(FIRST_LAYER);
                viewports.layers.push(layer);
                RenderedView::spawn(world, layer, request.size)
            });
        // The frame that first draws a view makes all the view is drawn through, and the frame
        // that first draws a scene all the scene is drawn with: a view made this frame stands
        // its scene from the next, so that no one frame makes both.
        if made {
            continue;
        }
        if let Some(inside) = request.lifted {
            // Aimed at the eye itself, so that nothing stands in the way of it to clear.
            lifting = Some(ClearingAim {
                camera: viewport.camera,
                target: request.transform.translation,
                span: Vec3::ZERO,
                girth: 0.0,
                everything: false,
                inside: Some(inside),
                step: 1.0,
                radius: Meters(0.0),
            });
        }
        let shade = match &weathered {
            Some((_, weather))
                if request.clouds != ViewClouds::LeftOut && *weather == request.weather =>
            {
                CloudShade::Falls
            }
            _ => CloudShade::LeftOut,
        };
        let weathered = (weathered.as_ref()).is_some_and(|(key, _)| *key == request.key);
        if weathered {
            ripple(world, &mut viewports.rippled, &request);
        }
        let key = request.key.clone();
        let pick = viewport.draw(world, editor.project.as_ref(), request, (weathered, shade));
        viewports.found(&key, pick);
    }
    world
        .resource_mut::<Clearing>()
        .set_if_neq(Clearing(lifting));
    hang_props(world);
    run_layers(world);
    let sounds = mirror::draw(world);
    if !editor.views.toggles.muted {
        play(world, sounds.into_iter().map(|sound| sound.id));
    }
    if let Some(clouds) = world.get_resource::<CloudDrift>() {
        editor.views.area.viewports.clouds = clouds.drift();
    }
    for viewport in editor.views.area.viewports.shown.values_mut() {
        viewport.holding = viewport.holds_through(world);
        viewport.look_over(world);
    }
}

/// Tells the world the liquids of the scene `request` shows and where its view looks, for the
/// rain to break them there as it breaks the game's; `rippled` is the area last told.
fn ripple(world: &mut World, rippled: &mut Option<Arc<Area>>, request: &Request) {
    let area = &request.picture.area;
    let told = world
        .get_resource::<RippledGround>()
        .filter(|_| rippled.as_ref().is_some_and(|was| Arc::ptr_eq(was, area)))
        .map(|told| told.ground.clone());
    let ground = told.unwrap_or_else(|| {
        world.insert_resource(ShownLiquids::of(&request.content, area));
        *rippled = Some(area.clone());
        Arc::new(GroundHeights {
            heights: area.heights.clone(),
            liquid: area.liquid.clone(),
            stood: area.stood_on().clone(),
            bounds: area.heights.size().bounds(),
        })
    });
    let at = request.camera.target;
    let high = area.heights.at_hand().height_at(at);
    world.insert_resource(RippledGround {
        ground,
        subject: request.camera.origin().world_point(at, high),
    });
}

/// What stands and plays in a view for what a live world shows, each by the entity it is there,
/// and what bursts over it.
#[derive(Default)]
struct LiveDrawn {
    actors: HashMap<Entity, Entity>,
    effects: HashMap<Entity, Entity>,
    pops: Pops,
    /// The camera that draws the pops over the picture.
    overlay: Option<Entity>,
}

impl LiveDrawn {
    fn clear(&mut self, world: &mut World) {
        self.pops.clear(world);
        self.let_go_overlay(world);
        for (_, entity) in self.actors.drain().chain(self.effects.drain()) {
            world.despawn(entity);
        }
    }

    fn let_go_overlay(&mut self, world: &mut World) {
        if let Some(overlay) = self.overlay.take() {
            world.despawn(overlay);
        }
    }
}

/// Names the actors of a live world as a view has them, and anything else as nothing there.
struct Mirrored<'a>(&'a HashMap<Entity, Entity>);

impl EntityMapper for Mirrored<'_> {
    fn get_mapped(&mut self, source: Entity) -> Entity {
        self.0.get(&source).copied().unwrap_or(Entity::PLACEHOLDER)
    }

    fn set_mapped(&mut self, _: Entity, _: Entity) {}
}

impl RenderedView {
    fn spawn(world: &mut World, layer: usize, size: [u32; 2]) -> RenderedView {
        let grade = world.resource::<Look>().picture;
        let (image, texture) = render_target(world, size, ImageSampler::linear());
        let root = world
            .spawn((
                OriginFrame,
                Transform::default(),
                Visibility::default(),
                bevy::app::Propagate(RenderLayers::from_layers(&[layer])),
            ))
            .id();
        let camera = world
            .spawn((
                Camera3d::default(),
                Camera {
                    order: -40 - (layer - FIRST_LAYER) as isize,
                    clear_color: ClearColorConfig::Custom(Color::BLACK),
                    ..default()
                },
                RenderTarget::Image(image.clone().into()),
                camera::lens(LENS, size[0], size[1]),
                camera::picture(grade),
                RenderLayers::from_layers(&[layer]),
                Transform::default(),
                Picking::default(),
            ))
            .id();
        RenderedView {
            layer,
            root,
            camera,
            image,
            texture,
            size,
            rendered: OrbitCamera::default(),
            scene: StandingScene::new(root, layer, camera),
            shaped: None,
            dab: None,
            reading_tops: None,
            reading_changes: None,
            ghost: None,
            in_hand: StandingInHand::default(),
            stood: None,
            cast: None,
            effect: None,
            live: LiveDrawn::default(),
            whole: false,
            awaited: AWAITING_GROUND,
            stood_at: None,
            asked: VecDeque::new(),
            drawn_over: None,
            shows: ShownStep::default(),
            holding: None,
        }
    }

    fn holds_through(&self, world: &World) -> Option<Mat4> {
        let (_, stood) = self.cast.as_ref()?;
        let props = world.get::<StageProps>(*stood.first()?)?;
        let joint = world.get::<ChildOf>(*props.hung.first()?)?.parent();
        let joint = world.get::<GlobalTransform>(joint)?.to_matrix();
        let eye = world.get::<GlobalTransform>(self.camera)?.to_matrix();
        let camera = world.get::<Camera>(self.camera)?;
        Some(camera.clip_from_view() * eye.inverse() * joint)
    }

    fn set_active(&self, world: &mut World, active: bool) {
        if let Some(mut camera) = world.get_mut::<Camera>(self.camera) {
            camera.is_active = active;
        }
    }

    /// Draws what `request` asks for of the files of `project`, the rain falling over it where it is
    /// the view `weathered` and its clouds' `shade` over it: what the world found under the pointer.
    fn draw(
        &mut self,
        world: &mut World,
        project: Option<&Project>,
        mut request: Request,
        (weathered, shade): (bool, CloudShade),
    ) -> Option<StagePick> {
        self.set_active(world, true);
        origin::move_origin(world, request.camera.origin());
        let lens = request.camera.lens();
        let relensed = lens != self.rendered.lens();
        if request.size != self.size && request.size[0] > 0 && request.size[1] > 0 {
            world
                .resource_mut::<EguiUserTextures>()
                .remove_image(&self.image);
            let (image, texture) = render_target(world, request.size, ImageSampler::linear());
            self.image = image;
            self.texture = texture;
            self.size = request.size;
            if let Ok(mut camera) = world.get_entity_mut(self.camera) {
                camera.insert((
                    RenderTarget::Image(self.image.clone().into()),
                    camera::lens(lens, request.size[0], request.size[1]),
                ));
            }
            self.live.let_go_overlay(world);
        } else if relensed && let Ok(mut camera) = world.get_entity_mut(self.camera) {
            camera.insert(camera::lens(lens, self.size[0], self.size[1]));
        }
        let area = request.picture.area.clone();
        let stands = self.scene.stand(world, &area, &request.content);
        let stands_of = self.stands_of(&area, request.pictured_of.take());
        let scene = stands_of.as_ref().map(|of| of.step).or(self.shows.scene);
        if stands == Stands::Coming && request.stroke.is_some() {
            // What comes stands on its area's own ground until the stroke is laid on it too.
            self.shaped = None;
            self.dab = None;
        }
        if stands == Stands::Another
            && let Some(area) = self.scene.area().cloned()
        {
            world.entity_mut(self.root).insert(ground_of(&area));
        }
        if weathered && request.clouds == ViewClouds::Sought {
            rain::drift_on_to_rain(
                world,
                area.at_hand(),
                &request.weather,
                request.camera.target,
            );
        }
        let daylight = request.hour.map_or(Daylight::Fixed, Daylight::Hour);
        (self.scene).light(world, (&request, shade), daylight, self.camera);
        self.scene.shade(world, self.camera);
        if shade == CloudShade::Falls && world.contains_resource::<Content>() {
            let rain = if weathered {
                world.resource::<RainField>().rain_at(request.camera.target)
            } else {
                0.0
            };
            sky::turn(
                world,
                Sky {
                    hour: request.hour,
                    weather: request.weather,
                    rain,
                },
            );
            sky::answer(world);
        }
        if weathered {
            let at = request.camera.target;
            let flash = (self.scene).rain(
                world,
                &request.weather,
                (request.rained, request.silent),
                at,
                self.camera,
            );
            world.insert_resource(scenery::shown_weather(
                &area.weather,
                &request.weather,
                flash,
            ));
        }
        let ground = area.heights.at_hand().height_at(request.camera.target);
        {
            let viewport = Vec2::new(request.size[0] as f32, request.size[1] as f32);
            let view = view_from(request.transform, viewport, request.camera.lens());
            let at = request.camera.target;
            let covered = view_reach(
                &world.resource::<Look>().camera,
                world.resource::<VideoPreferences>(),
            );
            let near_eye = within_reach_of(
                request.camera.origin().world_space(view.eye()),
                at,
                ground,
                covered,
            );
            let told = request.camera.origin();
            let reach = view
                .ground_reach(&told, at, area.heights.relief().lowest)
                .map_or(near_eye, |seen| Meters(seen.0.min(near_eye.0)));
            self.drawn_over = Some(Rect::new(
                Pos::new(at.x - reach.0, at.y - reach.0),
                Size::new(reach.0 * 2.0, reach.0 * 2.0),
            ));
            self.scene.see(
                world,
                Sight {
                    at,
                    reach,
                    covered,
                    horizon: None,
                    lens: view.lens(),
                    eyes: Eyes::standing(told.world_space(view.eye()), at, ground),
                },
            );
        }
        if let Ok(mut camera) = world.get_entity_mut(self.camera) {
            camera.insert((
                request.transform,
                CameraFocus(
                    request
                        .camera
                        .origin()
                        .world_point(request.camera.target, ground),
                ),
            ));
        }
        self.rendered = request.camera;
        if let Some(terrain) = request.paints {
            self.scene.ready_looks(world, &request.content, &[terrain]);
        }
        self.shape(world, &request);
        let asked = request.stroke.as_ref().map(|stroke| stroke.revision);
        let laid = asked.is_some() && self.shaped == asked;
        self.shows = ShownStep {
            scene,
            stroke: request.stroke_step.filter(|_| laid),
            stroked: self.shaped.is_some(),
            stroking: request.stroking && laid && self.dab == request.dabbed,
            dabbed: request.dabbed,
            dab: self.dab,
        };
        self.haunt(world, request.ghost);
        self.in_hand.stand(world, &request.in_hand, self.root);
        self.stand(world, request.stood);
        if !request.silent {
            sound(world, &area, &request.cast);
        }
        self.people(world, request.cast);
        self.rest_unseen(
            world,
            (request.transform, request.size),
            request.camera.lens(),
        );
        self.effect(world, &area, request.effect);
        match request.live {
            Some(live) => {
                self.mirror(world, &area, &live);
                if !request.silent {
                    play(world, live.sounds.iter().copied());
                }
                self.pop(world, &live, request.pixels_per_point);
            }
            None => self.live.clear(world),
        }
        let version = stands_of.as_ref().and_then(|of| of.scene);
        let follows = project.zip(version);
        for (set, outlines) in request.outlines.iter().enumerate() {
            self.scene.outline(world, set, outlines, |node| {
                let (project, version) = follows.ok_or(Unplaced::Gone)?;
                node.place(project, version)
            });
        }
        self.scene.mark(world, &request.shapes);
        let picked = self.scene.pick(world, request.pointer)?;
        let held = |node| {
            let of = stands_of.as_ref()?;
            Some(HeldNode::new(&of.bundle, node, of.scene?))
        };
        Some(StagePick {
            at: picked.at,
            node: picked.node.and_then(held),
        })
    }

    /// What the scene that stands now is of, `area` being pictured of `of`: a picture asked for a
    /// while ago may stand before the latest does.
    fn stands_of(&mut self, area: &Arc<Area>, of: Option<PicturedOf>) -> Option<PicturedOf> {
        let is = |asked: &Weak<Area>, area: &Arc<Area>| asked.as_ptr() == Arc::as_ptr(area);
        let of = of?;
        match self.asked.back_mut() {
            Some((last, known)) if is(last, area) => *known = of,
            _ => self.asked.push_back((Arc::downgrade(area), of)),
        }
        let stood = self.scene.area()?;
        let stands = (self.asked.iter()).position(|(asked, _)| is(asked, stood))?;
        self.asked.drain(..stands);
        Some(self.asked.front()?.1.clone())
    }

    /// Lays the terrain as the stroke shapes it, once per step of the stroke, and without its
    /// liquid while the bare bed is asked for.
    fn shape(&mut self, world: &mut World, request: &Request) {
        let Some(area) = self.scene.area().cloned() else {
            return;
        };
        let stroking = request.stroke.is_some();
        // What a read under way reads is of a stroke no longer shown, which another stroke must
        // never be shown as.
        if !stroking {
            self.reading_tops = None;
        }
        (self.reading_changes).take_if(|under_way| under_way.stroke.is_some() != stroking);
        let asked = request.stroke.as_ref().map(|stroke| stroke.revision);
        // Until the scene stands the picture asked for, it goes on showing the ground last laid on
        // it: the one it stands may be older than the stroke's that the picture holds.
        if self.shaped == asked || (!stroking && !Arc::ptr_eq(&area, &request.picture.area)) {
            return;
        }
        let (stroke, read) = match self.reading_changes.take() {
            Some(ReadingChanges { stroke, reading }) if reading.is_finished() => {
                (stroke, Some(reading))
            }
            Some(under_way) => {
                self.reading_changes = Some(under_way);
                return;
            }
            None => match &request.stroke {
                Some(latest) => match self.read_stroke(world.resource::<Work>(), latest) {
                    Some(stroke) => (Some(stroke), None),
                    None => return,
                },
                None => (None, None),
            },
        };
        let named = match &stroke {
            Some(stroke) => {
                let terrains: Option<Vec<TerrainId>> = stroke
                    .terrains
                    .iter()
                    .map(|terrain| request.content.by_path::<TerrainDef>(terrain))
                    .collect();
                let liquids: Option<Vec<LiquidId>> = stroke
                    .liquids
                    .iter()
                    .map(|liquid| request.content.by_path::<LiquidDef>(liquid))
                    .collect();
                // A stroke naming a terrain or a liquid the game no longer holds is laid once
                // it does.
                let (Some(terrains), Some(liquids)) = (terrains, liquids) else {
                    return;
                };
                (terrains, liquids)
            }
            None => default(),
        };
        let ground = match &stroke {
            Some(stroke) => ShapedGround::played(&stroke.ground, (&named.0, &named.1)),
            None => ShapedGround::of(&area),
        };
        if stroke.is_some() && !(self.scene).ready_looks(world, &request.content, ground.terrains) {
            self.reading_changes = read.map(|reading| ReadingChanges { stroke, reading });
            return;
        }
        if read.is_none() {
            let untold = self.scene.untold_ground(world, ground);
            if !untold.is_empty() {
                let reading = (world.resource::<Work>()).spawn(&READING_CHANGES, async move {
                    untold.iter().for_each(UntoldGround::tell);
                });
                self.reading_changes = Some(ReadingChanges { stroke, reading });
                return;
            }
        }
        self.scene.lay_ground(world, ground);
        self.dab = stroke.as_ref().and_then(|stroke| stroke.dab);
        self.shaped = stroke.map(|stroke| stroke.revision);
    }

    /// The latest of the stroke's grounds whose top tiles are in memory, so a read of them on a
    /// frame works nothing out: `stroke`'s once they are, else the one whose tops were read last
    /// while `stroke`'s are read on the view's task threads, as the game reads an area's before
    /// it shows it. A read under way is let finish however far the stroke has gone since, so the
    /// view shows each ground its reads reach.
    fn read_stroke(&mut self, work: &Work, stroke: &StrokeTerrain) -> Option<StrokeTerrain> {
        if tops_read(&stroke.ground) {
            self.reading_tops = None;
            return Some(stroke.clone());
        }
        if self
            .reading_tops
            .as_ref()
            .is_some_and(|(_, reading)| !reading.is_finished())
        {
            return None;
        }
        // A read that ended without them, as one of a file that doesn't load, lets its ground be
        // laid all the same.
        let read = self.reading_tops.take().map(|(read, _)| read);
        if read.as_ref().map(|read| read.revision) != Some(stroke.revision) {
            let grounds = stroke.ground.clone();
            let reading = work.spawn(&READING_TOPS, async move { read_tops(&grounds) });
            self.reading_tops = Some((stroke.clone(), reading));
        }
        read
    }

    /// Keeps the ghost of what is being placed under the pointer.
    fn haunt(&mut self, world: &mut World, ghost: Option<Ghost>) {
        let Some(ghost) = ghost else {
            if let Some((_, entity)) = self.ghost.take() {
                world.despawn(entity);
            }
            return;
        };
        let entity = match &self.ghost {
            Some((prop, entity)) if *prop == ghost.prop => *entity,
            _ => {
                if let Some((_, entity)) = self.ghost.take() {
                    world.despawn(entity);
                }
                let placed = ghost.place.transform(world.resource::<RenderOrigin>());
                let entity = stand_model(world, ghost.prop, placed, self.root);
                self.ghost = Some((ghost.prop, entity));
                entity
            }
        };
        let placed = ghost.place.transform(world.resource::<RenderOrigin>());
        if let Some(mut transform) = world.get_mut::<Transform>(entity) {
            *transform = placed;
        }
    }

    /// Takes down what stands for things the content now loaded tells otherwise: of a view that
    /// isn't drawn, whose rigs and models nobody asks for again until it is, all of them.
    fn renew(&mut self, world: &mut World, drawn: bool) {
        let outdated = |world: &World, models: &[Entity]| {
            !drawn || (models.iter()).any(|model| StoodModel::outdated(world, *model))
        };
        let ghost = self.ghost.map(|(_, model)| [model]);
        if ghost.is_some_and(|ghost| outdated(world, &ghost)) {
            self.haunt(world, None);
        }
        self.in_hand.clear(world);
        if let Some((_, models)) = self.stood.take_if(|(_, models)| outdated(world, models)) {
            for model in models {
                world.despawn(model);
            }
        }
        if !drawn {
            self.stop(world);
            self.live.clear(world);
            for rig in self.cast.take().into_iter().flat_map(|(_, rigs)| rigs) {
                world.despawn(rig);
            }
        }
        for rig in self.cast.iter().flat_map(|(_, rigs)| rigs) {
            let Some(held) = world.get::<StageProps>(*rig) else {
                continue;
            };
            if !outdated(world, &held.hung) {
                continue;
            }
            let hung = world
                .get_mut::<StageProps>(*rig)
                .map(|mut held| std::mem::take(&mut held.hung));
            for model in hung.into_iter().flatten() {
                world.despawn(model);
            }
        }
    }

    /// Stands the models asked for, anew whenever they change.
    fn stand(&mut self, world: &mut World, stood: Arc<[Ghost]>) {
        if self
            .stood
            .as_ref()
            .is_some_and(|(standing, _)| Arc::ptr_eq(standing, &stood) || **standing == *stood)
        {
            return;
        }
        if let Some((_, entities)) = self.stood.take() {
            for entity in entities {
                world.despawn(entity);
            }
        }
        let origin = *world.resource::<RenderOrigin>();
        let entities = stood
            .iter()
            .map(|ghost| {
                let placed = ghost.place.transform(&origin);
                stand_model(world, ghost.prop, placed, self.root)
            })
            .collect();
        self.stood = Some((stood, entities));
    }

    /// Plays `effect` on the ground of `area` at the moment of its run it asks for, begun anew when
    /// anything else of it changes, or the ground does.
    fn effect(&mut self, world: &mut World, area: &Arc<Area>, effect: Option<PlayedEffect>) {
        let Some(effect) = effect else {
            self.stop(world);
            return;
        };
        let Some(now) = server_now(world) else {
            return;
        };
        let started = now.before(effect.at);
        let until = effect.round.map(|round| started.after(round.ends));
        let as_before = self.effect.as_ref().is_some_and(
            |PlayingEffect {
                 effect: playing,
                 over,
                 instances,
             }| {
                let same = PlayedEffect {
                    at: playing.at,
                    ..effect.clone()
                };
                same == *playing
                    && Arc::ptr_eq(over, area)
                    && instances
                        .iter()
                        .all(|entity| world.entities().contains(*entity))
            },
        );
        if !as_before {
            self.stop(world);
            let cast = self.cast.as_ref().map_or(&[][..], |(_, stood)| stood);
            for (rig, size) in cast.iter().zip(&effect.sizes) {
                world.entity_mut(*rig).insert(*size);
            }
            if let Some(((_, entity), size)) = self.ghost.as_ref().zip(effect.ghost) {
                world.entity_mut(*entity).insert(size);
            }
            let mut played = Vec::new();
            let site = match &effect.on {
                PlayedOn::Cast(index) => cast.get(*index).copied().map(VfxSite::Actor),
                PlayedOn::Ghost => {
                    let ghost = self.ghost.as_ref();
                    ghost.map(|(_, entity)| VfxSite::Object(*entity))
                }
                PlayedOn::Area(shape) => Some(VfxSite::Area(*shape)),
                PlayedOn::Between(from, to) => {
                    cast.get(*from).zip(cast.get(*to)).map(|(from, to)| {
                        VfxSite::Path(vec![PathStop::Actor(*from), PathStop::Actor(*to)])
                    })
                }
            };
            played.extend(site.map(|site| (effect.vfx, site, effect.preview.clone())));
            if let Some(inside) = effect.inside {
                let each = cast
                    .iter()
                    .map(|rig| (inside, VfxSite::Actor(*rig), VfxPreview::default()));
                played.extend(each);
            }
            let layers = RenderLayers::from_layers(&[self.layer]);
            let ground = ground_of(area);
            let instances = played.into_iter().map(|(vfx, site, preview)| {
                let instance = VfxInstance {
                    vfx,
                    site,
                    part: VfxPart::Whole,
                    params: effect.params.clone(),
                    dealer: None,
                    heading: None,
                    started,
                    until,
                    storey: Storey::GROUND,
                };
                world
                    .spawn((instance, preview, ground.clone(), layers.clone()))
                    .id()
            });
            let instances = instances.collect();
            self.effect = Some(PlayingEffect {
                effect,
                over: area.clone(),
                instances,
            });
            return;
        }
        if let Some(PlayingEffect {
            effect: playing,
            instances,
            ..
        }) = &mut self.effect
        {
            playing.at = effect.at;
            for entity in instances {
                if let Some(mut instance) = world.get_mut::<VfxInstance>(*entity) {
                    instance.started = started;
                    instance.until = until;
                }
            }
        }
    }

    /// Has the actors and the effects `live` shows stand and play here as they do in its world.
    fn mirror(&mut self, world: &mut World, area: &Arc<Area>, live: &LiveShown) {
        let mut stood = std::mem::take(&mut self.live.actors);
        for actor in &live.actors {
            let onto = stood.remove(&actor.entity).unwrap_or_else(|| {
                let body = (Transform::default(), Visibility::default());
                let stood = (body, ground_of(area), ChildOf(self.root));
                world.spawn(stood).id()
            });
            actor.now.lay(&actor.was, live.into, world, onto);
            self.live.actors.insert(actor.entity, onto);
        }
        for gone in stood.into_values() {
            world.despawn(gone);
        }
        let mut playing = std::mem::take(&mut self.live.effects);
        for (told, instance) in &live.effects {
            let mut instance = instance.clone();
            instance.map_entities(&mut Mirrored(&self.live.actors));
            let entity = match playing.remove(told) {
                Some(entity) => {
                    if world.get::<VfxInstance>(entity) != Some(&instance) {
                        world.entity_mut(entity).insert(instance);
                    }
                    entity
                }
                None => {
                    let layers = RenderLayers::from_layers(&[self.layer]);
                    let drawn = (VfxPreview::default(), ground_of(area), layers);
                    world.spawn((instance, drawn)).id()
                }
            };
            self.live.effects.insert(*told, entity);
        }
        for gone in playing.into_values() {
            world.despawn(gone);
        }
    }

    /// Bursts what was just told over the actors of `live`, and draws what is in the air over the
    /// picture, whose pixels lie `pixels_per_point` to a point.
    fn pop(&mut self, world: &mut World, live: &LiveShown, pixels_per_point: f32) {
        let layer = OVERLAY_LAYERS + self.layer;
        if self.live.overlay.is_none() {
            let projection = OrthographicProjection {
                scale: 1.0 / pixels_per_point,
                ..OrthographicProjection::default_2d()
            };
            let overlay = (
                Camera2d,
                Camera {
                    order: OVERLAY_ORDER,
                    clear_color: ClearColorConfig::Custom(Color::NONE),
                    output_mode: CameraOutputMode::Write {
                        blend_state: Some(BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                        clear_color: ClearColorConfig::None,
                    },
                    ..default()
                },
                RenderTarget::Image(self.image.clone().into()),
                Projection::Orthographic(projection),
                RenderLayers::from_layers(&[layer]),
                Msaa::Off,
            );
            self.live.overlay = Some(world.spawn(overlay).id());
        }
        let size = Vec2::new(self.size[0] as f32, self.size[1] as f32) / pixels_per_point;
        let heights = self.scene.area().map(|area| area.heights.clone());
        let Some(heights) = heights else {
            return;
        };
        let camera = self.rendered;
        let view = view_from(camera.transform(heights.at_hand()), size, camera.lens());
        let seen = |world: &World, actor: Entity, up: fn(Meters) -> Meters| {
            let at = world.get::<RenderPosition>(actor)?.0;
            let height = up(world.get::<Hitbox>(actor)?.0.height);
            let foot = foot_height(world, actor, at);
            view.project(camera.origin().world_point(at, foot + height))
        };
        let mut piece = |world: &mut World| {
            let piece = screen_piece(world);
            world
                .entity_mut(piece)
                .insert(RenderLayers::from_layers(&[layer]));
            piece
        };
        for LivePop { told, struck_foe } in &live.pops {
            let on = told.actor.and_then(|actor| self.live.actors.get(&actor));
            let Some(&actor) = on else {
                continue;
            };
            let plated = live.actors.iter().any(|shown| {
                shown.plate.is_some() && self.live.actors.get(&shown.entity) == Some(&actor)
            });
            let leaves = seen(world, actor, leaves_at);
            let head = seen(world, actor, |height| height).filter(|_| plated);
            let from = PopFrom {
                actor,
                struck_foe: *struck_foe,
                plate_over: (leaves.zip(head)).map(|(leaves, head)| leaves.y - head.y + PLATE),
            };
            let pops = &mut self.live.pops;
            pops.burst(world, &from, &told.notification, &mut piece);
        }
        let origin = &mut |world: &mut World, actor| seen(world, actor, leaves_at);
        self.live.pops.draw(world, Some(size), origin);
    }

    /// Notes whether all the view is of shows by now, or what it still waits on.
    fn look_over(&mut self, world: &World) {
        if self.whole {
            return;
        }
        let cast = self.cast.iter().flat_map(|(_, rigs)| rigs);
        let mut bodies = cast.chain(self.live.actors.values());
        let undrawn = |rig: &Entity| !world.get::<Body>(*rig).is_some_and(Body::drawn);
        let undone = if !self.scene.shows(world) {
            Some(AWAITING_GROUND)
        } else {
            bodies.any(undrawn).then_some(AWAITING_BODIES)
        };
        if let Some(undone) = undone {
            self.awaited = undone;
            self.stood_at = None;
            return;
        }
        let drawn = frames_drawn(world).unwrap_or_default();
        let stood_at = *self.stood_at.get_or_insert(drawn);
        if drawn < stood_at + DRAWN_FRAMES_AFTER + TOLD_AFTER {
            return;
        }
        let work = world.resource::<WorkUnderWay>().foremost();
        match work.filter(|working| working.awaited) {
            Some(work) => self.awaited = work.kind.name,
            None => self.whole = true,
        }
    }

    fn stop(&mut self, world: &mut World) {
        for entity in self
            .effect
            .take()
            .into_iter()
            .flat_map(|playing| playing.instances)
        {
            world.despawn(entity);
        }
    }

    /// Lets those of the cast rest whose clips move them too little to be told from where the camera
    /// stands: by less than half a pixel, so one resting never lies a pixel off one playing.
    fn rest_unseen(&self, world: &mut World, (eye, size): (Transform, [u32; 2]), lens: Degrees) {
        let viewport = Vec2::new(size[0] as f32, size[1] as f32);
        let view = view_from(eye, viewport, lens);
        let Some((_, entities)) = &self.cast else {
            return;
        };
        for &entity in entities {
            let Some(mannequin) = world.get::<Mannequin>(entity) else {
                continue;
            };
            let travel = (world.get_resource::<PendingClips>())
                .and_then(|clips| clips.travel(mannequin.clip()));
            let layered = world.get::<Layered>(entity).is_some();
            let placed = world.get::<Transform>(entity).filter(|_| !layered);
            let rests = travel.zip(placed).is_some_and(|(travel, placed)| {
                let away = Meters(f64::from(placed.translation.distance(view.eye())));
                let moved = travel.0 as f32 * placed.scale.max_element();
                moved * view.pixels_per_meter(away) < camera::FEWEST_PIXELS / 2.0
            });
            if mannequin.rests() != rests
                && let Some(mut mannequin) = world.get_mut::<Mannequin>(entity)
            {
                mannequin.rest(rests);
            }
        }
    }

    /// Stands the cast: a rig already standing in its clip is dressed, moved and held as it is
    /// asked to, the rest are spawned anew. A rig stood anew is at rest until its clip plays on
    /// it, so one that only changes what it wears is never stood anew.
    fn people(&mut self, world: &mut World, cast: Arc<[StandingActor]>) {
        if self
            .cast
            .as_ref()
            .is_some_and(|(standing, _)| Arc::ptr_eq(standing, &cast) || **standing == *cast)
        {
            return;
        }
        let (stood, entities) = self
            .cast
            .take()
            .unwrap_or_else(|| (Arc::new([]), Vec::new()));
        let mut spare: Vec<(StandingActor, Entity)> = stood.iter().cloned().zip(entities).collect();
        let mut kept: Vec<Entity> = Vec::with_capacity(cast.len());
        for standing in cast.iter() {
            let dressed_alike = |(old, _): &(StandingActor, Entity)| {
                old.same_rig(standing) && old.body.skins == standing.body.skins
            };
            let reused = spare
                .iter()
                .position(dressed_alike)
                .or_else(|| spare.iter().position(|(old, _)| old.same_rig(standing)))
                .map(|index| spare.remove(index).1);
            let entity = match reused {
                Some(entity) => {
                    let placed = standing.place.transform(world.resource::<RenderOrigin>());
                    if let Some(mut transform) = world.get_mut::<Transform>(entity) {
                        *transform = placed;
                    }
                    if let Some(mut mannequin) = world.get_mut::<Mannequin>(entity) {
                        mannequin.hold(standing.held);
                    }
                    body::reskin(world, entity, &standing.body.skins);
                    rehang(world, entity, &standing.props);
                    ask_layers(world, entity, standing.layers);
                    world.entity_mut(entity).insert(standing.shows.clone());
                    entity
                }
                None => {
                    let placed = standing.place.transform(world.resource::<RenderOrigin>());
                    let rig = world
                        .spawn((
                            placed,
                            Visibility::default(),
                            standing.shows.clone(),
                            StageProps {
                                props: standing.props.clone(),
                                hung: Vec::new(),
                            },
                            ChildOf(self.root),
                        ))
                        .id();
                    if let Some(clip) = &standing.clip {
                        let tree = standing.body.rig.clone();
                        let made = rig_clip::rig_clip(
                            world,
                            tree.clone(),
                            &clip.file,
                            clip.animation,
                            rig_clip::maker(tree, clip.pairs.clone()),
                        );
                        let mut mannequin = mannequin(world, made);
                        mannequin.hold(standing.held);
                        world.entity_mut(rig).insert(mannequin);
                    }
                    body::dress(world, rig, &standing.body);
                    ask_layers(world, rig, standing.layers);
                    rig
                }
            };
            kept.push(entity);
        }
        for (_, entity) in spare {
            world.despawn(entity);
        }
        self.cast = Some((cast, kept));
    }

    fn despawn(mut self, world: &mut World) {
        self.stop(world);
        self.live.clear(world);
        self.scene.despawn(world);
        world.despawn(self.root);
        world.despawn(self.camera);
        world
            .resource_mut::<EguiUserTextures>()
            .remove_image(&self.image);
    }
}

/// The ground of `area`, for what is drawn over it.
fn ground_of(area: &Area) -> DrawnOver {
    DrawnOver(Arc::new(GroundHeights {
        heights: area.heights.clone(),
        liquid: area.liquid.clone(),
        stood: area.stood_on().clone(),
        bounds: area.heights.size().bounds(),
    }))
}

/// The prop a model stood for a view is of, and what it always shows.
#[derive(Component)]
struct StoodModel {
    file: String,
    effects: Vec<PropEffect>,
}

impl StoodModel {
    /// Whether the prop of the model `entity` shows something else in the content now loaded.
    fn outdated(world: &World, entity: Entity) -> bool {
        let content = world.resource::<Content>();
        world.get::<StoodModel>(entity).is_some_and(|stood| {
            let prop = content.by_path::<PropDef>(&stood.file);
            prop.is_none_or(|prop| prop.get(content).effects != stood.effects)
        })
    }
}

/// Stands the model of `prop` at `placed` under `parent`, playing what the prop always shows.
fn stand_model(world: &mut World, prop: PropId, placed: Transform, parent: Entity) -> Entity {
    let content = world.resource::<Content>().clone();
    let def = prop.get(&content);
    let stood = StoodModel {
        file: prop.path(&content).to_owned(),
        effects: def.effects.clone(),
    };
    let model = world
        .spawn((ShowsProp(prop), stood, placed, ChildOf(parent)))
        .id();
    if let Some(info) = def.info(&content) {
        let extent = scenery::extent_of(info, placed.scale.x);
        world.entity_mut(model).insert(extent);
    }
    scenery::play_effects(world, &def.effects, model);
    model
}

/// Sounds the cues each of `cast` crossed, on the ground of `area` under it, as the game sounds a
/// body's. A view's stage is the one thing heard, so its sounds play centred rather than from where
/// the rig stands.
fn sound(world: &mut World, area: &Area, cast: &[StandingActor]) {
    for standing in cast {
        let crossed: Vec<&Cue> = standing.crossed.iter().collect();
        let at = standing.place.at;
        let at = StoreyPos::ground(at);
        let (sounds, _) = render::cue_sounds(&crossed, None, Some(area), at);
        play(world, sounds.into_iter().map(|sound| sound.id));
    }
}

fn play(world: &mut World, sounds: impl Iterator<Item = SfxId>) {
    let place = SfxPlace::Interface;
    for id in sounds {
        playback::play(world, PlaySfx { id, place });
    }
}

/// Gives the stood rig `rig` the props `props`: moved in place where the same props are held
/// already, else taken down to be hung anew.
fn rehang(world: &mut World, rig: Entity, props: &[StandingProp]) {
    let Some(mut held) = world.get_mut::<StageProps>(rig) else {
        return;
    };
    let same = held.props.len() == props.len()
        && held
            .props
            .iter()
            .zip(props)
            .all(|(old, new)| old.joint == new.joint && old.prop == new.prop);
    if same {
        held.props = props.to_vec();
        let moved: Vec<(Entity, Transform, Option<Plumb>)> = held
            .hung
            .iter()
            .zip(props)
            .map(|(&prop, standing)| (prop, standing.transform, standing.plumb))
            .collect();
        for (prop, transform, plumb) in moved {
            let Ok(mut prop) = world.get_entity_mut(prop) else {
                continue;
            };
            prop.insert(transform);
            match plumb {
                Some(plumb) => prop.insert(plumb),
                None => prop.remove::<Plumb>(),
            };
        }
        return;
    }
    let gone = std::mem::take(&mut held.hung);
    held.props = props.to_vec();
    for prop in gone {
        if let Ok(prop) = world.get_entity_mut(prop) {
            prop.despawn();
        }
    }
}

/// Hangs each stood rig's props under their joints once its scene has spawned them.
fn hang_props(world: &mut World) {
    let waiting: Vec<(Entity, Vec<StandingProp>)> = world
        .query::<(Entity, &StageProps)>()
        .iter(world)
        .filter(|(_, held)| held.hung.is_empty() && !held.props.is_empty())
        .map(|(rig, held)| (rig, held.props.clone()))
        .collect();
    for (rig, props) in waiting {
        let joints: Vec<Option<Entity>> = props
            .iter()
            .map(|prop| {
                world
                    .get::<Body>(rig)
                    .and_then(|body| body.joint(&prop.joint))
            })
            .collect();
        if joints.iter().any(Option::is_none) {
            continue;
        }
        let hung: Vec<Entity> = props
            .iter()
            .zip(joints.into_iter().flatten())
            .map(|(prop, joint)| {
                let hung = stand_model(world, prop.prop, prop.transform, joint);
                if let Some(plumb) = prop.plumb {
                    world.entity_mut(hung).insert(plumb);
                }
                hung
            })
            .collect();
        if let Some(mut held) = world.get_mut::<StageProps>(rig) {
            held.hung = hung;
        }
    }
}

/// Tells the stood rig `rig` what its layers run during this frame, or takes them away.
fn ask_layers(world: &mut World, rig: Entity, asked: Option<StageLayers>) {
    let Ok(mut entity) = world.get_entity_mut(rig) else {
        return;
    };
    match asked {
        Some(asked) => match entity.get_mut::<StageLayering>() {
            Some(mut layering) if layering.asked.body == asked.body => layering.asked = asked,
            _ => {
                entity
                    .insert(StageLayering { asked, put: false })
                    .remove::<(Layered, Layering)>();
            }
        },
        None => {
            entity.remove::<(StageLayering, Layered, Layering)>();
        }
    }
}

/// Puts each stood rig's layers on its joints once its scene has spawned them, and drives them as
/// the game drives a puppet's.
fn run_layers(world: &mut World) {
    let Some(content) = world.get_resource::<Content>().cloned() else {
        return;
    };
    let waiting: Vec<(Entity, BodyId)> = world
        .query::<(Entity, &StageLayering)>()
        .iter(world)
        .filter(|(_, layering)| !layering.put)
        .map(|(rig, layering)| (rig, layering.asked.body))
        .collect();
    for (rig, body) in waiting {
        let Some(model) = ActorModel::loaded(&content, body) else {
            continue;
        };
        let Some(joints) = world.get::<Body>(rig).map(|body| body.joints().clone()) else {
            continue;
        };
        let tree = &model.rig().tree;
        let rigged = tree
            .joints()
            .all(|joint| joints.contains_key(&tree.nodes[joint].name));
        if !rigged {
            continue;
        }
        let mut entity = world.entity_mut(rig);
        if let Some((layered, layering)) = layering::layered(model, &joints) {
            entity.insert((layered, layering));
        }
        if let Some(mut layering) = entity.get_mut::<StageLayering>() {
            layering.put = true;
        }
    }
    for (mut layered, layering, stage, props) in world
        .query::<(&mut Layered, &Layering, &StageLayering, Option<&StageProps>)>()
        .iter_mut(world)
    {
        let holding: Vec<HandHold> = props
            .map_or(&[][..], |props| props.props.as_slice())
            .iter()
            .map(|prop| (prop.hand, prop.hold))
            .collect();
        layering::drive(
            &mut layered,
            layering,
            stage.asked.action,
            Pose::Idle,
            stage.asked.stance,
            &holding,
            stage.asked.stepped,
        );
    }
}
/// How far around `at`, on ground `ground` metres high, lies all the ground within `reach` of an
/// eye standing at `eye`: the scenery stands its props, covers and lights only that near an eye,
/// as the game does round its camera, and leaves the rest to the far field however far back the
/// stage draws.
fn within_reach_of(eye: DVec3, at: Pos<Meters>, ground: Meters, reach: Meters) -> Meters {
    let over = eye.y - ground.0;
    if over >= reach.0 {
        return Meters(0.0);
    }
    let across = Pos::new(eye.x, eye.z).distance_to(at);
    Meters(across + (reach.0 * reach.0 - over * over).sqrt())
}

/// An offscreen picture of `size` pixels a camera renders to, and the egui texture that shows it.
fn render_target(
    world: &mut World,
    size: [u32; 2],
    sampler: ImageSampler,
) -> (Handle<Image>, egui::TextureId) {
    let mut image = Image::new_target_texture(
        size[0].max(1),
        size[1].max(1),
        TextureFormat::Rgba8UnormSrgb,
        None,
    );
    image.sampler = sampler;
    image.texture_descriptor.usage |= TextureUsages::COPY_SRC;
    let image = world.resource_mut::<Assets<Image>>().add(image);
    let texture = world
        .resource_mut::<EguiUserTextures>()
        .add_image(EguiTextureHandle::Strong(image.clone()));
    (image, texture)
}

/// Reads the top tiles of each of `ground`'s grids into memory.
pub(super) fn read_tops(ground: &PlayedGround) {
    let read = [
        ground.heights.read_top(),
        ground.paint.read_top(),
        ground.liquid.read_top(),
        ground.liquid_map.read_top(),
    ];
    for problem in read.into_iter().filter_map(Result::err) {
        warn!("the ground being edited doesn't load: {problem}");
    }
}

/// Whether the top tiles of each of `ground`'s grids are in memory.
fn tops_read(ground: &PlayedGround) -> bool {
    ground.heights.top_read()
        && ground.paint.top_read()
        && ground.liquid.top_read()
        && ground.liquid_map.top_read()
}
