//! The views the lights cast their shadows through, kept to those whose shadows anyone sees and
//! to the work each has: bevy runs a camera's whole schedule for every face of every lamp's shadow
//! cube, and each view it runs one for costs the frame alike however little it draws.

use bevy::camera::primitives::Frustum;
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use bevy::core_pipeline::schedule::{RootNonCameraView, camera_driver};
use bevy::ecs::query::QueryData;
use bevy::ecs::system::{BoxedSystem, RunSystemError, SystemParam};
use bevy::pbr::{
    EARLY_SHADOW_PASS, ExtractedPointLight, GlobalClusterableObjectMeta, LightEntity,
    PendingShadowQueues, PointAndSpotLightViewEntities, PreprocessPipelines,
    RenderMeshInstanceFlags, RenderMeshInstances, Shadow, SkipGpuPreprocess, ViewLightEntities,
    ViewShadowBindings, allocate_uniforms, early_gpu_preprocess, per_view_shadow_pass,
    prepare_lights, unpack_bins,
};
use bevy::prelude::*;
use bevy::render::render_phase::{BinnedRenderPhase, ViewBinnedRenderPhases};
use bevy::render::render_resource::{PipelineCache, RenderPipelineId, TextureId};
use bevy::render::renderer::{CurrentView, RenderGraph, RenderGraphSystems};
use bevy::render::sync_world::MainEntity;
use bevy::render::view::{ExtractedView, RenderShadowMapVisibleEntities, RetainedViewEntity};
use bevy::render::{Render, RenderApp, RenderSystems};
use bevy::tasks::ComputeTaskPool;

use super::gpu::cull::{ShadowLight, cull_lamps_props};
use super::still_meshes::StillMeshes;
use crate::core::render::sample::{DrawnCount, DrawnViews, ViewsOf};
use crate::core::units::Meters;

/// What the lamps' faces that light anything a camera sees are counted as, those drawn anew in a
/// frame out of all of them.
pub const LAMP_SHADOW_MAPS: &str = "lamp shadow maps";

pub struct ShadowViewsPlugin;

impl Plugin for ShadowViewsPlugin {
    fn build(&self, app: &mut App) {
        let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        render_app
            .init_resource::<StillCasters>()
            .init_resource::<DrawnInPart>()
            .init_resource::<HeldShadows>()
            .init_resource::<FacesToDraw>()
            .add_systems(
                Render,
                (
                    let_go_of_unlit_faces
                        .in_set(RenderSystems::CreateViews)
                        .before(prepare_lights),
                    pass_over_unseen_faces
                        .in_set(RenderSystems::CreateViews)
                        .after(prepare_lights),
                    (pick_changed_faces, spare_views_without_meshes)
                        .chain()
                        .in_set(RenderSystems::PhaseSort),
                    forget_faces_drawn_in_part.in_set(RenderSystems::Cleanup),
                ),
            )
            .add_systems(
                RenderGraph,
                draw_faces
                    .in_set(RenderGraphSystems::Render)
                    .after(cull_lamps_props)
                    .before(camera_driver),
            );
    }
}

/// A lamp's face whose shadows fall nowhere any camera sees: nothing is drawn into it.
#[derive(Component)]
pub struct UnseenFace;

/// One state of something, told from every other.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct Stamp(u64);

impl Stamp {
    pub fn next() -> Stamp {
        static STAMPS: AtomicU64 = AtomicU64::new(0);
        Stamp(STAMPS.fetch_add(1, Ordering::Relaxed))
    }
}

/// What a caster's shadow takes its shape from: a state of something, or the pipeline it is drawn
/// on, another once its shader is compiled anew.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Look {
    Of(Stamp),
    DrawnBy(RenderPipelineId),
}

/// How what casts into the lights' views looks in each this frame, told by whatever draws it: a
/// view all of whose casters look as they did when its shadows were last drawn is not drawn
/// again. Whatever is drawn into a view and not told of here has it drawn every frame.
#[derive(Resource, Default)]
pub struct StillCasters(HashMap<(RetainedViewEntity, MainEntity), Vec<Look>>);

impl StillCasters {
    /// Tells that `caster` looks in `view` as it does whenever its `looks` are these.
    pub fn tell(
        &mut self,
        view: RetainedViewEntity,
        caster: MainEntity,
        looks: impl Into<Vec<Look>>,
    ) {
        self.0.insert((view, caster), looks.into());
    }
}

/// The views a draw was left out of this frame for want of something still on its way, told by
/// whoever left it out: shadows drawn in part are drawn anew.
#[derive(Resource, Default)]
pub struct DrawnInPart(Mutex<HashSet<RetainedViewEntity>>);

impl DrawnInPart {
    pub fn tell(&self, view: RetainedViewEntity) {
        self.0.lock().expect("the views drawn in part").insert(view);
    }
}

/// What the lamps' shadow maps hold, in the texture that holds them all: of each face of the lamp
/// at each place among the lamps.
#[derive(Resource, Default)]
struct HeldShadows {
    maps: Option<TextureId>,
    faces: HashMap<(usize, usize), HeldFace>,
}

/// The face whose shadows a map holds, where it stood, and what cast them and how it looked.
#[derive(PartialEq)]
struct HeldFace {
    face: RetainedViewEntity,
    world_from_view: GlobalTransform,
    clip_from_view: Mat4,
    casters: Casters,
}

/// Everything that casts into a face and how each looks, and whether any of it is a mesh of bevy's.
#[derive(PartialEq, Default)]
struct Casters {
    looks: Vec<(MainEntity, Look)>,
    meshes: bool,
}

/// The lamps' faces this frame draws the shadows of, of how many that light anything a camera
/// sees.
#[derive(Resource, Default)]
pub struct FacesToDraw {
    pub faces: Vec<Entity>,
    seen: u32,
}

/// Whether `face`, holding what a lamp's face lights, and `camera` share no point, nor come
/// within `margin` of sharing one.
pub fn apart(face: &Frustum, camera: &Frustum, margin: Meters) -> bool {
    let (Some(lit), Some(seen)) = (face.corners(), camera.corners()) else {
        return false;
    };
    let past = |bounds: &Frustum, corners: &[Vec3; 8]| {
        bounds.half_spaces.iter().any(|half_space| {
            corners
                .iter()
                .all(|corner| half_space.normal_d().dot(corner.extend(1.0)) < -(margin.0 as f32))
        })
    };
    past(camera, &lit) || past(face, &seen)
}

/// Lets go of the faces of the lamps no longer lit: bevy keeps the views of a lamp that has gone
/// out of sight, and goes on drawing its shadows into maps that by then are other lamps'.
fn let_go_of_unlit_faces(
    mut commands: Commands,
    unlit: Query<(Entity, &PointAndSpotLightViewEntities), Without<ExtractedPointLight>>,
) {
    for (lamp, faces) in &unlit {
        if !faces.is_empty() {
            commands
                .entity(lamp)
                .remove::<PointAndSpotLightViewEntities>();
        }
    }
}

/// Has bevy draw none of the faces whose light reaches nothing a camera sees: whatever their maps
/// hold is read nowhere.
fn pass_over_unseen_faces(
    mut commands: Commands,
    faces: Query<(
        Entity,
        &ExtractedView,
        &Frustum,
        &LightEntity,
        Has<UnseenFace>,
    )>,
    lamps: Query<&ExtractedPointLight>,
    cameras: Query<&Frustum, With<ViewLightEntities>>,
) {
    for (face, view, frustum, light, was_unseen) in &faces {
        let LightEntity::Point { light_entity, .. } = *light else {
            continue;
        };
        let Ok(lamp) = lamps.get(light_entity) else {
            continue;
        };
        let range = Meters(f64::from(lamp.range));
        let lit = ShadowLight::Lamp { range }.frustum(view, frustum);
        let unseen = read_beside(lamp, view)
            .is_some_and(|beside| cameras.iter().all(|camera| apart(&lit, camera, beside)));
        if unseen && !was_unseen {
            commands.entity(face).insert(UnseenFace);
        } else if !unseen && was_unseen {
            commands.entity(face).remove::<UnseenFace>();
        }
    }
}

/// How far beside the ground a face of `lamp` lights its map, drawn through `view`, is read, where
/// that has a bound: what is lit there reads its shadow from as far off it as bevy offsets the
/// point, spreads the samples it softens the shadow by, and blends the texels round each.
fn read_beside(lamp: &ExtractedPointLight, view: &ExtractedView) -> Option<Meters> {
    let texel = 2.0 / view.viewport.w as f32;
    let share = lamp.shadow_normal_bias + SOFTENED_SHARE + texel;
    (!lamp.soft_shadows_enabled).then(|| Meters(f64::from(lamp.range * share)))
}

/// How far to a side bevy reads a lamp's shadow round a point to soften it, as a share of how far
/// off the lamp the point lies. Bevy keeps it within its shaders (`POINT_SHADOW_SCALE`, and the
/// farthest of `D3D_SAMPLE_POINT_POSITIONS`, in `shadow_sampling.wesl`).
pub const SOFTENED_SHARE: f32 = 0.003 * 1.24;

/// Spares the lights' views that draw none of bevy's meshes this frame the passes bevy prepares
/// its meshes in, which it otherwise records for every view.
fn spare_views_without_meshes(
    mut commands: Commands,
    phases: Res<ViewBinnedRenderPhases<Shadow>>,
    to_draw: Res<FacesToDraw>,
    views: Query<(Entity, &ExtractedView, &LightEntity, Has<SkipGpuPreprocess>)>,
) {
    let to_draw: HashSet<Entity> = to_draw.faces.iter().copied().collect();
    for (entity, view, light, spared) in &views {
        let drawn = !matches!(light, LightEntity::Point { .. }) || to_draw.contains(&entity);
        let spare = !drawn || (phases.get(&view.retained_view_entity)).is_none_or(holds_no_mesh);
        if spare && !spared {
            commands.entity(entity).insert(SkipGpuPreprocess);
        } else if !spare && spared {
            commands.entity(entity).remove::<SkipGpuPreprocess>();
        }
    }
}

fn holds_no_mesh(phase: &BinnedRenderPhase<Shadow>) -> bool {
    phase.multidrawable_meshes.is_empty()
        && phase.batchable_meshes.is_empty()
        && phase.unbatchable_meshes.is_empty()
}

/// Takes the faces out of bevy's hands, which runs a camera's whole schedule for each, and picks
/// those to draw: of those any camera sees, all but the ones whose maps hold what they would draw.
fn pick_changed_faces(
    mut commands: Commands,
    (mut held, mut to_draw): (ResMut<HeldShadows>, ResMut<FacesToDraw>),
    told: ToldCasters,
    lamps: Res<GlobalClusterableObjectMeta>,
    maps: Query<&ViewShadowBindings>,
    faces: Query<LampFace>,
) {
    let maps = (maps.iter().next()).map(|maps| maps.point_light_depth_texture.id());
    if held.maps != maps {
        held.maps = maps;
        held.faces.clear();
    }
    to_draw.faces.clear();
    to_draw.seen = 0;
    for LampFaceItem {
        face,
        view,
        light,
        unseen,
        in_bevys_hands,
        ..
    } in &faces
    {
        let LightEntity::Point {
            light_entity,
            face_index,
        } = *light
        else {
            continue;
        };
        // Bevy marks a face so again whenever its lamp changes.
        if in_bevys_hands {
            commands.entity(face).remove::<RootNonCameraView>();
        }
        let retained = view.retained_view_entity;
        // Bevy keeps the views of a lamp it has no map for, but no phase of theirs.
        let (false, Some(&lamp), Some(phase)) = (
            unseen,
            lamps.entity_to_index.get(&light_entity),
            told.phases.get(&retained),
        ) else {
            continue;
        };
        // A lamp's place among the lamps is all that says which map of the texture is its.
        let map = (lamp, face_index);
        let now = told
            .casters(phase, retained, light_entity)
            .map(|casters| HeldFace {
                face: retained,
                world_from_view: view.world_from_view,
                clip_from_view: view.clip_from_view,
                casters,
            });
        let holds = now.is_some() && held.faces.get(&map) == now.as_ref();
        if !holds {
            to_draw.faces.push(face);
            match now {
                Some(now) => held.faces.insert(map, now),
                None => held.faces.remove(&map),
            };
        }
        to_draw.seen += 1;
    }
}

#[derive(QueryData)]
struct LampFace {
    face: Entity,
    view: &'static ExtractedView,
    light: &'static LightEntity,
    unseen: Has<UnseenFace>,
    in_bevys_hands: Has<RootNonCameraView>,
}

/// What casts into the lights' views, and what says how it looks this frame.
#[derive(SystemParam)]
struct ToldCasters<'w, 's> {
    phases: Res<'w, ViewBinnedRenderPhases<Shadow>>,
    still: ResMut<'w, StillCasters>,
    still_meshes: Res<'w, StillMeshes>,
    instances: Res<'w, RenderMeshInstances>,
    pending: Res<'w, PendingShadowQueues>,
    pipelines: Res<'w, PipelineCache>,
    visible: Query<'w, 's, &'static RenderShadowMapVisibleEntities>,
}

impl ToldCasters<'_, '_> {
    /// Everything `phase` draws into the face `view` of `lamp` and how it looks, none where any of
    /// it may look otherwise next frame.
    fn casters(
        &self,
        phase: &BinnedRenderPhase<Shadow>,
        view: RetainedViewEntity,
        lamp: Entity,
    ) -> Option<Casters> {
        let mut casters = Casters::default();
        if !holds_no_mesh(phase) {
            casters.meshes = true;
            self.meshes(phase, view, lamp, &mut casters.looks)?;
        }
        for &caster in (phase.non_mesh_items.values()).flat_map(|items| items.entities.keys()) {
            let looks = self.still.0.get(&(view, caster))?;
            (casters.looks).extend(looks.iter().map(|&look| (caster, look)));
        }
        casters.looks.sort_unstable();
        Some(casters)
    }

    /// Adds how each of bevy's meshes that casts into the face `view` of `lamp` looks to `looks`.
    fn meshes(
        &self,
        phase: &BinnedRenderPhase<Shadow>,
        view: RetainedViewEntity,
        lamp: Entity,
        looks: &mut Vec<(MainEntity, Look)>,
    ) -> Option<()> {
        let waited_for = (self.pending.get(&view)).is_some_and(|on| !on.current_frame.is_empty());
        if waited_for {
            return None;
        }
        let (_, visible) = self.visible.get(lamp).ok()?.subviews.get(&view)?;
        let visible = visible.get::<Mesh3d>()?;
        let entities = (visible.entities_cpu_culling.iter())
            .map(|(_, mesh)| *mesh)
            .chain(visible.entities_gpu_culling.keys().copied());
        for mesh in entities {
            let drawn = self.instances.render_mesh_queue_data(mesh)?;
            if drawn
                .flags()
                .contains(RenderMeshInstanceFlags::SHADOW_CASTER)
            {
                looks.push((mesh, Look::Of(self.still_meshes.looks(mesh.id())?)));
            }
        }
        let sets = (phase.multidrawable_meshes.keys())
            .chain(phase.batchable_meshes.keys().map(|(set, _)| set))
            .chain(phase.unbatchable_meshes.keys().map(|(set, _)| set));
        for set in sets {
            let pipeline = self.pipelines.get_render_pipeline(set.pipeline)?;
            looks.push((view.main_entity, Look::DrawnBy(pipeline.id())));
        }
        Some(())
    }
}

/// Draws the shadows of the faces to draw by bevy's own systems, as it draws a sun's cascades: all
/// of them seen by one view, recorded into as many encoders as there are threads to finish them,
/// as each encoder has a cost of its own and is finished by one thread.
fn draw_faces(world: &mut World, mut drawing: Local<Option<FaceDrawing>>) {
    let FacesToDraw { faces, seen } = world.resource::<FacesToDraw>();
    let (faces, seen) = (faces.clone(), *seen);
    let drawing = drawing.get_or_insert_with(|| FaceDrawing::new(world));
    let with_meshes: Vec<Entity> = (faces.iter().copied())
        .filter(|&face| world.get::<SkipGpuPreprocess>(face).is_none())
        .collect();
    let threads = ComputeTaskPool::get().thread_num().max(1);
    let shared = |faces: usize| faces.div_ceil(threads).max(1);
    for prepare in &mut drawing.prepare_meshes {
        for faces in with_meshes.chunks(shared(with_meshes.len())) {
            for &face in faces {
                run_for(prepare, face, world);
            }
            prepare.apply_deferred(world);
        }
    }
    let mut drawn = 0;
    for faces in faces.chunks(shared(faces.len())) {
        let lights = faces.to_vec();
        world
            .entity_mut(drawing.seer)
            .insert(ViewLightEntities { lights });
        if run_for(&mut drawing.draw, drawing.seer, world) {
            drawn += faces.len() as u32;
        }
        drawing.draw.apply_deferred(world);
    }
    if let Some(counts) = world.get_resource::<DrawnViews>() {
        for face in 0..seen {
            let count = DrawnCount {
                tested: 1,
                drawn: u32::from(face < drawn),
                ..default()
            };
            counts.count(ViewsOf::Lights, LAMP_SHADOW_MAPS, count);
        }
    }
    world.remove_resource::<CurrentView>();
}

/// The systems of bevy's that draw a light's views, and the view the faces are drawn for.
struct FaceDrawing {
    /// Those that place a view's meshes, each run over every face before the next is.
    prepare_meshes: [BoxedSystem; 3],
    /// Counts each face's meshes just before it draws them: bevy counts every view's from nought
    /// each time it counts one's.
    draw: BoxedSystem,
    seer: Entity,
}

impl FaceDrawing {
    fn new(world: &mut World) -> FaceDrawing {
        let mut boxed = |mut system: BoxedSystem| {
            system.initialize(world);
            system
        };
        FaceDrawing {
            prepare_meshes: [
                boxed(Box::new(IntoSystem::into_system(allocate_uniforms))),
                boxed(Box::new(IntoSystem::into_system(unpack_bins))),
                boxed(Box::new(IntoSystem::into_system(early_gpu_preprocess))),
            ],
            draw: boxed(Box::new(IntoSystem::into_system(
                per_view_shadow_pass::<EARLY_SHADOW_PASS>,
            ))),
            seer: world.spawn_empty().id(),
        }
    }
}

/// Runs `system` for `view`, what it records kept until its deferred work is applied: whether it
/// ran.
fn run_for(system: &mut BoxedSystem, view: Entity, world: &mut World) -> bool {
    world.insert_resource(CurrentView(view));
    match system.run_without_applying_deferred((), world) {
        Ok(()) => true,
        Err(RunSystemError::Skipped(_)) => false,
        Err(RunSystemError::Failed(error)) => {
            error!("a lamp's shadows were not drawn: {error}");
            false
        }
    }
}

/// Forgets what the maps of the faces drawn in part hold, and what casters were told of for the
/// frame. Bevy tells nowhere that it left a view's meshes out for want of a pipeline that places
/// them, so while it has yet to make one, every face with a mesh of its counts as drawn in part.
fn forget_faces_drawn_in_part(
    mut held: ResMut<HeldShadows>,
    mut in_part: ResMut<DrawnInPart>,
    mut still: ResMut<StillCasters>,
    placing: Option<Res<PreprocessPipelines>>,
    pipelines: Res<PipelineCache>,
) {
    let views = in_part.0.get_mut().expect("the views drawn in part");
    let places = placing.is_none_or(|placing| places_meshes(&placing, &pipelines));
    if !places || !views.is_empty() {
        (held.faces)
            .retain(|_, held| !(views.contains(&held.face) || !places && held.casters.meshes));
        views.clear();
    }
    still.0.clear();
}

/// Whether every pipeline bevy places and counts a light's view's meshes with is made, of those it
/// uses on this card.
fn places_meshes(bevys: &PreprocessPipelines, pipelines: &PipelineCache) -> bool {
    let (uniforms, early) = (&bevys.uniform_allocation, &bevys.early_phase);
    [
        uniforms.local_scan.pipeline_id_local_scan,
        uniforms.global_scan.pipeline_id_global_scan,
        uniforms.fan.pipeline_id_fan,
        bevys.bin_unpacking.pipeline_id,
        bevys.direct_preprocess.pipeline_id,
        bevys.gpu_frustum_culling_preprocess.pipeline_id,
        bevys
            .gpu_frustum_culling_build_indexed_indirect_params
            .pipeline_id,
        bevys
            .gpu_frustum_culling_build_non_indexed_indirect_params
            .pipeline_id,
        early.reset_indirect_batch_sets.pipeline_id,
        early
            .gpu_occlusion_culling_build_indexed_indirect_params
            .pipeline_id,
        early
            .gpu_occlusion_culling_build_non_indexed_indirect_params
            .pipeline_id,
    ]
    .into_iter()
    .flatten()
    .all(|pipeline| pipelines.get_compute_pipeline(pipeline).is_some())
}
