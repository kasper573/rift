//! The glyph of light on the ground at each place of the character select area: pictures drawn
//! added over the ground, each turning and breathing on its own, and motes rising off the chosen
//! place's. How it looks is the game's, a fixture every game provides; the engine only eases it
//! between how it shows at a free place, under the pointer and at the chosen place. It lies
//! draped over the ground, whatever its shape: its layers turn and grow by moving their pictures
//! over it, never by moving it, so it never lifts off a slope or sinks into a rise.

use std::f32::consts::{PI, TAU};

use bevy::asset::RenderAssetUsages;
use bevy::light::NotShadowCaster;
use bevy::math::{Affine2, DVec2};
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::content::{Content, ContentFile, Fixture, ImageRef, Nearby, RowCheck};
use crate::core::math::{Pos, Rgb};
use crate::core::render::{RenderOrigin, ground_height};
use crate::core::units::{DegreesPerSec, Meters, Seconds};

/// The glyphs every game provides at their place under `fixtures/`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, strum::IntoStaticStr, strum::VariantArray)]
#[strum(serialize_all = "snake_case")]
pub enum GlyphFixture {
    /// The glyph on the ground at each place of the character select area.
    Place,
}

impl Fixture for GlyphFixture {
    type Row = GlyphDef;
    const FOLDER: Option<&'static str> = None;
}

/// A glyph of light lying on the ground.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GlyphDef {
    /// How wide it lies, across its pictures.
    pub size: Meters,
    /// Its pictures, each drawn added over the ground and those before it.
    pub layers: Vec<GlyphLayer>,
    /// The specks of light that rise off it while it shows whole.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub motes: Option<GlyphMotes>,
    /// How long one breath of its layers lasts.
    pub breath: Seconds,
    /// How long it takes to brighten or dim as it is pointed at, chosen or left.
    pub ease: Seconds,
    /// How long it takes to grow to its whole size once chosen, overshooting a little first.
    pub grow: Seconds,
    /// How much of its whole size it lies at while it isn't chosen.
    pub unchosen_size: f32,
}

/// One picture of a glyph, square and centred on it: white where it lights the ground, clear
/// where it doesn't.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GlyphLayer {
    pub picture: ImageRef,
    pub color: Rgb,
    /// How many times as bright as its colour it shows at full strength: past one it glows.
    pub glow: f32,
    /// How fast it turns, seen from above; a negative speed turns it the other way.
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "is_still")]
    pub spin: DegreesPerSec,
    /// How much it dims with each breath, of its strength.
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "is_zero")]
    pub pulse: f32,
    /// How far into each breath it is brightest, of a breath.
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "is_zero")]
    pub phase: f32,
    /// How strongly it shows in each of the glyph's states, of its full strength.
    pub shown: GlyphStrengths,
}

/// How strongly something of a glyph shows at a free place, at one the pointer is on, and at the
/// chosen place.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GlyphStrengths {
    pub free: f32,
    pub pointed: f32,
    pub chosen: f32,
}

/// The specks of light that rise off a glyph shown whole, each from a point round its middle,
/// and fade as they rise.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GlyphMotes {
    pub picture: ImageRef,
    pub color: Rgb,
    pub glow: f32,
    pub count: u32,
    /// How wide a mote is at its fullest.
    pub size: Meters,
    /// How high one rises before it is gone.
    pub rise: Meters,
    /// How long one takes to rise.
    pub lasts: Seconds,
    /// How far from the glyph's middle they rise, nearest and furthest, of half its width.
    pub nearest: f32,
    pub furthest: f32,
}

impl ContentFile for GlyphDef {
    const TABLE: &'static str = "glyph";

    fn fresh(near: &Nearby) -> Result<GlyphDef, String> {
        let shown = GlyphStrengths {
            free: 0.2,
            pointed: 0.6,
            chosen: 1.0,
        };
        Ok(GlyphDef {
            size: Meters(1.5),
            layers: vec![GlyphLayer {
                picture: near.image()?,
                color: Rgb::WHITE,
                glow: 1.0,
                spin: DegreesPerSec(0.0),
                pulse: 0.0,
                phase: 0.0,
                shown,
            }],
            motes: None,
            breath: Seconds(3.0),
            ease: Seconds(0.3),
            grow: Seconds(0.5),
            unchosen_size: 0.9,
        })
    }

    fn check(&self, cx: &mut RowCheck) {
        cx.range("/size", self.size.0, 0.1, 20.0, "meters");
        if self.layers.is_empty() {
            cx.error(
                "/layers",
                "no layer",
                "a glyph with no picture",
                "a layer at the least",
            );
        }
        for (index, layer) in self.layers.iter().enumerate() {
            let at = format!("/layers/{index}");
            cx.at_least(format!("{at}/glow"), layer.glow, 0.0, "times its colour");
            cx.range(
                format!("{at}/pulse"),
                layer.pulse,
                0.0,
                1.0,
                "of its strength",
            );
            cx.range(format!("{at}/phase"), layer.phase, 0.0, 1.0, "of a breath");
            layer.shown.check(&format!("{at}/shown"), cx);
        }
        if let Some(motes) = &self.motes {
            cx.at_least("/motes/glow", motes.glow, 0.0, "times its colour");
            cx.range("/motes/count", motes.count, 1, 200, "motes");
            cx.at_least("/motes/size", motes.size.0, 0.001, "meters");
            cx.at_least("/motes/lasts", motes.lasts.0, 0.1, "seconds");
            cx.range(
                "/motes/nearest",
                motes.nearest,
                0.0,
                1.0,
                "of half its width",
            );
            cx.range(
                "/motes/furthest",
                motes.furthest,
                motes.nearest,
                1.0,
                "of half its width",
            );
        }
        cx.at_least("/breath", self.breath.0, 0.1, "seconds");
        cx.at_least("/ease", self.ease.0, 0.0, "seconds");
        cx.at_least("/grow", self.grow.0, 0.0, "seconds");
        cx.range(
            "/unchosen_size",
            self.unchosen_size,
            0.1,
            1.0,
            "of its whole size",
        );
    }
}

impl GlyphStrengths {
    fn check(&self, at: &str, cx: &mut RowCheck) {
        for (state, strength) in [
            ("free", self.free),
            ("pointed", self.pointed),
            ("chosen", self.chosen),
        ] {
            cx.range(
                format!("{at}/{state}"),
                strength,
                0.0,
                1.0,
                "of its strength",
            );
        }
    }

    fn at(&self, show: GlyphShow) -> f32 {
        match show {
            GlyphShow::Hidden => 0.0,
            GlyphShow::Free => self.free,
            GlyphShow::Pointed => self.pointed,
            GlyphShow::Chosen => self.chosen,
        }
    }
}

/// How a place's glyph shows: not at all, as a free place, under the pointer, or whole where the
/// chosen character stands.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GlyphShow {
    #[default]
    Hidden,
    Free,
    Pointed,
    Chosen,
}

impl LaidGlyph {
    /// How it was last asked to show.
    pub fn shown(&self) -> GlyphShow {
        self.shown
    }
}

/// A glyph lying at one place: the entity it hangs under, each layer's material and how strongly
/// it shows now, its motes, and how far it has grown toward its chosen size.
pub struct LaidGlyph {
    root: Entity,
    at: Pos<Meters>,
    base: Meters,
    layers: Vec<(Handle<StandardMaterial>, f32)>,
    motes: Vec<Entity>,
    mote_material: Option<Handle<StandardMaterial>>,
    motes_shown: f32,
    grown: f32,
    shown: GlyphShow,
}

/// Lays the place glyph at `at`, over the ground as it lies now, dark until shown.
pub fn lay(world: &mut World, at: Pos<Meters>) -> LaidGlyph {
    let origin = *world.resource::<RenderOrigin>();
    let content = world.resource::<Content>().clone();
    let def = GlyphFixture::Place.get(&content);
    let base = ground_height(world, at);
    let disc = draped(world, def, at, base);
    let disc = world.resource_mut::<Assets<Mesh>>().add(disc);
    let root = world
        .spawn((
            Transform::from_translation(origin.world_point(at, base)),
            Visibility::default(),
        ))
        .id();
    let layers = def
        .layers
        .iter()
        .enumerate()
        .map(|(index, layer)| {
            let material = glowing(world, &layer.picture);
            world.spawn((
                Mesh3d(disc.clone()),
                MeshMaterial3d(material.clone()),
                Transform::from_xyz(0.0, index as f32 * LAYER_GAP.0 as f32, 0.0),
                NotShadowCaster,
                ChildOf(root),
            ));
            (material, 0.0)
        })
        .collect();
    let (motes, mote_material) = match &def.motes {
        Some(motes) => {
            let material = glowing(world, &motes.picture);
            let speck = world
                .resource_mut::<Assets<Mesh>>()
                .add(Rectangle::new(motes.size.0 as f32, motes.size.0 as f32));
            let laid = (0..motes.count)
                .map(|_| {
                    world
                        .spawn((
                            Mesh3d(speck.clone()),
                            MeshMaterial3d(material.clone()),
                            Transform::from_scale(Vec3::ZERO),
                            NotShadowCaster,
                            ChildOf(root),
                        ))
                        .id()
                })
                .collect();
            (laid, Some(material))
        }
        None => (Vec::new(), None),
    };
    LaidGlyph {
        root,
        at,
        base,
        layers,
        motes,
        mote_material,
        motes_shown: 0.0,
        grown: 0.0,
        shown: GlyphShow::Hidden,
    }
}

impl LaidGlyph {
    /// Eases the glyph `dt` further toward how `show` has it show, and moves its layers and
    /// motes on to `time`, its motes facing `eye`.
    pub fn show(
        &mut self,
        world: &mut World,
        show: GlyphShow,
        time: Seconds,
        dt: Seconds,
        eye: Vec3,
    ) {
        let origin = *world.resource::<RenderOrigin>();
        self.shown = show;
        let content = world.resource::<Content>().clone();
        let def = GlyphFixture::Place.get(&content);
        let chosen = if show == GlyphShow::Chosen { 1.0 } else { 0.0 };
        self.grown = toward(self.grown, chosen, step(dt, def.grow));
        let size = def.unchosen_size + (1.0 - def.unchosen_size) * overshot(self.grown);
        let breath = TAU * time.0 / def.breath.0;
        let eased = step(dt, def.ease);
        for ((material, shown), layer) in self.layers.iter_mut().zip(&def.layers) {
            *shown = toward(*shown, layer.shown.at(show), eased);
            let pulse = 1.0 - layer.pulse * (0.5 - 0.5 * (breath - TAU * layer.phase).cos());
            let turned = layer.spin.0.to_radians() * time.0;
            let mut materials = world.resource_mut::<Assets<StandardMaterial>>();
            if let Some(mut drawn) = materials.get_mut(material.id()) {
                drawn.base_color = light(layer.color, layer.glow * *shown * pulse);
                drawn.uv_transform = Affine2::from_translation(Vec2::splat(0.5))
                    * Affine2::from_angle(turned)
                    * Affine2::from_scale(Vec2::splat(1.0 / size))
                    * Affine2::from_translation(Vec2::splat(-0.5));
            }
        }
        let Some(motes) = &def.motes else {
            return;
        };
        self.motes_shown = toward(self.motes_shown, chosen, eased);
        if let Some(material) = &self.mote_material
            && let Some(mut drawn) = world
                .resource_mut::<Assets<StandardMaterial>>()
                .get_mut(material.id())
        {
            drawn.base_color = light(motes.color, motes.glow * self.motes_shown);
        }
        let root = origin.world_point(self.at, self.base);
        let half = def.size.0 / 2.0;
        for (index, mote) in self.motes.iter().enumerate() {
            let seed = index as f32 * GOLDEN_TURN;
            let risen = (time.0 / motes.lasts.0 * (1.0 + 0.2 * (seed * 3.1).sin().abs())
                + seed * 0.37)
                .fract();
            let angle = seed + time.0 * 0.25;
            let reach = half
                * f64::from(
                    size * (motes.nearest
                        + (motes.furthest - motes.nearest) * (seed * 1.7).sin().abs()),
                );
            let across = DVec2::new(f64::from(angle.cos()), f64::from(angle.sin())) * reach;
            let under = ground_height(world, Pos::new(self.at.x + across.x, self.at.y + across.y));
            let local = Vec3::new(
                across.x as f32,
                (under.0 - self.base.0 + LIFT.0 + f64::from(risen) * motes.rise.0) as f32,
                across.y as f32,
            );
            let wide = (risen * PI).sin() * self.motes_shown;
            if let Some(mut transform) = world.get_mut::<Transform>(*mote) {
                transform.translation = local;
                transform.rotation = Transform::IDENTITY
                    .looking_to(root + local - eye, Vec3::Y)
                    .rotation;
                transform.scale = Vec3::splat(wide.max(0.0));
            }
        }
    }

    pub fn despawn(self, world: &mut World) {
        if let Ok(root) = world.get_entity_mut(self.root) {
            root.despawn();
        }
    }
}

/// How far over the ground a glyph lies, and its layers over each other.
const LIFT: Meters = Meters(0.025);
const LAYER_GAP: Meters = Meters(0.003);
/// How many rings and spokes its disc is draped in.
const RINGS: u32 = 28;
const SPOKES: u32 = 96;
/// How far past its pictures its disc reaches, so a picture shrunk and turned stays on it.
const REACH: f64 = 1.08;
/// The turn between one mote and the next, which spreads any number of them evenly round.
const GOLDEN_TURN: f32 = 2.399_963;

/// A disc as wide as the glyph and a little more, lying over the ground round `at`, `LIFT` above
/// it: its positions from `base` up, its picture spanning the glyph's size.
fn draped(world: &World, def: &GlyphDef, at: Pos<Meters>, base: Meters) -> Mesh {
    let size = def.size.0;
    let reach = size / 2.0 * REACH;
    let mut positions = Vec::new();
    let mut uvs = Vec::new();
    let mut put = |local: DVec2| {
        let ground = ground_height(world, Pos::new(at.x + local.x, at.y + local.y));
        positions.push([
            local.x as f32,
            (ground.0 - base.0 + LIFT.0) as f32,
            local.y as f32,
        ]);
        uvs.push([(0.5 + local.x / size) as f32, (0.5 + local.y / size) as f32]);
    };
    put(DVec2::ZERO);
    for ring in 1..=RINGS {
        let radius = reach * ring as f64 / RINGS as f64;
        for spoke in 0..SPOKES {
            let angle = f64::from(TAU) * spoke as f64 / SPOKES as f64;
            put(DVec2::new(angle.cos(), angle.sin()) * radius);
        }
    }
    let on_ring = |ring: u32, spoke: u32| 1 + (ring - 1) * SPOKES + spoke % SPOKES;
    let mut indices = Vec::new();
    for spoke in 0..SPOKES {
        indices.extend([0, on_ring(1, spoke + 1), on_ring(1, spoke)]);
    }
    for ring in 1..RINGS {
        for spoke in 0..SPOKES {
            let (a, b) = (on_ring(ring, spoke), on_ring(ring, spoke + 1));
            let (c, d) = (on_ring(ring + 1, spoke), on_ring(ring + 1, spoke + 1));
            indices.extend([a, b, d, a, d, c]);
        }
    }
    let normals = vec![[0.0, 1.0, 0.0]; positions.len()];
    Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    )
    .with_inserted_indices(Indices::U32(indices))
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
    .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, normals)
    .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, uvs)
}

/// A material that adds `picture` to what lies under it, unlit, dark until given a colour.
fn glowing(world: &mut World, picture: &ImageRef) -> Handle<StandardMaterial> {
    let texture = world.resource::<crate::core::work::Work>().load(
        world.resource::<AssetServer>(),
        &crate::core::assets::TEXTURES,
        picture.path(),
    );
    world
        .resource_mut::<Assets<StandardMaterial>>()
        .add(StandardMaterial {
            base_color: Color::NONE,
            base_color_texture: Some(texture),
            alpha_mode: AlphaMode::Add,
            unlit: true,
            fog_enabled: false,
            double_sided: true,
            cull_mode: None,
            ..default()
        })
}

fn light(color: Rgb, strength: f32) -> Color {
    let linear = color.color().to_linear();
    Color::LinearRgba(LinearRgba::rgb(
        linear.red * strength,
        linear.green * strength,
        linear.blue * strength,
    ))
}

fn step(dt: Seconds, over: Seconds) -> f32 {
    if over.0 > 0.0 { dt.0 / over.0 } else { 1.0 }
}

fn toward(from: f32, to: f32, step: f32) -> f32 {
    if from < to {
        (from + step).min(to)
    } else {
        (from - step).max(to)
    }
}

/// How far grown a glyph is, `x` of the way there: past whole a little before settling, so it
/// lands rather than stops.
fn overshot(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    let left = 1.0 - x;
    1.0 - left * left * left + 0.18 * (x * PI).sin() * left
}

fn is_still(speed: &DegreesPerSec) -> bool {
    speed.0 == 0.0
}

fn is_zero(value: &f32) -> bool {
    *value == 0.0
}
