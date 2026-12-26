//! The sky over the world and the daylight it stands in: an atmosphere scattering the sun's and
//! the moon's light, which paints the sky, blues the distance, reddens a low sun and lights
//! everything from above, as moist as the weather makes the air, or the dark of a cave or a
//! stage; the air the sun's shafts show in, and how an area's authored sun and ambient light
//! turn with the hour of a day cycle and dim under cloud, the full moon standing opposite the
//! sun and the eye opening to the dark.

use std::f32::consts::PI;

use bevy::asset::RenderAssetUsages;
use bevy::image::ImageSampler;
use bevy::light::atmosphere::{Falloff, PhaseFunction, ScatteringMedium, ScatteringTerm};
use bevy::light::{
    Atmosphere, AtmosphereEnvironmentMapLight, EnvironmentMapLight, FogVolume,
    GeneratedEnvironmentMapLight,
};
use bevy::pbr::AtmosphereSettings;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::sky_picture::{Repainted, SkyPicture};
use super::{DRAWN_FRAMES_AFTER, RenderProgress, SIGHT_LENGTHS, clouds, lights};
use crate::core::math::{Rect, Rgb, smoothstep};
use crate::core::render::Look;
use crate::core::render::RenderOrigin;
use crate::core::units::{Degrees, HourOfDay, Meters, Stops};

/// How high the air stands over the ground, which every height below is a share of.
const AIR_HEIGHT: f32 = 100_000.0;
/// What the gas of the air scatters of each colour a metre, thinning by a factor of e every
/// `GAS_THINS` metres up: the blue of the sky and of the distance (Hillaire 2020, as below).
const GAS_SCATTERS: Vec3 = Vec3::new(5.802e-6, 13.558e-6, 33.1e-6);
const GAS_THINS: f32 = 8_000.0;
/// What the dust and droplets of a clear day scatter and swallow a metre, alike of every
/// colour and mostly onward the way the light was going: the white of the horizon and the glow
/// round the sun.
const DUST_SCATTERS: f32 = 3.996e-6;
const DUST_SWALLOWS: f32 = 0.444e-6;
const DUST_THINS: f32 = 1_200.0;
/// The highest over the air's floor the sky is worked out from, in the air's metres: within the
/// hazy air the dust lies in, the sky is the one its ground sees, and over it the day's blue
/// deepens toward the black of the space round a round world, which a flat world drawn far back
/// over has none of. An eye drawn back higher sees the sky as from here.
pub(super) const SKY_SEEN_FROM: f32 = DUST_THINS;
/// How finely the shafts' air's shape is drawn across its box and up it, and how much of the
/// box's width it thins out over at each side.
const AIR_SHAPE_ACROSS: u32 = 32;
const AIR_SHAPE_UP: u32 = 16;
const AIR_SIDES: f32 = 0.25;
const DUST_ONWARD: f32 = 0.8;
/// What the ozone swallows of each colour a metre where it lies thickest, `OZONE_HIGH` up, in a
/// layer `OZONE_DEEP` deep: the blue the zenith keeps through twilight.
const OZONE_SWALLOWS: Vec3 = Vec3::new(0.650e-6, 1.881e-6, 0.085e-6);
const OZONE_HIGH: f32 = 25_000.0;
const OZONE_DEEP: f32 = 30_000.0;
/// How many steps the GPU tells the air's medium apart by, both up through it and round the
/// way its light is thrown.
const MEDIUM_STEPS: u32 = 256;
/// How many steps the air's moisture is told apart by: the GPU makes the air's medium anew
/// whenever it changes, so it follows the weather in steps, each too small to see.
const MOISTURE_STEPS: f32 = 16.0;
/// How many stretches a light's way down through the air is summed over.
const AIR_STEPS: u32 = 48;
/// How many ways up from the horizon the air tells a shader how much of itself a light from
/// beyond it crosses, each climbing the square of its share of the way to straight up, so they
/// crowd toward the horizon, where the air it crosses changes fastest.
pub const AIR_WAYS: usize = 16;
/// How bright the eye takes each colour of a light for.
const LUMINANCE: Vec3 = Vec3::new(0.2126, 0.7152, 0.0722);
/// How many pixels across each face of the map of the sky's light is: the sky is a smooth
/// gradient, and the light it sheds on a matte face smoother still.
const SKY_MAP: u32 = 32;
/// How far a sun turns, how much of its strength it gains or loses, and how many metres of air
/// the eye climbs, the air thinning by half a percent over them where it thins the fastest,
/// before the sky's light is taken to have changed while they are still changing.
const SUN_TURNED: Degrees = Degrees(0.1);
const SUN_BRIGHTENED: f32 = 0.005;
const AIR_CLIMBED: f32 = 6.0;
/// How many frames work that follows the sky is done for before it may rest: the frames its
/// pictures take to reach the GPU and be drawn into, once nothing is compiling.
const SKY_WARMED: u8 = DRAWN_FRAMES_AFTER as u8 + 2;
/// How many frames a sky must have held still before work off by little is done again: an eye on
/// the move climbs in the small steps its height is told in, and holds each for a few frames
/// without having come to rest.
const SKY_RESTED: u8 = 30;

/// How the air over the world looks, and how it and the sun light it through the day.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct SkyLook {
    /// How many metres of air a metre of the world stands for.
    ///
    /// Enough that the sky's horizon shows its haze band from the heights the camera stands at, and
    /// no more, so what stands near keeps its own colour.
    #[schemars(transform = crate::core::content::SchemaMark::Explained.with(true))]
    pub air_per_metre: f32,
    /// How much dust dry air holds, of an Earth's on a clear day: the haze that whitens the
    /// horizon and glows round the sun.
    pub dust: f32,
    /// The colour of the land past the world's edge, which the far air stands over.
    pub far_ground: Rgb,
    /// How moist cloud of no water at all leaves the air, of saturated.
    #[schemars(transform = crate::core::content::SchemaMark::Explained.with(true))]
    pub moisture_of_cloud: f32,
    /// How much the sky lights everything from above, of the atmosphere's own brightness.
    pub sky_light: f32,
    /// How many degrees across the sun's and the moon's discs are.
    pub sun_size: Degrees,
    /// How many degrees across the moon's disc is.
    pub moon_size: Degrees,
    /// The full moon's light, and how much of the sun's it sheds.
    pub moonlight: Rgb,
    /// How much light the full moon sheds, of the sun's.
    pub moon_share: f32,
    /// How many stops the eye opens for every stop the light falls, and how many at the most.
    pub adapting: f32,
    pub most_adapted: Stops,
    /// The sun's elevation above which the night has not begun to fall, and below which it is
    /// full.
    pub dusk_begins: Degrees,
    /// How low the sun stands once the night is full.
    pub night_falls: Degrees,
    /// How much of an area's ambient light the night leaves it, and how much of it the thickest
    /// cloud takes, each from 0 to 1.
    pub night_ambient: f32,
    /// How much of an area's ambient light the thickest cloud takes, from 0 to 1.
    pub cloud_dimming: f32,
}

/// What stands over an area: the air its sun lights, blue by day, or the dark of a cave or a
/// stage, which no sun lights however it shines below.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Sky {
    #[default]
    Air,
    Dark,
}

impl Sky {
    pub fn is_air(&self) -> bool {
        *self == Sky::Air
    }
}

/// Lets `camera` be lit by `sky`: the air's light shed from above, or none from the dark. The
/// camera keeps the means to work that light out for as long as it lives and only its strength
/// changes from sky to sky, since making them anew fills the GPU's command memory with the work
/// of making them, which it keeps for good.
pub fn show(world: &mut World, camera: Entity, sky: Sky) {
    let Some(look) = world.get_resource::<Look>().map(|look| look.sky) else {
        return;
    };
    let intensity = match sky {
        Sky::Air => look.sky_light,
        Sky::Dark => 0.0,
    };
    let Ok(mut camera) = world.get_entity_mut(camera) else {
        return;
    };
    if !camera.contains::<AtmosphereEnvironmentMapLight>() {
        camera.insert((
            AtmosphereEnvironmentMapLight {
                size: UVec2::splat(SKY_MAP),
                intensity,
                ..default()
            },
            SkyLight::default(),
        ));
    }
    if let Some(mut light) = camera.get_mut::<EnvironmentMapLight>()
        && light.intensity != intensity
    {
        light.intensity = intensity;
    }
}

/// How the camera that works the air's own light out round an eye works it out: the sky as it
/// shows from there, and how much of a light from beyond the air gets through it to each height,
/// but none of the air between the eye and the world, which a [`FlatAir`](super::air::FlatAir)
/// camera gathers along the level ground itself.
pub fn round_air() -> AtmosphereSettings {
    AtmosphereSettings {
        aerial_view_lut_size: UVec3::ONE,
        aerial_view_lut_samples: 1,
        ..default()
    }
}

/// A light shining on the air from beyond it, which the air's own light is worked out under: a
/// sun or a moon as it stands above the air, where the world is lit by it as it lands.
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct AirLight;

/// Works the sky's light on each camera out anew only when the sky it is filtered from has been
/// drawn anew: the light is the picture of the air a sky's camera draws, filtered, and the filter
/// reads the picture the frame before drew, so a camera's light is filtered the frame after a
/// sky's camera drew, and while the world is still being drawn whole.
pub(super) fn rest_sky_light(
    mut commands: Commands,
    mut cameras: Query<SkyLit, With<EnvironmentMapLight>>,
    skies: Query<&Camera, With<AtmosphereSettings>>,
    mut drawn_before: Local<bool>,
    progress: Option<Res<RenderProgress>>,
) {
    let Some(progress) = progress else {
        return;
    };
    let drawing = progress.settled();
    let sky_drawn = std::mem::replace(
        &mut *drawn_before,
        skies.iter().any(|camera| camera.is_active),
    );
    for (camera, mut light, filtering) in &mut cameras {
        light.warmth = warmed(light.warmth, drawing);
        let stale = light.warmth < SKY_WARMED || sky_drawn;
        match (stale, filtering) {
            (true, None) => {
                if let Some(source) = light.source.clone() {
                    commands.entity(camera).insert(source);
                }
            }
            (false, Some(source)) => {
                light.source.get_or_insert_with(|| source.clone());
                commands
                    .entity(camera)
                    .remove::<GeneratedEnvironmentMapLight>();
            }
            _ => {}
        }
    }
}

/// Has each sky's camera draw only on a frame when what it shows has changed by as much as it
/// shows: the air it works out round the eye, under its suns, and whatever is painted over it.
/// What it last drew stands meanwhile, for the eyes that see through its air
/// ([`FlatAir`](super::air::FlatAir)) and the waters and fogs that read its picture.
pub(super) fn rest_sky_cameras(
    mut cameras: Query<SkyCameraSeen, With<SkyPicture>>,
    suns: Query<(&DirectionalLight, &GlobalTransform), With<AirLight>>,
    airs: Query<(Entity, Ref<Atmosphere>, &GlobalTransform)>,
    mut media: MessageReader<AssetEvent<ScatteringMedium>>,
    progress: Option<Res<RenderProgress>>,
) {
    let Some(progress) = progress else {
        return;
    };
    let drawing = progress.settled();
    let remade = media.read().count() > 0 || airs.iter().any(|(_, air, _)| air.is_changed());
    for (mut camera, eye, mut rest, repainted) in &mut cameras {
        let now = SkySeen {
            shed: Shedding::seen_from(eye.translation(), &suns, &airs),
            airs: airs
                .iter()
                .map(|(_, _, placed)| placed.translation())
                .collect(),
            repainted: repainted.copied().unwrap_or_default(),
        };
        if remade {
            rest.0.forget();
        }
        let due = rest.0.due(now, drawing, SkySeen::far_from);
        if camera.is_active != due {
            camera.is_active = due;
        }
    }
}

/// Work that follows a sky which is always moving a little, done again only when the sky has
/// changed by as much as the work shows: at once when it is far from the sky the work last
/// followed, and when it is off by little once it has held still for `SKY_RESTED` frames, so work
/// on a sky at rest follows exactly that sky. While the world is still being drawn whole, and for
/// `SKY_WARMED` frames after, it is done every frame, as what it reads may not have reached the
/// GPU yet.
pub(crate) struct SkyRest<T> {
    warmth: u8,
    seen: Option<T>,
    rested: u8,
    followed: Option<T>,
}

impl<T> Default for SkyRest<T> {
    fn default() -> Self {
        Self {
            warmth: 0,
            seen: None,
            rested: 0,
            followed: None,
        }
    }
}

impl<T: Clone + PartialEq> SkyRest<T> {
    /// Notes the sky as it stands this frame, `drawing` whether the world is drawn whole with
    /// nothing compiling, and tells whether the work is due, `far` telling whether two skies are
    /// far apart.
    pub(crate) fn due(&mut self, now: T, drawing: bool, far: impl Fn(&T, &T) -> bool) -> bool {
        self.warmth = warmed(self.warmth, drawing);
        self.rested = if self.seen.as_ref() == Some(&now) {
            self.rested.saturating_add(1)
        } else {
            0
        };
        let due = self.warmth < SKY_WARMED
            || self.followed.as_ref().is_none_or(|followed| {
                far(&now, followed) || (now != *followed && self.rested >= SKY_RESTED)
            });
        if due {
            self.followed = Some(now.clone());
        }
        self.seen = Some(now);
        due
    }

    /// Forgets the sky the work last followed, so it is done again.
    pub(crate) fn forget(&mut self) {
        self.followed = None;
    }
}

/// Whether two ways a light shines from lie apart by as much as the sky's light takes for a
/// change.
pub(crate) fn turned_apart(a: Vec3, b: Vec3) -> bool {
    a.dot(b) < SUN_TURNED.radians().0.cos()
}

/// Whether two lights' strengths differ by as much as the sky's light takes for a change.
pub(crate) fn brightened_apart(a: Vec3, b: Vec3) -> bool {
    (a - b).abs().max_element() > SUN_BRIGHTENED * a.max(b).max_element()
}

/// How many frames running the world has been drawn whole with nothing compiling, `was` before
/// this one, up to `SKY_WARMED`: once warmed, a frame that compiles leaves it warmed.
fn warmed(was: u8, drawing: bool) -> u8 {
    match drawing {
        true => was.saturating_add(1),
        false if was < SKY_WARMED => 0,
        false => was,
    }
}

/// Where the game stands in its day: at a fixed hour that never moves, so an area's light stands
/// as authored, or at an hour of a cycle that turns through day and night.
#[derive(Resource, Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, Default, PartialEq)]
pub enum Daylight {
    #[default]
    Fixed,
    Hour(HourOfDay),
}

impl Daylight {
    /// The hour as a share of the day, for a shader; noon when fixed.
    pub fn share(self) -> f32 {
        match self {
            Daylight::Fixed => 0.5,
            Daylight::Hour(hour) => hour.share(),
        }
    }
}

/// A sun or a moon as it shines at some hour: where it stands and how.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SunLight {
    pub elevation: Degrees,
    pub azimuth: Degrees,
    pub color: Color,
    pub illuminance: f32,
}

impl SunLight {
    /// Whether this light has turned or changed its strength from `other` by as much as the
    /// sky's light takes for a change: what follows a light that is always moving redoes its
    /// work only then.
    pub fn far_from(&self, other: &SunLight) -> bool {
        let shed = |light: &SunLight| {
            (
                lights::toward(light.elevation, light.azimuth),
                light.color.to_linear().to_vec3() * light.illuminance,
            )
        };
        shed_apart(shed(self), shed(other))
    }
}

/// The air over the world under `sky`: an Earth's atmosphere whose dust scatters the light
/// `scattering` times as much as dry air's, the water in moist air scattering it white and
/// hazing the horizon the more it holds, scaled down so the world's few kilometres stretch over
/// enough air to haze, over a far ground of the look's colour; or over the dark, an air that
/// scatters nothing over a black ground.
pub fn atmosphere(
    media: &mut Assets<ScatteringMedium>,
    sky: Sky,
    scattering: f32,
    look: &SkyLook,
) -> impl Bundle {
    let mut atmosphere = Atmosphere::earth(media.add(medium(sky, scattering, look)));
    atmosphere.outer_radius = atmosphere.inner_radius + AIR_HEIGHT;
    atmosphere.ground_albedo = match sky {
        Sky::Air => look.far_ground.color().to_linear().to_vec3(),
        Sky::Dark => Vec3::ZERO,
    };
    let scale = 1.0 / look.air_per_metre;
    (
        Transform {
            translation: -Vec3::Y * atmosphere.inner_radius * scale,
            scale: Vec3::splat(scale),
            ..default()
        },
        atmosphere,
        Moistened(scattering),
    )
}

/// The lights of a sky as they shine at some hour: its sun, and where the day turns the full
/// moon, which always stands opposite it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SkyLights {
    pub sun: SunLight,
    pub moon: Option<SunLight>,
}

impl SkyLights {
    /// The lights of an area whose authored sun stands `noon_elevation` high at `noon_azimuth`
    /// in `color`, as they shine above the air at `daylight` under `clouds` holding `water`.
    pub fn at(
        daylight: Daylight,
        noon_elevation: Degrees,
        noon_azimuth: Degrees,
        color: Color,
        clouds: f32,
        water: f32,
        look: &Look,
    ) -> SkyLights {
        let sun = sun_at(
            daylight,
            noon_elevation,
            noon_azimuth,
            color,
            clouds,
            water,
            look,
        );
        SkyLights {
            sun,
            moon: match daylight {
                Daylight::Fixed => None,
                Daylight::Hour(_) => Some(moon_of(sun, clouds, water, look)),
            },
        }
    }

    /// These lights as they reach a point `height` over the air's floor through `air`.
    pub fn landed(&self, air: &SkyAir, height: Meters, look: &SkyLook) -> SkyLights {
        SkyLights {
            sun: air.landed(self.sun, look.sun_size, height),
            moon: self
                .moon
                .map(|moon| air.landed(moon, look.moon_size, height)),
        }
    }

    /// Whether the sun is the stronger of these lights: of the lights as they have landed, the
    /// stronger casts the world's shadows.
    pub fn sun_stronger(&self) -> bool {
        self.moon
            .is_none_or(|moon| self.sun.illuminance >= moon.illuminance)
    }

    /// The stronger of these lights.
    pub fn stronger(&self) -> SunLight {
        self.caster(self.sun_stronger()).0
    }

    /// The sun when `sun_casts`, or else the moon, and the other of the two.
    pub fn caster(&self, sun_casts: bool) -> (SunLight, Option<SunLight>) {
        match (sun_casts, self.moon) {
            (false, Some(moon)) => (moon, Some(self.sun)),
            _ => (self.sun, self.moon),
        }
    }

    /// Every one of these lights.
    pub fn all(&self) -> impl Iterator<Item = SunLight> {
        std::iter::once(self.sun).chain(self.moon)
    }
}

/// The air as a light crosses it on its way down to the world.
pub struct SkyAir {
    medium: ScatteringMedium,
    floor: f32,
    per_metre: f32,
}

impl SkyAir {
    /// The air under `sky`, scattering the light `scattering` times as much as dry air's dust.
    pub fn new(sky: Sky, scattering: f32, look: &SkyLook) -> SkyAir {
        SkyAir {
            medium: medium(sky, scattering, look),
            floor: Atmosphere::earth(Handle::default()).inner_radius,
            per_metre: look.air_per_metre,
        }
    }

    /// `light` as it reaches a point `height` over the air's floor, its disc `disc` across:
    /// dimmed and reddened by the air it crossed, the more the lower it stands, and gone once
    /// the ground has hidden all of its disc.
    pub fn landed(&self, light: SunLight, disc: Degrees, height: Meters) -> SunLight {
        let from = self.from(height);
        let horizon = -(self.floor / from).clamp(-1.0, 1.0).acos();
        let elevation = light.elevation.radians().0;
        let across = disc.radians().0.max(f32::EPSILON);
        let showing = ((elevation - horizon) / across + 0.5).clamp(0.0, 1.0);
        // A light the ground hides is coloured as one just clear of the horizon.
        let through = self.through(from, elevation.max(horizon + 1e-4));
        let kept = through.dot(LUMINANCE);
        let color = light.color.to_linear().to_vec3() * through / kept.max(f32::EPSILON);
        SunLight {
            color: Color::linear_rgb(color.x, color.y, color.z),
            illuminance: light.illuminance * kept * showing,
            ..light
        }
    }

    /// How much air a light from beyond it crosses down to a point `height` over the air's
    /// floor, for each colour, along each of `AIR_WAYS` ways up from the horizon.
    pub fn crossed_to(&self, height: Meters) -> [Vec3; AIR_WAYS] {
        let from = self.from(height);
        std::array::from_fn(|way| {
            let up = (way as f32 / (AIR_WAYS - 1) as f32).powi(2);
            self.crossed(from, up.asin())
        })
    }

    fn from(&self, height: Meters) -> f32 {
        self.floor + (height.0 as f32 * self.per_metre).max(1.0)
    }

    /// How much of each colour of a light standing `elevation` radians over the horizon
    /// crosses the air down to `from` metres from the middle of the world it lies round.
    fn through(&self, from: f32, elevation: f32) -> Vec3 {
        (-self.crossed(from, elevation)).exp()
    }

    fn crossed(&self, from: f32, elevation: f32) -> Vec3 {
        let up = elevation.sin();
        let top = self.floor + AIR_HEIGHT;
        let way = -from * up + (from * from * (up * up - 1.0) + top * top).max(0.0).sqrt();
        let mut crossed = Vec3::ZERO;
        for step in 0..AIR_STEPS {
            // Finer steps near the ground, where the air is thick.
            let (near, far) = (
                (step as f32 / AIR_STEPS as f32).powi(2) * way,
                ((step + 1) as f32 / AIR_STEPS as f32).powi(2) * way,
            );
            let along = (near + far) / 2.0;
            let high = (from * from + along * along + 2.0 * from * along * up).sqrt() - self.floor;
            let share = 1.0 - high / AIR_HEIGHT;
            for term in &self.medium.terms {
                crossed +=
                    (term.absorption + term.scattering) * term.falloff.sample(share) * (far - near);
            }
        }
        crossed
    }
}

/// How moist the air's medium is made for air as moist as `humidity`.
pub fn stepped_humidity(humidity: f32) -> f32 {
    (humidity.clamp(0.0, 1.0) * MOISTURE_STEPS).round() / MOISTURE_STEPS
}

/// Has the air of `atmosphere` scatter the light `scattering` times as much as dry air's dust,
/// when it doesn't already.
pub fn moisten(world: &mut World, atmosphere: Entity, sky: Sky, scattering: f32, look: &SkyLook) {
    let Some(mut moistened) = world.get_mut::<Moistened>(atmosphere) else {
        return;
    };
    if moistened.0 == scattering {
        return;
    }
    moistened.0 = scattering;
    let Some(handle) = world
        .get::<Atmosphere>(atmosphere)
        .map(|air| air.medium.clone())
    else {
        return;
    };
    if let Some(mut held) = world
        .resource_mut::<Assets<ScatteringMedium>>()
        .get_mut(&handle)
    {
        *held = medium(sky, scattering, look);
    }
}

/// The low air the sun's light shafts show in, as thick as `density`, standing `height` deep over
/// the ground `ground` high, over `within`, in `shape`. The shafts' air lets the sun's light in but
/// no light of the sky's, so a long way through it would only darken what lies behind: it stands
/// only round the eye.
pub fn air(
    within: Rect<Meters>,
    ground: Meters,
    height: Meters,
    density: f32,
    shape: &AirShape,
    origin: &RenderOrigin,
) -> (FogVolume, Transform) {
    let center = within.center();
    (
        FogVolume {
            density_factor: density,
            density_texture: Some(shape.0.clone()),
            absorption: 0.1,
            scattering: 0.3,
            scattering_asymmetry: 0.7,
            ..default()
        },
        Transform::from_translation(origin.world_point(center, Meters(ground.0 + height.0 / 2.0)))
            .with_scale(Vec3::new(
                within.size.width.max(f64::EPSILON) as f32,
                height.0.max(f64::EPSILON) as f32,
                within.size.height.max(f64::EPSILON) as f32,
            )),
    )
}

/// How the shafts' air lies within its box: thickest on the ground and thinning upward as a bank
/// of fog does, to nothing at the box's top, and thinning out toward its sides, so no face of the
/// box shows as an edge where the air ends.
#[derive(Resource)]
pub struct AirShape(pub Handle<Image>);

impl FromWorld for AirShape {
    fn from_world(world: &mut World) -> AirShape {
        let [across, up] = [AIR_SHAPE_ACROSS, AIR_SHAPE_UP];
        let share = |index: u32, count: u32| (index as f32 + 0.5) / count as f32;
        let side = |at: f32| smoothstep(0.0, AIR_SIDES, at) * smoothstep(0.0, AIR_SIDES, 1.0 - at);
        let top = (-SIGHT_LENGTHS).exp();
        let mut data = Vec::with_capacity((across * across * up) as usize);
        for z in 0..across {
            for y in 0..up {
                let fall = ((-SIGHT_LENGTHS * share(y, up)).exp() - top) / (1.0 - top);
                for x in 0..across {
                    let thick = fall * side(share(x, across)) * side(share(z, across));
                    data.push((thick.clamp(0.0, 1.0) * 255.0).round() as u8);
                }
            }
        }
        let mut image = Image::new(
            Extent3d {
                width: across,
                height: up,
                depth_or_array_layers: across,
            },
            TextureDimension::D3,
            data,
            TextureFormat::R8Unorm,
            RenderAssetUsages::RENDER_WORLD,
        );
        image.sampler = ImageSampler::linear();
        AirShape(world.resource_mut::<Assets<Image>>().add(image))
    }
}

/// How moist the air of an area is under `clouds` holding `water`, 0 dry to 1 saturated: the
/// more water the sky holds, the more the air does, and cloud of any kind means some.
pub fn humidity(clouds: f32, water: f32, look: &SkyLook) -> f32 {
    let dry = look.moisture_of_cloud;
    (clouds * (dry + (1.0 - dry) * water)).clamp(0.0, 1.0)
}

/// An area's authored sun as it shines above the air at `daylight`, under `clouds` holding
/// `water`: fixed, as written; at an hour, climbing from the east over the morning to its
/// authored noon height and bearing, setting over the evening and going on round under the
/// world. The air it shines through dims and reddens it on the way down ([`SkyAir::landed`]).
pub fn sun_at(
    daylight: Daylight,
    noon_elevation: Degrees,
    noon_azimuth: Degrees,
    color: Color,
    clouds: f32,
    water: f32,
    look: &Look,
) -> SunLight {
    let clouded = clouded(clouds, water, look);
    let sun_lux = look.light.sun_lux;
    match daylight {
        Daylight::Fixed => SunLight {
            elevation: noon_elevation,
            azimuth: noon_azimuth,
            color,
            illuminance: sun_lux * clouded,
        },
        Daylight::Hour(hour) => {
            let (elevation, azimuth) = orbit(noon_elevation, noon_azimuth, hour);
            SunLight {
                elevation,
                azimuth,
                color,
                illuminance: sun_lux * clouded,
            }
        }
    }
}

/// Where a sun standing `noon_elevation` high at `noon_azimuth` at noon stands at `hour`: on the
/// great circle through its noon place that rises due a quarter turn before its noon bearing and
/// sets a quarter turn after it, turned a twenty-fourth of the way round it each hour, as a sky
/// turns round the world.
fn orbit(noon_elevation: Degrees, noon_azimuth: Degrees, hour: HourOfDay) -> (Degrees, Degrees) {
    let noon = lights::toward(noon_elevation, noon_azimuth);
    let setting = lights::toward(Degrees(0.0), Degrees(noon_azimuth.0 + 90.0));
    let (along, across) = ((hour.0 - 12.0) / 12.0 * PI).sin_cos();
    let way = noon * across + setting * along;
    let elevation = way.y.clamp(-1.0, 1.0).asin();
    let azimuth = way.x.atan2(-way.z);
    (
        Degrees(elevation.to_degrees()),
        Degrees(azimuth.to_degrees().rem_euclid(360.0)),
    )
}

/// How the sky has turned at `daylight` over an area whose sun stands `noon_elevation` high at
/// `noon_azimuth` at noon: what carries a way of the world to the way of the sky's own it looks
/// along. The sky turns with its sun, about the pole of the sun's orbit, and stands as at noon
/// where the light stands fixed.
pub fn sky_turn(daylight: Daylight, noon_elevation: Degrees, noon_azimuth: Degrees) -> Mat3 {
    match daylight {
        Daylight::Fixed => Mat3::IDENTITY,
        Daylight::Hour(hour) => {
            let noon = lights::toward(noon_elevation, noon_azimuth);
            let setting = lights::toward(Degrees(0.0), Degrees(noon_azimuth.0 + 90.0));
            Mat3::from_axis_angle(
                noon.cross(setting).normalize(),
                -(hour.0 - 12.0) / 12.0 * PI,
            )
        }
    }
}

/// The moon as it shines above the air while `sun` shines, under `clouds` holding `water`:
/// always full, standing opposite the sun.
pub fn moon_of(sun: SunLight, clouds: f32, water: f32, look: &Look) -> SunLight {
    SunLight {
        elevation: Degrees(-sun.elevation.0),
        azimuth: Degrees((sun.azimuth.0 + 180.0).rem_euclid(360.0)),
        color: look.sky.moonlight.color(),
        illuminance: look.light.sun_lux * look.sky.moon_share * clouded(clouds, water, look),
    }
}

/// How far into the night the sky is under `sun`, 0 while any daylight lingers to 1 once the
/// stars are all out; never night when the light stands fixed.
pub fn night(daylight: Daylight, sun: SunLight, look: &SkyLook) -> f32 {
    match daylight {
        Daylight::Fixed => 0.0,
        Daylight::Hour(_) => smoothstep(look.dusk_begins.0, look.night_falls.0, sun.elevation.0),
    }
}

/// How much wider the eye opens at `daylight` under the lights `landed` on the ground, as an eye
/// opens to the dusk and the night: by `adapting` for every stop the light falls, the sky dimming
/// too as the lights stand lower, up to `most_adapted`; never under a fixed light, which stands
/// as authored.
pub fn adaptation(
    daylight: Daylight,
    landed: impl Iterator<Item = SunLight>,
    look: &Look,
) -> Stops {
    match daylight {
        Daylight::Fixed => Stops(0.0),
        Daylight::Hour(_) => {
            let strength: f32 = landed
                .map(|light| {
                    let height = light.elevation.radians().0.sin().max(0.0).sqrt();
                    light.illuminance / look.light.sun_lux * (0.3 + 0.7 * height)
                })
                .sum();
            let opened = -strength.max(1e-3).log2() * look.sky.adapting;
            Stops(opened.clamp(0.0, look.sky.most_adapted.0))
        }
    }
}

/// How much of the sun's light reaches the ground through `clouds` holding `water`.
pub fn clouded(clouds: f32, water: f32, look: &Look) -> f32 {
    1.0 - clouds::shade(water, &look.clouds) * clouds
}

/// How much of its authored brightness an area's ambient light keeps with its sun at
/// `elevation` (none for an area without one) and under `clouds` holding `water`: the sky's light
/// dims under cloud less than the sun's does, scattered through it rather than stopped.
pub fn ambient_at(
    daylight: Daylight,
    elevation: Option<Degrees>,
    clouds: f32,
    water: f32,
    look: &Look,
) -> f32 {
    let night = look.sky.night_ambient;
    daytime(daylight, elevation, &look.sky).map_or(1.0, |lit| night + (1.0 - night) * lit)
        * (1.0 - look.sky.cloud_dimming * clouds::shade(water, &look.clouds) * clouds)
}

/// How far into the day a sun at `elevation` is, 0 once the night has fallen and 1 before dusk
/// begins, or nothing when the light stands fixed or there is no sun to move.
fn daytime(daylight: Daylight, elevation: Option<Degrees>, look: &SkyLook) -> Option<f32> {
    match (daylight, elevation) {
        (Daylight::Hour(_), Some(elevation)) => Some(smoothstep(
            look.night_falls.0,
            look.dusk_begins.0,
            elevation.0,
        )),
        _ => None,
    }
}

/// What the air under `sky` is made of: the gas, the dust with the droplets of air scattering
/// `scattering` times as much as dry air's, and the ozone, each thinning with height as it does
/// over an Earth; nothing under the dark.
fn medium(sky: Sky, scattering: f32, look: &SkyLook) -> ScatteringMedium {
    let terms = match sky {
        Sky::Dark => Vec::new(),
        Sky::Air => vec![
            ScatteringTerm {
                absorption: Vec3::ZERO,
                scattering: GAS_SCATTERS,
                falloff: Falloff::Exponential {
                    scale: GAS_THINS / AIR_HEIGHT,
                },
                phase: PhaseFunction::Rayleigh,
            },
            ScatteringTerm {
                absorption: Vec3::splat(DUST_SWALLOWS * look.dust),
                scattering: Vec3::splat(DUST_SCATTERS * look.dust * scattering),
                falloff: Falloff::Exponential {
                    scale: DUST_THINS / AIR_HEIGHT,
                },
                phase: PhaseFunction::Mie {
                    asymmetry: DUST_ONWARD,
                },
            },
            ScatteringTerm {
                absorption: OZONE_SWALLOWS,
                scattering: Vec3::ZERO,
                falloff: Falloff::Tent {
                    center: 1.0 - OZONE_HIGH / AIR_HEIGHT,
                    width: OZONE_DEEP / AIR_HEIGHT,
                },
                phase: PhaseFunction::Isotropic,
            },
        ],
    };
    ScatteringMedium::new(MEDIUM_STEPS, MEDIUM_STEPS, terms)
}

/// How many times dry air's dust the air of an atmosphere scatters the light.
#[derive(Component, Clone, Copy, Debug, PartialEq)]
struct Moistened(f32);

/// A camera the sky lights, and whether its light is being filtered.
type SkyLit = (
    Entity,
    &'static mut SkyLight,
    Option<&'static GeneratedEnvironmentMapLight>,
);

/// A camera's sky light as it is kept: how many frames it has been worked out for with nothing
/// compiling, and the filter's source for the frames it rests.
#[derive(Component, Default)]
pub(super) struct SkyLight {
    warmth: u8,
    source: Option<GeneratedEnvironmentMapLight>,
}

/// A sky's camera, where it stands, what it last drew and how many times what is painted over
/// its sky has been painted anew.
type SkyCameraSeen = (
    &'static mut Camera,
    &'static GlobalTransform,
    &'static mut SkyCameraRest,
    Option<&'static Repainted>,
);

/// What a sky's camera drew last and what it has seen since.
#[derive(Component, Default)]
pub struct SkyCameraRest(SkyRest<SkySeen>);

/// What a sky's camera shows: the air's light where it stands, where each air stands, which its
/// air's ways are worked out from, and how many times its sky has been painted anew.
#[derive(Clone, PartialEq)]
struct SkySeen {
    shed: Shedding,
    airs: Vec<Vec3>,
    repainted: Repainted,
}

impl SkySeen {
    fn far_from(&self, other: &Self) -> bool {
        self.shed.far_from(&other.shed)
            || self.airs != other.airs
            || self.repainted != other.repainted
    }
}

/// What sheds a sky's light on an eye: every sun's way and radiance, and every air with how far
/// from its middle the eye stands, in its own metres.
#[derive(Clone, PartialEq)]
struct Shedding {
    suns: Vec<(Vec3, Vec3)>,
    airs: Vec<(Entity, f32)>,
}

impl Shedding {
    fn seen_from(
        eye: Vec3,
        suns: &Query<(&DirectionalLight, &GlobalTransform), With<AirLight>>,
        airs: &Query<(Entity, Ref<Atmosphere>, &GlobalTransform)>,
    ) -> Self {
        Self {
            suns: suns
                .iter()
                .map(|(sun, placed)| {
                    (
                        placed.forward().as_vec3(),
                        sun.color.to_linear().to_vec3() * sun.illuminance,
                    )
                })
                .collect(),
            airs: airs
                .iter()
                .map(|(air, _, placed)| {
                    (
                        air,
                        placed.affine().inverse().transform_point3(eye).length(),
                    )
                })
                .collect(),
        }
    }

    fn far_from(&self, other: &Self) -> bool {
        self.suns.len() != other.suns.len()
            || self.airs.len() != other.airs.len()
            || self
                .suns
                .iter()
                .zip(&other.suns)
                .any(|(a, b)| shed_apart(*a, *b))
            || self
                .airs
                .iter()
                .zip(&other.airs)
                .any(|(a, b)| a.0 != b.0 || (a.1 - b.1).abs() > AIR_CLIMBED)
    }
}

/// Whether two lights, each the way it lies and its radiance, differ by as much as the sky's
/// light takes for a change.
fn shed_apart(a: (Vec3, Vec3), b: (Vec3, Vec3)) -> bool {
    turned_apart(a.0, b.0) || brightened_apart(a.1, b.1)
}
