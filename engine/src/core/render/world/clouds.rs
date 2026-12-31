//! The clouds over an area: one field of cloud lying over the world at the clouds' height,
//! carried along by the wind and as thick as the cover of the weather over the ground it lies
//! over, which the sky paints the clouds from, and laid over the sun along its rays, so the ground
//! lies darker under every cloud overhead, where the light's rays carry its shadow. Some clouds
//! hold water: which, a second noise of the field says, read where the cloud lies, and the more
//! water the weather's clouds hold there, the more of them do; the darker their shadows, and the
//! rain falls from them.

use std::sync::{Arc, OnceLock};

use bevy::asset::RenderAssetUsages;
use bevy::image::{ImageAddressMode, ImageFilterMode, ImageSampler, ImageSamplerDescriptor};
use bevy::light::DirectionalLightTexture;
use bevy::math::{DVec2, DVec3};
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat, TextureUsages};
use half::f16;
use rayon::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::cloud_shadows::CloudShadows;
use crate::core::math::{Pos, smoothstep};
use crate::core::par;
use crate::core::units::{Meters, MetersPerSec};

/// How much ground one tile of the field covers, the field repeating past it.
pub const CLOUD_TILE: Meters = Meters(640.0);
/// How much ground the field's shadows reach over round an eye standing on the ground: as far as
/// the land shows them through the haze. Toward their rim they even out to the light they let
/// through together, which is all a cloud's shadow comes to that far off, and they repeat past it.
pub const SHADOW_SPAN: Meters = Meters(32_000.0);
/// How far round an eye high over the ground it looks down on the land, for every metre it stands
/// over it: past the farthest corner of the ground a view from there takes in looking down.
const SEEN_PER_HIGH: f64 = 4.0;
/// The lowest a light stands over the horizon, in degrees, for the field to cast its shadows.
pub const LOWEST_LIGHT: f32 = 2.0;
/// Texels a side of the field and of its shadows: the shadows' texels about as wide as the soft
/// rim round a real cloud's shadow, where the sun's disc is half hidden.
const SHEET: u32 = 256;
pub(super) const SHADOWS: u32 = 2048;
pub(super) const SHADOWS_FORMAT: TextureFormat = TextureFormat::R8Unorm;
/// How far the light and the clouds travel before the shadows are laid anew, as a share of the
/// ground they are laid over: well within it, so the ground never sees where they repeat.
const RELAID_SHARE: f64 = 1.0 / 32.0;
/// The least two shades differ by for the shadows to tell them apart, as their format holds them.
const SHADE_STEP: f32 = 1.0 / u8::MAX as f32;
/// Cloud cells across a tile at the coarsest; each octave doubles.
const CELLS: u32 = 4;
const OCTAVES: u32 = 3;
/// How far, in tiles, the field's noise is pushed about where it is read.
const WARP: f32 = 0.12;
/// The reads of the field every point blends: the first as the field lies, the rest each turned, scaled and carried
/// by amounts no small whole numbers relate, so they only fall in step again far past anything
/// in view, and the turns cross the rows the noise's square lattice would otherwise line its
/// clouds up in. The cloud's noise is read again as finely, and once more coarser, so clouds of
/// every size lie among each other; the broad noise is read twice, tens of tiles to a swell, and
/// thickens the cloud where it swells and thins it where it sinks, so the clouds gather in banks
/// with clear sky between, as the sky's weather does over a wide land.
const CLOUD_READS: [Read; 5] = [
    Read {
        scale: 1.0,
        turn: 0.0,
        shift: Vec2::ZERO,
    },
    Read {
        scale: 0.754_877_7,
        turn: 1.0,
        shift: Vec2::new(0.373, 0.619),
    },
    Read {
        scale: 0.371_3,
        turn: 2.2,
        shift: Vec2::new(0.211, 0.834),
    },
    Read {
        scale: 0.041_7,
        turn: 0.6,
        shift: Vec2::new(0.47, 0.113),
    },
    Read {
        scale: 0.031_48,
        turn: 1.9,
        shift: Vec2::new(0.689, 0.307),
    },
];
/// How far, in the cloud's noise, the broad noise's swells move where cloud begins.
pub const BROAD_SWING: f32 = 1.4;

/// How the clouds look: where they lie, how they drift, how much of the sun they take and how
/// they thicken with the weather.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct CloudLook {
    /// The height the field of cloud lies at.
    pub height: Meters,
    /// How high they look from the ground: the higher, the less they move as the eye does. Their
    /// shadows stay the size Height makes them.
    #[schemars(transform = crate::core::content::SchemaMark::Explained.with(true))]
    pub looks_high: Meters,
    /// How fast the clouds drift for a full wind.
    pub speed: MetersPerSec,
    /// How much of the sun a cloud takes, from fair-weather cloud to storm cloud.
    pub fair_shade: f32,
    /// How much of the sun a storm cloud takes.
    pub storm_shade: f32,
    /// How dense the field of cloud must be for cloud to form under a clear sky: the lower, the
    /// more cloud.
    #[schemars(transform = crate::core::content::SchemaMark::Explained.with(true))]
    pub clear_sky: f32,
    /// How dense the field of cloud must be for cloud to form under a full cover: the lower, the
    /// fuller.
    #[schemars(transform = crate::core::content::SchemaMark::Explained.with(true))]
    pub full_cover: f32,
    /// How gradually a cloud thickens from its edge.
    pub softness: f32,
}

impl CloudLook {
    /// Whether the clouds let as much light through everywhere under the cover `now` as under `was`,
    /// as near as their shadows tell: every place told by the most that a cover can change a shade
    /// there, which is where a cloud is thickening fastest.
    fn shades_alike(&self, was: &Arc<CloudCover>, now: &Arc<CloudCover>) -> bool {
        if Arc::ptr_eq(was, now) {
            return true;
        }
        let thickens = STEEPEST_STEP / self.softness;
        let darkest = self.fair_shade.max(self.storm_shade);
        let by_clouds = thickens * (self.full_cover - self.clear_sky).abs() * darkest;
        let by_water = thickens * WATER_EDGES * (self.storm_shade - self.fair_shade).abs();
        let [columns, rows] = was.lines_with(now);
        let mut crossings =
            (rows.iter()).flat_map(|&y| columns.iter().map(move |&x| Pos::new(x, y)));
        crossings.all(|at| {
            let (was, now) = (was.at(at), now.at(at));
            let shade = (now.clouds - was.clouds).abs() * by_clouds
                + (now.water - was.water).abs() * by_water;
            shade < SHADE_STEP
        })
    }
}

/// The one field of cloud every sky paints and every sun casts: `field`, the noise the clouds are
/// drawn from in red and the noise saying which hold water in green, each read twice and blended
/// where it is read (`read`), so it never shows where it repeats, and thresholded at the cover's
/// `edge` and the water's `water_edge`; and `shadows`, how much of the light reaches the ground
/// through it, laid along the light's rays as the light and the drift last stood. The GPU draws the
/// shadows in the frame they are laid in, before whatever the light falls on, from the noises as
/// `finely` holds them: what `field` cuts off each value would thin every cloud's shadow.
#[derive(Resource)]
pub struct CloudSheet {
    field: Handle<Image>,
    finely: Handle<Image>,
    shadows: Handle<Image>,
    reading: CloudReading,
    laid: Option<Laid>,
}

/// The field of cloud as it is read: its two noises, the cover it is thickened to over the
/// ground, how far it has drifted over the ground, and how it looks. Cheap to copy, so a job off
/// the main thread reads it as the sheet does.
#[derive(Clone)]
pub struct CloudReading {
    noise: Arc<[f32]>,
    wet: Arc<[f32]>,
    broad: Arc<[f32]>,
    cover: Arc<CloudCover>,
    drift: DVec2,
    look: CloudLook,
}

/// How much of the sky cloud covers, 0 none to 1 all of it, and how much of the cloud holds water,
/// 0 none to 1 most of it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Cover {
    pub clouds: f32,
    pub water: f32,
}

/// How cloud covers the sky over the ground: as told at the points of a grid over it, `spacing`
/// apart from `first` east and south, `columns` to a row, blended between the four round a place,
/// and past the grid as at its nearest edge. One point covers all the ground alike.
#[derive(Clone, Debug, PartialEq)]
pub struct CloudCover {
    pub first: Pos<Meters>,
    pub spacing: Meters,
    pub columns: usize,
    pub covers: Vec<Cover>,
}

impl CloudSheet {
    pub fn new(world: &mut World, look: CloudLook) -> CloudSheet {
        let reading = CloudReading::clear(look);
        let mut images = world.resource_mut::<Assets<Image>>();
        let field =
            images.add(reading.picture(TextureFormat::Rgba8Unorm, |value| [(value * 255.0) as u8]));
        let finely = images.add(reading.picture(TextureFormat::Rgba16Float, |value| {
            f16::from_f32(value).to_le_bytes()
        }));
        let shadows = images.add(shadows_picture());
        CloudSheet {
            field,
            finely,
            shadows,
            reading,
            laid: None,
        }
    }

    /// The clouds looking as `look` says from now on.
    pub fn restyle(&mut self, look: CloudLook) {
        self.reading.look = look;
    }

    pub fn look(&self) -> &CloudLook {
        &self.reading.look
    }

    /// The field as it reads now, for a job to read away from the sheet.
    pub fn reading(&self) -> CloudReading {
        self.reading.clone()
    }
    /// The field's shadows laid over a sun.
    pub fn over_sun(&self) -> DirectionalLightTexture {
        DirectionalLightTexture {
            image: self.shadows.clone(),
            tiled: true,
        }
    }

    /// How much of the light the cloud up its rays takes from `at`, 0 none to 1 all of it, `at`
    /// told from a place `origin` lies at in the field: none before any shadows are laid.
    pub fn shade_over(&self, at: Vec3, origin: DVec2) -> f32 {
        self.laid.as_ref().map_or(0.0, |laid| {
            1.0 - self.reading.lit(at, laid.light.back().as_vec3(), origin)
        })
    }

    /// The field as the sky reads it.
    pub fn field(&self) -> Handle<Image> {
        self.field.clone()
    }

    /// Thickens or thins the field's shadows as `cover` covers the ground, the field drifted
    /// `drift` over it.
    pub fn cover(&mut self, cover: CloudCover, drift: DVec2) {
        if *self.reading.cover != cover {
            self.reading.cover = Arc::new(cover);
        }
        self.reading.drift = drift;
    }

    /// Lays the field's shadows along the rays of a light standing as `light` does, told from a
    /// place `origin` lies at in the field, in tiles, and returns where the light stands to cast
    /// them. The shadows are laid anew only once the light has turned far enough to slip them a
    /// texel, or it and the clouds have travelled `RELAID_SHARE` of the ground they are laid over
    /// since, or they are to be laid over more or less of it, or the clouds changed as far as the
    /// shadows can tell. Until then the light is carried along with the clouds, so the shadows last
    /// laid fall where the clouds have drifted since.
    pub fn lay(&mut self, light: Transform, origin: DVec2) -> Transform {
        let laid = self
            .laid
            .take()
            .filter(|laid| laid.holds(light, origin, &self.reading))
            .unwrap_or_else(|| Laid {
                light,
                origin,
                look: self.reading.look,
                cover: self.reading.cover.clone(),
                shadows: Arc::new(self.reading.shadows(light, origin)),
            });
        let translation = laid.carried(origin);
        self.laid = Some(laid);
        Transform {
            translation,
            ..light
        }
    }

    /// The shadows as they were last laid, for the GPU to draw.
    pub(super) fn laid(&self) -> Option<LaidShadows> {
        self.laid.as_ref().map(|laid| LaidShadows {
            shadows: laid.shadows.clone(),
            field: self.finely.id(),
            onto: self.shadows.id(),
        })
    }
}

/// Shadows to draw: how they fall, the picture of the field they fall from and the one they are
/// drawn onto.
#[derive(Clone)]
pub(super) struct LaidShadows {
    pub shadows: Arc<CloudShadows>,
    pub field: AssetId<Image>,
    pub onto: AssetId<Image>,
}

impl CloudReading {
    /// The field under a clear sky, looking as `look` says. Its noises are the same for every
    /// reader, so they are drawn once for the whole program and shared.
    pub fn clear(look: CloudLook) -> CloudReading {
        let noises = CloudNoises::drawn();
        CloudReading {
            noise: noises.noise.clone(),
            wet: noises.wet.clone(),
            broad: noises.broad.clone(),
            cover: Arc::new(CloudCover::even(Cover::default())),
            drift: DVec2::ZERO,
            look,
        }
    }

    /// The noises the field is drawn from, each value as `held` holds it in `format`.
    fn picture<const BYTES: usize>(
        &self,
        format: TextureFormat,
        held: fn(f32) -> [u8; BYTES],
    ) -> Image {
        let noises = (self.noise.iter().zip(self.wet.iter())).zip(self.broad.iter());
        let values = noises.flat_map(|((&noise, &wet), &broad)| [noise, wet, broad, 1.0]);
        texture(SHEET, values.flat_map(held).collect(), format)
    }

    /// The field thickened as `cover` covers the ground, drifted `drift` over it.
    pub fn covering(self, cover: CloudCover, drift: DVec2) -> CloudReading {
        CloudReading {
            cover: Arc::new(cover),
            drift,
            ..self
        }
    }

    /// How cloudy the sky is at `at`, in tiles, 0 clear to 1 thick, as the sky reads the field.
    pub fn cloudiness(&self, at: DVec2) -> f32 {
        self.cloudiness_under(at, self.cover_at(at))
    }

    /// How much water the cloud at `at`, in tiles, holds, 0 none to 1 as much as a storm cloud:
    /// none where there is no cloud.
    pub fn water(&self, at: DVec2) -> f32 {
        self.water_under(at, self.cover_at(at))
    }

    /// How much water the cloud at `at`, in tiles, holds where the sky is covered as `cover` says.
    pub fn water_under(&self, at: DVec2, cover: Cover) -> f32 {
        self.cloudiness_under(at, cover) * self.held(at, cover)
    }

    fn cloudiness_under(&self, at: DVec2, cover: Cover) -> f32 {
        let edge = edge(cover.clouds, &self.look);
        smoothstep(edge, edge + self.look.softness, self.cloud_read(at))
    }

    /// How much of the water a cloud at `at`, in tiles, could hold it holds, 0 none to 1 all.
    fn held(&self, at: DVec2, cover: Cover) -> f32 {
        let edge = water_edge(cover.water);
        smoothstep(edge, edge + self.look.softness, self.wet_read(at))
    }

    /// The cover over the ground the field's point `at`, in tiles, has drifted over.
    fn cover_at(&self, at: DVec2) -> Cover {
        let ground = at * CLOUD_TILE.0 + self.drift;
        self.cover.at(Pos::new(ground.x, ground.y))
    }

    /// The height the field lies at.
    pub fn height(&self) -> Meters {
        self.look.height
    }

    /// How much of a light shining from `toward` reaches `at`, told from a place `origin` lies at
    /// in the field, in tiles.
    fn lit(&self, at: Vec3, toward: Vec3, origin: DVec2) -> f32 {
        let under = origin + self.up_the_rays(at.as_dvec3(), toward) / CLOUD_TILE.0;
        let cover = self.cover_at(under);
        let cloudy = self.cloudiness_under(under, cover);
        if cloudy <= 0.0 {
            return 1.0;
        }
        1.0 - shade(self.held(under, cover), &self.look) * cloudy
    }

    /// Where the rays of a light shining from `toward` that fall on `at` come through the field.
    fn up_the_rays(&self, at: DVec3, toward: Vec3) -> DVec2 {
        let rise = f64::from(toward.y.max(LOWEST_LIGHT.to_radians().sin()));
        (at + toward.as_dvec3() * (self.look.height.0 - at.y) / rise).xz()
    }

    /// The shadows laid along the rays of `light`, told from a place `origin` lies at in the field.
    fn shadows(&self, light: Transform, origin: DVec2) -> CloudShadows {
        let toward = light.back().as_vec3();
        let over = |across: f32, down: f32| {
            let near = light.transform_point(Vec3::new(1.0 - 2.0 * across, 2.0 * down - 1.0, 0.0));
            self.up_the_rays(near.as_dvec3(), toward)
        };
        let first = over(0.0, 0.0);
        let ground = origin * CLOUD_TILE.0 + self.drift;
        let cover = &self.cover;
        CloudShadows {
            over: first.as_vec2(),
            across: (over(1.0, 0.0) - first).as_vec2(),
            down: (over(0.0, 1.0) - first).as_vec2(),
            shades: Vec2::new(self.look.fair_shade, self.look.storm_shade),
            evened: Vec2::new(1.0 - 2.0 * EVENED_SHARE, 1.0 - EVENED_SHARE),
            cloud_tile: CLOUD_TILE.0 as f32,
            cloud_softness: self.look.softness,
            cloud_edges: cloud_edges(&self.look),
            cloud_reads: cloud_reads(origin),
            cloud_swing: BROAD_SWING,
            cover_grid: cover.told_from(Pos::new(ground.x, ground.y)),
            cover: cover.told(),
        }
    }
}

/// How far in from the shadows' rim the light they let through together stands for them, as a share
/// of the way in to their middle, having evened out to it over as much ground again: the ground that
/// passes from one repeat to the next as they are laid anew, so the repeats join, and no ground
/// shows the shadows changing as they are laid.
const EVENED_SHARE: f32 = (2.0 * RELAID_SHARE) as f32;

impl CloudCover {
    /// All the ground covered alike, as `cover` says.
    pub fn even(cover: Cover) -> CloudCover {
        CloudCover {
            first: Pos::new(0.0, 0.0),
            spacing: Meters(1.0),
            columns: 1,
            covers: vec![cover],
        }
    }

    /// Where the columns and the rows of the points of both covers lie. Each cover is blended evenly
    /// between its own, and past them as at its edge, so whatever the two differ by anywhere, they
    /// differ by as much where one of these columns crosses one of these rows.
    fn lines_with(&self, other: &CloudCover) -> [Vec<f64>; 2] {
        let lines = |first: fn(&CloudCover) -> f64, count: fn(&CloudCover) -> usize| {
            let of = |cover: &CloudCover| {
                let (first, spacing) = (first(cover), cover.spacing.0);
                (0..count(cover)).map(move |line| first + line as f64 * spacing)
            };
            let mut lines: Vec<f64> = of(self).chain(of(other)).collect();
            lines.sort_by(f64::total_cmp);
            lines.dedup();
            lines
        };
        [
            lines(|cover| cover.first.x, |cover| cover.columns),
            lines(|cover| cover.first.y, CloudCover::rows),
        ]
    }

    /// How many rows of points the grid holds.
    pub fn rows(&self) -> usize {
        self.covers.len() / self.columns
    }

    /// The grid as a shader reads it, for points told from `origin`: its first point's place in x and
    /// y, how far apart the points lie in z and how many to a row in w.
    pub fn told_from(&self, origin: Pos<Meters>) -> Vec4 {
        Vec4::new(
            (self.first.x - origin.x) as f32,
            (self.first.y - origin.y) as f32,
            self.spacing.0 as f32,
            self.columns as f32,
        )
    }

    /// The grid's points as a shader reads them: each one's cover and how much of its cloud holds
    /// water in x and y, row by row.
    pub fn told(&self) -> Vec<Vec4> {
        let told = |cover: &Cover| Vec4::new(cover.clouds, cover.water, 0.0, 0.0);
        self.covers.iter().map(told).collect()
    }

    /// The cover over the ground at `at`.
    pub fn at(&self, at: Pos<Meters>) -> Cover {
        let along = |value: f64, first: f64, points: usize| {
            let place = ((value - first) / self.spacing.0).clamp(0.0, (points - 1) as f64);
            let low = (place.floor() as usize).min(points.saturating_sub(2));
            (low, (low + 1).min(points - 1), (place - low as f64) as f32)
        };
        let (west, east, across) = along(at.x, self.first.x, self.columns);
        let (north, south, down) = along(at.y, self.first.y, self.rows());
        let point = |column: usize, row: usize| self.covers[row * self.columns + column];
        let blend = |a: Cover, b: Cover, share: f32| Cover {
            clouds: a.clouds + (b.clouds - a.clouds) * share,
            water: a.water + (b.water - a.water) * share,
        };
        blend(
            blend(point(west, north), point(east, north), across),
            blend(point(west, south), point(east, south), across),
            down,
        )
    }
}

/// How much of the sun a cloud holding `water`, 0 none to 1 as much as a storm cloud, takes.
pub fn shade(water: f32, look: &CloudLook) -> f32 {
    look.fair_shade + (look.storm_shade - look.fair_shade) * water.clamp(0.0, 1.0)
}

/// How far the clouds over an area have drifted along the ground on whatever wind has blown. The
/// server of the area carries them from where its weather's course began, and tells every client
/// how far they have come as it welcomes it; each carries them on from there by its own clock.
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq)]
pub struct CloudDrift {
    drift: Vec2,
    at: Option<f32>,
}

impl CloudDrift {
    /// Clouds that have already drifted for `seconds` on whatever wind first blows them.
    pub fn carried_for(seconds: f32) -> CloudDrift {
        CloudDrift {
            at: Some(-seconds),
            ..default()
        }
    }

    /// Clouds that have drifted `drift` by now, to be carried on from here.
    pub fn told(drift: Vec2) -> CloudDrift {
        CloudDrift { drift, at: None }
    }

    /// The drift at `seconds` into the program's run, the clouds carried on `wind` since it was
    /// last asked.
    pub fn blown(&mut self, wind: Vec2, seconds: f32, look: &CloudLook) -> Vec2 {
        let since = self.at.map_or(0.0, |at| (seconds - at).max(0.0));
        self.drift += wind * look.speed.0.0 as f32 * since;
        self.at = Some(seconds);
        self.drift
    }

    /// The drift as it was last blown.
    pub fn drift(&self) -> Vec2 {
        self.drift
    }
}

/// Where the shadows were last laid: along the rays of `light`, told from a place `origin` lies
/// at in the field, in tiles.
struct Laid {
    light: Transform,
    origin: DVec2,
    look: CloudLook,
    cover: Arc<CloudCover>,
    shadows: Arc<CloudShadows>,
}

impl Laid {
    /// Where the light the shadows were laid along stands once the clouds have drifted to where
    /// `origin` is told from, carrying the shadows along with them.
    fn carried(&self, origin: DVec2) -> Vec3 {
        let carried = ((self.origin - origin) * CLOUD_TILE.0).as_vec2();
        self.light.translation + Vec3::new(carried.x, 0.0, carried.y)
    }

    /// Whether the shadows laid here still fall true under `light` told from `origin`, from the
    /// clouds as `reading` has them.
    fn holds(&self, light: Transform, origin: DVec2, reading: &CloudReading) -> bool {
        let span = 2.0 * self.light.scale.x;
        let slip = self.look.height.0 as f32 * (lean(self.light) - lean(light)).length();
        let travelled = f64::from(self.light.translation.distance(light.translation))
            + self.origin.distance(origin) * CLOUD_TILE.0;
        self.look == reading.look
            && self.light.scale.x == light.scale.x
            && slip < span / SHADOWS as f32
            && travelled < RELAID_SHARE * f64::from(span)
            && self.look.shades_alike(&self.cover, &reading.cover)
    }
}

/// How far a light's rays run along the ground for every metre they fall.
fn lean(light: Transform) -> Vec2 {
    let toward = light.back();
    Vec2::new(toward.x, toward.z) / toward.y
}

/// Where, in the noise's range, cloud begins under `clouds`.
pub fn edge(clouds: f32, look: &CloudLook) -> f32 {
    look.clear_sky + (look.full_cover - look.clear_sky) * clouds.clamp(0.0, 1.0)
}

/// Where in the noise cloud begins under a clear sky and under a full cover, in x and y, and where
/// cloud begins holding water when none of it does and when most does, in z and w.
pub fn cloud_edges(look: &CloudLook) -> Vec4 {
    Vec4::new(
        edge(0.0, look),
        edge(1.0, look),
        water_edge(0.0),
        water_edge(1.0),
    )
}

/// Where, in the field's second noise, cloud begins holding water when the weather's clouds hold
/// `water`: past its top for none, so no cloud does, and low in it for a storm, so most do.
pub fn water_edge(water: f32) -> f32 {
    1.0 - WATER_EDGES * water.clamp(0.0, 1.0)
}

/// How far down the field's second noise the edge of what holds water lies from a clear sky's to a
/// storm's.
const WATER_EDGES: f32 = 0.75;
/// How steeply a `smoothstep` rises where it does so the most, for each of the width it rises over.
const STEEPEST_STEP: f32 = 1.5;

/// One of the field's reads: where it reads a point `at`, in tiles, the field turned by `turn`
/// radians and scaled by `scale`, then carried `shift`.
#[derive(Clone, Copy)]
struct Read {
    scale: f32,
    turn: f32,
    shift: Vec2,
}

impl Read {
    fn turned(self) -> Mat2 {
        Mat2::from_scale_angle(Vec2::splat(self.scale), self.turn)
    }

    /// Where in its tile of the noise it reads `at`, worked out in the world's own precision, so
    /// a read anywhere on the widest ground lands on the texel it should.
    fn at(self, at: DVec2) -> Vec2 {
        let (sin, cos) = f64::from(self.turn).sin_cos();
        let scale = f64::from(self.scale);
        let x = scale * (cos * at.x - sin * at.y) + f64::from(self.shift.x);
        let y = scale * (sin * at.x + cos * at.y) + f64::from(self.shift.y);
        Vec2::new(x.rem_euclid(1.0) as f32, y.rem_euclid(1.0) as f32)
    }
}

/// The field's reads as a sky's shader takes them, for points told from a place `origin` lies at
/// in the field, in tiles: each read's turn and scale by columns, then where it reads that place,
/// so the shader reads every point from how far it lies from the place alone.
pub fn cloud_reads(origin: DVec2) -> [Vec4; 2 * CLOUD_READS.len()] {
    let mut packed = [Vec4::ZERO; 2 * CLOUD_READS.len()];
    for (index, read) in CLOUD_READS.iter().enumerate() {
        let turned = read.turned();
        packed[2 * index] = Vec4::new(
            turned.x_axis.x,
            turned.x_axis.y,
            turned.y_axis.x,
            turned.y_axis.y,
        );
        packed[2 * index + 1] = read.at(origin).extend(0.0).extend(0.0);
    }
    packed
}

/// How much ground the field's shadows are laid over round an eye standing `high` over the ground
/// below it: [`SHADOW_SPAN`], or from high enough all the ground it looks down on, widened in steps
/// of half an octave, so an eye rising or sinking has them laid anew only now and then.
pub fn shadow_span(high: Meters) -> Meters {
    let seen = 2.0 * SEEN_PER_HIGH * high.0;
    if seen <= SHADOW_SPAN.0 {
        return SHADOW_SPAN;
    }
    let steps = (2.0 * (seen / SHADOW_SPAN.0).log2()).ceil();
    Meters(SHADOW_SPAN.0 * (steps / 2.0).exp2())
}

/// Where a place told from the render origin lies in the field drifted `drift` over the world's
/// own ground, in tiles: the origin's own place, less the drift, and the place's distance from it.
pub fn in_field(origin: Pos<Meters>, drift: DVec2, from_origin: Vec2) -> DVec2 {
    (DVec2::new(origin.x, origin.y) - drift + from_origin.as_dvec2()) / CLOUD_TILE.0
}

impl CloudReading {
    /// The cloud's noise at `at`, in tiles: its three reads blended, as varied as any alone, and
    /// moved by the broad noise's swell there.
    fn cloud_read(&self, at: DVec2) -> f32 {
        let [first, second, coarser, broad, broad_second] = CLOUD_READS;
        let reads = sampled(&self.noise, first.at(at))
            + sampled(&self.noise, second.at(at))
            + sampled(&self.noise, coarser.at(at));
        let blended = 0.5 + (reads - 1.5) / 3.0f32.sqrt();
        let swell = sampled(&self.broad, broad.at(at)) + sampled(&self.broad, broad_second.at(at));
        blended + (swell - 1.0) * std::f32::consts::FRAC_1_SQRT_2 * BROAD_SWING
    }

    /// The water's noise at `at`, in tiles: its two reads blended, as varied as either alone.
    fn wet_read(&self, at: DVec2) -> f32 {
        let [first, second, ..] = CLOUD_READS;
        let reads = sampled(&self.wet, first.at(at)) + sampled(&self.wet, second.at(at));
        0.5 + (reads - 1.0) * std::f32::consts::FRAC_1_SQRT_2
    }
}

/// The field's noise at `at`, in tiles, blended between texels and repeating every tile.
fn sampled(cloud: &[f32], at: Vec2) -> f32 {
    blended(SHEET, at, |texel| cloud[texel])
}

/// A square picture `size` texels a side, `texel` the value of each, read at `at` as the GPU
/// reads it: repeating every way and blended between texels.
fn blended(size: u32, at: Vec2, texel: impl Fn(usize) -> f32) -> f32 {
    let at = at * size as f32 - 0.5;
    let corner = at.floor();
    let t = at - corner;
    let value = |dx: i32, dy: i32| {
        let x = (corner.x as i32 + dx).rem_euclid(size as i32) as usize;
        let y = (corner.y as i32 + dy).rem_euclid(size as i32) as usize;
        texel(y * size as usize + x)
    };
    let low = value(0, 0) + (value(1, 0) - value(0, 0)) * t.x;
    let high = value(0, 1) + (value(1, 1) - value(0, 1)) * t.x;
    low + (high - low) * t.y
}

/// The shadows' texels as the light reads them, how much of it each lets through: all of it until
/// any are drawn.
fn shadows_picture() -> Image {
    let clear = vec![u8::MAX; (SHADOWS * SHADOWS) as usize];
    let mut image = texture(SHADOWS, clear, SHADOWS_FORMAT);
    image.texture_descriptor.usage |= TextureUsages::RENDER_ATTACHMENT;
    image
}

/// A square picture `size` texels a side, repeating every way and blended between texels.
fn texture(size: u32, data: Vec<u8>, format: TextureFormat) -> Image {
    let mut image = Image::new(
        Extent3d {
            width: size,
            height: size,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        data,
        format,
        RenderAssetUsages::RENDER_WORLD,
    );
    image.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
        address_mode_u: ImageAddressMode::Repeat,
        address_mode_v: ImageAddressMode::Repeat,
        mag_filter: ImageFilterMode::Linear,
        min_filter: ImageFilterMode::Linear,
        ..default()
    });
    image
}

/// The noise the field is drawn from over the unit square, wrapping at its edges, in 0..1: octaves
/// of value noise read at a point pushed about by two more, so the outlines it draws stretch and
/// curl as clouds do rather than ringing round each peak.
fn noise(at: Vec2) -> f32 {
    let push = Vec2::new(octaves(at, 1), octaves(at, 2)) - 0.5;
    octaves((at + push * WARP).rem_euclid(Vec2::ONE), 0)
}

/// The noise saying which clouds hold water over the unit square, wrapping at its edges, in 0..1:
/// broad and slow beside the clouds' own, so a cloud holds water through and through, and drawn
/// apart from it, so it is the weather that says which clouds do, not how thick they are.
fn wet_noise(at: Vec2) -> f32 {
    octaves(at, 3)
}

/// The noise the cloud gathers by over the unit square, wrapping at its edges, in 0..1: as smooth
/// as the cloud's own, read far coarser.
fn broad_noise(at: Vec2) -> f32 {
    octaves(at, 4)
}

/// Octaves of value noise over the unit square, each wrapping at its edges, in 0..1; each `salt`
/// draws a noise of its own.
fn octaves(at: Vec2, salt: u32) -> f32 {
    let mut sum = 0.0;
    let mut weight = 0.5;
    let mut total = 0.0;
    for octave in 0..OCTAVES {
        let cells = CELLS << octave;
        sum += weight * value_noise(at * cells as f32, cells, salt * OCTAVES + octave);
        total += weight;
        weight *= 0.5;
    }
    sum / total
}

/// Value noise on a lattice of `cells` a side, wrapping, blended between the lattice's corners.
fn value_noise(at: Vec2, cells: u32, octave: u32) -> f32 {
    let cell = at.floor();
    let t = at - cell;
    let fade = |t: f32| t * t * t * (t * (t * 6.0 - 15.0) + 10.0);
    let (fx, fy) = (fade(t.x), fade(t.y));
    let corner = |dx: u32, dy: u32| {
        let x = (cell.x as u32 + dx) % cells;
        let y = (cell.y as u32 + dy) % cells;
        hash(x, y, octave)
    };
    let low = corner(0, 0) + (corner(1, 0) - corner(0, 0)) * fx;
    let high = corner(0, 1) + (corner(1, 1) - corner(0, 1)) * fx;
    low + (high - low) * fy
}

fn hash(x: u32, y: u32, octave: u32) -> f32 {
    let mut state = x
        .wrapping_mul(374_761_393)
        .wrapping_add(y.wrapping_mul(668_265_263))
        .wrapping_add(octave.wrapping_mul(2_246_822_519));
    state = (state ^ (state >> 13)).wrapping_mul(1_274_126_177);
    (state ^ (state >> 16)) as f32 / u32::MAX as f32
}

/// The code a shader reads the field with, whose telling it holds at `held`: every name
/// `cloud_field.wgsl` reads there, as [`cloud_edges`], [`cloud_reads`] and [`CloudCover`] tell them.
pub fn cloud_field(held: &str) -> String {
    include_str!("cloud_field.wgsl").replace("FIELD", held)
}

/// The noises every reading of the field shares.
struct CloudNoises {
    noise: Arc<[f32]>,
    wet: Arc<[f32]>,
    broad: Arc<[f32]>,
}

impl CloudNoises {
    fn drawn() -> &'static CloudNoises {
        static NOISES: OnceLock<CloudNoises> = OnceLock::new();
        par::made_once(&NOISES, || {
            let texel_at = |texel: u32| {
                Vec2::new((texel % SHEET) as f32, (texel / SHEET) as f32) / SHEET as f32
            };
            let drawn = |draw: fn(Vec2) -> f32| -> Arc<[f32]> {
                (0..SHEET * SHEET)
                    .into_par_iter()
                    .map(|texel| draw(texel_at(texel)))
                    .collect::<Vec<f32>>()
                    .into()
            };
            CloudNoises {
                noise: drawn(noise),
                wet: drawn(wet_noise),
                broad: drawn(broad_noise),
            }
        })
    }
}

/// Draws the noises every reading of the field shares, where no reading has yet: what a program
/// that draws the clouds does off the frame as it starts, so the frame its sheet is first laid
/// in finds them drawn.
pub fn draw_noises() {
    CloudNoises::drawn();
}
