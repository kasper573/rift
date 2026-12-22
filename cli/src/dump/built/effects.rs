//! Every effect as it is drawn: its layers with nothing left to a default, and each parameter of
//! their shaders with the value it is drawn with.

use std::collections::BTreeMap;
use std::io;
use std::path::Path;

use engine::core::content::Content;
use engine::core::units::{Degrees, DegreesPerSec, Meters, MetersPerSec, Seconds};
use engine::core::vfx::{
    ColorFill, LayerMotion, LayerPlace, LayerRun, MeshFit, MeshShape, ParamFill, ParamKind,
    ParamValue, ParticleEmit, ParticleLook, ParticleSource, ParticleVelocity, VfxAnchor, VfxBlend,
    VfxColor, VfxDef, VfxEase, VfxLayer, VfxShaderId, VfxTrack,
};
use serde::Serialize;

use super::file_in;
use crate::dump::canonical;

/// Writes every effect of `content` into `folder`. Hands back how many.
pub fn write(content: &Content, folder: &Path) -> io::Result<usize> {
    let effects = content.table::<VfxDef>();
    for (id, def) in effects.iter() {
        canonical::write(
            &file_in(folder, id.path(content)),
            &Effect::of(content, def),
        )?;
    }
    Ok(effects.len())
}

#[derive(Serialize)]
struct Effect {
    params: Vec<Param>,
    layers: Vec<Layer>,
    /// How long one play of it goes on.
    lasts: Seconds,
    socket: Option<String>,
    on_actors_inside: Option<String>,
}

#[derive(Serialize)]
struct Param {
    name: String,
    value: Filled,
}

/// What a parameter holds: a value, or what whoever plays the effect gives it by a name.
#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Filled {
    Bool(bool),
    Number(f32),
    Color([u8; 4]),
    Light(Light),
    Given(String),
}

/// A colour with how bright it shines and how much of it covers what is behind.
#[derive(Serialize)]
struct Light {
    color: Color,
    brightness: f32,
    alpha: f32,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Color {
    Value([u8; 4]),
    Given(String),
}

#[derive(Serialize)]
struct Layer {
    draws: Drawn,
    place: Option<Place>,
    delay: Seconds,
    duration: Seconds,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Drawn {
    Shader {
        on: Surface,
        shader: String,
        params: Vec<Param>,
        blend: Blend,
    },
    Model {
        model: String,
        motion: Motion,
    },
    Particles {
        emit: Emit,
        from: Source,
        velocity: Velocity,
        gravity: f32,
        drag: f32,
        carried: f32,
        life: [Seconds; 2],
        size: Vec<Key<Meters>>,
        size_spread: [f32; 2],
        color: Vec<Key<Light>>,
        look: Look,
        blend: Blend,
    },
    Tint {
        tint: Option<Track<Light>>,
        rim: Option<Track<Light>>,
        glow: Option<Track<Light>>,
    },
    Light {
        color: Light,
        intensity: Track<f32>,
        radius: Meters,
        flicker: f32,
        shadows_from: Option<Meters>,
        aura: Option<Meters>,
    },
    Shake {
        strength: Meters,
        reach: Meters,
    },
}

/// What a layer's shader is drawn on.
#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Surface {
    Shape {
        shape: Shape,
        fit: Fit,
        motion: Motion,
        faces_viewer: bool,
    },
    Coat {
        inflate: Meters,
    },
    Ground {
        size: Meters,
        fit: bool,
        offset: [Meters; 3],
        stays: bool,
    },
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Shape {
    Band {
        angle: Degrees,
        inner: Meters,
        outer: Meters,
    },
    Tube {
        angle: Degrees,
        bottom: Meters,
        top: Meters,
        height: Meters,
        twist: Degrees,
        sides: u32,
    },
    Sphere {
        angle: Degrees,
        from: Degrees,
        to: Degrees,
    },
    PathTube {
        radius: Meters,
        jitter: Meters,
        hertz: f32,
        branches: f32,
    },
    Jaw {
        radius: Meters,
        angle: Degrees,
        teeth: u32,
    },
    Burst {
        spikes: u32,
        inner: Meters,
        outer: Meters,
    },
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Fit {
    None,
    Area,
    Cone,
    Wrap,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Blend {
    Add,
    Alpha,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Emit {
    Burst(u32),
    PerSecond(f32),
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Source {
    Point,
    Sphere { radius: Meters },
    Disc { radius: Meters, rim: bool },
    Body { radius: Meters, height: Meters },
    Area,
    Part,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Velocity {
    Out {
        speed: [MetersPerSec; 2],
        up: MetersPerSec,
    },
    Cone {
        way: [f32; 3],
        spread: Degrees,
        speed: [MetersPerSec; 2],
    },
    Swirl {
        speed: MetersPerSec,
        up: MetersPerSec,
        inward: MetersPerSec,
    },
    Normal {
        speed: [MetersPerSec; 2],
        up: MetersPerSec,
    },
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Look {
    Glow,
    Twinkle,
    Streak { stretch: f32 },
    Puff,
    Shard,
    Spike,
    Model(String),
    Rune,
    Flame,
    Smoke,
}

#[derive(Serialize)]
struct Motion {
    size: Option<Track<[f32; 3]>>,
    drift: Option<Track<[Meters; 3]>>,
    swing: Option<Track<[Degrees; 3]>>,
    spin: [DegreesPerSec; 3],
}

#[derive(Serialize)]
struct Place {
    anchor: Anchor,
    offset: [Meters; 3],
    turn: [Degrees; 3],
    roll: Degrees,
    roll_by: Option<String>,
    stays: bool,
    travel: Option<Travel>,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Anchor {
    Feet,
    Center,
    Head,
    Hand,
    Socket,
    Part,
    Top,
}

#[derive(Serialize)]
struct Travel {
    arc: Meters,
    ease: Ease,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Ease {
    Linear,
    In,
    Out,
    InOut,
    Back,
}

#[derive(Serialize)]
struct Track<T> {
    keys: Vec<Key<T>>,
    ease: Ease,
}

#[derive(Serialize)]
struct Key<T> {
    at: f32,
    value: T,
}

impl Effect {
    fn of(content: &Content, def: &VfxDef) -> Effect {
        Effect {
            params: def
                .params
                .iter()
                .map(|param| Param {
                    name: param.name.clone(),
                    value: param.default.into(),
                })
                .collect(),
            layers: def
                .layers
                .iter()
                .map(|layer| Layer::of(content, def, layer))
                .collect(),
            lasts: def.cycle(),
            socket: def.socket.clone(),
            on_actors_inside: def
                .on_actors_inside
                .map(|effect| effect.path(content).to_owned()),
        }
    }
}

impl Layer {
    fn of(content: &Content, def: &VfxDef, layer: &VfxLayer) -> Layer {
        let LayerRun { delay, duration } = layer.run();
        let shaded = |on, shader: VfxShaderId, fills, blend: VfxBlend| Drawn::Shader {
            on,
            shader: shader.path(content).to_owned(),
            params: shader_params(content, def, shader, fills),
            blend: blend.into(),
        };
        let draws = match layer {
            VfxLayer::Mesh(mesh) => shaded(
                Surface::Shape {
                    shape: (&mesh.shape).into(),
                    fit: match mesh.fit {
                        MeshFit::None => Fit::None,
                        MeshFit::Area => Fit::Area,
                        MeshFit::Cone => Fit::Cone,
                        MeshFit::Wrap => Fit::Wrap,
                    },
                    motion: (&mesh.motion).into(),
                    faces_viewer: mesh.faces_viewer,
                },
                mesh.shader,
                &mesh.params,
                mesh.blend,
            ),
            VfxLayer::Coat(coat) => shaded(
                Surface::Coat {
                    inflate: coat.inflate,
                },
                coat.shader,
                &coat.params,
                coat.blend,
            ),
            VfxLayer::Ground(ground) => shaded(
                Surface::Ground {
                    size: ground.size,
                    fit: ground.fit,
                    offset: ground.offset,
                    stays: ground.stays,
                },
                ground.shader,
                &ground.params,
                ground.blend,
            ),
            VfxLayer::Model(model) => Drawn::Model {
                model: model.model.path(),
                motion: (&model.motion).into(),
            },
            VfxLayer::Particles(particles) => Drawn::Particles {
                emit: match particles.emit {
                    ParticleEmit::Burst { count } => Emit::Burst(count),
                    ParticleEmit::Rate { per_second } => Emit::PerSecond(per_second),
                },
                from: (&particles.from).into(),
                velocity: (&particles.velocity).into(),
                gravity: particles.gravity,
                drag: particles.drag,
                carried: particles.carried,
                life: particles.life,
                size: keys(&particles.size, |size| *size),
                size_spread: particles.size_spread,
                color: keys(&particles.color, |color| color.into()),
                look: (&particles.look).into(),
                blend: particles.blend.into(),
            },
            VfxLayer::Surface(surface) => {
                let lit = |track: &Option<VfxTrack<VfxColor>>| {
                    track
                        .as_ref()
                        .map(|lit| Track::of(lit, |color| color.into()))
                };
                Drawn::Tint {
                    tint: lit(&surface.tint),
                    rim: lit(&surface.rim),
                    glow: lit(&surface.glow),
                }
            }
            VfxLayer::Light(light) => Drawn::Light {
                color: (&light.color).into(),
                intensity: Track::of(&light.intensity, |intensity| *intensity),
                radius: light.radius,
                flicker: light.flicker,
                shadows_from: light.shadows_from,
                aura: light.aura,
            },
            VfxLayer::Shake(shake) => Drawn::Shake {
                strength: shake.strength,
                reach: shake.reach,
            },
        };
        Layer {
            draws,
            place: layer.place().map(Place::from),
            delay,
            duration,
        }
    }
}

/// Every parameter `shader` declares, as `fills` fills it, and with its own default where they
/// don't or give it a value of another kind, as the shader is drawn.
fn shader_params(
    content: &Content,
    def: &VfxDef,
    shader: VfxShaderId,
    fills: &BTreeMap<String, ParamFill>,
) -> Vec<Param> {
    shader
        .get(content)
        .params
        .iter()
        .map(|param| {
            let filled = fills.get(&param.name).filter(|fill| {
                let kind = match fill {
                    ParamFill::Param { param } => def.declares(param),
                    ParamFill::Color(_) => Some(ParamKind::Color),
                    ParamFill::Value(value) => Some(value.kind()),
                };
                kind == Some(param.kind)
            });
            Param {
                name: param.name.clone(),
                value: match filled {
                    None => param.default.into(),
                    Some(ParamFill::Param { param }) => Filled::Given(param.clone()),
                    Some(ParamFill::Color(color)) => Filled::Light(color.into()),
                    Some(ParamFill::Value(value)) => (*value).into(),
                },
            }
        })
        .collect()
}

fn keys<T, U>(keys: &[(f32, T)], of: impl Fn(&T) -> U) -> Vec<Key<U>> {
    keys.iter()
        .map(|(at, value)| Key {
            at: *at,
            value: of(value),
        })
        .collect()
}

impl<T> Track<T> {
    fn of<U>(track: &VfxTrack<U>, of: impl Fn(&U) -> T) -> Track<T> {
        Track {
            keys: keys(&track.keys, of),
            ease: track.ease.into(),
        }
    }
}

impl From<ParamValue> for Filled {
    fn from(value: ParamValue) -> Filled {
        match value {
            ParamValue::Bool(value) => Filled::Bool(value),
            ParamValue::Number(value) => Filled::Number(value),
            ParamValue::Color(value) => Filled::Color(value.into()),
        }
    }
}

impl From<&VfxColor> for Light {
    fn from(color: &VfxColor) -> Light {
        Light {
            color: match &color.color {
                ColorFill::Value(value) => Color::Value((*value).into()),
                ColorFill::Param { param } => Color::Given(param.clone()),
            },
            brightness: color.brightness,
            alpha: color.alpha,
        }
    }
}

impl From<&LayerPlace> for Place {
    fn from(place: &LayerPlace) -> Place {
        Place {
            anchor: match place.anchor {
                VfxAnchor::Feet => Anchor::Feet,
                VfxAnchor::Center => Anchor::Center,
                VfxAnchor::Head => Anchor::Head,
                VfxAnchor::Hand => Anchor::Hand,
                VfxAnchor::Socket => Anchor::Socket,
                VfxAnchor::Part => Anchor::Part,
                VfxAnchor::Top => Anchor::Top,
            },
            offset: place.offset,
            turn: place.turn,
            roll: place.roll,
            roll_by: place.roll_by.clone(),
            stays: place.stays,
            travel: place.travel.as_ref().map(|travel| Travel {
                arc: travel.arc,
                ease: travel.ease.into(),
            }),
        }
    }
}

impl From<&LayerMotion> for Motion {
    fn from(motion: &LayerMotion) -> Motion {
        Motion {
            size: motion.size.as_ref().map(|size| Track::of(size, |at| *at)),
            drift: motion
                .drift
                .as_ref()
                .map(|drift| Track::of(drift, |at| *at)),
            swing: motion
                .swing
                .as_ref()
                .map(|swing| Track::of(swing, |at| *at)),
            spin: motion.spin,
        }
    }
}

impl From<VfxEase> for Ease {
    fn from(ease: VfxEase) -> Ease {
        match ease {
            VfxEase::Linear => Ease::Linear,
            VfxEase::In => Ease::In,
            VfxEase::Out => Ease::Out,
            VfxEase::InOut => Ease::InOut,
            VfxEase::Back => Ease::Back,
        }
    }
}

impl From<VfxBlend> for Blend {
    fn from(blend: VfxBlend) -> Blend {
        match blend {
            VfxBlend::Add => Blend::Add,
            VfxBlend::Alpha => Blend::Alpha,
        }
    }
}

impl From<&MeshShape> for Shape {
    fn from(shape: &MeshShape) -> Shape {
        match *shape {
            MeshShape::Band {
                angle,
                inner,
                outer,
            } => Shape::Band {
                angle,
                inner,
                outer,
            },
            MeshShape::Tube {
                angle,
                bottom,
                top,
                height,
                twist,
                sides,
            } => Shape::Tube {
                angle,
                bottom,
                top,
                height,
                twist,
                sides,
            },
            MeshShape::Sphere { angle, from, to } => Shape::Sphere { angle, from, to },
            MeshShape::PathTube {
                radius,
                jitter,
                rate,
                branches,
            } => Shape::PathTube {
                radius,
                jitter,
                hertz: rate.0,
                branches,
            },
            MeshShape::Jaw {
                radius,
                angle,
                teeth,
            } => Shape::Jaw {
                radius,
                angle,
                teeth,
            },
            MeshShape::Burst {
                spikes,
                inner,
                outer,
            } => Shape::Burst {
                spikes,
                inner,
                outer,
            },
        }
    }
}

impl From<&ParticleSource> for Source {
    fn from(source: &ParticleSource) -> Source {
        match *source {
            ParticleSource::Point => Source::Point,
            ParticleSource::Sphere { radius } => Source::Sphere { radius },
            ParticleSource::Disc { radius, rim } => Source::Disc { radius, rim },
            ParticleSource::Body { radius, height } => Source::Body { radius, height },
            ParticleSource::Area => Source::Area,
            ParticleSource::Part => Source::Part,
        }
    }
}

impl From<&ParticleVelocity> for Velocity {
    fn from(velocity: &ParticleVelocity) -> Velocity {
        match *velocity {
            ParticleVelocity::Out { speed, up } => Velocity::Out { speed, up },
            ParticleVelocity::Cone { way, spread, speed } => Velocity::Cone { way, spread, speed },
            ParticleVelocity::Swirl { speed, up, inward } => Velocity::Swirl { speed, up, inward },
            ParticleVelocity::Normal { speed, up } => Velocity::Normal { speed, up },
        }
    }
}

impl From<&ParticleLook> for Look {
    fn from(look: &ParticleLook) -> Look {
        match look {
            ParticleLook::Glow => Look::Glow,
            ParticleLook::Twinkle => Look::Twinkle,
            ParticleLook::Streak { stretch } => Look::Streak { stretch: *stretch },
            ParticleLook::Puff => Look::Puff,
            ParticleLook::Shard => Look::Shard,
            ParticleLook::Spike => Look::Spike,
            ParticleLook::Model { model } => Look::Model(model.path()),
            ParticleLook::Rune => Look::Rune,
            ParticleLook::Flame => Look::Flame,
            ParticleLook::Smoke => Look::Smoke,
        }
    }
}
