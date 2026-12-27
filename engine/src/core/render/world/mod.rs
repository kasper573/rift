//! The world as the client draws it in three dimensions: the material, meshes, lights, marks and
//! fades every scene is built from. What stands in the world is the game's to spawn; this module
//! only knows how it is drawn.

pub mod afloat;
pub mod air;
pub mod backdrop;
pub mod body;
pub mod cloud_shadows;
pub mod clouds;
pub mod cover;
pub mod decal;
pub mod gpu;
pub mod haze;
pub mod layers;
pub mod lids;
pub mod lights;
pub mod liquid;
pub mod lod;
pub mod mannequin;
pub mod material;
pub mod model;
pub mod opacity;
pub mod outline;
pub mod paint;
pub mod plumb;
pub mod rig_clip;
pub mod shadow_views;
pub mod shine;
pub mod sky;
pub mod sky_picture;
pub mod still_meshes;
pub mod terrain;
pub mod veil;

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

use bevy::app::HierarchyPropagatePlugin;
use bevy::camera::visibility::RenderLayers;
use bevy::core_pipeline::blit::{BlitPipeline, BlitPipelineKey, init_blit_pipeline};
use bevy::light::cascade::build_directional_light_cascades;
use bevy::light::cluster::GlobalClusterSettings;
use bevy::light::{DirectionalLightShadowMap, PointLightShadowMap, SimulationLightSystems};
use bevy::pbr::{ExtendedMaterial, MaterialExtension, MaterialPlugin, ScreenSpaceTransmission};
use bevy::platform::collections::HashSet;
use bevy::prelude::*;
use bevy::render::batching::gpu_preprocessing::{GpuPreprocessingMode, GpuPreprocessingSupport};
use bevy::render::render_resource::{
    CachedPipelineState, PipelineCache, SpecializedRenderPipelines, TextureFormat, TextureUsages,
};
use bevy::render::renderer::RenderAdapterInfo;
use bevy::render::{Render, RenderApp, RenderStartup, RenderSystems};
use bevy::world_serialization::{WorldAssetRoot, WorldInstance, WorldInstanceSpawner};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use wgpu::Backend;

use super::Look;
use super::camera::{self, CameraRig};
use super::transition::WorldViewSystems;
use super::video::VideoPreferences;
use crate::core::work::{Work, WorkKind, WorkStep};

/// The width of each cascade of the sun's shadow map in texels.
pub(super) const SHADOW_MAP: usize = 2048;

pub struct WorldScenePlugin;

impl Plugin for WorldScenePlugin {
    /// The lights are clustered on the processor: an area holds few to a tile, which the main
    /// world sorts in no time, where the GPU's clustering costs the render world a pass and its
    /// bindings every frame.
    fn finish(&self, app: &mut App) {
        if let Some(mut settings) = app.world_mut().get_resource_mut::<GlobalClusterSettings>() {
            settings.gpu_clustering = None;
        }
    }

    fn build(&self, app: &mut App) {
        crate::core::work::WorkPlugin::ensure(app);
        app.world()
            .resource::<Work>()
            .spawn(&DRAWING_CLOUDS, async { clouds::draw_noises() })
            .detach();
        app.init_resource::<crate::core::render::RenderOrigin>();
        crate::shader_library!(app, "shade.wesl");
        crate::shader_library!(app, "wear.wesl");
        crate::shader_library!(app, "variety.wesl");
        crate::shader_library!(app, "prepass_write.wesl");
        crate::shader_library!(app, "clearing.wesl");
        crate::shader_library!(app, "opacity.wesl");
        crate::shader_library!(app, "shine.wesl");
        bevy::asset::embedded_asset!(app, "material.wesl");
        bevy::asset::embedded_asset!(app, "material_prepass.wesl");
        bevy::asset::embedded_asset!(app, "decal.wesl");
        bevy::asset::embedded_asset!(app, "backdrop.wesl");
        bevy::asset::embedded_asset!(app, "afloat.wesl");
        app.register_asset_loader(crate::core::assets::loader::PngLoader);
        // A renderer registers the shader buffers itself, and registering them again would empty
        // the store of what was laid in it; a world shown without one registers them here.
        if !app
            .world()
            .contains_resource::<Assets<bevy::render::storage::ShaderBuffer>>()
        {
            app.init_asset::<bevy::render::storage::ShaderBuffer>();
        }
        shine::install(app);
        gpu::clearing::install_buffer(app);
        if let Some(render_app) = app.get_sub_app_mut(RenderApp) {
            let progress = RenderProgress::default();
            render_app
                .insert_resource(progress.clone())
                .add_systems(
                    Render,
                    (
                        begin_progress.in_set(RenderSystems::ExtractCommands),
                        count_progress.in_set(RenderSystems::Cleanup),
                    ),
                )
                .add_systems(
                    RenderStartup,
                    (
                        draw_meshes_directly_on_lavapipe
                            .after(bevy::render::init_gpu_resource::<GpuPreprocessingSupport>),
                        ask_picture_upscaling.after(init_blit_pipeline).after(
                            bevy::render::init_gpu_resource::<
                                SpecializedRenderPipelines<BlitPipeline>,
                            >,
                        ),
                    ),
                );
            app.insert_resource(progress);
        }
        app.add_plugins((
            MaterialPlugin::<cover::CoverMaterial>::default(),
            MaterialPlugin::<backdrop::BackdropMaterial>::default(),
            MaterialPlugin::<liquid::LiquidMaterial>::default(),
            MaterialPlugin::<afloat::LiquidLidMaterial>::default(),
            sky_picture::SkyPicturePlugin,
            air::FlatAirPlugin,
            cloud_shadows::CloudShadowsPlugin,
        ));
        app.add_plugins((
            MaterialPlugin::<material::WorldMaterial>::default(),
            MaterialPlugin::<decal::DecalMaterial>::default(),
            HierarchyPropagatePlugin::<RenderLayers>::new(PostUpdate),
            body::BodyPlugin,
            gpu::draw::GroundDrawPlugin,
            gpu::arena::ModelArenaPlugin,
            gpu::cull::PropCullPlugin,
            gpu::prop_draw::PropDrawPlugin,
            gpu::grass::GrassPlugin,
            gpu::pick::PickPlugin,
            gpu::impostor::ImpostorPlugin,
            gpu::clipmap::GroundClipmapPlugin,
            haze::HazePlugin,
            layers::JointLayersPlugin,
            veil::MeshVeilPlugin,
        ))
        .add_plugins((
            outline::OutlineScenePlugin,
            still_meshes::StillMeshesPlugin,
            shadow_views::ShadowViewsPlugin,
        ))
        // Every camera draws clear glass over a copy of what it has drawn behind the pane, which
        // the pane bends.
        .register_required_components::<Camera3d, ScreenSpaceTransmission>()
        .insert_resource(DirectionalLightShadowMap { size: SHADOW_MAP })
        .init_resource::<PointLightShadowMap>()
        .init_resource::<VideoPreferences>()
        .init_resource::<material::MaterialCache>()
        .init_resource::<material::PlainMaterial>()
        .init_resource::<material::MaterialPictures>()
        .init_resource::<afloat::LidMaterial>()
        .init_resource::<sky::AirShape>()
        .init_resource::<cover::CoverVariants>()
        .add_observer(material::dress_scenes)
        .add_observer(mannequin::start)
        .add_observer(camera::finish_new_picture)
        .add_systems(
            First,
            cloud_look.run_if(resource_exists_and_changed::<Look>),
        )
        .add_systems(
            Update,
            (
                camera::refinish_pictures,
                super::video::show_window.run_if(resource_changed::<VideoPreferences>),
                lights::cast_shadows,
                lights::cast_lamp_shadows,
                lights::size_shadow_maps.run_if(resource_changed::<VideoPreferences>),
                mannequin::hold,
                terrain::stack_pictures,
                terrain::phase_pictures,
                material::forget_dropped,
                cover::forget_dropped,
            ),
        )
        // A tally tells the frame as it ends, so it counts what any system of the frame set going.
        .add_systems(PostUpdate, report_on_its_way)
        // A lamp is lit, placed and faded with what carries it, a vfx or a held light, as the world
        // is viewed; dimmed before that, a lamp new this frame would shine its brightest once.
        .add_systems(PostUpdate, lights::shine.after(WorldViewSystems))
        .add_systems(
            PostUpdate,
            lights::turn_cascades_in_place
                .in_set(SimulationLightSystems::UpdateDirectionalLightCascades)
                .after(build_directional_light_cascades),
        )
        .add_systems(
            PostUpdate,
            decal::lay_decals
                .run_if(resource_exists::<super::GroundHeights>)
                .run_if(resource_exists::<CameraRig>)
                .after(camera::place)
                .before(bevy::transform::TransformSystems::Propagate),
        )
        .add_systems(
            PostUpdate,
            (
                let_depth_be_read,
                shine::tag.in_set(shine::MeshesTagged),
                gpu::clearing::lay_clearing
                    .after(gpu::clearing::aim_clearing)
                    .run_if(resource_exists::<gpu::clearing::Clearing>),
                afloat::lid_the_floating,
                plumb::hang
                    .after(BodiesOnJoints)
                    .in_set(BodiesPosed)
                    .before(bevy::transform::TransformSystems::Propagate),
                sky::rest_sky_cameras
                    .after(air::stand_air_cameras)
                    .after(bevy::asset::AssetEventSystems)
                    .before(bevy::camera::visibility::VisibilitySystems::CheckVisibility),
                sky::rest_sky_light.after(sky::rest_sky_cameras),
            ),
        );
    }
}

/// The systems that pose every body for the frame, its layers and what hangs from it, before
/// transforms propagate: what stands on a body's nodes reads them after these.
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BodiesPosed;

/// The systems that set a body on a joint of another as that body stands posed this frame, as a
/// rider in their seat: after every body's clips and layers have posed it, before what hangs
/// plumb from a body.
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BodiesOnJoints;

/// Every camera's depth can be read once its prepass is drawn, for the passes that sample it.
fn let_depth_be_read(mut cameras: Query<&mut Camera3d, Changed<Camera3d>>) {
    for mut camera in &mut cameras {
        let usages = TextureUsages::from(camera.depth_texture_usages);
        if !usages.contains(TextureUsages::TEXTURE_BINDING) {
            camera.depth_texture_usages = (usages | TextureUsages::TEXTURE_BINDING).into();
        }
    }
}

/// Works around a bug in Mesa's lavapipe, its Vulkan driver over llvmpipe: a draw whose count is
/// read from a buffer leaves that buffer set for every later indirect draw recorded with it, so a
/// later multi-draw issues no more draws than that buffer held (`handle_draw_indirect` in
/// `src/gallium/frontends/lavapipe/lvp_execute.c` sets no count buffer, and
/// `handle_draw_indirect_count` leaves its own). Bevy draws its meshes with such counts, so any
/// multi-draw recorded after them would issue as few draws as the count it finds. Capped at
/// preprocessing only, bevy draws its meshes directly instead, as it does on drivers it knows are
/// unfit for indirect culling. Remove this once a Mesa release clears the count buffer for a draw
/// that has none: neither Mesa 26.0.8 nor Mesa's main branch does, as of November 2026.
fn draw_meshes_directly_on_lavapipe(
    adapter: Res<RenderAdapterInfo>,
    mut support: ResMut<GpuPreprocessingSupport>,
) {
    if adapter.backend == Backend::Vulkan && adapter.driver == "llvmpipe" {
        support.max_supported_mode = support.min(GpuPreprocessingMode::PreprocessingOnly);
    }
}

/// The formats the engine draws a picture off screen in: a view's or a stage's, and a sky's.
const PICTURE_FORMATS: [TextureFormat; 2] =
    [TextureFormat::Rgba8UnormSrgb, TextureFormat::Rgba16Float];

/// Asks for the pipeline that writes a picture drawn off screen to its texture, in each format
/// the engine draws one in, before any is drawn. Bevy holds the frame a view of a format it has
/// no such pipeline for is first drawn in until the pipeline is made, which comes behind every
/// pipeline asked for before it, the view's own among them: a tenth of a second and more of the
/// frame an area is first shown in.
fn ask_picture_upscaling(
    cache: Res<PipelineCache>,
    blit: Res<BlitPipeline>,
    mut pipelines: ResMut<SpecializedRenderPipelines<BlitPipeline>>,
) {
    for target_format in PICTURE_FORMATS {
        pipelines.specialize(
            &cache,
            &blit,
            BlitPipelineKey {
                target_format,
                blend_state: None,
                samples: 1,
                source_space: None,
            },
        );
    }
}

/// The clouds look as the game's look says, once it is known and whenever it changes.
fn cloud_look(world: &mut World) {
    let look = world.resource::<Look>().clouds;
    match world.get_resource_mut::<clouds::CloudSheet>() {
        Some(mut sheet) => sheet.restyle(look),
        None => {
            let sheet = clouds::CloudSheet::new(world, look);
            world.insert_resource(sheet);
            world.init_resource::<clouds::CloudDrift>();
        }
    }
}

/// What the render world last counted at the end of a frame: how many pipelines the GPU is still
/// compiling, how many frames it has drawn, and whether the last of them drew everything it was
/// given. A draw is left out of a frame while what it needs is on its way: its pipeline
/// compiling, asked for only as the frame that first draws with it is queued, or its material or
/// bindings not yet prepared.
#[derive(Resource, Clone, Default)]
pub struct RenderProgress(Arc<Progress>);

#[derive(Default)]
struct Progress {
    compiling: AtomicUsize,
    frames: AtomicU64,
    left_out: AtomicBool,
    whole: AtomicBool,
    awaits_pipeline: AtomicBool,
    awaited_pipeline: AtomicBool,
}

impl RenderProgress {
    /// How many frames the render world has drawn.
    pub(crate) fn drawn(&self) -> u64 {
        self.0.frames.load(Ordering::Relaxed)
    }

    /// How many pipelines the GPU was still compiling at the end of the last frame drawn.
    pub(crate) fn compiling(&self) -> usize {
        self.0.compiling.load(Ordering::Relaxed)
    }

    /// Whether the renderer has had the frames a change takes to reach the screen since it was
    /// first asked of `since`, and is compiling no pipeline.
    pub fn drawn_since(&self, since: &mut Option<u64>) -> bool {
        let from = *since.get_or_insert(self.drawn());
        self.compiling() == 0 && self.drawn() >= from + DRAWN_FRAMES_AFTER
    }

    /// Whether the render world has drawn a frame and was compiling nothing at the end of the
    /// last.
    pub(crate) fn settled(&self) -> bool {
        self.drawn() > 0 && self.compiling() == 0
    }

    /// Notes that a draw of this frame was left out for want of something still on its way.
    pub(crate) fn left_out(&self) {
        self.0.left_out.store(true, Ordering::Relaxed);
    }

    /// Whether a draw of the last frame was left out for want of a pipeline still compiling.
    pub(crate) fn awaited_pipeline(&self) -> bool {
        self.0.awaited_pipeline.load(Ordering::Relaxed)
    }

    /// Notes a draw left out for want of a pipeline in `state`, unless it failed for good.
    pub(crate) fn awaiting(&self, state: &CachedPipelineState) {
        if !matches!(state, CachedPipelineState::Err(_)) {
            self.0.awaits_pipeline.store(true, Ordering::Relaxed);
            self.left_out();
        }
    }
}

fn begin_progress(progress: Res<RenderProgress>) {
    progress.0.left_out.store(false, Ordering::Relaxed);
    progress.0.awaits_pipeline.store(false, Ordering::Relaxed);
}

fn count_progress(cache: Res<PipelineCache>, progress: Res<RenderProgress>) {
    progress
        .0
        .compiling
        .store(cache.waiting_pipelines().count(), Ordering::Relaxed);
    progress.0.whole.store(
        !progress.0.left_out.load(Ordering::Relaxed),
        Ordering::Relaxed,
    );
    progress.0.awaited_pipeline.store(
        progress.0.awaits_pipeline.load(Ordering::Relaxed),
        Ordering::Relaxed,
    );
    progress.0.frames.fetch_add(1, Ordering::Relaxed);
}

/// How many frames the render world has drawn, none without one. A change to what the world
/// draws is drawn, and whatever it draws with asked of the GPU, only once the render world has
/// finished the frame it was extracted into: `DRAWN_FRAMES_AFTER` more than it had drawn when the
/// change was made, since the frame being drawn then may have been extracted before it.
pub fn frames_drawn(world: &World) -> Option<u64> {
    world
        .get_resource::<RenderProgress>()
        .map(|progress| progress.drawn())
}

pub const DRAWN_FRAMES_AFTER: u64 = 2;

/// How many lengths of fading through fog or liquid leave a twentieth of a thing's contrast: what
/// counts as the farthest it is seen, as weather services measure visibility.
pub const SIGHT_LENGTHS: f32 = 3.0;

/// Whether anything the world draws is still on its way to standing. A view is shown only once
/// nothing is, so it is first seen whole.
pub fn readying(world: &mut World) -> bool {
    on_its_way(world).any()
}

/// What the world draws that is still on its way to standing: grounds whose pictures are loading
/// or being stacked, bodies whose skin waits on its rig or its paint, pipelines compiling, a draw
/// the latest frame left out for want of something, impostors baking, models loading or not yet
/// spawned, and textures a model or a cover draws with still decoding.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OnItsWay {
    pub pictures: u32,
    pub skins: u32,
    pub compiling: u32,
    pub left_out: bool,
    pub baking: u32,
    pub models: u32,
    pub textures: u32,
}

impl OnItsWay {
    pub fn any(self) -> bool {
        self != OnItsWay::default()
    }
}

impl fmt::Display for OnItsWay {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let counted = [
            ("pictures", self.pictures),
            ("skins", self.skins),
            ("pipelines compiling", self.compiling),
            ("impostors baking", self.baking),
            ("models", self.models),
            ("textures", self.textures),
        ];
        let mut parts: Vec<String> = counted
            .into_iter()
            .filter(|(_, count)| *count > 0)
            .map(|(what, count)| format!("{count} {what}"))
            .collect();
        if self.left_out {
            parts.push("a draw left out".to_owned());
        }
        if parts.is_empty() {
            f.write_str("nothing")
        } else {
            f.write_str(&parts.join(", "))
        }
    }
}

pub fn on_its_way(world: &mut World) -> OnItsWay {
    let pictures = world
        .query_filtered::<(), With<terrain::GroundPictures>>()
        .iter(world)
        .count() as u32;
    let skins = world
        .query_filtered::<(), With<body::SkinOf>>()
        .iter(world)
        .count() as u32;
    let models: Vec<Entity> = world
        .query_filtered::<Entity, With<WorldAssetRoot>>()
        .iter(world)
        .collect();
    let mut textures = drawn_textures::<material::WorldLook>(world);
    textures.extend(drawn_textures::<cover::CoverVfx>(world));
    let (compiling, left_out) =
        world
            .get_resource::<RenderProgress>()
            .map_or((0, false), |progress| {
                (
                    progress.compiling() as u32,
                    !progress.0.whole.load(Ordering::Relaxed),
                )
            });
    let Some(assets) = world.get_resource::<AssetServer>() else {
        return OnItsWay {
            pictures,
            skins,
            compiling,
            left_out,
            ..OnItsWay::default()
        };
    };
    OnItsWay {
        pictures,
        skins,
        compiling,
        left_out,
        baking: world
            .get_resource::<gpu::impostor::ImpostorStore>()
            .map_or(0, |store| store.pending() as u32),
        models: models
            .into_iter()
            .filter(|model| !model_stands(world, *model))
            .count() as u32,
        textures: textures
            .iter()
            .filter(|texture| assets.load_state(*texture).is_loading())
            .count() as u32,
    }
}

pub static COMPILING: WorkKind = WorkKind::new("Compiling shaders", WorkStep::Preparing);
static DRAWING_CLOUDS: WorkKind = WorkKind::new("Drawing the clouds' noise", WorkStep::Preparing);
pub static PAINTING: WorkKind = WorkKind::new("Painting the ground", WorkStep::Preparing);
pub static DRESSING: WorkKind = WorkKind::new("Dressing characters", WorkStep::Preparing);
pub static PLACING_MODELS: WorkKind = WorkKind::new("Placing models", WorkStep::Preparing);
pub static MODEL_TEXTURES: WorkKind = WorkKind::new("Loading model textures", WorkStep::Loading);
pub static LEFT_OUT: WorkKind = WorkKind::new("Preparing materials", WorkStep::Drawing);
pub static BAKING: WorkKind = WorkKind::new("Baking impostors", WorkStep::Refining);

/// Tells what the world draws that is still on its way as work under way. A view waits on what
/// it draws: not on pipelines merely compiling, which a draw waiting on leaves out, nor on the
/// impostors, whose props draw as their models meanwhile.
fn report_on_its_way(world: &mut World) {
    let coming = on_its_way(world);
    let work = world.resource::<Work>();
    work.report(&COMPILING, coming.compiling);
    work.report_awaited(&PAINTING, coming.pictures);
    work.report_awaited(&DRESSING, coming.skins);
    work.report_awaited(&PLACING_MODELS, coming.models);
    work.report_awaited(&MODEL_TEXTURES, coming.textures);
    work.report_awaited(&LEFT_OUT, u32::from(coming.left_out));
    work.report(&BAKING, coming.baking);
}

/// The textures of the standard part of every material of kind `E` a mesh draws with.
fn drawn_textures<E: MaterialExtension>(world: &mut World) -> Vec<Handle<Image>> {
    let mut dressed = world.query::<&MeshMaterial3d<ExtendedMaterial<StandardMaterial, E>>>();
    let Some(materials) = world.get_resource::<Assets<ExtendedMaterial<StandardMaterial, E>>>()
    else {
        return Vec::new();
    };
    dressed
        .iter(world)
        .filter_map(|dressed| materials.get(&dressed.0))
        .flat_map(|material| material::textures(&material.base).cloned())
        .collect()
}

/// Whether the model `entity` was spawned with stands: instanced, or failed to load, so nothing
/// more of it is coming.
pub fn model_stands(world: &World, entity: Entity) -> bool {
    let (Some(root), Some(assets), Some(spawner)) = (
        world.get::<WorldAssetRoot>(entity),
        world.get_resource::<AssetServer>(),
        world.get_resource::<WorldInstanceSpawner>(),
    ) else {
        return true;
    };
    assets.load_state(root.0.id()).is_failed()
        || world
            .get::<WorldInstance>(entity)
            .is_some_and(|instance| spawner.instance_is_ready(**instance))
}

/// The assets of a kind dropped since last asked, so what a cache made from them can go too.
fn dropped<A: Asset>(events: &mut MessageReader<AssetEvent<A>>) -> HashSet<AssetId<A>> {
    events
        .read()
        .filter_map(|event| match *event {
            AssetEvent::Removed { id } => Some(id),
            _ => None,
        })
        .collect()
}
