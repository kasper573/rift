//! The lights of the world: one sun with its shadows, cloud shadows and shafts of light, an
//! ambient glow, and up to a few point lights, some of which flicker.

use bevy::ecs::entity::EntityHashMap;
use bevy::light::cascade::Cascade;
use bevy::light::{
    CascadeShadowConfig, CascadeShadowConfigBuilder, Cascades, DirectionalLight,
    DirectionalLightShadowMap, PointLight, PointLightShadowMap, SunDisk, VolumetricLight,
};
use bevy::math::{DMat3, DQuat, DVec2, DVec3};
use bevy::pbr::MAX_CASCADES_PER_LIGHT;
use bevy::prelude::*;

use super::clouds::{LOWEST_LIGHT, shadow_span};
use super::opacity::Opacity;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::render::RenderOrigin;
use crate::core::render::video::{ShadowQuality, VideoPreferences};
use crate::core::render::world::gpu::clipmap::ClipmapShown;
use crate::core::render::world::sky::SunLight;
use crate::core::units::{Degrees, Meters, Seconds};

/// How strong the world's lights are.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct LightLook {
    /// The sun's illuminance, in lux.
    ///
    /// With the camera's exposure, a white face square to the sun is lit to the top of the screen's
    /// range.
    #[schemars(transform = crate::core::content::SchemaMark::Explained.with(true))]
    pub sun_lux: f32,
    /// How bright an ambient light of full white is, in candela per square metre.
    ///
    /// Outside it is the fill that keeps a shadow a few steps under the sun rather than black;
    /// inside, where no sky reaches, the whole of the light between the lamps.
    #[schemars(transform = crate::core::content::SchemaMark::Explained.with(true))]
    pub ambient_nits: f32,
}
/// Lumens per unit of a content light's intensity.
const LUMENS_PER_UNIT: f32 = 4_000.0;
/// How far the sun's shadows reach where no camera's view says how far it sees, and the farthest
/// they reach in a single cascade, which spread any farther loses the shapes of what casts them.
const CLOSE_REACH: Meters = Meters(70.0);

/// The share of the shadows' reach the finest cascade takes, nearest the camera, and the farthest
/// it reaches.
const NEAR_SHARE: f64 = 25.0 / 70.0;
const NEAR_REACH: Meters = Meters(25.0);

/// How many times farther each cascade reaches than the one before it, at the most: a reach that
/// asks for more takes another cascade. A cascade's texels are spread evenly over all it reaches,
/// so where it begins they are this many times coarser beside the view's pixels than where it
/// ends.
const CASCADE_GROWTH: f64 = 4.3;

/// How near the camera the shadows reach at the least.
const LEAST_REACH: Meters = Meters(1.0);

/// How many steps a shadows' reach takes as it doubles: the shadow map's texels grow and shrink
/// with it, so it moves only by steps, and only on to the next once the view needs it.
const REACH_STEPS_A_DOUBLING: f64 = 4.0;

/// How many rays along each edge of a camera's view find how far it sees the ground.
const RIM_RAYS: u32 = 8;

/// A sun shining from `elevation` above the horizon at `azimuth` clockwise from north: shadows
/// in cascades, and shafts of light through the air.
pub fn sun(color: Color, illuminance: f32, elevation: Degrees, azimuth: Degrees) -> impl Bundle {
    (
        DirectionalLight {
            color,
            illuminance,
            shadow_maps_enabled: true,
            ..default()
        },
        shadow_cascades(ShadowQuality::High, ShadowReach::CLOSE),
        ShadowReach::CLOSE,
        CascadeGrids::default(),
        VolumetricLight,
        SunDisk::OFF,
        sun_transform(elevation, azimuth, Vec2::ZERO, Meters(0.0)),
    )
}

/// The other light of a sky whose sun casts the shadows, or whose moon does: it lights the air
/// and the ground and casts none.
pub fn unshadowed(light: SunLight) -> impl Bundle {
    (
        DirectionalLight {
            color: light.color,
            illuminance: light.illuminance,
            shadow_maps_enabled: false,
            ..default()
        },
        SunDisk::OFF,
        shining_from(light.elevation, light.azimuth),
    )
}

/// Where a light `elevation` above the horizon at `azimuth` clockwise from north shines from.
pub fn shining_from(elevation: Degrees, azimuth: Degrees) -> Transform {
    Transform::default().looking_to(-toward(elevation, azimuth), Vec3::Y)
}

/// The disc of a light `size` across: as wide as that where the ground hides it, and `drawn`
/// in the sky by the air, or left to whatever else paints the sky.
pub fn disc(size: Degrees, drawn: bool) -> SunDisk {
    SunDisk {
        angular_size: size.radians().0,
        intensity: if drawn { 1.0 } else { 0.0 },
    }
}

/// How far off its camera a sun's shadows reach: as far as the camera sees the ground, and no
/// farther than its cascades hold the shapes of what casts them. The sun's shadow map spans what
/// its cascades reach, so the nearer the farthest ground in view, the finer its texels: a camera
/// looking down on the ground from near it spends them all on the ground it sees, and one looking
/// out over the land spreads them to the horizon. The sun turns as the day goes, and each frame
/// its shadows are drawn anew under it, so a texel coarse beside the screen's pixels would show
/// the edges of every shadow shifting from frame to frame.
#[derive(Component, Clone, Copy, Debug, PartialEq)]
pub struct ShadowReach(pub Meters);

impl ShadowReach {
    /// The reach of a sun no camera's view has reached yet.
    pub const CLOSE: ShadowReach = ShadowReach(CLOSE_REACH);

    /// The farthest a sun's shadows reach: where the last of all the cascades a light casts
    /// ends, each grown as far past the one before it as a cascade may.
    pub fn farthest() -> ShadowReach {
        let grown = CASCADE_GROWTH.powi(MAX_CASCADES_PER_LIGHT as i32 - 1);
        ShadowReach(Meters(NEAR_REACH.0 * grown))
    }

    /// The reach a camera with `clip_from_view` at `eye` needs over the `ground` as it is drawn:
    /// as far along the camera's gaze as the farthest ground the rim of its view can show. Over
    /// a field of heights, the higher up the view a point lies the farther the ground it shows,
    /// so no ground in view lies farther than the rim's. The eye is told from `origin`.
    pub fn seen(
        clip_from_view: Mat4,
        eye: &GlobalTransform,
        origin: &RenderOrigin,
        ground: &ClipmapShown,
    ) -> ShadowReach {
        let forward = eye.forward().as_dvec3();
        let from = origin.world_space(eye.translation());
        let farthest = ShadowReach::farthest().0;
        let seen = rim()
            .filter_map(|corner| {
                let ray = origin.ray(ray_through(clip_from_view, eye, corner)?);
                let along = ground.sight(ray, farthest)?;
                Some((ray.origin + ray.direction * along - from).dot(forward))
            })
            .fold(0.0, f64::max);
        ShadowReach::stepped_to(Meters(seen))
    }

    /// The reach that follows this one to `needed`: on up a step as soon as the view needs more,
    /// and down only once it needs two steps less, so a view on the edge of a step keeps to it.
    pub fn following(self, needed: ShadowReach) -> ShadowReach {
        let step = 2.0f64.powf(1.0 / REACH_STEPS_A_DOUBLING);
        if needed.0.0 > self.0.0 || needed.0.0 * step * step < self.0.0 {
            needed
        } else {
            self
        }
    }

    fn stepped_to(farthest: Meters) -> ShadowReach {
        let steps = (farthest.0.max(LEAST_REACH.0).log2() * REACH_STEPS_A_DOUBLING).ceil();
        ShadowReach(Meters(
            (steps / REACH_STEPS_A_DOUBLING)
                .exp2()
                .min(ShadowReach::farthest().0.0),
        ))
    }
}

/// Where the texels of each cascade of a sun's shadows lay last, for each view it is cast for.
#[derive(Component, Default)]
pub struct CascadeGrids(EntityHashMap<Vec<CascadeGrid>>);

/// The sun's turn a cascade was laid out under, the middle it was laid out round across the
/// sun's rays, and how far apart its texels stood.
#[derive(Clone, Copy)]
struct CascadeGrid {
    turn: DQuat,
    middle: DVec2,
    texel: f32,
}

/// Lays every cascade of a sun's shadows out again so its texels turn with the sun about the
/// middle of what the cascade covers, holding their place there from frame to frame: the middle
/// of its box, where its shadows fall, never its near plane, which may stand far up toward the
/// sun, where a turn would move the ground under it. Laid out as they come, the texels stand
/// fixed under the sun's rotation about the world's origin, so at the sun's pace they would
/// sweep across an area lying kilometres from it, set every texel of the map somewhere new each
/// frame and show every shadow's edge flickering. Turned about its middle, a cascade's texels
/// move at the most as far as half its width turns, a fraction of a texel a frame, and a camera
/// that moves moves them only by whole texels, as the cascades come.
pub(super) fn turn_cascades_in_place(
    mut lights: Query<(&GlobalTransform, &mut Cascades, &mut CascadeGrids)>,
) {
    for (transform, mut cascades, mut grids) in &mut lights {
        let turn = transform.rotation().as_dquat();
        let world_from_light = DMat3::from_quat(turn);
        let light_from_world = world_from_light.transpose();
        let mut laid = EntityHashMap::default();
        for (view, cascades) in cascades.cascades.iter_mut() {
            let was = grids.0.remove(view).unwrap_or_default();
            let grids: Vec<CascadeGrid> = cascades
                .iter_mut()
                .enumerate()
                .map(|(index, cascade)| {
                    let came =
                        light_from_world * cascade.world_from_cascade.w_axis.truncate().as_dvec3();
                    let covered = cascade
                        .clip_from_world
                        .inverse()
                        .project_point3(Vec3::new(0.0, 0.0, 0.5))
                        .as_dvec3();
                    let middle = match was.get(index).filter(|was| was.texel == cascade.texel_size)
                    {
                        Some(was) => kept_in_place(
                            was,
                            covered,
                            came.truncate(),
                            turn,
                            f64::from(cascade.texel_size),
                        ),
                        None => came.truncate(),
                    };
                    lay_round(cascade, transform.rotation(), middle.extend(came.z));
                    CascadeGrid {
                        turn,
                        middle,
                        texel: cascade.texel_size,
                    }
                })
                .collect();
            laid.insert(*view, grids);
        }
        grids.0 = laid;
    }
}

/// The middle across the sun's rays, under its new `turn`, that keeps the texels of a cascade
/// laid out as `was` where they stood at `pivot`, the nearest such middle to `wanted`.
fn kept_in_place(was: &CascadeGrid, pivot: DVec3, wanted: DVec2, turn: DQuat, texel: f64) -> DVec2 {
    let then = (DMat3::from_quat(was.turn).transpose() * pivot).truncate();
    let off = (then - was.middle) / texel;
    let phase = off - off.floor();
    let now = (DMat3::from_quat(turn).transpose() * pivot).truncate();
    let middle = now - phase * texel;
    middle + ((wanted - middle) / texel).round() * texel
}

/// `cascade` laid out under the sun's `turn` with its near plane's middle at `middle` in the
/// light's space.
fn lay_round(cascade: &mut Cascade, turn: Quat, middle: DVec3) {
    let world_from_light = Mat4::from_quat(turn);
    let light_from_world = world_from_light.transpose();
    let cascade_from_world = Mat4::from_cols(
        light_from_world.x_axis,
        light_from_world.y_axis,
        light_from_world.z_axis,
        (-middle).as_vec3().extend(1.0),
    );
    let world_from_cascade = Mat4::from_cols(
        world_from_light.x_axis,
        world_from_light.y_axis,
        world_from_light.z_axis,
        (DMat3::from_quat(turn.as_dquat()) * middle)
            .as_vec3()
            .extend(1.0),
    );
    cascade.world_from_cascade = world_from_cascade;
    cascade.clip_from_world = cascade.clip_from_cascade * cascade_from_world;
}

/// Every light that casts the world's shadows casts them as the player's video preferences ask,
/// as far as its camera sees, anew whenever either changes.
pub(super) fn cast_shadows(
    video: Res<VideoPreferences>,
    mut lights: Query<(
        &mut DirectionalLight,
        &mut CascadeShadowConfig,
        Ref<ShadowReach>,
    )>,
) {
    for (mut light, mut cascades, reach) in &mut lights {
        if !light.is_added() && !video.is_changed() && !reach.is_changed() {
            continue;
        }
        light.shadow_maps_enabled = video.shadows != ShadowQuality::Off;
        *cascades = shadow_cascades(video.shadows, *reach);
    }
}

/// Where a sun `elevation` above the horizon at `azimuth` clockwise from north shines from, the
/// field of cloud's shadows laid over the ground round `over`, under an eye standing `high` over
/// it, along its rays, squeezed across them as the light sinks so they reach as far at every hour,
/// and no further once it stands on the horizon, where they would reach without end.
pub fn sun_transform(elevation: Degrees, azimuth: Degrees, over: Vec2, high: Meters) -> Transform {
    let toward_sun = toward(elevation, azimuth);
    let over = Vec3::new(over.x, 0.0, over.y);
    let span = (shadow_span(high).0 / 2.0) as f32;
    let slant = Degrees(elevation.0.max(LOWEST_LIGHT)).radians().0.sin();
    Transform::from_translation(over + toward_sun * 50.0)
        .looking_at(over, Vec3::Y)
        .with_scale(Vec3::new(span, span * slant, span))
}

/// The unit way toward a light `elevation` above the horizon at `azimuth` clockwise from north.
pub fn toward(elevation: Degrees, azimuth: Degrees) -> Vec3 {
    let (sin_e, cos_e) = elevation.radians().0.sin_cos();
    let (sin_a, cos_a) = azimuth.radians().0.sin_cos();
    Vec3::new(sin_a * cos_e, sin_e, -cos_a * cos_e)
}

/// A lamp: a light `intensity` units bright that reaches `radius`, `flicker` of its brightness
/// coming and going, and what stands `shadows_from` it or farther casting shadows, where the
/// player's video preferences draw any. It shines from the point it stands on, or as an `aura`
/// from every side of it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lamp {
    pub color: Color,
    pub intensity: f32,
    pub radius: Meters,
    pub flicker: f32,
    pub shadows_from: Option<Meters>,
    pub aura: Option<Meters>,
}

impl Lamp {
    /// Lights the lamp where the world begins, to be stood where it shines from, its flicker
    /// `phase` into its wave.
    pub fn spawn(self, world: &mut World, phase: f32) -> Entity {
        let Some(aura) = self.aura else {
            return self.point(world, phase, 1.0);
        };
        let lamp = world
            .spawn((Transform::default(), Visibility::default()))
            .id();
        for from in AURA_SIDES {
            let side = self.point(world, phase, AURA_SHARE);
            world.entity_mut(side).insert((
                Transform::from_translation(from * aura.0 as f32),
                ChildOf(lamp),
            ));
        }
        lamp
    }

    /// One point light of the lamp, shining with `share` of its brightness.
    fn point(self, world: &mut World, phase: f32, share: f32) -> Entity {
        let casting = self.shadows_from.is_some()
            && world
                .get_resource::<VideoPreferences>()
                .is_some_and(|video| video.shadows != ShadowQuality::Off);
        let full = self.intensity * share * LUMENS_PER_UNIT;
        let light = PointLight {
            color: self.color,
            intensity: full,
            range: self.radius.0 as f32,
            radius: 0.05,
            shadow_maps_enabled: casting,
            ..default()
        };
        let light = match self.shadows_from {
            Some(from) => PointLight {
                shadow_map_near_z: from.0 as f32,
                ..light
            },
            None => light,
        };
        let mut lamp = world.spawn((
            light,
            Shine {
                full,
                flicker: self.flicker,
                phase,
            },
            Transform::default(),
            Visibility::default(),
        ));
        if self.shadows_from.is_some() {
            lamp.insert(ShadowCasting);
        }
        lamp.id()
    }
}

/// Where an aura's lights stand round its middle, in auras: on four sides of it, and twice as far
/// over it, clear of the head of whoever stands in its midst.
const AURA_SIDES: [Vec3; 5] = [
    Vec3::X,
    Vec3::NEG_X,
    Vec3::Z,
    Vec3::NEG_Z,
    Vec3::new(0.0, 2.0, 0.0),
];

/// How much of a lamp's brightness each light of its aura shines with: together they shed more
/// than the lamp would from one point, and light what stands among them as brightly as that one
/// point lights the ground beside it.
const AURA_SHARE: f32 = 1.0 / 3.0;

/// A lamp whose light casts shadows.
#[derive(Component)]
pub struct ShadowCasting;

/// Every lamp that casts shadows casts them while the player's video preferences draw shadows.
pub(super) fn cast_lamp_shadows(
    video: Res<VideoPreferences>,
    mut lamps: Query<&mut PointLight, With<ShadowCasting>>,
) {
    let wanted = video.shadows != ShadowQuality::Off;
    for mut lamp in &mut lamps {
        if lamp.shadow_maps_enabled != wanted {
            lamp.shadow_maps_enabled = wanted;
        }
    }
}

/// The shadow maps as wide as the player's video preferences draw shadows: the narrowest where
/// they draw none, as the GPU keeps a map of each kind whether or not any light casts into it.
pub(super) fn size_shadow_maps(
    video: Res<VideoPreferences>,
    mut sun: ResMut<DirectionalLightShadowMap>,
    mut lamps: ResMut<PointLightShadowMap>,
) {
    let (sun_side, lamp_side) = match video.shadows {
        ShadowQuality::Off => (UNCAST_MAP, UNCAST_MAP),
        ShadowQuality::Low | ShadowQuality::High => {
            (super::SHADOW_MAP, PointLightShadowMap::default().size)
        }
    };
    if sun.size != sun_side {
        sun.size = sun_side;
    }
    if lamps.size != lamp_side {
        lamps.size = lamp_side;
    }
}

/// The width in texels of a shadow map no light casts into.
const UNCAST_MAP: usize = 1;

/// How brightly a lamp's light shines: `full` at its brightest, `flicker` of that coming and
/// going, `phase` into its wave.
#[derive(Component, Clone, Copy, Debug, PartialEq)]
pub struct Shine {
    pub full: f32,
    pub flicker: f32,
    pub phase: f32,
}

/// Every lamp shines as brightly as its flicker has it this moment, dimmed as far as it or what
/// holds it has faded.
pub(super) fn shine(
    time: Res<Time>,
    mut lights: Query<(Entity, &Shine, &mut PointLight)>,
    opacities: Query<&Opacity>,
    holders: Query<&ChildOf>,
) {
    let now = Seconds(time.elapsed_secs());
    for (entity, shine, mut light) in &mut lights {
        let t = now.0 * 7.0 + shine.phase;
        let wave =
            (t.sin() * 0.5 + (t * 2.3 + 1.7).sin() * 0.3 + (t * 5.1).sin() * 0.2) * 0.5 + 0.5;
        let shown = Opacity::inherited(entity, &opacities, &holders);
        let intensity = shine.full * (1.0 - shine.flicker * wave) * shown;
        if light.intensity != intensity {
            light.intensity = intensity;
        }
    }
}

/// The cascades `quality` asks for out to `reach`: at the highest a fine one near the camera, and
/// past it as many more as reach the rest without outgrowing one another; otherwise one alone,
/// reaching no farther than close by.
fn shadow_cascades(quality: ShadowQuality, reach: ShadowReach) -> CascadeShadowConfig {
    let (reach, most) = match quality {
        ShadowQuality::High => (reach.0.0, MAX_CASCADES_PER_LIGHT),
        ShadowQuality::Low | ShadowQuality::Off => (reach.0.0.min(CLOSE_REACH.0), 1),
    };
    let near = (reach * NEAR_SHARE).min(NEAR_REACH.0);
    let past_near = ((reach / near).ln() / CASCADE_GROWTH.ln()).ceil() as usize;
    CascadeShadowConfigBuilder {
        num_cascades: (1 + past_near).clamp(most.min(2), most),
        maximum_distance: reach as f32,
        first_cascade_far_bound: near as f32,
        ..default()
    }
    .build()
}

/// Points round the rim of a view, in normalized device coordinates.
fn rim() -> impl Iterator<Item = Vec2> {
    (0..RIM_RAYS).flat_map(|nth| {
        let along = nth as f32 / RIM_RAYS as f32 * 2.0 - 1.0;
        [
            Vec2::new(along, 1.0),
            Vec2::new(1.0, -along),
            Vec2::new(-along, -1.0),
            Vec2::new(-1.0, along),
        ]
    })
}

/// The ray from a camera with `clip_from_view` at `eye` through `ndc` of its view.
fn ray_through(clip_from_view: Mat4, eye: &GlobalTransform, ndc: Vec2) -> Option<Ray3d> {
    let view_from_clip = clip_from_view.inverse();
    let near = view_from_clip.project_point3(ndc.extend(1.0));
    let far = view_from_clip.project_point3(ndc.extend(f32::EPSILON));
    let direction = Dir3::new(eye.affine().transform_vector3(far - near)).ok()?;
    Some(Ray3d::new(eye.transform_point(near), direction))
}
