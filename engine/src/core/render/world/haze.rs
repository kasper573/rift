//! Fog that lies in banks standing on the ground, drawn over everything the camera sees once
//! the world is drawn, the sky included: thicker air, thickest at each bank's floor and thinning
//! upward, each pixel fogged by how much of it the way from the eye to what it shows crosses,
//! and lit by the sky it lies under.

use std::sync::Arc;

use super::gpu::kept::KeptBindGroup;
use super::{SIGHT_LENGTHS, sky_picture};
use crate::core::geometry::GroundPiece;
use crate::core::math::Pos;
use crate::core::units::Meters;
use crate::core::work::Work;
use bevy::core_pipeline::core_3d::main_transparent_pass_3d;
use bevy::core_pipeline::{Core3d, Core3dSystems, FullscreenShader};
use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use bevy::render::camera::ExtractedCamera;
use bevy::render::diagnostic::RecordDiagnostics;
use bevy::render::extract_component::{
    ComponentUniforms, DynamicUniformIndex, ExtractComponent, ExtractComponentPlugin,
    UniformComponentPlugin,
};
use bevy::render::render_asset::RenderAssets;
use bevy::render::render_resource::binding_types::{
    sampler, texture_2d, texture_2d_array, texture_depth_2d, uniform_buffer,
};
use bevy::render::render_resource::{
    BindGroupEntries, BindGroupLayoutDescriptor, BindGroupLayoutEntries, BlendComponent,
    BlendState, CachedRenderPipelineId, ColorTargetState, ColorWrites, Extent3d, FilterMode,
    FragmentState, PipelineCache, RenderPassDescriptor, RenderPipelineDescriptor, Sampler,
    SamplerBindingType, SamplerDescriptor, ShaderStages, ShaderType, TextureDataOrder,
    TextureDescriptor, TextureDimension, TextureFormat, TextureSampleType, TextureUsages,
    TextureView, TextureViewDescriptor, TextureViewDimension,
};
use bevy::render::renderer::{RenderContext, RenderDevice, RenderQueue, ViewQuery};
use bevy::render::sync_component::SyncComponent;
use bevy::render::texture::{FallbackImage, GpuImage};
use bevy::render::view::{
    ExtractedView, ViewDepthStencilTexture, ViewTarget, ViewUniform, ViewUniformOffset,
    ViewUniforms,
};
use bevy::render::{Render, RenderApp, RenderStartup, RenderSystems};
use half::f16;

/// The most banks of haze a camera looks through at once: the nearest of them.
pub const MAX_HAZE_BANKS: usize = 32;

/// The fog a camera sees the world through: lying in `banks`, lit by `lights`, and by the sky's
/// picture the camera holds as its [`HazeSky`] where it stands `under_sky`.
#[derive(Component, Clone, Debug, Default, PartialEq)]
pub struct Haze {
    lights: [HazeLight; 2],
    banks: Vec<HazeBank>,
    under_sky: bool,
}

/// A camera's haze as its shader reads it: `banks`, the first `count` of them, each over the
/// ground its layer of the [`HazeShapes`] tells, and `under_sky` 1 or 0.
#[derive(Component, ShaderType, Clone, Copy, Debug, Default)]
pub struct HazeUniform {
    lights: [HazeLight; 2],
    boxes: [HazeBox; MAX_HAZE_BANKS],
    count: u32,
    under_sky: u32,
}

/// The shapes of the banks of a camera's haze, in their order.
#[derive(Component, Clone, Debug, PartialEq)]
pub struct HazeShapes(Vec<HazeShape>);

impl SyncComponent<RenderApp> for Haze {
    type Target = (HazeUniform, HazeShapes);
}

impl ExtractComponent<RenderApp> for Haze {
    type QueryData = &'static Haze;
    type QueryFilter = ();
    type Out = (HazeUniform, HazeShapes);

    fn extract_component(haze: &Haze) -> Option<Self::Out> {
        let mut uniform = HazeUniform {
            lights: haze.lights,
            count: haze.banks.len() as u32,
            under_sky: u32::from(haze.under_sky),
            ..HazeUniform::default()
        };
        for (slot, bank) in uniform.boxes.iter_mut().zip(&haze.banks) {
            *slot = bank.within;
        }
        let shapes = haze.banks.iter().map(|bank| bank.shape.clone()).collect();
        Some((uniform, HazeShapes(shapes)))
    }
}

/// A light the fog throws onward: the unit way toward it, and what it sheds on the fog round
/// the eye, in lux for each colour.
#[derive(ShaderType, Clone, Copy, Debug, Default, PartialEq)]
pub struct HazeLight {
    pub toward: Vec3,
    pub shed: Vec3,
}

/// The picture of the sky the fog a camera sees is lit by.
#[derive(Component, ExtractComponent, Clone, Debug, PartialEq)]
#[extract_app(RenderApp)]
pub struct HazeSky(pub Handle<Image>);

/// A bank of fog: the air of it, and the ground it lies over.
#[derive(Clone, Debug, PartialEq)]
pub struct HazeBank {
    pub within: HazeBox,
    pub shape: HazeShape,
}

/// The air of a bank of fog whose ground lies between `low` and `high` (x east, y south):
/// `thickest` at `floor`, for every metre looked through it there, falling to a third of that (by
/// e) every `fall` metres up, thinning out over `edge` metres in from its sides, and shedding
/// `glow` of its own, in candela per square metre.
#[derive(ShaderType, Clone, Copy, Debug, Default, PartialEq)]
pub struct HazeBox {
    pub low: Vec2,
    pub high: Vec2,
    pub floor: f32,
    pub fall: f32,
    pub thickest: f32,
    pub edge: f32,
    pub glow: Vec3,
}

/// The ground a bank lies over, whatever its shape: how many metres in from its sides each point
/// of a grid from the lowest to the highest corner of the box round it lies, less than nothing
/// outside it. Read between its points it tells a straight side exactly, however coarse it is.
#[derive(Clone, Debug)]
pub struct HazeShape(Arc<[f32]>);

impl PartialEq for HazeShape {
    fn eq(&self, other: &HazeShape) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || self.0 == other.0
    }
}

/// The points along each side of a bank's shape: as many as show a bend in its side.
const SHAPE_SIDE: u32 = 128;

impl HazeShape {
    pub fn of(ground: &GroundPiece) -> HazeShape {
        let bounds = ground.bounds();
        let along = |index: u32| f64::from(index) / f64::from(SHAPE_SIDE - 1);
        HazeShape(
            (0..SHAPE_SIDE)
                .flat_map(|row| (0..SHAPE_SIDE).map(move |column| (column, row)))
                .map(|(column, row)| {
                    let at = Pos::new(
                        bounds.origin.x + bounds.size.width * along(column),
                        bounds.origin.y + bounds.size.height * along(row),
                    );
                    ground.inward(at).0 as f32
                })
                .collect(),
        )
    }

    /// How far in from the sides the point `share` of the way over the box round it lies.
    fn inward(&self, share: Vec2) -> f32 {
        let last = SHAPE_SIDE - 1;
        let at = share.clamp(Vec2::ZERO, Vec2::ONE) * last as f32;
        let low = at.floor().as_uvec2().min(UVec2::splat(last - 1));
        let t = at - low.as_vec2();
        let held = |column: u32, row: u32| self.0[(row * SHAPE_SIDE + column) as usize];
        let north = held(low.x, low.y).lerp(held(low.x + 1, low.y), t.x);
        let south = held(low.x, low.y + 1).lerp(held(low.x + 1, low.y + 1), t.x);
        north.lerp(south, t.y)
    }
}

impl Haze {
    /// Fog lying in `banks`, the first [`MAX_HAZE_BANKS`] of them taken, lit by `lights` and,
    /// when `under_sky`, by the sky's picture.
    pub fn new(
        lights: [HazeLight; 2],
        under_sky: bool,
        banks: impl IntoIterator<Item = HazeBank>,
    ) -> Haze {
        Haze {
            lights,
            banks: banks.into_iter().take(MAX_HAZE_BANKS).collect(),
            under_sky,
        }
    }

    /// How far a thing still shows through the fog standing at `at`, looking level: nothing
    /// where no bank lies over `at`.
    pub fn sight_at(&self, at: Vec3) -> Option<Meters> {
        let thick: f32 = self.banks.iter().map(|bank| bank.thick_at(at)).sum();
        (thick > 0.0).then(|| Meters(f64::from(SIGHT_LENGTHS / thick)))
    }
}

impl HazeBank {
    /// How much of the bank's fog a line of sight from `eye` to `point` crosses: lengths of it,
    /// each of which leaves 1/e of what is seen through it. Its way over the box round the bank
    /// is gone along in [`STRETCHES`], between whose ends the line sinks and nears the bank's
    /// sides evenly.
    pub fn crossed(&self, eye: Vec3, point: Vec3) -> f32 {
        let air = &self.within;
        let way = point - eye;
        let across = span(eye.x, way.x, air.low.x, air.high.x);
        let along = span(eye.z, way.z, air.low.y, air.high.y);
        let enter = across.0.max(along.0).max(0.0);
        let leave = across.1.min(along.1).min(1.0);
        if leave <= enter {
            return 0.0;
        }
        let run = way.length() * (leave - enter) / STRETCHES as f32;
        let at = |stretch: u32| {
            let at = eye + way * enter.lerp(leave, stretch as f32 / STRETCHES as f32);
            (self.inward_at(at.xz()), self.falls_at(at.y))
        };
        let crossed: f32 = (0..STRETCHES)
            .map(|stretch| {
                let ((from_in, from_up), (to_in, to_up)) = (at(stretch), at(stretch + 1));
                thick_between(from_up, to_up) * sides_between(from_in, to_in, air.edge)
            })
            .sum();
        air.thickest * crossed * run
    }

    /// How thick the bank's fog stands at `at`: lengths of it to the metre.
    fn thick_at(&self, at: Vec3) -> f32 {
        let (low, high) = (self.within.low, self.within.high);
        if at.xz() != at.xz().clamp(low, high) {
            return 0.0;
        }
        let inward = self.inward_at(at.xz());
        let sides = sides_between(inward, inward, self.within.edge);
        self.within.thickest * (-self.falls_at(at.y)).exp() * sides
    }

    fn inward_at(&self, at: Vec2) -> f32 {
        let (low, high) = (self.within.low, self.within.high);
        self.shape.inward((at - low) / (high - low))
    }

    /// How many times over the bank's air has fallen to a third at `height`. Ground under the
    /// floor is taken to lie at it.
    fn falls_at(&self, height: f32) -> f32 {
        (height - self.within.floor).max(0.0) / self.within.fall
    }
}

/// The stretches a line of sight's way over a bank is gone along in: as many as tell one side of a
/// bank from the next.
const STRETCHES: u32 = 16;

/// How thick the air stands from where it has fallen `from` times to where it has `to`, of its
/// thickest.
fn thick_between(from: f32, to: f32) -> f32 {
    let rise = to - from;
    // A level line crosses air of one thickness, where the closed form divides by nothing.
    if rise.abs() > 1.0e-3 {
        ((-from).exp() - (-to).exp()) / rise
    } else {
        (-(from + to) / 2.0).exp()
    }
}

/// How thick a bank thinning over `edge` metres in from its sides stands between a point `from`
/// metres in from them and one `to` metres in, of how thick it stands in its middle.
fn sides_between(from: f32, to: f32, edge: f32) -> f32 {
    let edge = edge.max(1.0e-3);
    let (low, high) = (from.min(to), from.max(to));
    if low >= edge {
        return 1.0;
    }
    if high <= 0.0 {
        return 0.0;
    }
    if high - low < 1.0e-3 * edge {
        return (low / edge).clamp(0.0, 1.0);
    }
    let under = |inward: f32| {
        let thinned = inward.clamp(0.0, edge);
        thinned * thinned / (2.0 * edge) + (inward - edge).max(0.0)
    };
    (under(high) - under(low)) / (high - low)
}

/// The shares of the way from `start`, going `step` along, at which it enters and leaves the
/// stretch from `low` to `high`.
fn span(start: f32, step: f32, low: f32, high: f32) -> (f32, f32) {
    if step.abs() < 1e-6 {
        return if start >= low && start <= high {
            (0.0, 1.0)
        } else {
            (1.0, 0.0)
        };
    }
    let (a, b) = ((low - start) / step, (high - start) / step);
    (a.min(b), a.max(b))
}

/// Where a camera's rays run over the ground before they meet it: from under its eye, between
/// the two ways its outermost rays run, or every way when it looks straight down or up, and as
/// far as a ray of its runs before it has sunk to the lowest the ground lies, or any distance
/// when one runs level or upward. A bank of haze none of them crosses hazes nothing the camera
/// sees.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HazeSight {
    eye: Vec2,
    between: Option<[Vec2; 2]>,
    reach: f32,
}

impl HazeSight {
    /// The sight of a camera of lens `clip_from_view` standing as `eye` does over ground that
    /// lies nowhere lower than `floor`.
    pub fn of(clip_from_view: Mat4, eye: &GlobalTransform, floor: f32) -> HazeSight {
        let world_from_view = eye.affine();
        let sees = |way: Vec3| {
            let seen = world_from_view.inverse().transform_vector3(way);
            let clip = clip_from_view * seen.extend(1.0);
            clip.w > 0.0 && clip.x.abs() <= clip.w && clip.y.abs() <= clip.w
        };
        let view_from_clip = clip_from_view.inverse();
        let rays = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)].map(|(x, y)| {
            let widened = Vec3::new(x, y, 0.0) * (1.0 + SIGHT_MARGIN);
            world_from_view
                .transform_vector3(view_from_clip.project_point3(widened.with_z(0.5)))
                .normalize_or_zero()
        });
        let ways = rays.map(|ray| ray.xz().normalize_or_zero());
        let outermost = |side: f32| {
            ways.into_iter().find(|way| {
                ways.iter()
                    .all(|other| way.perp_dot(*other) * side >= -1e-6)
            })
        };
        let between = match (sees(Vec3::Y), sees(Vec3::NEG_Y), ways.contains(&Vec2::ZERO)) {
            (false, false, false) => outermost(1.0).zip(outermost(-1.0)).map(|(a, b)| [a, b]),
            _ => None,
        };
        let above = (eye.translation().y - floor).max(0.0);
        let reach = rays
            .into_iter()
            .map(|ray| {
                if ray.y < -1e-3 {
                    above * ray.xz().length() / -ray.y
                } else {
                    f32::INFINITY
                }
            })
            .fold(0.0, f32::max);
        HazeSight {
            eye: eye.translation().xz(),
            between,
            reach,
        }
    }

    /// Whether any ray of the camera's runs over the rect from `low` to `high`.
    pub fn crosses(&self, low: Vec2, high: Vec2) -> bool {
        if self.eye.distance(self.eye.clamp(low, high)) > self.reach {
            return false;
        }
        let Some([first, last]) = self.between else {
            return true;
        };
        let corners = [
            low,
            Vec2::new(high.x, low.y),
            high,
            Vec2::new(low.x, high.y),
        ]
        .map(|corner| corner - self.eye);
        corners.iter().any(|corner| first.perp_dot(*corner) >= 0.0)
            && corners.iter().any(|corner| last.perp_dot(*corner) <= 0.0)
    }
}

/// How much wider than the lens a camera's sight is taken to be, as a share of the lens, for
/// the jitter its picture is drawn with from frame to frame.
const SIGHT_MARGIN: f32 = 0.01;

pub struct HazePlugin;

/// Where the haze is laid over what a camera sees, for what is laid over the haze in turn.
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Hazing;

impl Plugin for HazePlugin {
    fn build(&self, app: &mut App) {
        bevy::asset::embedded_asset!(app, "haze.wesl");
        app.add_plugins((
            ExtractComponentPlugin::<Haze>::default(),
            ExtractComponentPlugin::<HazeSky>::default(),
            UniformComponentPlugin::<HazeUniform>::default(),
        ));
        let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        render_app
            .add_systems(RenderStartup, start_pipeline)
            .add_systems(
                Render,
                (
                    queue_pipelines.in_set(RenderSystems::Queue),
                    bind_haze.in_set(RenderSystems::PrepareBindGroups),
                ),
            )
            .add_systems(
                Core3d,
                draw_haze
                    .after(main_transparent_pass_3d)
                    .in_set(Core3dSystems::MainPass)
                    .in_set(Hazing),
            );
    }
}

#[derive(Resource)]
struct HazePipeline {
    layout: BindGroupLayoutDescriptor,
    /// What the shapes of banks are read by, between their points.
    between: Sampler,
    shader: Handle<Shader>,
}

#[derive(Component, Clone, Copy)]
struct HazePipelineId(CachedRenderPipelineId);

type HazedCamera = (With<HazeUniform>, With<ExtractedCamera>);

type HazedView = (
    &'static ExtractedCamera,
    &'static ViewTarget,
    &'static ViewUniformOffset,
    &'static HazeUniform,
    &'static DynamicUniformIndex<HazeUniform>,
    &'static HazePipelineId,
    &'static HazeBinding,
);

type HazeBound = (
    Entity,
    &'static ViewDepthStencilTexture,
    &'static HazeShapes,
    Option<&'static HazeSky>,
    Option<&'static mut HazeBinding>,
);

/// What a hazed view's haze is drawn with: the views' and the hazes' uniforms, its depth, the
/// shapes of its banks, and the sky's picture.
#[derive(Component, Default)]
struct HazeBinding {
    shapes: Option<(HazeShapes, TextureView)>,
    sky: sky_picture::EverySize,
    group: Option<KeptBindGroup>,
}

fn start_pipeline(
    mut commands: Commands,
    device: Res<RenderDevice>,
    assets: Res<AssetServer>,
    work: Res<Work>,
) {
    commands.insert_resource(HazePipeline {
        layout: BindGroupLayoutDescriptor::new(
            "haze_bind_group_layout",
            &BindGroupLayoutEntries::sequential(
                ShaderStages::FRAGMENT,
                (
                    uniform_buffer::<ViewUniform>(true),
                    uniform_buffer::<HazeUniform>(true),
                    texture_depth_2d(),
                    texture_2d(TextureSampleType::Float { filterable: true }),
                    sampler(SamplerBindingType::Filtering),
                    texture_2d_array(TextureSampleType::Float { filterable: true }),
                    sampler(SamplerBindingType::Filtering),
                ),
            ),
        ),
        between: device.create_sampler(&SamplerDescriptor {
            label: Some("haze_shapes"),
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            ..default()
        }),
        shader: crate::embedded_asset_handle!(work, assets.as_ref(), "haze.wesl"),
    });
}

fn queue_pipelines(
    mut commands: Commands,
    cache: Res<PipelineCache>,
    pipeline: Res<HazePipeline>,
    fullscreen: Res<FullscreenShader>,
    views: Query<(Entity, &ExtractedView), HazedCamera>,
    mut queued: Local<HashMap<TextureFormat, CachedRenderPipelineId>>,
) {
    for (entity, view) in &views {
        let id = *queued.entry(view.target_format).or_insert_with(|| {
            cache.queue_render_pipeline(RenderPipelineDescriptor {
                label: Some("haze_pipeline".into()),
                layout: vec![pipeline.layout.clone()],
                vertex: fullscreen.to_vertex_state(),
                fragment: Some(FragmentState {
                    shader: pipeline.shader.clone(),
                    targets: vec![Some(ColorTargetState {
                        format: view.target_format,
                        blend: Some(BlendState {
                            color: BlendComponent::OVER,
                            alpha: BlendComponent::OVER,
                        }),
                        write_mask: ColorWrites::ALL,
                    })],
                    ..default()
                }),
                ..default()
            })
        });
        commands.entity(entity).insert(HazePipelineId(id));
    }
}

#[allow(clippy::too_many_arguments)]
fn bind_haze(
    mut commands: Commands,
    (device, queue): (Res<RenderDevice>, Res<RenderQueue>),
    pipeline: Option<Res<HazePipeline>>,
    cache: Res<PipelineCache>,
    (view_uniforms, hazes): (Res<ViewUniforms>, Res<ComponentUniforms<HazeUniform>>),
    (images, fallback): (Res<RenderAssets<GpuImage>>, Res<FallbackImage>),
    mut views: Query<HazeBound, HazedCamera>,
) {
    let (Some(pipeline), Some(view_binding), Some(haze_binding)) = (
        pipeline,
        view_uniforms.uniforms.binding(),
        hazes.uniforms().binding(),
    ) else {
        return;
    };
    let layout = cache.get_bind_group_layout(&pipeline.layout);
    for (entity, depth, shapes, sky, kept) in &mut views {
        let Some(depth_view) = depth.attachment.depth_stencil_views().depth_only_view() else {
            continue;
        };
        let mut made = None;
        let binding = match kept {
            Some(kept) => kept.into_inner(),
            None => made.insert(HazeBinding::default()),
        };
        let sky = sky.and_then(|sky| images.get(&sky.0));
        let (sky_view, sky_sampler) = match sky {
            Some(picture) => (binding.sky.of(picture), &picture.sampler),
            None => (&fallback.d2.texture_view, &fallback.d2.sampler),
        };
        let shapes = match &binding.shapes {
            Some((held, view)) if held == shapes => view.clone(),
            _ => {
                let view = shapes.stacked(&device, &queue);
                binding.shapes = Some((shapes.clone(), view.clone()));
                view
            }
        };
        binding.group = Some(KeptBindGroup::kept_or_made(
            binding.group.take(),
            &device,
            "haze_bind_group",
            &layout,
            &BindGroupEntries::sequential((
                view_binding.clone(),
                haze_binding.clone(),
                depth_view,
                sky_view,
                sky_sampler,
                &shapes,
                &pipeline.between,
            )),
        ));
        if let Some(made) = made {
            commands.entity(entity).insert(made);
        }
    }
}

impl HazeShapes {
    /// The shapes on the GPU, a layer each.
    fn stacked(&self, device: &RenderDevice, queue: &RenderQueue) -> TextureView {
        let points = (SHAPE_SIDE * SHAPE_SIDE) as usize;
        let mut bytes: Vec<u8> = self
            .0
            .iter()
            .flat_map(|shape| shape.0.iter())
            .flat_map(|inward| f16::from_f32(*inward).to_le_bytes())
            .collect();
        // A texture has a layer, though no bank lies.
        let layers = self.0.len().max(1);
        bytes.resize(layers * points * size_of::<f16>(), 0);
        let texture = device.create_texture_with_data(
            queue,
            &TextureDescriptor {
                label: Some("haze_shapes"),
                size: Extent3d {
                    width: SHAPE_SIDE,
                    height: SHAPE_SIDE,
                    depth_or_array_layers: layers as u32,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format: TextureFormat::R16Float,
                usage: TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            },
            TextureDataOrder::LayerMajor,
            &bytes,
        );
        texture.create_view(&TextureViewDescriptor {
            dimension: Some(TextureViewDimension::D2Array),
            ..default()
        })
    }
}

fn draw_haze(view: ViewQuery<HazedView>, cache: Res<PipelineCache>, mut ctx: RenderContext) {
    let (camera, target, view_offset, haze, haze_index, pipeline_id, binding) = view.into_inner();
    if haze.count == 0 {
        return;
    }
    let (Some(bind_group), Some(render_pipeline)) = (
        binding.group.as_ref(),
        cache.get_render_pipeline(pipeline_id.0),
    ) else {
        return;
    };
    let recorder = ctx.diagnostic_recorder();
    let recorder = recorder.as_deref();
    let span = recorder.map(|recorder| recorder.time_span(ctx.command_encoder(), HAZE));
    let mut pass = ctx.begin_tracked_render_pass(RenderPassDescriptor {
        label: Some(HAZE),
        color_attachments: &[Some(target.get_color_attachment())],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    if let Some(viewport) = camera.viewport.as_ref() {
        pass.set_camera_viewport(viewport);
    }
    pass.set_render_pipeline(render_pipeline);
    pass.set_bind_group(
        0,
        bind_group.group(),
        &[view_offset.offset, haze_index.index()],
    );
    pass.draw(0..3, 0..1);
    drop(pass);
    if let Some(span) = span {
        span.end(ctx.command_encoder());
    }
}

const HAZE: &str = "haze";
