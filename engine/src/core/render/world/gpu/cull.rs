//! Which prop instances each view draws, worked out on the GPU. Every scenery's arena has a draw
//! table: for each prop whose model is on the GPU, the sphere round its model, and for each of its
//! parts a command per level. Each frame, every view lists the arena's chunks whose box reaches
//! into its frustum, and the kernel culls their instances one by one: those it sees count in the
//! command of the level their size on screen asks for, of each part; the commands' regions of the
//! view's drawn instances are then laid out as large as their counts, one after another, and the
//! seen instances listed in them. So a view's drawn instances take room for what it may see, each
//! instance once for each part of its model, and never for every level besides. Instances smaller
//! on screen than the grain are thinned by their seeds and grown to make up for those dropped, as
//! strewn copies are. The commands are drawn indirectly, so what the kernel leaves out is never
//! seen by the CPU.

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use bevy::camera::primitives::{Aabb, Frustum};
use bevy::camera::visibility::RenderLayers;
use bevy::core_pipeline::mip_generation::experimental::depth::{
    DepthPyramidDummyTexture, DownsampleDepthPipelines, ViewDepthPyramid,
};
use bevy::core_pipeline::{Core3d, Core3dSystems};
use bevy::ecs::system::SystemParam;
use bevy::light::CascadeShadowConfig;
use bevy::math::{Affine3A, Vec3A};
use bevy::pbr::{
    EARLY_SHADOW_PASS, ExtractedDirectionalLight, ExtractedPointLight, LightEntity,
    ViewLightEntities, per_view_shadow_pass, shared_shadow_pass,
};
use bevy::prelude::*;
use bevy::render::diagnostic::RecordDiagnostics;
use bevy::render::extract_component::ExtractComponentPlugin;
use bevy::render::extract_resource::ExtractResourcePlugin;
use bevy::render::render_resource::binding_types::{
    storage_buffer_read_only_sized, storage_buffer_sized, texture_2d, uniform_buffer,
};
use bevy::render::render_resource::{
    BindGroupEntries, BindGroupId, BindGroupLayout, BindGroupLayoutEntries, BindingResource,
    Buffer, BufferDescriptor, BufferUsages, CommandEncoder, ComputePassDescriptor, ComputePipeline,
    DrawIndexedIndirectArgs, MapMode, PipelineCache, PipelineCompilationOptions,
    PipelineLayoutDescriptor, RawComputePipelineDescriptor, ShaderModuleDescriptor, ShaderSource,
    ShaderStages, ShaderType, StorageBuffer, TextureSampleType, TextureView, UniformBuffer,
};
use bevy::render::renderer::{
    RenderContext, RenderDevice, RenderGraph, RenderGraphSystems, RenderQueue, ViewQuery,
};
use bevy::render::sync_world::MainEntity;
use bevy::render::texture::TextureCache;
use bevy::render::view::{ExtractedView, RetainedViewEntity, ViewDepthStencilTexture};
use bevy::render::{Render, RenderApp, RenderStartup, RenderSystems};
use bevy::shape::{HalfSpace, ViewFrustum};
use bevy::tasks::futures::check_ready;

use super::super::shadow_views::{FacesToDraw, Stamp, UnseenFace};
use super::arena::{
    self, BOX_INDICES, ColorVariety, ExtractedPropArena, GpuChunk, GpuInstances, Housed,
    InstanceArenas, InstanceRecord, ModelArena, ModelKey, PlacedModel, QUAD_INDICES,
};
use super::clearing::{self, BodySpan, Clearing, FollowedBody, FramedWhole};
use super::impostor::{self, AtlasKey, ImpostorAtlas, ImpostorKeys};
use super::kept::{self, KeptBindGroup, KeptBuffer};
use crate::core::math::Pos;
use crate::core::render::camera::ShownStoreys;
use crate::core::render::camera::{CameraFocus, FEWEST_PIXELS, NEAR_PLANE};
use crate::core::render::origin::{OriginPlugin, RenderOrigin};
use crate::core::render::sample::{DrawnCount, DrawnViews, ViewsOf};
use crate::core::render::video::VideoPreferences;
use crate::core::render::world::RenderProgress;
use crate::core::render::world::lod::{
    CROWD_LEAST, CROWD_STEPS, DRAWN_STRAY_PIXELS, GRAIN_PIXELS, SPLIT_SHARE, cover_band,
    horizon_band,
};
use crate::core::units::Meters;
use crate::core::work::{Work, WorkKind, WorkStep, WorkTask};

pub struct PropCullPlugin;

impl Plugin for PropCullPlugin {
    fn build(&self, app: &mut App) {
        if !app.is_plugin_added::<OriginPlugin>() {
            app.add_plugins(OriginPlugin);
        }
        app.init_resource::<Clearing>()
            .init_resource::<ShownStoreys>()
            .init_resource::<FramedWhole>()
            .init_resource::<FollowedBody>()
            .add_plugins((
                ExtractResourcePlugin::<Clearing>::default(),
                ExtractResourcePlugin::<VideoPreferences>::default(),
                ExtractComponentPlugin::<CameraFocus>::default(),
            ))
            .add_systems(PostUpdate, clearing::aim_clearing);
        let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        render_app
            .init_resource::<PropCulls>()
            .init_resource::<LitFloors>()
            .add_systems(RenderStartup, make_kernel)
            .add_systems(
                Render,
                (
                    take_kernel
                        .run_if(resource_exists::<CompilingKernel>)
                        .before(prepare_culls),
                    prepare_culls
                        .after(arena::write_models)
                        .after(arena::write_instances)
                        .after(impostor::ImpostorsPrepared)
                        .before(RenderSystems::Queue),
                    prepare_occlusion.in_set(RenderSystems::PrepareBindGroups),
                ),
            )
            .add_systems(
                RenderGraph,
                cull_lamps_props.in_set(RenderGraphSystems::Begin),
            )
            .add_systems(
                Core3d,
                (
                    cull_props
                        .before(Core3dSystems::Prepass)
                        .before(per_view_shadow_pass::<EARLY_SHADOW_PASS>)
                        .before(shared_shadow_pass::<EARLY_SHADOW_PASS>),
                    occlude_props
                        .after(Core3dSystems::Prepass)
                        .before(Core3dSystems::MainPass),
                ),
            );
    }
}

/// The name the props a frame's views drew, read back from the GPU, go by among the render
/// diagnostics: one measurement for each scenery a view culled.
pub const PROPS_DRAWN: &str = "props_drawn";
/// The name the props a frame's camera views drew coarser than their size asked go by among the
/// render diagnostics, counted as `PROPS_DRAWN` is.
pub const PROPS_COARSER: &str = "props_coarser";
/// The diagnostic the lights' views count the prop instances they drew into shadow maps under.
pub const PROPS_CAST: &str = "props_cast";

/// The name the passes culling a view's props and its shadows' go by among the render
/// diagnostics.
pub const PROP_CULL: &str = "prop_cull";
/// The GPU pass that builds a view's depth pyramid and keeps what it doesn't hide, in the frame's
/// timings.
pub const PROP_OCCLUDE: &str = "prop_occlude";

/// How a view culls: its frustum's half-spaces (left, right, bottom, top, near and far), where
/// sizes on screen are measured from and how many pixels a metre spans a metre off it, whether a
/// metre spans as many however far it lies, whether what lies behind the near half-space is left
/// out, the sizes on screen the kernel judges by and how far off the eye its focus lies, how far
/// off the eye props still stand (none for as far as they go), for the view that clears what
/// hides the camera's subject, whom it follows and how far it reaches up and down, whether
/// everything clears where it hides them, what of the building they stand in it lifts off and
/// how far a lift moves this frame, and how many chunks it sees this frame.
#[derive(ShaderType, Clone, Copy, Debug, PartialEq)]
pub struct CullView {
    planes: [Vec4; 6],
    eye: Vec3,
    pixels_at_a_meter: f32,
    orthographic: u32,
    test_near: u32,
    casting_sine: f32,
    floor: f32,
    seen_through: [Vec4; 6],
    falls: Vec3,
    seen_through_any: u32,
    softened: f32,
    grain_pixels: f32,
    fewest_pixels: f32,
    stray_pixels: f32,
    near: f32,
    impostor_pixels: f32,
    band_pixels: f32,
    eased_pixels: f32,
    focus: f32,
    horizon_start: f32,
    horizon: f32,
    crowded_from: Vec3,
    crowd_most: f32,
    split_share: f32,
    crowd_least: f32,
    crowd_steps: f32,
    subject: Vec3,
    lift_step: f32,
    subject_span: Vec3,
    clears_all: u32,
    lifted: u32,
    chunks_seen: u32,
    clears: u32,
    subject_girth: f32,
    range: f32,
    covered_start: f32,
    covered: f32,
}

impl CullView {
    /// The view through `frustum` from `eye`, `pixels_at_a_meter` the pixels a metre spans a metre
    /// off it, or wherever it lies where `orthographic`; a sun's view keeps what lies behind its
    /// near half-space, whose shadows still fall into what it sees.
    pub fn new(
        frustum: &Frustum,
        eye: Vec3,
        pixels_at_a_meter: f32,
        orthographic: bool,
        sun: bool,
    ) -> CullView {
        CullView {
            planes: frustum.half_spaces.map(|half_space| half_space.normal_d()),
            eye,
            pixels_at_a_meter,
            orthographic: u32::from(orthographic),
            test_near: u32::from(!sun),
            casting_sine: 0.0,
            floor: 0.0,
            seen_through: [Vec4::ZERO; 6],
            falls: Vec3::ZERO,
            seen_through_any: 0,
            softened: 0.0,
            grain_pixels: GRAIN_PIXELS,
            fewest_pixels: FEWEST_PIXELS,
            stray_pixels: DRAWN_STRAY_PIXELS,
            near: NEAR_PLANE.0 as f32,
            impostor_pixels: IMPOSTOR_PIXELS,
            band_pixels: BAND_PIXELS,
            eased_pixels: IMPOSTOR_PIXELS,
            focus: 0.0,
            horizon_start: 0.0,
            horizon: 0.0,
            crowded_from: Vec3::ZERO,
            crowd_most: 0.0,
            split_share: 0.0,
            crowd_least: CROWD_LEAST,
            crowd_steps: CROWD_STEPS,
            subject: Vec3::ZERO,
            lift_step: 0.0,
            subject_span: Vec3::ZERO,
            clears_all: 0,
            lifted: Housed::NOWHERE.bits(),
            chunks_seen: 0,
            clears: 0,
            subject_girth: 0.0,
            range: 0.0,
            covered_start: 0.0,
            covered: 0.0,
        }
    }

    /// The view but for what changes from frame to frame without changing what it sees: how far
    /// its lifts move, and how many chunks it sees.
    fn sight(self) -> CullView {
        CullView {
            lift_step: 0.0,
            chunks_seen: 0,
            ..self
        }
    }

    /// The view with its props standing no farther off its eye than `horizon`, thinning out
    /// toward it.
    pub fn within(self, horizon: Option<Meters>) -> CullView {
        let (horizon_start, horizon) = horizon_band(horizon);
        CullView {
            horizon_start,
            horizon,
            ..self
        }
    }

    /// The view thinning its props as a node holding `most` props of a source keeps them, as wide
    /// as one that may stand as far off `from`, the eye whose nodes stand, as they lie.
    pub fn crowded(self, from: Vec3, most: u32) -> CullView {
        CullView {
            crowded_from: from,
            crowd_most: most as f32,
            split_share: SPLIT_SHARE as f32,
            ..self
        }
    }

    /// The view with what is strewn over the ground thinning out to nothing `covered` off the eye
    /// its props are crowded from.
    pub fn covered(self, covered: Option<Meters>) -> CullView {
        let (covered_start, covered) = cover_band(covered);
        CullView {
            covered_start,
            covered,
            ..self
        }
    }

    /// The view handing each prop from its model to its impostor where it spans `eased` pixels
    /// across, eased as far as it stands past the view's `focus`: one no farther off the eye than
    /// the focus hands over where its picture still stands sharp, and the ease comes in fully by
    /// twice as far. A view with no focus eases every prop alike.
    pub fn handing_over_at(self, eased: f32, focus: Option<Vec3>) -> CullView {
        CullView {
            eased_pixels: eased,
            focus: focus.map_or(0.0, |focus| focus.distance(self.eye)),
            ..self
        }
    }

    /// The view clearing what fades where it hides its subject, `body`, as far as it stands in
    /// their way. Every other view draws its props whole.
    pub fn clearing(self, body: BodySpan) -> CullView {
        CullView {
            subject: (body.foot + body.top) / 2.0,
            subject_span: (body.top - body.foot) / 2.0,
            subject_girth: body.girth,
            clears: 1,
            ..self
        }
    }

    /// The view clearing as it does everything that hides a subject framed whole, whether its
    /// prop fades or not, but what holds the eye or the subject.
    pub fn clearing_everything(self) -> CullView {
        CullView {
            clears_all: 1,
            ..self
        }
    }

    /// The view lifting off what of the building its subject is `inside` lies over the storey
    /// the subject is on: its roof, its storeys above and what stands on them, each lift moving
    /// `step` of the way between whole and gone this frame.
    pub fn lifting(self, inside: Housed, step: f32) -> CullView {
        CullView {
            lifted: inside.bits(),
            lift_step: step,
            ..self
        }
    }

    /// The view an extracted view culls through, `frustum` its own.
    pub fn of(view: &ExtractedView, frustum: &Frustum) -> CullView {
        CullView::looking(view, frustum, false)
    }

    /// The view `view` casts the shadows of `light` through, `frustum` as bevy gives it, and the
    /// frustum it culls to: `light`'s own (see [`ShadowLight::frustum`]).
    pub fn casting(
        view: &ExtractedView,
        frustum: &Frustum,
        light: &ShadowLight,
    ) -> (CullView, Frustum) {
        let frustum = light.frustum(view, frustum);
        let culled = match light {
            ShadowLight::Sun { floor, seen } => {
                let culled =
                    CullView::looking(view, &frustum, true).lit_from(sun_sine(view), *floor);
                match seen {
                    Some(seen) => {
                        culled.seen_through(&seen.frustum, view.world_from_view.forward().as_vec3())
                    }
                    None => culled,
                }
            }
            ShadowLight::Lamp { range } => CullView {
                range: range.0 as f32,
                ..CullView::looking(view, &frustum, false)
            },
        };
        (culled, frustum)
    }

    fn looking(view: &ExtractedView, frustum: &Frustum, sun: bool) -> CullView {
        let orthographic = view.clip_from_view.w_axis.w == 1.0;
        let pixels_at_a_meter = view.viewport.w as f32 / 2.0 * view.clip_from_view.y_axis.y;
        CullView::new(
            frustum,
            view.world_from_view.translation(),
            pixels_at_a_meter,
            orthographic,
            sun,
        )
    }

    /// A sun's view, the sun standing `sine` of the way up the sky, over ground no lower than
    /// `floor`: a caster farther toward the sun than its top stands over that ground, over the
    /// sine, throws its shadow short of what the view sees, so the view leaves it out, as far as
    /// the near half-space those casters lie behind tells. The ground under a caster may lie
    /// higher than `floor`, but its shadow may run down a slope to ground as low.
    pub fn lit_from(self, sine: f32, floor: Meters) -> CullView {
        if sine <= SUN_RIM {
            return self;
        }
        CullView {
            test_near: 1,
            casting_sine: sine,
            floor: floor.0 as f32,
            ..self
        }
    }

    /// A sun's view casting only what throws its shadow into `seen`, what the view its shadows
    /// are seen through sees of them, the shadows falling the way of `falls`: a sun's own
    /// frustum is a box about that, and holds much whose shadow never reaches it. A shadow is
    /// read softened, so what throws one within [`SOFTENED_TEXELS`] of `seen` casts too.
    pub fn seen_through(self, seen: &Frustum, falls: Vec3) -> CullView {
        CullView {
            seen_through: seen.half_spaces.map(|half_space| half_space.normal_d()),
            falls: falls.normalize_or_zero(),
            seen_through_any: 1,
            softened: SOFTENED_TEXELS / self.pixels_at_a_meter.max(f32::EPSILON),
            ..self
        }
    }

    /// Whether what stands within `bounds` may show through `frustum`, the view's own: for a
    /// light's view, whether it may throw its shadow into what the view shows.
    pub fn reaches(&self, frustum: &Frustum, bounds: &Aabb) -> bool {
        let top = bounds.max().y;
        let casting = casting_frustum(frustum, self.casting_from(top));
        casting.intersects_obb(bounds, &Affine3A::IDENTITY, self.intersect_near(), true)
            && self.shines_on(bounds)
            && self.casts_into_sight(
                Vec3::from(bounds.center),
                Vec3::from(bounds.half_extents).length(),
                top,
            )
    }

    /// Whether anything within `bounds` stands in the range of the lamp the view is of: always for
    /// every other view. The corners of a face's frustum lie far past the range its sides end at.
    fn shines_on(&self, bounds: &Aabb) -> bool {
        let nearest = Vec3A::from(self.eye).clamp(bounds.min(), bounds.max());
        self.range <= 0.0 || nearest.distance(Vec3A::from(self.eye)) < self.range
    }

    fn intersect_near(&self) -> bool {
        self.test_near != 0
    }

    /// Whether what stands within `radius` of `center`, its top at `top`, may throw its shadow
    /// into the view the light's shadows are seen through: always for a view that tells none, or
    /// whose sun stands too low to bound its shadows.
    fn casts_into_sight(&self, center: Vec3, radius: f32, top: f32) -> bool {
        if self.seen_through_any == 0 || self.casting_sine <= 0.0 {
            return true;
        }
        let fallen = self.falls * self.casting_from(top);
        self.seen_through.iter().all(|half_space| {
            let stands = half_space.dot(center.extend(1.0));
            let falls = stands + half_space.truncate().dot(fallen);
            stands.max(falls) + radius + self.softened > 0.0
        })
    }

    /// How far behind the near half-space a caster whose top stands at `top` may still throw its
    /// shadow into the view, in metres: without end for a view that keeps all behind it.
    fn casting_from(&self, top: f32) -> f32 {
        if self.casting_sine > 0.0 {
            (top - self.floor).max(0.0) / self.casting_sine
        } else {
            f32::INFINITY
        }
    }
}

/// How high the sun's sine must stand for a light's view to bound its casters: lower, their
/// shadows run too long for the bound to leave any out.
pub const SUN_RIM: f32 = 0.01;

/// The sine of how high the sun of a light's view stands over the horizon: what the view looks
/// back along, lifted.
pub fn sun_sine(view: &ExtractedView) -> f32 {
    view.world_from_view.back().y
}

/// A light a view casts shadows of, by what bounds the casters whose shadows anyone sees.
#[derive(Clone, Copy, Debug)]
pub enum ShadowLight {
    /// A light so far off that its rays run side by side: its shadows fall over ground no lower
    /// than `floor`, and are `seen` through one camera's view where they are cast for one alone.
    Sun {
        floor: Meters,
        seen: Option<ShadowsSeen>,
    },
    /// A light shining from where it stands on nothing farther off than `range`: what stands
    /// farther casts no shadow on anything it lights.
    Lamp { range: Meters },
}

/// What a camera sees of the shadows cast for it, and where its eye stands.
#[derive(Clone, Copy, Debug)]
pub struct ShadowsSeen {
    pub frustum: Frustum,
    pub eye: Vec3,
}

impl ShadowLight {
    /// The frustum of `view`, which casts the light's shadows, holding the casters it bounds,
    /// from `frustum` as bevy gives it: a lamp's ends at its range, where bevy gives every face of
    /// the lamp's shadow cube the far half-space of the way the lamp itself is turned, which
    /// leaves all but one of them without an end.
    pub fn frustum(&self, view: &ExtractedView, frustum: &Frustum) -> Frustum {
        let mut frustum = lit_frustum(&clip_from_world_of(view), frustum);
        if let ShadowLight::Lamp { range } = *self {
            let gaze = view.world_from_view.forward().as_vec3();
            let along = gaze.dot(view.world_from_view.translation());
            frustum.half_spaces[ViewFrustum::FAR_PLANE_IDX] =
                HalfSpace::new((-gaze).extend(along + range.0 as f32));
        }
        frustum
    }
}

/// The lights the render world casts shadows of.
#[derive(SystemParam)]
pub struct ShadowLights<'w, 's> {
    floors: Res<'w, LitFloors>,
    suns: Query<'w, 's, &'static ExtractedDirectionalLight>,
    lamps: Query<'w, 's, &'static ExtractedPointLight>,
}

impl ShadowLights<'_, '_> {
    /// The light `view` casts the shadows of as `light`, its sun's shadows falling no lower than
    /// `lowest` where it holds no ground, seen by one of `cameras`: none for a lamp no longer lit.
    pub fn cast_by<'a>(
        &self,
        view: &ExtractedView,
        light: &LightEntity,
        lowest: Meters,
        cameras: impl Iterator<Item = (&'a ExtractedView, &'a Frustum)>,
    ) -> Option<ShadowLight> {
        match *light {
            LightEntity::Directional {
                light_entity,
                cascade_index,
            } => Some(ShadowLight::Sun {
                floor: self.floors.of(view.retained_view_entity).unwrap_or(lowest),
                seen: self.suns.get(light_entity).ok().and_then(|sun| {
                    shadows_seen(view, &sun.cascade_shadow_config, cascade_index, cameras)
                }),
            }),
            LightEntity::Point { light_entity, .. } | LightEntity::Spot { light_entity } => {
                let lamp = self.lamps.get(light_entity).ok()?;
                Some(ShadowLight::Lamp {
                    range: Meters(f64::from(lamp.range)),
                })
            }
        }
    }
}

/// A light's `frustum` with the near half-space its projection puts there. The frustum bevy
/// derives from a reversed-depth orthographic projection holds no near half-space (its fifth lies
/// twice the far depth off), so that every caster behind a cascade casts into it; a cull that
/// bounds those casters needs the plane.
pub fn lit_frustum(clip_from_world: &Mat4, frustum: &Frustum) -> Frustum {
    let mut frustum = *frustum;
    frustum.half_spaces[ViewFrustum::NEAR_PLANE_IDX] =
        HalfSpace::new(clip_from_world.row(3) - clip_from_world.row(2));
    frustum
}

/// The matrix an extracted view projects the world through.
pub fn clip_from_world_of(view: &ExtractedView) -> Mat4 {
    view.clip_from_view * view.world_from_view.to_matrix().inverse()
}

/// How many texels past a shadow's edge a view still reads it, softened.
pub const SOFTENED_TEXELS: f32 = 3.0;

/// What is seen of the shadows a sun's `view` casts into the cascade `cascade_index` of
/// `cascades`, each for one camera: of the camera's among `cameras`, the depths along its gaze
/// the cascade shades, from where the cascade before it has handed over in full to where its own
/// bound ends (a cascade's own frustum is a box about that, far larger).
fn shadows_seen<'a>(
    view: &ExtractedView,
    cascades: &CascadeShadowConfig,
    cascade_index: usize,
    mut cameras: impl Iterator<Item = (&'a ExtractedView, &'a Frustum)>,
) -> Option<ShadowsSeen> {
    let (camera, frustum) = cameras.find(|(camera, _)| {
        Some(camera.retained_view_entity.main_entity) == view.retained_view_entity.auxiliary_entity
    })?;
    let far = *cascades.bounds.get(cascade_index)?;
    let near = cascade_index.checked_sub(1).map_or(0.0, |before| {
        cascades.bounds[before] * (1.0 - cascades.overlap_proportion)
    });
    let eye = camera.world_from_view.translation();
    let gaze = camera.world_from_view.forward().as_vec3();
    let mut seen = *frustum;
    seen.half_spaces[4] = HalfSpace::new(gaze.extend(-gaze.dot(eye) - near));
    seen.half_spaces[5] = HalfSpace::new((-gaze).extend(gaze.dot(eye) + far));
    Some(ShadowsSeen { frustum: seen, eye })
}

/// `frustum` with its near half-space moved `beyond` metres back, so a light's view keeps the
/// casters behind it that still throw their shadows into it.
pub fn casting_frustum(frustum: &Frustum, beyond: f32) -> Frustum {
    let mut frustum = *frustum;
    if beyond.is_finite() {
        let near = frustum.half_spaces[4].normal_d();
        frustum.half_spaces[4] = HalfSpace::new(near + Vec4::new(0.0, 0.0, 0.0, beyond));
    }
    frustum
}

/// What a scenery's arena draws, as the kernel reads it: for each prop by its place among the
/// content's props, the sphere round its model and its parts; each part's levels, finest first;
/// each level's command; and the commands as they start each frame, with nothing drawn by them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DrawTable {
    pub props: Vec<PropDraw>,
    pub parts: Vec<PartDraw>,
    pub levels: Vec<LevelDraw>,
    pub commands: Vec<DrawCommand>,
    /// The parts drawn, each in its material, with its levels' commands among `commands`.
    pub buckets: Vec<DrawBucket>,
    /// The command drawing every prop's impostors, and the one drawing every prop's boxes, the
    /// last two of `commands`: each one shape whatever it stands in for, so one command draws
    /// all of it however many props a view shows.
    pub impostors: u32,
    pub proxies: u32,
    /// The atlas each prop is drawn from afar by, by its place among `props`: none for a prop
    /// drawn by nothing or as its mesh alone.
    pub atlases: Vec<Option<ImpostorKeys>>,
}

#[derive(ShaderType, Clone, Copy, Debug, Default, PartialEq)]
pub struct PropDraw {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub radius: f32,
    pub extent: f32,
    pub first_part: u32,
    pub parts: u32,
    /// Whether the prop clears away where it hides the camera's subject, tested by its box, `half`
    /// each way of the middle.
    pub fades: u32,
    pub half_x: f32,
    pub half_y: f32,
    pub half_z: f32,
    /// How translucent its materials are at most, which its impostor is lit by.
    pub translucency: f32,
    /// How far its instances vary in brightness, as a share of its own, and in hue, in radians,
    /// either way.
    pub brightness: f32,
    pub hue: f32,
}

#[derive(ShaderType, Clone, Copy, Debug, Default, PartialEq)]
pub struct PartDraw {
    pub first_level: u32,
    pub levels: u32,
}

#[derive(ShaderType, Clone, Copy, Debug, Default, PartialEq)]
pub struct LevelDraw {
    pub strays: f32,
    pub command: u32,
}

/// A command drawing one level of one part: its indices among the model slab's, and the vertex
/// they count from. Its region of the drawn instances is the kernel's to lay out each frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DrawCommand {
    pub first_index: u32,
    pub indices: u32,
    pub base_vertex: u32,
}

impl DrawCommand {
    pub const BYTES: u64 = 20;

    /// The command as a frame starts it: nothing drawn, and its region nowhere yet.
    fn start(&self) -> DrawIndexedIndirectArgs {
        DrawIndexedIndirectArgs {
            index_count: self.indices,
            instance_count: 0,
            first_index: self.first_index,
            base_vertex: self.base_vertex as i32,
            first_instance: 0,
        }
    }
}

/// A part of a prop's model, drawn in its own material, by its place among the model's parts: its
/// levels' commands one after another.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DrawBucket {
    pub prop: u32,
    pub part: u32,
    pub commands: Range<u32>,
}

/// A prop as the table is made from: its model as the slabs hold it, how many of its instances
/// the arena holds, whether its parts are drawn, in their materials, and whether it clears away
/// where it hides the camera's subject.
#[derive(Clone, Copy)]
pub struct DrawnProp<'a> {
    pub model: ModelKey,
    pub placed: &'a PlacedModel,
    pub instances: u32,
    pub dressed: bool,
    pub fades: bool,
    /// How far its shaders draw past its model, in the model's metres, which its sphere and box
    /// grow by.
    pub overhang: f32,
    /// How translucent its materials are at most.
    pub translucency: f32,
    /// The atlas it is drawn from afar by, if it has one.
    pub impostor: Option<ImpostorKeys>,
    /// How far its instances vary in colour.
    pub variety: ColorVariety,
}

impl DrawTable {
    /// The table drawing `props`: each prop by its place among the content's props, the counts of
    /// a prop named more than once, as by each chunk it stands in, added up. A prop's parts are
    /// drawn only while it is dressed; its impostor and its box whenever its model is held.
    pub fn of<'a>(props: impl IntoIterator<Item = (u32, DrawnProp<'a>)>) -> DrawTable {
        let mut held: BTreeMap<u32, DrawnProp> = BTreeMap::new();
        for (prop, drawn) in props {
            match held.entry(prop) {
                Entry::Vacant(vacant) => {
                    vacant.insert(drawn);
                }
                Entry::Occupied(mut occupied) => occupied.get_mut().instances += drawn.instances,
            }
        }
        let props: Vec<(u32, DrawnProp)> = held
            .into_iter()
            .filter(|(_, drawn)| drawn.instances > 0)
            .collect();
        let count = props.last().map_or(0, |(prop, _)| *prop as usize + 1);
        let mut table = DrawTable {
            props: vec![PropDraw::default(); count],
            atlases: vec![None; count],
            ..default()
        };
        for (prop, drawn) in &props {
            let model = drawn.placed;
            let middle = model.bounds.center;
            let half = model.bounds.half_extents + Vec3A::splat(drawn.overhang);
            table.atlases[*prop as usize] = drawn.impostor;
            table.props[*prop as usize] = PropDraw {
                x: middle.x,
                y: middle.y,
                z: middle.z,
                radius: (model.bounds.half_extents.length() + drawn.overhang)
                    .max(f32::MIN_POSITIVE),
                extent: 2.0 * half.max_element(),
                first_part: table.parts.len() as u32,
                parts: if drawn.dressed {
                    model.parts.len() as u32
                } else {
                    0
                },
                fades: u32::from(drawn.fades),
                half_x: half.x,
                half_y: half.y,
                half_z: half.z,
                translucency: drawn.translucency,
                brightness: drawn.variety.brightness,
                hue: drawn.variety.hue.0.to_radians(),
            };
            if !drawn.dressed {
                continue;
            }
            let prop = *prop;
            for (at, part) in (0..).zip(&model.parts) {
                let first_command = table.commands.len() as u32;
                table.parts.push(PartDraw {
                    first_level: table.levels.len() as u32,
                    levels: part.levels.len() as u32,
                });
                for level in &part.levels {
                    table.levels.push(LevelDraw {
                        strays: level.strays,
                        command: table.commands.len() as u32,
                    });
                    table.commands.push(DrawCommand {
                        first_index: level.first_index,
                        indices: level.indices,
                        base_vertex: part.first_vertex,
                    });
                }
                table.buckets.push(DrawBucket {
                    prop,
                    part: at,
                    commands: first_command..table.commands.len() as u32,
                });
            }
        }
        if !props.is_empty() {
            table.impostors = table.commands.len() as u32;
            table.commands.push(Shapes::QUAD);
            table.proxies = table.commands.len() as u32;
            table.commands.push(Shapes::BOX);
        }
        table
    }

    /// How many times an instance of `prop` may be listed at most: once for each part of its
    /// model and once more for its impostor or its box; none when nothing of it is drawn.
    fn listings_of(&self, prop: u32) -> u32 {
        self.props
            .get(prop as usize)
            .filter(|drawn| drawn.radius > 0.0)
            .map_or(0, |drawn| drawn.parts + 1)
    }

    /// The radius round a placement the model of `prop` reaches, at scale 1.
    pub fn radius_of(&self, prop: u32) -> f32 {
        self.props
            .get(prop as usize)
            .filter(|drawn| drawn.radius > 0.0)
            .map_or(0.0, |drawn| {
                drawn.radius + Vec3::new(drawn.x, drawn.y, drawn.z).length()
            })
    }
}

/// The culling kernel and the layout of what it reads and writes.
#[derive(Resource)]
pub struct CullKernel {
    layout: BindGroupLayout,
    occlusion_layout: BindGroupLayout,
    count: ComputePipeline,
    place: ComputePipeline,
    list: ComputePipeline,
    reset_kept: ComputePipeline,
    occlude: ComputePipeline,
}

/// What the occlusion of a view's listings reads: its matrices.
#[derive(ShaderType, Clone, Copy, Debug, PartialEq)]
struct Occlusion {
    view_from_world: Mat4,
    clip_from_view: Mat4,
}

impl CullKernel {
    pub fn new(device: &RenderDevice) -> CullKernel {
        let layout = device.create_bind_group_layout(
            "prop cull",
            &BindGroupLayoutEntries::sequential(
                ShaderStages::COMPUTE,
                (
                    uniform_buffer::<CullView>(false),
                    storage_buffer_read_only_sized(false, None),
                    storage_buffer_read_only_sized(false, None),
                    storage_buffer_read_only_sized(false, None),
                    storage_buffer_read_only_sized(false, None),
                    storage_buffer_read_only_sized(false, None),
                    storage_buffer_sized(false, None),
                    storage_buffer_sized(false, None),
                    storage_buffer_sized(false, None),
                    storage_buffer_read_only_sized(false, None),
                    storage_buffer_read_only_sized(false, None),
                ),
            ),
        );
        let occlusion_layout = device.create_bind_group_layout(
            "prop occlusion",
            &BindGroupLayoutEntries::sequential(
                ShaderStages::COMPUTE,
                (
                    uniform_buffer::<Occlusion>(false),
                    texture_2d(TextureSampleType::Float { filterable: false }),
                    storage_buffer_sized(false, None),
                    storage_buffer_sized(false, None),
                ),
            ),
        );
        let module = device.create_and_validate_shader_module(ShaderModuleDescriptor {
            label: Some("prop cull"),
            source: ShaderSource::Wgsl(include_str!("cull.wgsl").into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("prop cull"),
            bind_group_layouts: &[Some(&layout)],
            ..default()
        });
        let occlusion_pipeline_layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("prop occlusion"),
            bind_group_layouts: &[Some(&layout), Some(&occlusion_layout)],
            ..default()
        });
        let pass = |pipeline_layout: &_, entry: &'static str| {
            device.create_compute_pipeline(&RawComputePipelineDescriptor {
                label: Some(entry),
                layout: Some(pipeline_layout),
                module: &module,
                entry_point: Some(entry),
                compilation_options: PipelineCompilationOptions::default(),
                cache: None,
            })
        };
        CullKernel {
            count: pass(&pipeline_layout, "count"),
            place: pass(&pipeline_layout, "place"),
            list: pass(&pipeline_layout, "list"),
            reset_kept: pass(&occlusion_pipeline_layout, "reset_kept"),
            occlude: pass(&occlusion_pipeline_layout, "occlude"),
            layout,
            occlusion_layout,
        }
    }
}

/// A draw table on the GPU.
pub struct GpuDrawTable {
    table: DrawTable,
    props: StorageBuffer<Vec<PropDraw>>,
    parts: StorageBuffer<Vec<PartDraw>>,
    levels: StorageBuffer<Vec<LevelDraw>>,
    /// Each prop's layer of the impostor atlas, one more than it is, 0 for none, and the
    /// residency's round it was written after.
    impostors: StorageBuffer<Vec<UVec2>>,
    impostors_after: Option<u64>,
    /// The commands as each frame starts them, after the bytes the counts take.
    starts: Buffer,
}

impl GpuDrawTable {
    /// `table` on the GPU; none when it draws nothing.
    pub fn new(
        device: &RenderDevice,
        queue: &RenderQueue,
        table: DrawTable,
    ) -> Option<GpuDrawTable> {
        if table.commands.is_empty() {
            return None;
        }
        let mut props = StorageBuffer::from(table.props.clone());
        let mut parts = StorageBuffer::from(table.parts.clone());
        let mut levels = StorageBuffer::from(table.levels.clone());
        let mut impostors = StorageBuffer::from(vec![UVec2::ZERO; table.props.len().max(1)]);
        props.write_buffer(device, queue);
        parts.write_buffer(device, queue);
        levels.write_buffer(device, queue);
        impostors.write_buffer(device, queue);
        let starts = device.create_buffer(&BufferDescriptor {
            label: Some("prop draw starts"),
            size: commands_bytes(table.commands.len()),
            usage: BufferUsages::COPY_SRC | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&starts, 0, &starts_bytes(&table.commands));
        Some(GpuDrawTable {
            table,
            props,
            parts,
            levels,
            impostors,
            impostors_after: None,
            starts,
        })
    }

    pub fn table(&self) -> &DrawTable {
        &self.table
    }

    /// Tells the kernel which props the impostor atlas holds a picture of, at which layer, and at
    /// which what glows of them, as `layer_of` says, once the atlas's `round` differs from the one
    /// told before: the props whose pictures lie elsewhere than they did, by their place in the
    /// table.
    pub fn place_impostors(
        &mut self,
        device: &RenderDevice,
        queue: &RenderQueue,
        round: u64,
        layer_of: impl Fn(AtlasKey) -> Option<u32>,
    ) -> Vec<u32> {
        if self.impostors_after == Some(round) {
            return Vec::new();
        }
        let placed = |key: Option<AtlasKey>| key.and_then(&layer_of).map_or(0, |layer| layer + 1);
        let layers: Vec<UVec2> = self
            .table
            .atlases
            .iter()
            .map(|keys| {
                let whole = keys.map(|keys| keys.whole);
                let glow = keys.and_then(|keys| keys.glow);
                UVec2::new(placed(whole), placed(glow))
            })
            .collect();
        let told = self.impostors.get();
        let moved = (0..)
            .zip(&layers)
            .filter(|&(prop, layer)| *layer != told.get(prop as usize).copied().unwrap_or_default())
            .map(|(prop, _)| prop)
            .collect();
        self.impostors.set(if layers.is_empty() {
            vec![UVec2::ZERO]
        } else {
            layers
        });
        self.impostors.write_buffer(device, queue);
        self.impostors_after = Some(round);
        moved
    }

    /// The props' bindings the stages read beside the instances: the props and their impostor
    /// layers.
    pub fn prop_bindings(&self) -> Option<(BindingResource<'_>, BindingResource<'_>)> {
        Some((self.props.binding()?, self.impostors.binding()?))
    }
}

/// What one view draws of a scenery: the view, the chunks it may see, each by its first instance
/// in the arena and how many it holds, the commands, and the instances they draw, with room for
/// every instance the chunks hold, once for each part of its model; and for a view whose prepass
/// depth is read, the commands and instances kept of them for the lit passes.
pub struct ViewCull {
    view: Option<UniformBuffer<CullView>>,
    chunks: StorageBuffer<Vec<UVec4>>,
    /// The workgroups that give every instance of the chunks seen a thread.
    groups: u32,
    commands: Buffer,
    drawn: Buffer,
    bind_group: Option<KeptBindGroup>,
    kept_commands: Buffer,
    kept: Buffer,
    occlusion: Option<UniformBuffer<Occlusion>>,
    occluding: Option<KeptBindGroup>,
    /// Whether the lit passes draw what the prepass's depth leaves of the listings this frame.
    occludes: bool,
    /// The props standing in the chunks the view sees, by their place in the table.
    props_seen: HashSet<u32>,
    /// Which props, by their place in the table, stand where the view reaches: no other's
    /// listings draw anything in it.
    props_reached: Vec<bool>,
    /// The view the chunks seen were worked out through, but for what it changes from frame to
    /// frame without changing what it sees.
    seen_through: Option<CullView>,
    chunks_seen: u32,
    instances_seen: u32,
    sighting: Sighting,
    /// What the listings are culled from.
    culled_from: Option<CulledFrom>,
    /// Whether the listings are still to be culled from it: they stand from frame to frame, so a
    /// view that sees what it saw culls nothing anew.
    due: AtomicBool,
    /// How what stands where the view reaches looks in it, and the view it looks so through.
    looks: Stamp,
    looked_through: Option<CullView>,
}

/// What a view's listings are culled from: the view, and the buffers bound.
#[derive(Clone, Copy, PartialEq)]
struct CulledFrom {
    view: CullView,
    bound: BindGroupId,
}

/// Which working-out of what a view sees its cull holds: a new one whenever the props it sees
/// change, so what is drawn of them needs working out again only then.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Sighting(u64);

impl Sighting {
    fn new() -> Sighting {
        static SIGHTINGS: AtomicU64 = AtomicU64::new(0);
        Sighting(SIGHTINGS.fetch_add(1, Ordering::Relaxed))
    }
}

impl ViewCull {
    /// Room for a view to draw what `table` does.
    pub fn new(device: &RenderDevice, table: &GpuDrawTable) -> ViewCull {
        ViewCull {
            view: None,
            chunks: StorageBuffer::default(),
            groups: 0,
            commands: commands_buffer(device, table),
            drawn: drawn_buffer(device, 1),
            bind_group: None,
            kept_commands: commands_buffer(device, table),
            kept: drawn_buffer(device, 1),
            occlusion: None,
            occluding: None,
            occludes: false,
            props_seen: HashSet::new(),
            props_reached: Vec::new(),
            seen_through: None,
            chunks_seen: 0,
            instances_seen: 0,
            sighting: Sighting::new(),
            culled_from: None,
            due: AtomicBool::new(true),
            looks: Stamp::next(),
            looked_through: None,
        }
    }

    /// The view drawing what `table` does in place of the table before it, which `self` drew:
    /// culled anew, and looking as it did but for the props that changed.
    fn drawing(&self, device: &RenderDevice, table: &GpuDrawTable) -> ViewCull {
        ViewCull {
            props_reached: self.props_reached.clone(),
            looks: self.looks,
            looked_through: self.looked_through,
            ..ViewCull::new(device, table)
        }
    }

    /// How what stands where the view reaches looks in it.
    pub fn looks(&self) -> Stamp {
        self.looks
    }

    /// Tells that the view is seen through `view` now, and whether anything it reaches has
    /// `changed`: it looks as it did where neither differs.
    fn look(&mut self, view: CullView, changed: bool) {
        if changed || self.looked_through != Some(view) {
            self.looks = Stamp::next();
            self.looked_through = Some(view);
        }
    }

    /// Has the view culled anew though it sees the same chunks, as when what stands in them has
    /// moved.
    pub fn cull_again(&mut self) {
        *self.due.get_mut() = true;
    }

    /// Whether the view sees any chunk the prop at `prop` in the table stands in.
    pub fn sees(&self, prop: u32) -> bool {
        self.props_seen.contains(&prop)
    }

    /// Whether any instance of the prop at `prop` in the table may stand where the view reaches.
    pub fn reaches(&self, prop: u32) -> bool {
        self.props_reached.get(prop as usize) == Some(&true)
    }

    /// Whether anything may stand where the view reaches: a view with nothing in it draws
    /// nothing.
    pub fn reaches_any(&self) -> bool {
        self.instances_seen > 0
    }

    /// Whether the chunks the view sees are still those it sees through `view`, while nothing in
    /// its reach has changed: whether they were worked out through a view that sees what it sees.
    pub fn sees_through(&self, view: &CullView) -> bool {
        self.seen_through == Some(view.sight())
    }

    /// How many chunks the view sees, and how many instances they hold.
    pub fn seen(&self) -> (u32, u32) {
        (self.chunks_seen, self.instances_seen)
    }

    /// Which working-out of the props the view sees it holds.
    pub fn sighting(&self) -> Sighting {
        self.sighting
    }

    /// Keeps for the lit passes only the listings whose instances the depth the prepass drew,
    /// `pyramid` holding each level of it, doesn't hide whole; until the next update. The view
    /// is the one of `world_from_view` through `clip_from_view`.
    pub fn occlude_with(
        &mut self,
        device: &RenderDevice,
        queue: &RenderQueue,
        kernel: &CullKernel,
        pyramid: &TextureView,
        world_from_view: Mat4,
        clip_from_view: Mat4,
    ) {
        let occlusion = Occlusion {
            view_from_world: world_from_view.inverse(),
            clip_from_view,
        };
        let uniform = self
            .occlusion
            .get_or_insert_with(|| UniformBuffer::from(occlusion));
        kept::hold_uniform(uniform, occlusion, device, queue);
        self.occluding = Some(KeptBindGroup::kept_or_made(
            self.occluding.take(),
            device,
            "prop occlusion",
            &kernel.occlusion_layout,
            &BindGroupEntries::sequential((
                uniform.binding().expect("an occlusion just written"),
                pyramid,
                self.kept_commands.as_entire_binding(),
                self.kept.as_entire_binding(),
            )),
        ));
        self.occludes = true;
    }

    /// Whether the lit passes draw what the prepass's depth leaves of the listings.
    pub fn occludes(&self) -> bool {
        self.occludes
    }

    /// The commands the lit passes draw with: [`Self::commands`] but for what the prepass's
    /// depth hides.
    pub fn lit_commands(&self) -> &Buffer {
        if self.occludes() {
            &self.kept_commands
        } else {
            &self.commands
        }
    }

    /// The instances the lit passes draw: [`Self::drawn`] but for what the prepass's depth hides.
    pub fn lit_drawn(&self) -> &Buffer {
        if self.occludes() {
            &self.kept
        } else {
            &self.drawn
        }
    }

    /// Keeps the listings the prepass's depth doesn't hide for the lit passes, once the prepass is
    /// drawn and `pyramid` holds its depth.
    pub fn encode_occlusion(
        &self,
        kernel: &CullKernel,
        table: &GpuDrawTable,
        encoder: &mut CommandEncoder,
    ) {
        let (Some(bind_group), Some(occluding)) = (
            self.bind_group.as_ref().map(KeptBindGroup::group),
            self.occluding
                .as_ref()
                .filter(|_| self.occludes)
                .map(KeptBindGroup::group),
        ) else {
            return;
        };
        encoder.copy_buffer_to_buffer(
            &self.commands,
            0,
            &self.kept_commands,
            0,
            self.commands.size(),
        );
        let listings = (self.drawn.size() / DRAWN_BYTES) as u32;
        for (label, pipeline, groups) in [
            (
                "prop occlusion reset",
                &kernel.reset_kept,
                (table.table.commands.len() as u32).div_ceil(THREADS),
            ),
            (
                "prop occlusion",
                &kernel.occlude,
                listings.div_ceil(THREADS),
            ),
        ] {
            let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor {
                label: Some(label),
                timestamp_writes: None,
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, bind_group, &[]);
            pass.set_bind_group(1, occluding, &[]);
            let (columns, rows) = spread(groups);
            pass.dispatch_workgroups(columns, rows, 1);
        }
    }

    /// Culls the chunks `seen` of the instances `records` holds through `view` this frame, `shown`
    /// holding how far each shows for being lifted off and `anchors` where each chunk's anchor
    /// lies from the views' origin.
    #[allow(clippy::too_many_arguments)]
    pub fn update(
        &mut self,
        device: &RenderDevice,
        queue: &RenderQueue,
        kernel: &CullKernel,
        table: &GpuDrawTable,
        records: &Buffer,
        shown: &Buffer,
        anchors: &Buffer,
        seen: SeenChunks,
        view: CullView,
    ) {
        if u64::from(seen.listed) * DRAWN_BYTES > self.drawn.size() {
            self.drawn = drawn_buffer(device, seen.listed);
            self.kept = drawn_buffer(device, seen.listed);
        }
        self.groups = seen.instances.div_ceil(THREADS);
        if self.props_seen != seen.props {
            self.sighting = Sighting::new();
        }
        self.props_seen = seen.props;
        self.props_reached = seen.reached;
        self.seen_through = Some(view.sight());
        self.chunks_seen = seen.spans.len() as u32;
        self.instances_seen = seen.instances;
        let chunks = if seen.spans.is_empty() {
            vec![UVec4::ZERO]
        } else {
            seen.spans
        };
        kept::hold_storage(&mut self.chunks, chunks, device, queue);
        self.refresh(device, queue, kernel, table, records, shown, anchors, view);
    }

    /// Culls the chunks the view last saw through `view` this frame: for a frame whose view
    /// [`Self::sees_through`] what the last one saw.
    #[allow(clippy::too_many_arguments)]
    pub fn refresh(
        &mut self,
        device: &RenderDevice,
        queue: &RenderQueue,
        kernel: &CullKernel,
        table: &GpuDrawTable,
        records: &Buffer,
        shown: &Buffer,
        anchors: &Buffer,
        view: CullView,
    ) {
        self.occludes = false;
        let view = CullView {
            chunks_seen: self.chunks_seen,
            ..view
        };
        let uniform = self.view.get_or_insert_with(|| UniformBuffer::from(view));
        kept::hold_uniform(uniform, view, device, queue);
        let bind_group = KeptBindGroup::kept_or_made(
            self.bind_group.take(),
            device,
            "prop cull",
            &kernel.layout,
            &BindGroupEntries::sequential((
                uniform.binding().expect("a view just written"),
                records.as_entire_binding(),
                self.chunks.binding().expect("chunks just written"),
                table.props.binding().expect("a table written when made"),
                table.parts.binding().expect("a table written when made"),
                table.levels.binding().expect("a table written when made"),
                self.commands.as_entire_binding(),
                self.drawn.as_entire_binding(),
                shown.as_entire_binding(),
                table
                    .impostors
                    .binding()
                    .expect("a table written when made"),
                anchors.as_entire_binding(),
            )),
        );
        let from = CulledFrom {
            view,
            bound: bind_group.group().id(),
        };
        // A lift moves what it lifts a step further each time the view is culled.
        if view.lift_step > 0.0 || self.culled_from != Some(from) {
            *self.due.get_mut() = true;
        }
        self.culled_from = Some(from);
        self.bind_group = Some(bind_group);
    }

    /// Starts every command of each of `culls` anew and culls the chunks its view sees into them,
    /// but for those that hold what their view sees already: counted, placed and listed, each
    /// pass over all of them once the one before is through.
    pub fn encode<'a>(
        culls: impl IntoIterator<Item = (&'a ViewCull, &'a GpuDrawTable)>,
        kernel: &CullKernel,
        encoder: &mut CommandEncoder,
    ) {
        let mut culled = Vec::new();
        for (cull, table) in culls {
            if !cull.due.swap(false, Ordering::Relaxed) {
                continue;
            }
            let commands = &cull.commands;
            encoder.copy_buffer_to_buffer(&table.starts, 0, commands, 0, commands.size());
            if let Some(bind_group) = &cull.bind_group
                && cull.groups > 0
            {
                culled.push((bind_group.group(), cull.groups));
            }
        }
        if culled.is_empty() {
            return;
        }
        for (label, pipeline, once) in [
            ("prop cull count", &kernel.count, false),
            ("prop cull place", &kernel.place, true),
            ("prop cull list", &kernel.list, false),
        ] {
            let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor {
                label: Some(label),
                timestamp_writes: None,
            });
            pass.set_pipeline(pipeline);
            for &(bind_group, groups) in &culled {
                pass.set_bind_group(0, bind_group, &[]);
                let (columns, rows) = spread(if once { 1 } else { groups });
                pass.dispatch_workgroups(columns, rows, 1);
            }
        }
    }

    /// The commands the view draws its props with, after the bytes the counts take: the
    /// instances drawn, and those drawn coarser than their size asks.
    pub fn commands(&self) -> &Buffer {
        &self.commands
    }

    /// The instances the commands draw, each by its place among the arena's, the scale it is drawn
    /// at, whether it clears where it hides the camera's subject, and how far it fades in.
    pub fn drawn(&self) -> &Buffer {
        &self.drawn
    }

    /// Where `command` lies among [`Self::commands`].
    pub fn command_offset(command: u32) -> u64 {
        COUNT_BYTES + u64::from(command) * DrawCommand::BYTES
    }

    /// Reads back what the view's kernel drew, waiting for the GPU: for checks of the kernel.
    pub fn read(&self, device: &RenderDevice, queue: &RenderQueue) -> CullReadback {
        let commands = read_buffer(device, queue, &self.commands);
        let words = |bytes: &[u8]| -> Vec<u32> {
            bytes
                .as_chunks::<4>()
                .0
                .iter()
                .map(|word| u32::from_le_bytes(*word))
                .collect()
        };
        let regions = |bytes: &[u8]| -> Vec<Range<u32>> {
            words(bytes)[2..]
                .as_chunks::<5>()
                .0
                .iter()
                .map(|&[_, instances, _, _, first]| first..first + instances)
                .collect()
        };
        let listings = |bytes: &[u8]| -> Vec<ListedInstance> {
            words(bytes)
                .as_chunks::<4>()
                .0
                .iter()
                .map(|&[record, scale, clears, packed]| ListedInstance {
                    record,
                    scale: f32::from_bits(scale),
                    in_the_way: f32::from_bits(clears),
                    faded_in: packed as f32 / 65535.0,
                })
                .collect()
        };
        let command_words = words(&commands);
        let (kept_commands, kept) = if self.occludes() {
            (
                regions(&read_buffer(device, queue, &self.kept_commands)),
                listings(&read_buffer(device, queue, &self.kept)),
            )
        } else {
            (Vec::new(), Vec::new())
        };
        CullReadback {
            drawn: command_words[0],
            missing: command_words[1],
            commands: regions(&commands),
            listed: listings(&read_buffer(device, queue, &self.drawn)),
            kept_commands,
            kept,
        }
    }
}

/// What a view's kernel drew: how many instances in all, how many of them coarser than their
/// size asks, each command's region of the drawn instances' list, and the list, as far as it
/// was filled.
#[derive(Clone, Debug, PartialEq)]
pub struct CullReadback {
    pub drawn: u32,
    pub missing: u32,
    pub commands: Vec<Range<u32>>,
    pub listed: Vec<ListedInstance>,
    /// What the lit passes draw of them once the prepass's depth has hidden its share: each
    /// command's region of the kept list, and the list; nothing for a view that occludes nothing.
    pub kept_commands: Vec<Range<u32>>,
    pub kept: Vec<ListedInstance>,
}

/// An instance a view draws: its place among the arena's, the scale it is drawn at, how far it
/// stands in the way of the camera's subject, the share of it that clears where it hides them,
/// and how far it has faded into the representation the listing draws it as.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ListedInstance {
    pub record: u32,
    pub scale: f32,
    pub in_the_way: f32,
    pub faded_in: f32,
}

/// The chunks of an arena a view may see: each by its first instance among the arena's and how
/// many it holds, and how many drawn instances they can list at most.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SeenChunks {
    pub spans: Vec<UVec4>,
    /// The props standing in the chunks, by their place in the table.
    pub props: HashSet<u32>,
    /// Which props, by their place in the table, stand where the view reaches: a chunk holds many
    /// that stand elsewhere in it.
    pub reached: Vec<bool>,
    /// How many instances the chunks hold together.
    pub instances: u32,
    pub listed: u32,
}

/// The chunks an arena draws whose box reaches into `view`'s frustum, the views telling
/// positions from `origin`, in the order of their keys: a chunk held unseen is in no view.
pub fn seen_chunks(
    chunks: &HashMap<u64, GpuChunk>,
    table: &DrawTable,
    frustum: &Frustum,
    view: &CullView,
    origin: Pos<Meters>,
) -> SeenChunks {
    let mut listed = 0;
    let mut props = HashSet::new();
    let mut reached = vec![false; table.props.len()];
    let reaches =
        |low: Vec3, high: Vec3, reach: f32| view.reaches(frustum, &grown((low, high), reach));
    let mut seen: Vec<(u64, UVec4)> = Vec::new();
    for (&key, chunk) in chunks.iter().filter(|(_, chunk)| chunk.shown) {
        let contents = &chunk.contents;
        let from = anchor_offset(contents.anchor, origin);
        let widest = (contents.props.iter())
            .map(|held| table.radius_of(held.prop))
            .fold(0.0, f32::max);
        if !reaches(
            contents.low + from,
            contents.high + from,
            widest * contents.largest_scale,
        ) {
            continue;
        }
        let mut any = false;
        for held in &contents.props {
            props.insert(held.prop);
            let reach = table.radius_of(held.prop) * held.largest_scale;
            if reach > 0.0 && reaches(held.low + from, held.high + from, reach) {
                any = true;
                listed += held.instances * table.listings_of(held.prop);
                reached[held.prop as usize] = true;
            }
        }
        if any {
            let first = (chunk.offset / InstanceRecord::BYTES) as u32;
            seen.push((
                key,
                UVec4::new(first, chunk.instances, u32::from(contents.strewn), 0),
            ));
        }
    }
    seen.sort_by_key(|(key, _)| *key);
    let mut instances = 0;
    let spans = seen
        .into_iter()
        .map(|(_, mut span)| {
            span.w = instances;
            instances += span.y;
            span
        })
        .collect();
    SeenChunks {
        spans,
        props,
        reached,
        instances,
        listed,
    }
}

/// The box from `low` to `high`, `by` metres larger every way.
fn grown((low, high): (Vec3, Vec3), by: f32) -> Aabb {
    let around = Vec3::splat(by);
    Aabb::from_min_max(low - around, high + around)
}

/// The boxes the models of the instances of `arena` that stand otherwise than the frame before
/// fill, told from `origin`, each prop reaching `radius_of` round where it stands.
fn restood(arena: &GpuInstances, radius_of: impl Fn(u32) -> f32, origin: Pos<Meters>) -> Vec<Aabb> {
    (arena.restood.iter())
        .filter_map(|stood| {
            let reach = radius_of(stood.prop) * stood.largest_scale;
            let from = anchor_offset(stood.anchor, origin);
            (reach > 0.0).then(|| grown((stood.low + from, stood.high + from), reach))
        })
        .collect()
}

/// The props of `arena` that look otherwise than the frame before wherever they stand: dressed
/// otherwise or drawing another model, or one of `models` made anew.
fn redressed(arena: &GpuInstances, models: &ModelArena) -> HashSet<u32> {
    let remade = (arena.props.iter())
        .filter(|(_, held)| models.remade.contains(&held.model))
        .map(|(&prop, _)| prop);
    arena.redressed.iter().copied().chain(remade).collect()
}

/// The lowest ground each sun's view holds, for the views that hold any: a shadow the view
/// shows falls no lower. An area's ground may lie far lower elsewhere, and a caster's shadow
/// bounded by that reaches much farther than any ground near it lets it fall.
#[derive(Resource, Default)]
pub struct LitFloors(HashMap<RetainedViewEntity, f32>);

impl LitFloors {
    pub fn clear(&mut self) {
        self.0.clear();
    }

    /// Tells that ground as low as `floor` lies in `view`.
    pub fn hold(&mut self, view: RetainedViewEntity, floor: f32) {
        self.0
            .entry(view)
            .and_modify(|lowest| *lowest = lowest.min(floor))
            .or_insert(floor);
    }

    pub fn of(&self, view: RetainedViewEntity) -> Option<Meters> {
        self.0.get(&view).map(|floor| Meters(f64::from(*floor)))
    }
}

/// What each scenery draws: its table, and what each view draws of it.
#[derive(Resource, Default)]
pub struct PropCulls(pub HashMap<Entity, SceneryCull>);

#[derive(Default)]
pub struct SceneryCull {
    pub table: Option<GpuDrawTable>,
    /// The arena's changes to what it draws and the models' changes the table was made after.
    made_after: Option<(u64, u64)>,
    /// Where each chunk's anchor lies from the views' origin, by its place among the arena's
    /// anchors, as told for the arena's changes and the origin they were told for.
    pub anchors: Option<KeptBuffer>,
    anchored_for: Option<(u64, Pos<Meters>)>,
    pub views: HashMap<RetainedViewEntity, ViewCull>,
}

/// The bytes a drawn instance takes: its place among the arena's, its scale, whether it clears,
/// and how far it fades in.
const DRAWN_BYTES: u64 = 16;

/// The threads of a workgroup of the count and list passes, as the kernel lays them out.
const THREADS: u32 = 64;

/// The most workgroups a dispatch may lay in a row, as the kernel lays them out.
const GROUPS_A_ROW: u32 = 65535;

/// `groups` workgroups laid out in rows the kernel reads: as many columns as fit a row, and the
/// rows they take.
fn spread(groups: u32) -> (u32, u32) {
    (groups.min(GROUPS_A_ROW), groups.div_ceil(GROUPS_A_ROW))
}
/// The bytes the counts take before the commands: the instances drawn, and those drawn coarser
/// than their size asks.
const COUNT_BYTES: u64 = 8;

/// How many pixels across an instance spans at the middle of the band where its model gives way
/// to its impostor: the atlas cell's side, below which the cell's picture loses nothing of the
/// model; and how wide the band is.
pub const IMPOSTOR_PIXELS: f32 = impostor::CELL_PIXELS as f32;
pub const BAND_PIXELS: f32 = 16.0;

/// The commands drawing the shapes the impostor stages pull their vertices by.
struct Shapes;

impl Shapes {
    const QUAD: DrawCommand = DrawCommand {
        first_index: QUAD_INDICES.start,
        indices: QUAD_INDICES.end - QUAD_INDICES.start,
        base_vertex: 0,
    };
    const BOX: DrawCommand = DrawCommand {
        first_index: BOX_INDICES.start,
        indices: BOX_INDICES.end - BOX_INDICES.start,
        base_vertex: 0,
    };
}

/// The kernel compiling off the frame: the render world's first frame is long enough with all
/// else it makes.
#[derive(Resource)]
struct CompilingKernel(WorkTask<CullKernel>);

static COMPILING_KERNEL: WorkKind = WorkKind::new("Compiling the culling", WorkStep::Preparing);

fn make_kernel(mut commands: Commands, device: Res<RenderDevice>, work: Res<Work>) {
    let device = device.clone();
    let kernel = work.spawn(&COMPILING_KERNEL, async move { CullKernel::new(&device) });
    commands.insert_resource(CompilingKernel(kernel));
}

fn take_kernel(mut commands: Commands, mut compiling: ResMut<CompilingKernel>) {
    if let Some(kernel) = check_ready(&mut compiling.0) {
        commands.insert_resource(kernel);
        commands.remove_resource::<CompilingKernel>();
    }
}

/// A view as it culls: what it sees through, which layers it draws, what its camera looks at, and
/// whether it is a light's.
type CulledView = (
    &'static ExtractedView,
    &'static Frustum,
    Option<&'static RenderLayers>,
    Option<&'static CameraFocus>,
    Option<&'static LightEntity>,
);

/// Makes each scenery's table anew once its arena or the models have changed, and what each view
/// that shows it culls: the chunks that reach into its frustum.
#[allow(clippy::too_many_arguments)]
pub(super) fn prepare_culls(
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
    kernel: Option<Res<CullKernel>>,
    arenas: Res<InstanceArenas>,
    models: Res<ModelArena>,
    atlas: Option<Res<ImpostorAtlas>>,
    clearing: Res<Clearing>,
    video: Res<VideoPreferences>,
    mut culls: ResMut<PropCulls>,
    sceneries: Query<(&MainEntity, &ExtractedPropArena)>,
    views: Query<CulledView, Without<UnseenFace>>,
    lights: ShadowLights,
    origin: Res<RenderOrigin>,
    (counts, progress): (Option<Res<DrawnViews>>, Res<RenderProgress>),
) {
    let origin = origin.at();
    let Some(kernel) = kernel else {
        if !sceneries.is_empty() {
            progress.left_out();
        }
        return;
    };
    culls
        .0
        .retain(|scenery, _| sceneries.iter().any(|(main, _)| main.id() == *scenery));
    for (main, drawn) in &sceneries {
        let Some(arena) = arenas.0.get(&main.id()) else {
            continue;
        };
        let cull = culls.0.entry(main.id()).or_default();
        let mut redressed = redressed(arena, &models);
        let changes = (arena.drawn_changes, models.changes);
        let mut before = None;
        if cull.made_after != Some(changes) {
            let made = GpuDrawTable::new(&device, &queue, draw_table(arena, &models));
            before = std::mem::replace(&mut cull.table, made);
            cull.made_after = Some(changes);
            if let (Some(table), Some(before)) = (&mut cull.table, &before) {
                table.impostors.set(before.impostors.get().clone());
                for view in cull.views.values_mut() {
                    *view = view.drawing(&device, table);
                }
            }
        }
        if cull.anchored_for != Some((arena.changes, origin)) {
            cull.anchors = Some(anchors_buffer(
                cull.anchors.take(),
                (&device, &queue),
                &arena.chunks,
                origin,
            ));
            cull.anchored_for = Some((arena.changes, origin));
        }
        if let (Some(table), Some(atlas)) = (&mut cull.table, atlas.as_deref()) {
            redressed.extend(
                table.place_impostors(&device, &queue, atlas.round, |key| atlas.layers.slot(key)),
            );
        }
        let (Some(table), Some(records), Some(shares), Some(anchors)) = (
            &cull.table,
            arena.slab.buffer(),
            arena.shown.buffer(),
            cull.anchors.as_ref().map(KeptBuffer::buffer),
        ) else {
            cull.views.clear();
            continue;
        };
        let radius_of = |prop| {
            let before = (before.as_ref()).map_or(0.0, |before| before.table.radius_of(prop));
            table.table.radius_of(prop).max(before)
        };
        let restood = restood(arena, radius_of, origin);
        let mut shown = HashSet::new();
        let most = video.view_distance.most_props_a_node();
        for (view, frustum, layers, focus, of_light) in &views {
            if !layers.unwrap_or_default().intersects(&drawn.layers) {
                continue;
            }
            let light = of_light.is_some();
            let (mut culled, frustum) = match of_light {
                Some(of_light) => {
                    let cameras = (views.iter()).map(|(camera, seen, ..)| (camera, seen));
                    let Some(cast) = lights.cast_by(view, of_light, drawn.floor, cameras) else {
                        continue;
                    };
                    let (culled, frustum) = CullView::casting(view, frustum, &cast);
                    let culled = match cast {
                        ShadowLight::Sun {
                            seen: Some(seen), ..
                        } => culled.crowded(seen.eye, most).covered(drawn.covered),
                        _ => culled,
                    };
                    (culled, frustum)
                }
                None => {
                    let culled = CullView::of(view, frustum)
                        .crowded(view.world_from_view.translation(), most)
                        .covered(drawn.covered);
                    (culled, *frustum)
                }
            };
            if !light {
                culled = culled
                    .within(video.view_distance.horizon())
                    .handing_over_at(
                        IMPOSTOR_PIXELS * video.detail.impostor_widths(),
                        focus.map(|focus| focus.0),
                    );
            }
            if let Some(clearing) = clearing.0
                && !light
                && view.retained_view_entity.main_entity.id() == clearing.camera
            {
                let cleared = culled.clearing(clearing.body());
                culled = if clearing.everything {
                    cleared.clearing_everything()
                } else {
                    cleared
                }
                .lifting(drawn.numbers.housed(clearing.inside), clearing.step);
            }
            let view_cull = cull
                .views
                .entry(view.retained_view_entity)
                .or_insert_with(|| ViewCull::new(&device, table));
            let stirred = (restood.iter()).any(|stood| culled.reaches(&frustum, stood));
            let reaches_redressed =
                |view_cull: &ViewCull| redressed.iter().any(|&prop| view_cull.reaches(prop));
            // One let go of its model is reached no more.
            let reached_redressed = reaches_redressed(view_cull);
            if !stirred && view_cull.sees_through(&culled) {
                view_cull.refresh(
                    &device, &queue, &kernel, table, records, shares, anchors, culled,
                );
            } else {
                let seen = seen_chunks(&arena.chunks, &table.table, &frustum, &culled, origin);
                view_cull.update(
                    &device, &queue, &kernel, table, records, shares, anchors, seen, culled,
                );
            }
            let changed = stirred || reached_redressed || reaches_redressed(view_cull);
            if changed {
                view_cull.cull_again();
            }
            view_cull.look(culled, changed);
            if let Some(counts) = &counts {
                let (chunks_seen, instances_seen) = view_cull.seen();
                counts.count(
                    ViewsOf::of(light),
                    "prop chunks",
                    DrawnCount {
                        tested: arena.chunks.len() as u32,
                        drawn: chunks_seen,
                        ..default()
                    },
                );
                counts.count(
                    ViewsOf::of(light),
                    "prop instances",
                    DrawnCount {
                        tested: instances_seen,
                        ..default()
                    },
                );
            }
            shown.insert(view.retained_view_entity);
        }
        cull.views.retain(|view, _| shown.contains(view));
    }
}

/// The pyramid of a view's prepass depth, for a view of its size, and the bind group that builds
/// it from the depth.
#[derive(Component)]
pub(super) struct PropPyramid {
    pyramid: ViewDepthPyramid,
    size: UVec2,
    downsample: Option<KeptBindGroup>,
}

/// Gives every camera view that culls props a pyramid of its prepass depth, and sets each of its
/// culls to keep only what that depth doesn't hide for the lit passes.
#[allow(clippy::too_many_arguments)]
pub(super) fn prepare_occlusion(
    mut commands: Commands,
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
    dummy: Option<Res<DepthPyramidDummyTexture>>,
    pipelines: Option<Res<DownsampleDepthPipelines>>,
    cache: Res<PipelineCache>,
    kernel: Option<Res<CullKernel>>,
    mut culls: ResMut<PropCulls>,
    mut views: Query<
        (
            Entity,
            &ExtractedView,
            &ViewDepthStencilTexture,
            Option<&mut PropPyramid>,
        ),
        Without<LightEntity>,
    >,
) {
    let (Some(dummy), Some(pipelines), Some(kernel)) = (dummy, pipelines, kernel) else {
        return;
    };
    let ready = [&pipelines.first, &pipelines.second]
        .iter()
        .all(|pipeline| {
            pipeline
                .pipeline_id
                .is_some_and(|id| cache.get_compute_pipeline(id).is_some())
        });
    for (entity, view, depth, kept) in &mut views {
        let culled = ready
            && culls
                .0
                .values()
                .any(|cull| cull.views.contains_key(&view.retained_view_entity));
        let Some(depth_view) = depth
            .attachment
            .depth_stencil_views()
            .depth_only_view()
            .filter(|_| culled && depth.texture().sample_count() == 1)
        else {
            commands.entity(entity).remove::<PropPyramid>();
            continue;
        };
        let size = view.viewport.zw();
        let mut made = None;
        let prop_pyramid = match kept {
            Some(kept) if kept.size == size => kept.into_inner(),
            _ => made.insert(PropPyramid {
                // A cache of the pyramid's own, as the one the views share hands each texture
                // it holds to another view once a frame has gone without its asking for it.
                pyramid: ViewDepthPyramid::new(
                    &device,
                    &mut TextureCache::default(),
                    &dummy,
                    size,
                    "prop depth pyramid",
                    "prop depth pyramid level",
                ),
                size,
                downsample: None,
            }),
        };
        let pyramid = &prop_pyramid.pyramid;
        for cull in culls.0.values_mut() {
            if let Some(culled) = cull.views.get_mut(&view.retained_view_entity) {
                culled.occlude_with(
                    &device,
                    &queue,
                    &kernel,
                    &pyramid.all_mips,
                    view.world_from_view.to_matrix(),
                    view.clip_from_view,
                );
            }
        }
        let mips = &pyramid.mips;
        prop_pyramid.downsample = Some(KeptBindGroup::kept_or_made(
            prop_pyramid.downsample.take(),
            &device,
            "prop depth pyramid",
            &cache.get_bind_group_layout(&pipelines.first.bind_group_layout),
            // The bindings `ViewDepthPyramid::create_bind_group` makes, which the downsampling
            // shader reads.
            &BindGroupEntries::sequential((
                depth_view,
                &mips[0],
                &mips[1],
                &mips[2],
                &mips[3],
                &mips[4],
                &mips[5],
                &mips[6],
                &mips[7],
                &mips[8],
                &mips[9],
                &mips[10],
                &mips[11],
                &pipelines.sampler,
            )),
        ));
        if let Some(made) = made {
            commands.entity(entity).insert(made);
        }
    }
}

/// Builds the view's pyramid of the depth the prepass drew, and keeps for the lit passes what
/// it doesn't hide of each cull's listings.
fn occlude_props(
    view: ViewQuery<(&ExtractedView, &PropPyramid)>,
    pipelines: Option<Res<DownsampleDepthPipelines>>,
    cache: Res<PipelineCache>,
    kernel: Option<Res<CullKernel>>,
    culls: Res<PropCulls>,
    mut ctx: RenderContext,
) {
    let (seen, prop_pyramid) = view.into_inner();
    let (Some(pipelines), Some(kernel)) = (pipelines, kernel) else {
        return;
    };
    let (Some(first), Some(second), Some(downsample)) = (
        pipelines
            .first
            .pipeline_id
            .and_then(|id| cache.get_compute_pipeline(id)),
        pipelines
            .second
            .pipeline_id
            .and_then(|id| cache.get_compute_pipeline(id)),
        prop_pyramid.downsample.as_ref(),
    ) else {
        return;
    };
    let recorder = ctx.diagnostic_recorder();
    let recorder = recorder.as_deref();
    let span = recorder.map(|recorder| recorder.time_span(ctx.command_encoder(), PROP_OCCLUDE));
    prop_pyramid.pyramid.downsample_depth_with_ctx(
        "prop depth pyramid",
        &mut ctx,
        seen.viewport.zw(),
        downsample.group(),
        first,
        second,
    );
    let encoder = ctx.command_encoder();
    for cull in culls.0.values() {
        let Some(table) = &cull.table else {
            continue;
        };
        if let Some(culled) = cull.views.get(&seen.retained_view_entity) {
            culled.encode_occlusion(&kernel, table, encoder);
        }
    }
    if let Some(span) = span {
        span.end(encoder);
    }
}

/// Culls every scenery a camera shows, and what each of the suns it is lit by casts shadows of,
/// before anything of the view or its shadows is drawn: the props the view itself draws counted
/// among the render diagnostics.
fn cull_props(
    view: ViewQuery<(&ExtractedView, Option<&ViewLightEntities>), Without<LightEntity>>,
    lights: Query<&ExtractedView, With<LightEntity>>,
    kernel: Option<Res<CullKernel>>,
    culls: Res<PropCulls>,
    mut ctx: RenderContext,
) {
    let Some(kernel) = kernel else {
        return;
    };
    let (seen, view_lights) = view.into_inner();
    let shadows = view_lights
        .into_iter()
        .flat_map(|view_lights| view_lights.lights.iter())
        .filter_map(|&light| lights.get(light).ok())
        .map(|light| (light.retained_view_entity, true));
    let views = std::iter::once((seen.retained_view_entity, false)).chain(shadows);
    encode_culls(&culls, views, &kernel, &mut ctx);
}

/// Culls what the lamps' faces drawn this frame cast shadows of, all of them together before any
/// view is drawn.
pub fn cull_lamps_props(
    to_draw: Res<FacesToDraw>,
    faces: Query<(&ExtractedView, &LightEntity)>,
    kernel: Option<Res<CullKernel>>,
    culls: Res<PropCulls>,
    mut ctx: RenderContext,
) {
    let Some(kernel) = kernel else {
        return;
    };
    let spots = (faces.iter()).filter(|(_, light)| matches!(light, LightEntity::Spot { .. }));
    let faces = (to_draw.faces.iter())
        .filter_map(|&face| faces.get(face).ok())
        .chain(spots)
        .map(|(face, _)| (face.retained_view_entity, true));
    encode_culls(&culls, faces, &kernel, &mut ctx);
}

/// Culls every scenery for each of `views`, each with whether it is a light's, and counts what
/// each draws among the render diagnostics.
fn encode_culls(
    culls: &PropCulls,
    views: impl Iterator<Item = (RetainedViewEntity, bool)>,
    kernel: &CullKernel,
    ctx: &mut RenderContext,
) {
    let culled: Vec<(&ViewCull, &GpuDrawTable, bool)> = views
        .flat_map(|(view, light)| {
            culls
                .0
                .values()
                .filter_map(move |cull| Some((cull.views.get(&view)?, cull.table.as_ref()?, light)))
        })
        .collect();
    if culled.is_empty() {
        return;
    }
    let recorder = ctx.diagnostic_recorder();
    let recorder = recorder.as_deref();
    let encoder = ctx.command_encoder();
    let span = recorder.map(|recorder| recorder.time_span(encoder, PROP_CULL));
    let both = culled.iter().map(|&(culled, table, _)| (culled, table));
    ViewCull::encode(both, kernel, encoder);
    if let Some(recorder) = recorder {
        for (culled, _, light) in culled {
            if light {
                recorder.record_u32(encoder, &culled.commands.slice(0..4), PROPS_CAST);
            } else {
                recorder.record_u32(encoder, &culled.commands.slice(0..4), PROPS_DRAWN);
                recorder.record_u32(encoder, &culled.commands.slice(4..8), PROPS_COARSER);
            }
        }
    }
    if let Some(span) = span {
        span.end(encoder);
    }
}

/// Where the anchor of each of `chunks` lies from `origin`, east and south, by its place among
/// the arena's anchors.
pub fn anchors_buffer(
    kept: Option<KeptBuffer>,
    (device, queue): (&RenderDevice, &RenderQueue),
    chunks: &HashMap<u64, GpuChunk>,
    origin: Pos<Meters>,
) -> KeptBuffer {
    // Room to grow into: a buffer made anew has every view that binds it cull again.
    let places = chunks
        .values()
        .map(|chunk| chunk.anchor as usize + 1)
        .max()
        .unwrap_or(1)
        .next_power_of_two();
    let mut bytes = vec![0u8; places * ANCHOR_BYTES];
    for chunk in chunks.values() {
        let from = anchor_offset(chunk.contents.anchor, origin);
        let at = chunk.anchor as usize * ANCHOR_BYTES;
        let fields = [from.x.to_le_bytes(), from.z.to_le_bytes()];
        bytes[at..at + ANCHOR_BYTES].copy_from_slice(&fields.concat());
    }
    KeptBuffer::holding(
        kept,
        device,
        queue,
        "prop anchors",
        BufferUsages::STORAGE,
        &bytes,
    )
}

/// The bytes an anchor takes on the GPU: how far east and south of the origin it lies.
const ANCHOR_BYTES: usize = 8;

/// Where `anchor` lies from `origin`, in the world the views see.
fn anchor_offset(anchor: Pos<Meters>, origin: Pos<Meters>) -> Vec3 {
    Vec3::new(
        (anchor.x - origin.x) as f32,
        0.0,
        (anchor.y - origin.y) as f32,
    )
}

/// The table drawing what `arena` holds of the props whose models are on the GPU: their parts
/// where they are dressed, their impostors and boxes regardless.
fn draw_table(arena: &GpuInstances, models: &ModelArena) -> DrawTable {
    DrawTable::of(arena.props.iter().filter_map(|(&prop, held)| {
        let dressed = arena.dressed.get(&prop);
        Some((
            prop,
            DrawnProp {
                model: held.model,
                placed: models.slabs.get(&held.model)?,
                instances: held.instances,
                dressed: dressed.is_some(),
                fades: dressed.is_some_and(|dressed| dressed.fades),
                overhang: dressed.map_or(0.0, |dressed| dressed.overhang.0 as f32),
                translucency: dressed.map_or(0.0, |dressed| dressed.translucency),
                impostor: dressed.and_then(|dressed| dressed.impostor),
                variety: dressed.map_or_else(ColorVariety::default, |dressed| dressed.variety),
            },
        ))
    }))
}

fn commands_bytes(commands: usize) -> u64 {
    COUNT_BYTES + commands as u64 * DrawCommand::BYTES
}

/// The bytes of `commands` as each frame starts them: none drawn, none missing, and no instance
/// in any.
fn starts_bytes(commands: &[DrawCommand]) -> Vec<u8> {
    let mut bytes = vec![0; COUNT_BYTES as usize];
    for command in commands {
        bytes.extend_from_slice(command.start().as_bytes());
    }
    bytes
}

/// Room for `listed` drawn instances, at least one.
fn commands_buffer(device: &RenderDevice, table: &GpuDrawTable) -> Buffer {
    device.create_buffer(&BufferDescriptor {
        label: Some("prop draw commands"),
        size: commands_bytes(table.table.commands.len()),
        usage: BufferUsages::STORAGE
            | BufferUsages::INDIRECT
            | BufferUsages::COPY_DST
            | BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    })
}

fn drawn_buffer(device: &RenderDevice, listed: u32) -> Buffer {
    device.create_buffer(&BufferDescriptor {
        label: Some("props drawn"),
        size: u64::from(listed.max(1)) * DRAWN_BYTES,
        usage: BufferUsages::STORAGE | BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    })
}

pub(super) fn read_buffer(device: &RenderDevice, queue: &RenderQueue, buffer: &Buffer) -> Vec<u8> {
    let staging = device.create_buffer(&BufferDescriptor {
        label: Some("prop cull readback"),
        size: buffer.size(),
        usage: BufferUsages::MAP_READ | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&default());
    encoder.copy_buffer_to_buffer(buffer, 0, &staging, 0, buffer.size());
    queue.submit([encoder.finish()]);
    let slice = staging.slice(..);
    let (sender, receiver) = std::sync::mpsc::channel();
    slice.map_async(MapMode::Read, move |mapped| {
        let _ = sender.send(mapped);
    });
    device
        .poll(bevy::render::render_resource::PollType::wait_indefinitely())
        .expect("the GPU finishing the readback");
    receiver
        .recv()
        .expect("the readback's answer")
        .expect("the readback mapping");
    let bytes = slice
        .get_mapped_range()
        .expect("the readback mapped")
        .to_vec();
    staging.unmap();
    bytes
}
