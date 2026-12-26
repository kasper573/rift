//! What an effect's layers are: shapes, coats and patches of ground drawn by a shader, models,
//! particles, tints of a thing's own surface, lights and camera shake. Every one stands in the
//! world in three dimensions, and only a shape told to face its viewer turns with the camera.

use std::borrow::Cow;
use std::collections::BTreeMap;

use schemars::{JsonSchema, Schema, SchemaGenerator};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::{ParamFill, ParamKind, SiteKind, VfxDef, VfxShaderId};
use crate::core::content::{ModelRef, RowCheck, SchemaMark, serial};
use crate::core::math::Rgb;
use crate::core::units::{Degrees, DegreesPerSec, Hertz, Meters, MetersPerSec, Seconds};

/// The rule a layer breaks that states what the shape it is drawn on doesn't take.
pub const NOT_OF_ITS_SHAPE: &str = "nothing its shape takes";

/// The most letters a layer's name has.
const LONGEST_NAME: usize = 40;

#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum VfxLayer {
    /// A shape, a coat over the thing or a patch of ground, drawn by a shader.
    Shader(ShaderLayer),
    /// Many small things flung from somewhere: sparks, dust, smoke.
    Particles(ParticleLayer),
    /// A tint, a glow round the outline and light laid over the thing's own surface.
    Surface(SurfaceLayer),
    /// A light cast on everything round it.
    Light(LightLayer),
    /// Shakes the camera of whoever sees it, less the farther they stand.
    Shake(ShakeLayer),
    /// A model drawn as the world draws it: an arrow in flight, a thrown knife.
    Model(ModelLayer),
}

/// When a layer runs within its effect.
#[derive(JsonSchema, Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LayerSpan {
    /// How long after the effect starts the layer begins.
    #[schemars(extend("default" = 0.0, "minimum" = 0.0))]
    #[serde(default, skip_serializing_if = "Seconds::is_zero")]
    pub delay: Seconds,
    /// How long the layer runs.
    #[schemars(extend("minimum" = super::SHORTEST_RUN))]
    #[schemars(transform = SchemaMark::Blank.with("to the end of the effect"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lasts: Option<Seconds>,
}

/// When a layer runs, as its effect's length works it out: `delay` seconds after the effect
/// starts, for `duration`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayerRun {
    pub delay: Seconds,
    pub duration: Seconds,
}

#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShaderLayer {
    /// What the layer is called here. No player sees it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("named after its shader"))]
    pub name: Option<String>,
    /// The code that draws it.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub shader: VfxShaderId,
    /// What it is drawn on.
    pub on: ShaderShape,
    /// What its shape takes from where the effect plays.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("drawn at the size written"))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub fit: Option<ShaderFit>,
    /// What this layer sets of what the shader reads.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[schemars(transform = SchemaMark::ParamsOf.with("shader"))]
    pub params: BTreeMap<String, ParamFill>,
    /// How it is laid over what is behind it.
    pub blend: VfxBlend,
    /// Whether it is turned to whoever looks at it, however the thing it plays on stands.
    // Its own y axis turns toward their eye and its x axis to their right, so a flat shape laid in
    // its x and z reads upright from anywhere, as a sign over a head must. Its spin still turns it.
    #[schemars(title = "Faces the viewer", extend("default" = false))]
    #[serde(default, skip_serializing_if = "serial::is_default")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[schemars(transform = SchemaMark::Start.with(true))]
    pub faces_viewer: bool,
    /// Where it stands.
    #[schemars(extend("default" = LayerPlace::default()))]
    #[serde(default, skip_serializing_if = "serial::is_default")]
    pub place: LayerPlace,
    /// How it grows, moves and turns.
    #[schemars(extend("default" = LayerMotion::default()))]
    #[serde(default, skip_serializing_if = "serial::is_default")]
    pub motion: LayerMotion,
    /// When it runs.
    #[schemars(extend("default" = LayerSpan::default()))]
    #[serde(default, skip_serializing_if = "serial::is_default")]
    pub time: LayerSpan,
}

#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelLayer {
    /// What the layer is called here. No player sees it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("named after its model"))]
    pub name: Option<String>,
    /// The model that is drawn.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub model: ModelRef,
    /// Where it stands.
    #[schemars(extend("default" = LayerPlace::default()))]
    #[serde(default, skip_serializing_if = "serial::is_default")]
    pub place: LayerPlace,
    /// How it grows, moves and turns.
    #[schemars(extend("default" = LayerMotion::default()))]
    #[serde(default, skip_serializing_if = "serial::is_default")]
    pub motion: LayerMotion,
    /// When it runs.
    #[schemars(extend("default" = LayerSpan::default()))]
    #[serde(default, skip_serializing_if = "serial::is_default")]
    pub time: LayerSpan,
}

/// How a shape or a model grows, moves and turns over its run, from where it is placed.
#[derive(JsonSchema, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LayerMotion {
    /// How many times its own measures it is drawn over the run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("its own size"))]
    #[schemars(transform = SchemaMark::Start.with(one_key(1.0)))]
    pub size: Option<VfxTrack<LayerScale>>,
    /// How far it moves from where it stands over the run, in its own frame.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("stays in place"))]
    #[schemars(transform = SchemaMark::Start.with(one_key([0.0; 3])))]
    pub drift: Option<VfxTrack<[Meters; 3]>>,
    /// Pitch, yaw and roll added to its turn over the run: a jaw snapping shut.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("no swing"))]
    #[schemars(transform = SchemaMark::Start.with(one_key([0.0; 3])))]
    pub swing: Option<VfxTrack<[Degrees; 3]>>,
    /// Spin while it plays: how fast it turns round its own x, y and z.
    #[schemars(title = "Turn", extend("default" = [0.0, 0.0, 0.0]))]
    #[serde(default, skip_serializing_if = "serial::is_default")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[schemars(transform = SchemaMark::Start.with(serde_json::json!([0.0, 90.0, 0.0])))]
    pub spin: [DegreesPerSec; 3],
}

/// How many times its own measures something is drawn across its own x, y and z.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayerScale(pub [f32; 3]);

impl LayerScale {
    pub const fn even(times: f32) -> LayerScale {
        LayerScale([times; 3])
    }
}

/// A scale as its file states it: one number where it is even.
#[derive(JsonSchema, Serialize, Deserialize)]
#[serde(untagged)]
enum LayerScaleRow {
    #[schemars(title = "The same each way")]
    Even(f32),
    #[schemars(title = "Its own each way")]
    Each([f32; 3]),
}

impl Serialize for LayerScale {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let [x, y, z] = self.0;
        let row = if x == y && y == z {
            LayerScaleRow::Even(x)
        } else {
            LayerScaleRow::Each(self.0)
        };
        row.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for LayerScale {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<LayerScale, D::Error> {
        Ok(match LayerScaleRow::deserialize(deserializer)? {
            LayerScaleRow::Even(times) => LayerScale::even(times),
            LayerScaleRow::Each(each) => LayerScale(each),
        })
    }
}

impl JsonSchema for LayerScale {
    fn schema_name() -> Cow<'static, str> {
        "LayerScale".into()
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        LayerScaleRow::json_schema(generator)
    }
}

/// What a shader layer is drawn on: a shape, at a size of one metre unless its measures say
/// otherwise, or the thing or the ground itself.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ShaderShape {
    /// A flat band round the up axis, centred ahead: a ring, a disc, an arc.
    #[schemars(title = "A ring")]
    Ring {
        /// How much of a full circle the ring covers.
        #[schemars(extend("default" = FULL_TURN))]
        #[serde(default = "full_turn", skip_serializing_if = "is_full_turn")]
        angle: Degrees,
        /// How far from the middle its inner edge is.
        inner: Meters,
        /// How far from the middle its outer edge is.
        outer: Meters,
    },
    /// An open tube up the up axis: a cylinder, a cone, a twister, a curved wall.
    #[schemars(title = "A tube")]
    Tube {
        /// How much of a full circle the tube wraps.
        #[schemars(extend("default" = FULL_TURN))]
        #[serde(default = "full_turn", skip_serializing_if = "is_full_turn")]
        angle: Degrees,
        /// How wide its foot is, from the middle out.
        bottom: Meters,
        /// How wide its top is, from the middle out.
        top: Meters,
        /// How tall it stands.
        height: Meters,
        /// How far its top is turned against its foot.
        #[schemars(extend("default" = 0.0))]
        #[serde(default, skip_serializing_if = "serial::is_default")]
        twist: Degrees,
        /// Flat sides round it, as a prism; round when none.
        #[schemars(extend("default" = 0), transform = SchemaMark::Count.with(true))]
        #[serde(default, skip_serializing_if = "serial::is_default")]
        sides: u32,
    },
    /// A sphere, or the part of one between two latitudes and across an angle round it.
    #[schemars(title = "A sphere")]
    Sphere {
        /// How far round the sphere it reaches.
        #[schemars(extend("default" = FULL_TURN))]
        #[serde(default = "full_turn", skip_serializing_if = "is_full_turn")]
        angle: Degrees,
        /// The latitude it starts at.
        #[schemars(extend("default" = LOWEST))]
        #[serde(default = "lowest", skip_serializing_if = "is_lowest")]
        from: Degrees,
        /// The latitude it ends at.
        #[schemars(extend("default" = HIGHEST))]
        #[serde(default = "highest", skip_serializing_if = "is_highest")]
        to: Degrees,
    },
    /// A jagged tube along the path the effect plays on: lightning, a beam.
    #[schemars(title = "A bolt")]
    Bolt {
        /// How thick the tube is, from its middle out.
        radius: Meters,
        /// How far it jags from a straight run.
        jitter: Meters,
        /// How often it is drawn anew.
        rate: Hertz,
        /// How many forks split off each stretch.
        #[schemars(extend("default" = 0.0))]
        #[serde(default, skip_serializing_if = "serial::is_default")]
        branches: f32,
    },
    /// An upper jaw a metre round, bent in a U and set with teeth, opening toward its hinge.
    #[schemars(title = "A jaw")]
    Jaw {
        /// How much of a circle the U covers.
        angle: Degrees,
        /// How many teeth point down from it.
        #[schemars(transform = SchemaMark::Count.with(true))]
        teeth: u32,
    },
    /// A starburst whose points reach half a metre every way.
    #[schemars(title = "A burst")]
    Burst {
        /// How many points it has.
        #[schemars(transform = SchemaMark::Count.with(true))]
        spikes: u32,
        /// How round its core is, from the middle out.
        inner: Meters,
    },
    /// Over the surfaces of the thing the effect plays on, a hull that moves with them; on an area,
    /// over its ground.
    #[schemars(title = "The body")]
    Body {
        /// How far off the surfaces the hull stands.
        #[schemars(extend("default" = 0.0, "minimum" = 0.0))]
        #[serde(default, skip_serializing_if = "serial::is_default")]
        off: Meters,
    },
    /// On the ground under the thing, a square.
    #[schemars(title = "The ground")]
    Ground {
        /// The side of the square; laid over an area, a share of the area's bounds.
        #[schemars(extend("default" = A_METRE))]
        #[serde(default = "a_metre", skip_serializing_if = "is_a_metre")]
        size: Meters,
    },
}

/// What a layer's shape takes from where the effect plays.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShaderFit {
    /// Scaled over the area it plays on.
    Area,
    /// A ring takes an area cone's angle and length.
    Cone,
    /// Wrapped round the part of the thing it plays on.
    Wrap,
}

const FULL_TURN: Degrees = Degrees(360.0);
const LOWEST: Degrees = Degrees(-90.0);
const HIGHEST: Degrees = Degrees(90.0);
const A_METRE: Meters = Meters(1.0);

fn full_turn() -> Degrees {
    FULL_TURN
}

fn is_full_turn(angle: &Degrees) -> bool {
    *angle == FULL_TURN
}

fn lowest() -> Degrees {
    LOWEST
}

fn is_lowest(latitude: &Degrees) -> bool {
    *latitude == LOWEST
}

fn highest() -> Degrees {
    HIGHEST
}

fn is_highest(latitude: &Degrees) -> bool {
    *latitude == HIGHEST
}

fn a_metre() -> Meters {
    A_METRE
}

fn is_a_metre(size: &Meters) -> bool {
    *size == A_METRE
}

#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParticleLayer {
    /// What the layer is called here. No player sees it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("named after how its particles look"))]
    pub name: Option<String>,
    /// How many particles are born, and when.
    pub emit: ParticleEmit,
    /// Where they are born.
    pub from: ParticleSource,
    /// Which way the particles fly, and how fast.
    pub velocity: ParticleVelocity,
    /// How fast each particle falls; a negative pull rises, as smoke and flame do.
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "serial::is_zero_f32")]
    pub gravity: f32,
    /// How much of its speed against the air it drifts in each particle loses a second.
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "serial::is_zero_f32")]
    #[schemars(extend("minimum" = 0.0))]
    pub drag: f32,
    /// How much of the motion of where the layer emits from the air its particles drift in
    /// shares, from 0 to 1. Each particle is born moving with that air and drags toward it. At 0
    /// the air is still, so a moving emitter leaves its particles behind, as a trail; at 1 the air
    /// moves along with the emitter, as the glass of a lantern carries its flame. A flame in the
    /// open sits between: it leans back as its torch is carried, without trailing far behind.
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "serial::is_zero_f32")]
    #[schemars(extend("minimum" = 0.0, "maximum" = 1.0))]
    pub carried: f32,
    /// How long each particle lives, least and most.
    pub life: [Seconds; 2],
    /// How big each particle is across over its life, from 0 at its birth to 1 at its end.
    pub size: Vec<(f32, Meters)>,
    /// How much bigger or smaller one particle is drawn than another, least and most.
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub size_spread: [f32; 2],
    /// Its colour over its life.
    pub color: Vec<(f32, VfxColor)>,
    /// How each is drawn.
    pub look: ParticleLook,
    /// How they are laid over what is behind them.
    pub blend: VfxBlend,
    /// Where it stands.
    #[schemars(extend("default" = LayerPlace::default()))]
    #[serde(default, skip_serializing_if = "serial::is_default")]
    pub place: LayerPlace,
    /// When it runs.
    #[schemars(extend("default" = LayerSpan::default()))]
    #[serde(default, skip_serializing_if = "serial::is_default")]
    pub time: LayerSpan,
}

#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ParticleEmit {
    /// All at once as the layer starts.
    Burst {
        /// How many particles burst out.
        #[schemars(extend("default" = burst_of()), transform = SchemaMark::Count.with(true))]
        #[serde(default = "burst_of")]
        count: u32,
    },
    /// Steadily for the layer's run.
    Rate {
        /// How many particles are born each second.
        #[schemars(extend("default" = rate_of()))]
        #[serde(default = "rate_of")]
        per_second: f32,
    },
}

/// Where particles are born.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ParticleSource {
    /// All born at one point.
    Point,
    /// Born within a ball.
    Sphere {
        /// How big the ball is, from its middle out.
        radius: Meters,
    },
    /// A flat disc, or a ring when only its rim emits.
    Disc {
        /// How wide the disc is, from its middle out.
        radius: Meters,
        /// Whether particles are born on the edge alone, as a ring.
        #[schemars(extend("default" = false))]
        #[serde(default, skip_serializing_if = "serial::is_false")]
        rim: bool,
    },
    /// Round the thing the vfx plays on: a cylinder this wide and tall.
    Body {
        /// How wide round the thing they are born.
        radius: Meters,
        /// How far up the thing they are born.
        height: Meters,
    },
    /// Across the area the vfx plays on.
    Area,
    /// Over the surface of the part of the thing the vfx plays on, wherever it is and however it
    /// moves; across an area's ground.
    Part,
}

#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ParticleVelocity {
    /// Away from the emitter's centre, and up.
    Out {
        /// How fast they fly, least and most.
        speed: [MetersPerSec; 2],
        /// Extra speed upward.
        #[schemars(extend("default" = 0.0))]
        #[serde(default, skip_serializing_if = "serial::is_default")]
        up: MetersPerSec,
    },
    /// Flung one way, spreading out as a cone.
    Cone {
        /// The way they are flung: to the right, up and ahead.
        way: [f32; 3],
        /// How far they may stray from that way.
        spread: Degrees,
        /// How fast they fly, least and most.
        speed: [MetersPerSec; 2],
    },
    /// Round the y axis, in toward it, and up.
    Swirl {
        /// How fast they circle.
        speed: MetersPerSec,
        /// How fast they rise.
        #[schemars(extend("default" = 0.0))]
        #[serde(default, skip_serializing_if = "serial::is_default")]
        up: MetersPerSec,
        /// How fast they draw in toward the middle.
        #[schemars(extend("default" = 0.0))]
        #[serde(default, skip_serializing_if = "serial::is_default")]
        inward: MetersPerSec,
    },
    /// Straight off the surface where each particle is born, and up: from a part emitter, along
    /// the part's surface there; from any other, away from the emitter's centre.
    Normal {
        /// How fast they fly off the surface, least and most.
        speed: [MetersPerSec; 2],
        /// Extra speed upward.
        #[schemars(extend("default" = 0.0))]
        #[serde(default, skip_serializing_if = "serial::is_default")]
        up: MetersPerSec,
    },
}

/// How a particle is drawn.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ParticleLook {
    /// A soft round point of light.
    Glow,
    /// A four-pointed glint that flares and turns.
    Twinkle,
    /// A spark drawn long along its flight, the longer the faster it flies.
    Streak {
        /// How long the spark is drawn for its speed.
        stretch: f32,
    },
    /// A rounded ball lit in two tones: dust, steam.
    Puff,
    /// A sharp shard that tumbles: stone, glass, ice.
    Shard,
    /// A model's mesh, laid along its flight.
    Model {
        /// The model each particle is drawn as.
        model: ModelRef,
    },
    /// A glyph of a few strokes, different for each particle.
    Rune,
    /// A tongue of flame, ragged and swaying as it rises.
    Flame,
    /// A billow of smoke, soft-edged and torn by noise that churns as it lives, lit from above.
    Smoke,
}

#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SurfaceLayer {
    /// What the layer is called here. No player sees it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("called a surface"))]
    pub name: Option<String>,
    /// The colour laid over the surface, and how much of it, over the run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("no tint"))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[schemars(transform = SchemaMark::Start.with(one_key(half_seen())))]
    pub tint: Option<VfxTrack<VfxColor>>,
    /// A glow round the silhouette, brightest where the surface turns away from the eye.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("no glow round it"))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[schemars(transform = SchemaMark::Start.with(fading()))]
    pub rim: Option<VfxTrack<VfxColor>>,
    /// Light added evenly over the whole surface.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("no light"))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[schemars(transform = SchemaMark::Start.with(fading()))]
    pub glow: Option<VfxTrack<VfxColor>>,
    /// When it runs.
    #[schemars(extend("default" = LayerSpan::default()))]
    #[serde(default, skip_serializing_if = "serial::is_default")]
    pub time: LayerSpan,
}

#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LightLayer {
    /// What the layer is called here. No player sees it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("called a light"))]
    pub name: Option<String>,
    /// The colour it shines in.
    pub color: VfxColor,
    /// How bright it shines over the run.
    pub intensity: VfxTrack<f32>,
    /// How far the light reaches.
    #[schemars(extend("minimum" = super::SHORTEST_REACH, "maximum" = super::LONGEST_REACH))]
    pub radius: Meters,
    /// How much of its brightness comes and goes, as a flame's does.
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "serial::is_zero_f32")]
    #[schemars(extend("minimum" = 0.0, "maximum" = 1.0))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[schemars(transform = SchemaMark::Start.with(0.2))]
    pub flicker: f32,
    /// How far from the light whatever stands in it starts casting a shadow away from it; left
    /// out, nothing casts one. What carries the light stands nearer and is spared, as the head of
    /// a torch is; the frame of a lantern stands farther, and throws its bars.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(title = "Casts shadows from", extend("minimum" = super::NEAREST_SHADOW))]
    #[schemars(transform = SchemaMark::Blank.with("casts no shadows"))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub shadows_from: Option<Meters>,
    /// How far out the light shines in from on every side, and from twice as far above, rather
    /// than from one point: an aura, lighting whatever stands in its midst. Left out, it shines
    /// from where it is placed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("minimum" = super::NARROWEST_AURA))]
    #[schemars(transform = SchemaMark::Blank.with("shines from one point"))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[schemars(transform = SchemaMark::Start.with(super::SHORTEST_REACH))]
    pub aura: Option<Meters>,
    /// Where it stands.
    #[schemars(extend("default" = LayerPlace::default()))]
    #[serde(default, skip_serializing_if = "serial::is_default")]
    pub place: LayerPlace,
    /// When it runs.
    #[schemars(extend("default" = LayerSpan::default()))]
    #[serde(default, skip_serializing_if = "serial::is_default")]
    pub time: LayerSpan,
}

#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShakeLayer {
    /// What the layer is called here. No player sees it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("called a shake"))]
    pub name: Option<String>,
    /// How far the camera is thrown at the start, easing to rest over the run.
    #[schemars(extend("minimum" = 0.0))]
    pub strength: Meters,
    /// How far from the site it is felt, less and less until nothing at this distance.
    #[schemars(extend("exclusiveMinimum" = 0.0))]
    pub reach: Meters,
    /// When it runs.
    #[schemars(extend("default" = LayerSpan::default()))]
    #[serde(default, skip_serializing_if = "serial::is_default")]
    pub time: LayerSpan,
}

/// Where a layer stands, in the frame of the vfx's heading: x to the right, y up, z ahead.
#[derive(JsonSchema, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LayerPlace {
    /// Which point of what the effect plays on it stands at.
    #[schemars(extend("default" = VfxAnchor::default()))]
    #[serde(default, skip_serializing_if = "serial::is_default")]
    pub anchor: VfxAnchor,
    /// How far to the right, up and ahead of its anchor it stands.
    #[schemars(extend("default" = [0.0, 0.0, 0.0]))]
    #[serde(default, skip_serializing_if = "serial::is_default")]
    pub offset: [Meters; 3],
    /// Pitch, yaw and roll, after facing the heading.
    #[schemars(title = "Turned by", extend("default" = [0.0, 0.0, 0.0]))]
    #[serde(default, skip_serializing_if = "serial::is_default")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[schemars(transform = SchemaMark::Start.with(serde_json::json!([0.0, 45.0, 0.0])))]
    pub turn: [Degrees; 3],
    /// How far it is tipped about the way it faces: which way across a slash cuts.
    #[schemars(extend("default" = 0.0))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[schemars(transform = SchemaMark::Start.with(45.0))]
    #[serde(default, skip_serializing_if = "serial::is_default")]
    pub roll: Degrees,
    /// A number setting of the effect, in degrees, added to the roll.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("nothing added"))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub roll_by: Option<String>,
    /// Left where it started rather than following the thing it plays on.
    #[schemars(title = "Stays where it was laid", extend("default" = false))]
    #[serde(default, skip_serializing_if = "serial::is_false")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[schemars(transform = SchemaMark::Start.with(true))]
    pub stays: bool,
    /// Flies along the path the effect plays on, from its first point to its last over the
    /// layer's run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("stays where it is"))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub travel: Option<Travel>,
}

/// Which point of its site a layer stands at.
#[derive(JsonSchema, Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VfxAnchor {
    #[default]
    Feet,
    Center,
    Head,
    /// The hand of whoever dealt the vfx: where a skill leaves from.
    Hand,
    /// The vfx's socket on the thing it plays on.
    Socket,
    /// The middle of the part of the thing the vfx plays on.
    Part,
    /// Just over the top of the thing it plays on, however tall it stands.
    Top,
}

#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Travel {
    /// How high the flight bows above the straight line at its middle.
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "serial::is_default")]
    pub arc: Meters,
    /// How it speeds up and slows down on the way.
    #[schemars(extend("default" = VfxEase::Linear))]
    #[serde(default = "evenly", skip_serializing_if = "is_even")]
    pub ease: VfxEase,
}

/// How a value eases from one key to the next.
#[derive(JsonSchema, Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VfxEase {
    /// At an even pace.
    Linear,
    /// Starts slowly.
    In,
    /// Ends slowly.
    Out,
    /// Slow, fast, slow.
    #[default]
    InOut,
    /// Overshoots and settles.
    Back,
}

fn evenly() -> VfxEase {
    VfxEase::Linear
}

fn is_even(ease: &VfxEase) -> bool {
    *ease == VfxEase::Linear
}

/// A value over a layer's run: keys from 0 at its start to 1 at its end, eased between.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VfxTrack<T> {
    /// The value at moments of the run, from 0 at its start to 1 at its end.
    pub keys: Vec<(f32, T)>,
    /// How it goes from one moment's value to the next.
    #[schemars(extend("default" = VfxEase::default()))]
    #[serde(default, skip_serializing_if = "serial::is_default")]
    pub ease: VfxEase,
}

/// How a layer is laid over what is behind it.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VfxBlend {
    /// Adds light: glows, flashes, sparks.
    Add,
    /// Covers what is behind it: smoke, dust, solid shapes.
    Alpha,
}

/// A colour a layer draws in: one of its own, or one of the effect's by the name it goes by there,
/// as whoever plays the effect fills it.
#[derive(Clone, Debug, PartialEq)]
pub struct VfxColor {
    pub color: ColorFill,
    pub brightness: f32,
    pub alpha: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ColorFill {
    Value(Rgb),
    /// The name the effect gives the colour.
    Param(String),
}

impl VfxColor {
    /// `color` as it is, seen whole.
    pub fn plain(color: Rgb) -> VfxColor {
        VfxColor {
            color: ColorFill::Value(color),
            brightness: 1.0,
            alpha: 1.0,
        }
    }

    /// The name of the effect's colour it takes, where it takes one.
    pub fn named(&self) -> Option<&str> {
        match &self.color {
            ColorFill::Param(name) => Some(name),
            ColorFill::Value(_) => None,
        }
    }
}

/// A colour as its file states it: bare where that is all there is to say.
#[derive(JsonSchema, Serialize, Deserialize)]
#[serde(untagged)]
enum VfxColorRow {
    #[schemars(title = "A colour")]
    Plain(Rgb),
    #[schemars(title = "How bright and how solid")]
    Shown(ShownColor),
}

/// A colour, how bright it shines and how solid it is.
#[derive(JsonSchema, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ShownColor {
    /// The colour, or the name of one the effect lets whoever plays it choose.
    color: ColorRow,
    /// How many times brighter the colour is drawn; above 1 it glows.
    #[serde(
        default = "serial::one_f32",
        skip_serializing_if = "serial::is_one_f32"
    )]
    #[schemars(extend("minimum" = 0.0, "default" = serial::one_f32()))]
    brightness: f32,
    /// How solid it is, from 0 unseen to 1 opaque.
    #[serde(
        default = "serial::one_f32",
        skip_serializing_if = "serial::is_one_f32"
    )]
    #[schemars(extend("minimum" = 0.0, "maximum" = 1.0, "default" = serial::one_f32()))]
    alpha: f32,
}

#[derive(JsonSchema, Serialize, Deserialize)]
#[serde(untagged)]
enum ColorRow {
    #[schemars(title = "A colour")]
    Value(Rgb),
    #[schemars(title = "One whoever plays it chooses")]
    Param(String),
}

impl Serialize for VfxColor {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let row = match &self.color {
            ColorFill::Value(color) if self.brightness == 1.0 && self.alpha == 1.0 => {
                VfxColorRow::Plain(*color)
            }
            color => VfxColorRow::Shown(ShownColor {
                color: match color {
                    ColorFill::Value(color) => ColorRow::Value(*color),
                    ColorFill::Param(name) => ColorRow::Param(name.clone()),
                },
                brightness: self.brightness,
                alpha: self.alpha,
            }),
        };
        row.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for VfxColor {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<VfxColor, D::Error> {
        Ok(match VfxColorRow::deserialize(deserializer)? {
            VfxColorRow::Plain(color) => VfxColor::plain(color),
            VfxColorRow::Shown(ShownColor {
                color,
                brightness,
                alpha,
            }) => VfxColor {
                color: match color {
                    ColorRow::Value(color) => ColorFill::Value(color),
                    ColorRow::Param(name) => ColorFill::Param(name),
                },
                brightness,
                alpha,
            },
        })
    }
}

impl JsonSchema for VfxColor {
    fn schema_name() -> Cow<'static, str> {
        "VfxColor".into()
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        VfxColorRow::json_schema(generator)
    }
}

/// How many particles come at once, and how many a second, where a layer names none.
const BURST: u32 = 24;
const RATE: f32 = 30.0;

fn burst_of() -> u32 {
    BURST
}

fn rate_of() -> f32 {
    RATE
}

/// What a glow starts as when a layer is given one: white, gone by the end.
fn fading() -> serde_json::Value {
    let gone = VfxColor {
        alpha: 0.0,
        ..VfxColor::plain(Rgb::WHITE)
    };
    let track = VfxTrack {
        keys: vec![(0.0, VfxColor::plain(Rgb::WHITE)), (1.0, gone)],
        ease: VfxEase::default(),
    };
    serde_json::to_value(track).unwrap_or_default()
}

/// What a value that may change over a run starts as when it is given one: a single key, the same
/// all through.
fn one_key<T: Serialize>(value: T) -> serde_json::Value {
    let track = VfxTrack {
        keys: vec![(0.0, value)],
        ease: VfxEase::default(),
    };
    serde_json::to_value(track).unwrap_or_default()
}

fn half_seen() -> VfxColor {
    VfxColor {
        alpha: 0.5,
        ..VfxColor::plain(Rgb::WHITE)
    }
}

impl VfxLayer {
    pub fn time(&self) -> LayerSpan {
        match self {
            VfxLayer::Shader(layer) => layer.time,
            VfxLayer::Model(layer) => layer.time,
            VfxLayer::Particles(layer) => layer.time,
            VfxLayer::Surface(layer) => layer.time,
            VfxLayer::Light(layer) => layer.time,
            VfxLayer::Shake(layer) => layer.time,
        }
    }

    /// What the layer is called, where it is called anything.
    pub fn name(&self) -> Option<&str> {
        let name = match self {
            VfxLayer::Shader(layer) => &layer.name,
            VfxLayer::Model(layer) => &layer.name,
            VfxLayer::Particles(layer) => &layer.name,
            VfxLayer::Surface(layer) => &layer.name,
            VfxLayer::Light(layer) => &layer.name,
            VfxLayer::Shake(layer) => &layer.name,
        };
        name.as_deref()
    }

    /// The shader the layer draws with, and what it sets of it.
    pub fn shader(&self) -> Option<(VfxShaderId, &BTreeMap<String, ParamFill>)> {
        match self {
            VfxLayer::Shader(ShaderLayer { shader, params, .. }) => Some((*shader, params)),
            VfxLayer::Model(_)
            | VfxLayer::Particles(_)
            | VfxLayer::Surface(_)
            | VfxLayer::Light(_)
            | VfxLayer::Shake(_) => None,
        }
    }

    pub fn place(&self) -> Option<&LayerPlace> {
        match self {
            VfxLayer::Shader(layer) => Some(&layer.place),
            VfxLayer::Model(layer) => Some(&layer.place),
            VfxLayer::Particles(layer) => Some(&layer.place),
            VfxLayer::Light(layer) => Some(&layer.place),
            VfxLayer::Surface(_) | VfxLayer::Shake(_) => None,
        }
    }

    pub fn time_mut(&mut self) -> &mut LayerSpan {
        match self {
            VfxLayer::Shader(layer) => &mut layer.time,
            VfxLayer::Model(layer) => &mut layer.time,
            VfxLayer::Particles(layer) => &mut layer.time,
            VfxLayer::Surface(layer) => &mut layer.time,
            VfxLayer::Light(layer) => &mut layer.time,
            VfxLayer::Shake(layer) => &mut layer.time,
        }
    }

    pub fn place_mut(&mut self) -> Option<&mut LayerPlace> {
        match self {
            VfxLayer::Shader(layer) => Some(&mut layer.place),
            VfxLayer::Model(layer) => Some(&mut layer.place),
            VfxLayer::Particles(layer) => Some(&mut layer.place),
            VfxLayer::Light(layer) => Some(&mut layer.place),
            VfxLayer::Surface(_) | VfxLayer::Shake(_) => None,
        }
    }

    /// Every colour the layer draws in, in the order [`VfxLayer::colors_at`] gives them.
    pub fn colors_mut(&mut self) -> Vec<&mut VfxColor> {
        match self {
            VfxLayer::Particles(layer) => {
                let keys = layer.color.iter_mut();
                keys.map(|(_, color)| color).collect()
            }
            VfxLayer::Surface(layer) => [&mut layer.tint, &mut layer.rim, &mut layer.glow]
                .into_iter()
                .flatten()
                .flat_map(|track| &mut track.keys)
                .map(|(_, color)| color)
                .collect(),
            VfxLayer::Light(layer) => vec![&mut layer.color],
            VfxLayer::Shader(layer) => layer
                .params
                .values_mut()
                .filter_map(|fill| match fill {
                    ParamFill::Color(color) => Some(color),
                    _ => None,
                })
                .collect(),
            VfxLayer::Model(_) | VfxLayer::Shake(_) => Vec::new(),
        }
    }

    /// Every colour the layer draws in.
    pub fn colors(&self) -> Vec<&VfxColor> {
        self.colors_at()
            .into_iter()
            .map(|(_, color)| color)
            .collect()
    }

    /// Every colour the layer draws in, by where in the layer it is.
    pub fn colors_at(&self) -> Vec<(String, &VfxColor)> {
        fn keyed<'c>(
            at: &str,
            track: &'c Option<VfxTrack<VfxColor>>,
        ) -> Vec<(String, &'c VfxColor)> {
            let keys = track.iter().flat_map(|track| &track.keys);
            keys.enumerate()
                .map(|(index, (_, color))| (format!("{at}/keys/{index}/1"), color))
                .collect()
        }
        match self {
            VfxLayer::Particles(layer) => layer
                .color
                .iter()
                .enumerate()
                .map(|(index, (_, color))| (format!("color/{index}/1"), color))
                .collect(),
            VfxLayer::Surface(layer) => [
                ("tint", &layer.tint),
                ("rim", &layer.rim),
                ("glow", &layer.glow),
            ]
            .into_iter()
            .flat_map(|(at, track)| keyed(at, track))
            .collect(),
            VfxLayer::Light(layer) => vec![("color".to_owned(), &layer.color)],
            VfxLayer::Shader(layer) => layer
                .params
                .iter()
                .filter_map(|(name, fill)| match fill {
                    ParamFill::Color(color) => Some((format!("params/{name}"), color)),
                    _ => None,
                })
                .collect(),
            VfxLayer::Model(_) | VfxLayer::Shake(_) => Vec::new(),
        }
    }
}

impl VfxLayer {
    /// How long what the layer flung lives on once its run is over: its particles' longest life.
    pub fn lingers(&self) -> Seconds {
        match self {
            VfxLayer::Particles(layer) => layer.life[1],
            _ => Seconds(0.0),
        }
    }
}

impl LayerRun {
    pub fn ends(&self) -> Seconds {
        self.delay + self.duration
    }
}

impl VfxLayer {
    /// What the layer is, as a sentence names it.
    pub fn label(&self) -> &'static str {
        match self {
            VfxLayer::Shader(layer) => match layer.on {
                ShaderShape::Body { .. } => "coat",
                ShaderShape::Ground { .. } => "ground",
                _ => "shader",
            },
            VfxLayer::Model(_) => "model",
            VfxLayer::Particles(_) => "particles",
            VfxLayer::Surface(_) => "surface",
            VfxLayer::Light(_) => "light",
            VfxLayer::Shake(_) => "shake",
        }
    }

    /// Whether the layer can play on a site of `kind`: a coat needs surfaces or ground, a surface
    /// a thing's own, a fitted shape or an area emitter an area, a travel or a bolt a path, a socket
    /// a thing that may have one.
    pub fn plays_on(&self, kind: SiteKind) -> bool {
        let thing = matches!(kind, SiteKind::Actor | SiteKind::Object);
        let world = thing || matches!(kind, SiteKind::Area | SiteKind::Path);
        let placed = |place: &LayerPlace| {
            (place.travel.is_none() || kind == SiteKind::Path)
                && (place.anchor != VfxAnchor::Socket || thing)
        };
        match self {
            VfxLayer::Shader(layer) => {
                let shape = match layer.on {
                    ShaderShape::Bolt { .. } => kind == SiteKind::Path,
                    ShaderShape::Body { .. } => thing || kind == SiteKind::Area,
                    _ => true,
                };
                let fit = match layer.fit {
                    None => true,
                    Some(ShaderFit::Area | ShaderFit::Cone) => kind == SiteKind::Area,
                    Some(ShaderFit::Wrap) => thing,
                };
                world && shape && fit && placed(&layer.place)
            }
            VfxLayer::Model(layer) => world && placed(&layer.place),
            VfxLayer::Particles(layer) => {
                let source = match layer.from {
                    ParticleSource::Area => kind == SiteKind::Area,
                    ParticleSource::Part => thing || kind == SiteKind::Area,
                    ParticleSource::Body { .. } => thing,
                    _ => true,
                };
                world && source && placed(&layer.place)
            }
            VfxLayer::Surface(_) => thing,
            VfxLayer::Light(layer) => world && placed(&layer.place),
            VfxLayer::Shake(_) => world,
        }
    }

    /// Refuses, under `pointer`, what the layer holds that no site would mend: a run too short or
    /// past the effect's own, tracks out of order, measures out of range, what its shape doesn't
    /// take, and params of the effect it names that the effect doesn't have or has as another kind.
    pub(super) fn check(&self, def: &VfxDef, pointer: &str, check: &mut RowCheck) {
        let at = |field: &str| format!("{pointer}/{field}");
        if let Some(name) = self.name() {
            check.text(at("name"), name, 1, LONGEST_NAME);
        }
        let time = self.time();
        check.at_least(at("time/delay"), time.delay.0, 0.0, "seconds");
        if let Some(lasts) = time.lasts {
            check.at_least(
                at("time/lasts"),
                f64::from(lasts.0),
                super::SHORTEST_RUN,
                "seconds",
            );
        }
        let ends = def.run(self).ends();
        if ends.0 > def.lasts.0 + SAME_MOMENT || time.delay.0 >= def.lasts.0 {
            check.error(
                at("time"),
                "layer past the end",
                format!("ends at {} s, the effect lasts {} s", ends.0, def.lasts.0),
                "a layer that ends with the effect at the latest: make the effect longer",
            );
        }
        for (pointer, color) in self.colors_at() {
            if let Some(name) = color.named() {
                check_param(def, check, at(&pointer), name, ParamKind::Color);
            }
        }
        if let Some((_, params)) = self.shader() {
            for (name, fill) in params {
                if let ParamFill::Param(param) = fill
                    && def.declares(param).is_none()
                {
                    check_declared(def, check, at(&format!("params/{name}")), param);
                }
            }
        }
        if let Some(place) = self.place()
            && let Some(by) = &place.roll_by
        {
            check_param(def, check, at("place/roll_by"), by, ParamKind::Number);
        }
        if self
            .place()
            .is_some_and(|place| place.anchor == VfxAnchor::Socket)
            && def.socket.is_none()
        {
            check.error(
                at("place/anchor"),
                "no socket",
                "stands on a socket, and the effect names none",
                "the effect's socket named, or another point",
            );
        }
        if let VfxLayer::Shader(layer) = self {
            layer.check_shape(&at, check);
        }
        match self {
            VfxLayer::Shader(ShaderLayer { motion, .. })
            | VfxLayer::Model(ModelLayer { motion, .. }) => {
                for (field, keys) in [
                    ("motion/size", motion.size.as_ref().map(VfxTrack::times)),
                    ("motion/drift", motion.drift.as_ref().map(VfxTrack::times)),
                    ("motion/swing", motion.swing.as_ref().map(VfxTrack::times)),
                ] {
                    if let Some(keys) = keys {
                        check_keys(check, at(field), &keys);
                    }
                }
            }
            VfxLayer::Particles(layer) => {
                match layer.emit {
                    ParticleEmit::Burst { count } => {
                        check.range(at("emit/count"), count, 1, MAX_BURST, "particles");
                    }
                    ParticleEmit::Rate { per_second } => {
                        let most = MAX_RATE;
                        check.range(at("emit/per_second"), per_second, 0.1, most, "a second");
                    }
                }
                let [least, most] = layer.life;
                check.range(at("life/0"), least.0, 0.01, most.0.max(0.01), "seconds");
                let [low, high] = layer.size_spread;
                check.range(at("size_spread/0"), low, 0.01, high.max(0.01), "times");
                let sizes: Vec<f32> = layer.size.iter().map(|(t, _)| *t).collect();
                check_listed(check, at("size"), &sizes);
                let colors: Vec<f32> = layer.color.iter().map(|(t, _)| *t).collect();
                check_listed(check, at("color"), &colors);
            }
            VfxLayer::Surface(layer) => {
                for (field, track) in [
                    ("tint", &layer.tint),
                    ("rim", &layer.rim),
                    ("glow", &layer.glow),
                ] {
                    if let Some(track) = track {
                        check_keys(check, at(field), &track.times());
                    }
                }
            }
            VfxLayer::Light(layer) => {
                if let Some(aura) = layer.aura {
                    let narrowest = super::NARROWEST_AURA;
                    check.range(at("aura"), aura.0, narrowest, layer.radius.0, "m");
                }
                if let Some(from) = layer.shadows_from {
                    let nearest = super::NEAREST_SHADOW;
                    check.range(at("shadows_from"), from.0, nearest, layer.radius.0, "m");
                }
                let (nearest, farthest) = (super::SHORTEST_REACH, super::LONGEST_REACH);
                check.range(at("radius"), layer.radius.0, nearest, farthest, "m");
                check.range(at("flicker"), layer.flicker, 0.0, 1.0, "flicker");
                check_keys(check, at("intensity"), &layer.intensity.times());
            }
            VfxLayer::Shake(layer) => {
                check.range(at("reach"), layer.reach.0, 0.1, super::LONGEST_REACH, "m");
            }
        }
    }
}

impl<T> VfxTrack<T> {
    fn times(&self) -> Vec<f32> {
        self.keys.iter().map(|(t, _)| *t).collect()
    }
}

/// The most particles a burst may fling at once, and a rate may give a second.
const MAX_BURST: u32 = 4096;
const MAX_RATE: f32 = 4096.0;

/// How far apart two times written in decimals may come out and still be the same moment.
const SAME_MOMENT: f32 = 1e-4;

impl ShaderLayer {
    /// Refuses what the layer states that the shape it is drawn on doesn't take.
    fn check_shape(&self, at: &impl Fn(&str) -> String, check: &mut RowCheck) {
        let mut refuse = |field: &str, found: &str, expected: &str| {
            check.error(at(field), NOT_OF_ITS_SHAPE, found, expected);
        };
        let ringed = matches!(self.on, ShaderShape::Ring { .. });
        match self.on {
            ShaderShape::Body { .. } => {
                for (field, stated) in [
                    ("fit", self.fit.is_some()),
                    ("faces_viewer", self.faces_viewer),
                    ("place", self.place != LayerPlace::default()),
                    ("motion", self.motion != LayerMotion::default()),
                ] {
                    if stated {
                        let found = match field {
                            "place" => "a coat has no place of its own",
                            "motion" => "a coat has no motion of its own",
                            "fit" => "a coat fits the thing it covers",
                            _ => "a coat faces as the thing it covers",
                        };
                        refuse(field, found, "nothing here on the body");
                    }
                }
            }
            ShaderShape::Ground { .. } => {
                if self.faces_viewer {
                    let found = "a patch of ground faces up";
                    refuse("faces_viewer", found, "nothing here on the ground");
                }
                if self.motion != LayerMotion::default() {
                    let found = "a patch of ground has no motion of its own";
                    refuse("motion", found, "nothing here on the ground");
                }
                if !matches!(self.fit, None | Some(ShaderFit::Area)) {
                    let found = "a patch of ground fits an area alone";
                    refuse("fit", found, "area, or nothing");
                }
                let kept = LayerPlace {
                    offset: self.place.offset,
                    stays: self.place.stays,
                    ..LayerPlace::default()
                };
                if self.place != kept {
                    let found = "a patch of ground lies under the thing, turned as it is";
                    refuse("place", found, "an offset and whether it stays, alone");
                }
            }
            _ => {}
        }
        if self.fit == Some(ShaderFit::Cone) && !ringed {
            refuse("fit", "only a ring takes a cone", "a ring, or another fit");
        }
    }
}

/// As [`check_keys`], of a list of keys rather than of a track that holds one.
fn check_listed(check: &mut RowCheck, pointer: String, keys: &[f32]) {
    check_moments(check, &pointer, &pointer, keys);
}

/// Refuses keys that are none, or that leave the run or go back in it.
fn check_keys(check: &mut RowCheck, pointer: String, keys: &[f32]) {
    check_moments(check, &pointer, &format!("{pointer}/keys"), keys);
}

fn check_moments(check: &mut RowCheck, pointer: &str, listed: &str, keys: &[f32]) {
    if keys.is_empty() {
        check.error(pointer, "no keys", "none", "at least one key");
        return;
    }
    for (index, pair) in keys.windows(2).enumerate() {
        if pair[1] < pair[0] {
            check.error(
                format!("{listed}/{}/0", index + 1),
                "keys out of order",
                pair[1],
                format!("at least {}", pair[0]),
            );
        }
    }
    for (index, key) in keys.iter().enumerate() {
        if !(0.0..=1.0).contains(key) {
            check.error(
                format!("{listed}/{index}/0"),
                "key out of the run",
                key,
                "0..1",
            );
        }
    }
}

fn check_param(def: &VfxDef, check: &mut RowCheck, pointer: String, name: &str, kind: ParamKind) {
    match def.declares(name) {
        None => check_declared(def, check, pointer, name),
        Some(declared) if declared != kind => check.error(
            pointer,
            "wrong parameter kind",
            declared.label(),
            format!("a {}", kind.label()),
        ),
        Some(_) => {}
    }
}

/// Refuses, at `pointer`, `name` as a name the effect gives no param.
fn check_declared(def: &VfxDef, check: &mut RowCheck, pointer: String, name: &str) {
    let known = def.param_names();
    let expected = if known.is_empty() {
        "a value of its own: this effect lets whoever plays it set nothing".to_owned()
    } else {
        format!("one of {}", known.join(", "))
    };
    check.error(pointer, "undeclared parameter", name, expected);
}
