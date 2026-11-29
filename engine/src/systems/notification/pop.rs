use std::collections::HashMap;

use bevy::asset::RenderAssetUsages;
use bevy::ecs::entity::MapEntities;
use bevy::image::ImageSampler;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use strum::{IntoStaticStr, VariantArray};
use ui::face::Face;
use ui::raster::{Stretch, raster_line};

use super::{Notification, NotificationKind, NotificationSent};
use crate::core::content::fixture::FixtureLock;
use crate::core::content::{Content, Fixture, ImageRef, Nearby, RowCheck};
use crate::core::gui;
use crate::core::math::{Rgb, Rgba, Rng};
use crate::core::render::camera;
use crate::core::render::transition::WorldViewSystems;
use crate::core::render::window_point;
use crate::core::text::LineText;
use crate::core::time::{self, WallClock};
use crate::core::units::{Meters, Seconds};
use crate::core::vfx::render::{
    Run, SiteFrame, SiteTexture, compiled_shader, hide, present_shader, screen_piece,
};
use crate::core::vfx::uniform::{ParamsUniform, ShaderValue};
use crate::core::vfx::{
    ParamKind, ParamValue, ShaderParam, Stage, VfxParams, VfxShaderDef, VfxShaderId,
};
use crate::systems::GameSettings;
use crate::systems::actor::{Hitbox, plate};
use crate::systems::combat::damage_type::DamageTypeId;
use crate::systems::combat::{self, Verdict};
use crate::systems::messages;
use crate::systems::movement::RenderPosition;
use crate::systems::player::session;
use crate::systems::screen::ClientScreen;
use crate::systems::skill::SkillId;
use crate::systems::status::StatusEffectId;
use crate::systems::visibility;

const FACE: Face = Face::SmallCapsBold;
const SIZE: f32 = 35.0;
const PAD: u32 = 6;
const SPREAD: f32 = 0.6;
const SPEED: (f32, f32) = (210.0, 270.0);
const FALL: f32 = 600.0;
const SCATTER: f32 = 10.0;
/// How far apart a pop starts from one it gives way to.
const GAP: f32 = 4.0;
const PUNCH: f32 = 0.6;
const PUNCH_SECS: f32 = 0.16;
const BODY_SHARE: f32 = 0.35;
const TEXTS_KEPT: usize = 256;
const ICON_GAP: f32 = 4.0;

/// Bursts `text` out of `actor` for everyone who sees it, drawn by `shader` with `params`, or by
/// the game's own pop shader when no shader is given. A pop is feedback of the moment: it is not
/// kept in anyone's history.
pub fn pop(
    world: &mut World,
    actor: Entity,
    text: impl Into<String>,
    shader: Option<VfxShaderId>,
    params: VfxParams,
) {
    burst_out(world, actor, text.into(), shader, params, PopSubject::Words);
}

/// A pop that tells of `subject` and wears what that calls for around `text`, drawn by the
/// game's own shader for the kind of moment it marks.
pub fn pop_about(
    world: &mut World,
    actor: Entity,
    text: impl Into<String>,
    look: PopShader,
    subject: PopSubject,
) {
    let shader = look.id(world.resource::<Content>());
    let params = VfxParams::default();
    burst_out(world, actor, text.into(), Some(shader), params, subject);
}

/// What a pop tells of beside its words, which decides what it wears: a picture before them and
/// a word after them.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, Default, PartialEq)]
pub enum PopSubject {
    #[default]
    Words,
    /// A status that a ward kept off the actor: the status's icon and the word for it.
    Warded(StatusEffectId),
    /// A move the actor would not be taken on: the word for it, after the icon of the skill
    /// that would have moved it, when one would.
    Unmoved(Option<SkillId>),
    /// The blows one effect landed on the actor at one moment, told as one number: what they
    /// took together of the part the pop tells of, which the pop's text says, in the game's
    /// style for a blow of that size. What shields took is told apart from what health took, with
    /// the word for it after. When none of them could touch the actor, it says so instead, with
    /// the word for it after the icon of the damage that could not.
    Blows {
        blows: Vec<PoppedBlow>,
        /// The status whose script dealt them, when one did.
        tick: Option<StatusEffectId>,
        part: PoppedPart,
    },
    /// Shield a strip took off the actor, `points` of it, which the pop's text says, with the
    /// word for it after.
    Stripped { points: f32 },
}

/// One of the blows a pop totals: the health it took, the points of shield it took, of what,
/// and what it came to.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq)]
pub struct PoppedBlow {
    pub amount: f32,
    pub absorbed: f32,
    pub of: Option<DamageTypeId>,
    pub verdict: Verdict,
}

/// Which of what blows took a pop of them tells.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PoppedPart {
    Health,
    Shields,
}

/// How the game draws the number a blow pops, by whom it struck, and the number of what shields
/// lost.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct DamageNotificationStyles {
    /// For a blow that struck someone the player's character is an enemy of.
    pub damage_to_enemies: DamageStyles,
    /// For a blow that struck the player's character, or anyone else it is no enemy of.
    pub damage_to_allies: DamageStyles,
    /// For what shields took of a blow, or what a strip took of them, whoever held them.
    pub shields: DamageStyles,
}

impl DamageNotificationStyles {
    pub fn check(&self, pointer: &str, check: &mut RowCheck) {
        self.damage_to_enemies
            .check(&format!("{pointer}/damage_to_enemies"), check);
        self.damage_to_allies
            .check(&format!("{pointer}/damage_to_allies"), check);
        self.shields.check(&format!("{pointer}/shields"), check);
    }

    fn toward(&self, enemy: bool) -> &DamageStyles {
        if enemy {
            &self.damage_to_enemies
        } else {
            &self.damage_to_allies
        }
    }
}

/// Styles for blows by how much they took, from the least to the most. Each holds from its own
/// amount up to the next one's, so every amount has one style and no two share one.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(transparent)]
pub struct DamageStyles(pub Vec<DamageStyle>);

impl DamageStyles {
    fn check(&self, pointer: &str, check: &mut RowCheck) {
        let expected = "styles from the least damage to the most, the first from 0";
        match self.0.first() {
            Some(first) if first.from == 0.0 => {}
            Some(first) => check.error(format!("{pointer}/0/from"), "out of range", first.from, 0),
            None => check.error(pointer, "empty", "no style", expected),
        }
        for (index, pair) in self.0.windows(2).enumerate() {
            if pair[1].from <= pair[0].from {
                let at = format!("{pointer}/{}/from", index + 1);
                let above = format!("more than the style before it, {}", pair[0].from);
                check.error(at, "out of order", pair[1].from, above);
            }
        }
        for (index, style) in self.0.iter().enumerate() {
            if style.size <= 0.0 {
                let at = format!("{pointer}/{index}/size");
                check.error(at, "out of range", style.size, "more than 0 pixels");
            }
        }
    }

    /// The style of a blow that took `amount`.
    fn of(&self, amount: f32) -> Option<&DamageStyle> {
        self.0.iter().rev().find(|style| style.from <= amount)
    }
}

#[derive(JsonSchema, Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct DamageStyle {
    /// The least a blow takes to be drawn so. The style holds up to where the next one starts.
    pub from: f32,
    /// How tall the number is drawn, in pixels.
    pub size: f32,
    pub color: Rgb,
}

/// The shaders every game provides for the pops that burst out of actors, one look for each kind of
/// moment they mark.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, VariantArray, IntoStaticStr)]
#[strum(serialize_all = "snake_case")]
pub enum PopShader {
    Pop,
    DamagePop,
    HealPop,
    StatusPop,
    ImmunePop,
    LevelPop,
    FailurePop,
}

impl Fixture for PopShader {
    type Row = VfxShaderDef;
    const FOLDER: Option<&'static str> = Some("vfx");

    fn locks(self) -> Vec<FixtureLock> {
        VfxShaderDef::fixture_locks(Stage::TEXT, &self.params())
    }

    fn fresh(self, near: &Nearby) -> Result<VfxShaderDef, String> {
        VfxShaderDef::fixture_fresh(near, Stage::TEXT, self.params())
    }
}

impl PopShader {
    /// What the engine fills in of the shader's parameters: for a blow, the colour of the style
    /// the game gives one of its size, and for a status, the colour the status pops in.
    fn params(self) -> Vec<ShaderParam> {
        match self {
            PopShader::DamagePop | PopShader::StatusPop => vec![ShaderParam {
                name: TINT.to_owned(),
                kind: ParamKind::Color,
                default: ParamValue::Color(Rgba::WHITE),
                min: None,
                max: None,
            }],
            _ => Vec::new(),
        }
    }
}

/// A pop drawn by the game's own shader for the kind of moment it marks.
pub fn pop_as(world: &mut World, actor: Entity, text: impl Into<String>, look: PopShader) {
    let shader = look.id(world.resource::<Content>());
    pop(world, actor, text, Some(shader), VfxParams::default());
}

/// The name of a status its bearer has just gained, in the colour the status pops in.
pub fn pop_status(world: &mut World, actor: Entity, name: impl Into<String>, color: Rgb) {
    let shader = PopShader::StatusPop.id(world.resource::<Content>());
    pop(
        world,
        actor,
        name,
        Some(shader),
        VfxParams(vec![tinted(color)]),
    );
}

pub struct PopPlugin;

impl Plugin for PopPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Pops>()
            .init_resource::<PopTexts>()
            .add_systems(
                PostUpdate,
                burst
                    .in_set(WorldViewSystems)
                    .run_if(in_state(ClientScreen::Area)),
            )
            .add_systems(OnExit(ClientScreen::Area), super::forget::<Pops>);
    }
}

pub fn show(world: &mut World, sent: NotificationSent) {
    let NotificationKind::Pop {
        shader,
        params,
        subject,
        ..
    } = sent.notification.kind
    else {
        return;
    };
    let Some(actor) = sent.actor.filter(|actor| world.get_entity(*actor).is_ok()) else {
        return;
    };
    let content = world.resource::<Content>().clone();
    let shader = shader.unwrap_or_else(|| PopShader::Pop.id(&content));
    let dress = PopDress::of(world, &content, actor, &subject);
    let said = sent.notification.text.plain_words(&content);
    let texture = text_texture(world, &said, &dress);
    let mut params = params;
    params.0.extend(dress.tint.map(tinted));
    let born = time::uptime(world);
    let mut piece = || {
        let piece = screen_piece(world);
        world
            .entity_mut(piece)
            .insert(DespawnOnExit(ClientScreen::Area));
        piece
    };
    let words = piece();
    let icon = dress.icon.map(|image| (piece(), image));
    let body = texture.body(icon.is_some());
    // A pop out of an actor wearing a plate starts over the plate, clear of the name.
    let over_plate = origin(world, actor)
        .zip(plate::top(world, actor))
        .map_or(0.0, |(origin, plate)| origin.y - plate + GAP + body.max.y);
    let over_plate = over_plate.max(0.0);
    let mut pops = world.resource_mut::<Pops>();
    let (start, launch) = pops.throw(actor, born, body, over_plate);
    pops.live.push(LivePop {
        words,
        icon,
        actor,
        subject,
        texture,
        shader,
        params,
        born,
        body,
        start,
        launch,
    });
}

/// A pop in the air: the actor it bursts out of, its words and what it tells of.
#[derive(MapEntities, Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
pub struct ShownPop {
    #[entities]
    #[schemars(with = "u64")]
    pub actor: Entity,
    pub text: String,
    pub subject: PopSubject,
}

pub fn shown(world: &World) -> Vec<ShownPop> {
    world
        .resource::<Pops>()
        .live
        .iter()
        .map(|pop| ShownPop {
            actor: pop.actor,
            text: pop.texture.said.clone(),
            subject: pop.subject.clone(),
        })
        .collect()
}

/// The statuses a ward has just kept off `actor`, for as long as the pops that told of it are in
/// the air.
pub fn warded_off(world: &World, actor: Entity) -> Vec<StatusEffectId> {
    world
        .resource::<Pops>()
        .live
        .iter()
        .filter(|pop| pop.actor == actor)
        .filter_map(|pop| match pop.subject {
            PopSubject::Warded(status) => Some(status),
            PopSubject::Words
            | PopSubject::Unmoved(_)
            | PopSubject::Blows { .. }
            | PopSubject::Stripped { .. } => None,
        })
        .collect()
}

/// What a pop wears for its subject.
struct PopDress {
    icon: Option<ImageRef>,
    word: Option<String>,
    /// How large it is beside a pop of words alone.
    scale: f32,
    /// The colour its shader inks its words in, where the shader takes one.
    tint: Option<Rgb>,
}

impl Default for PopDress {
    fn default() -> PopDress {
        PopDress {
            icon: None,
            word: None,
            scale: 1.0,
            tint: None,
        }
    }
}

impl PopDress {
    fn of(world: &World, content: &Content, actor: Entity, subject: &PopSubject) -> PopDress {
        let words = &messages::of(content).combat;
        match subject {
            PopSubject::Words => PopDress::default(),
            &PopSubject::Warded(status) => PopDress {
                icon: Some(status.get(content).icon.clone()),
                word: Some(words.immune().to_owned()),
                ..PopDress::default()
            },
            &PopSubject::Unmoved(skill) => PopDress {
                icon: skill.map(|skill| skill.get(content).icon.clone()),
                word: Some(words.immune().to_owned()),
                ..PopDress::default()
            },
            &PopSubject::Stripped { points } => {
                PopDress::of_shields(content, points, words.stripped())
            }
            PopSubject::Blows {
                blows,
                part: PoppedPart::Shields,
                ..
            } => {
                let points: f32 = blows.iter().map(|blow| blow.absorbed).sum();
                PopDress::of_shields(content, points, words.absorbed())
            }
            PopSubject::Blows { blows, .. } => {
                let amount: f32 = blows.iter().map(|blow| blow.amount).sum();
                if amount <= 0.0 {
                    let stopped = blows.iter().find_map(|blow| blow.of);
                    return PopDress {
                        icon: stopped.map(|of| of.get(content).icon.clone()),
                        word: Some(words.immune().to_owned()),
                        ..PopDress::default()
                    };
                }
                let struck_foe = session::me(world).is_some_and(|me| {
                    combat::relation(world, me, actor) == combat::Relation::Enemy
                });
                let styles = &content.built::<GameSettings>().damage_notification_styles;
                let style = styles.toward(struck_foe).of(amount);
                PopDress {
                    scale: style.map_or(1.0, |style| style.size / SIZE),
                    tint: style.map(|style| style.color),
                    ..PopDress::default()
                }
            }
        }
    }
}

impl PopDress {
    /// The dress of a number of `points` of shield lost, in the game's style for shields, with
    /// `word` after it.
    fn of_shields(content: &Content, points: f32, word: &str) -> PopDress {
        let styles = &content.built::<GameSettings>().damage_notification_styles;
        let style = styles.shields.of(points);
        PopDress {
            word: Some(word.to_owned()),
            scale: style.map_or(1.0, |style| style.size / SIZE),
            tint: style.map(|style| style.color),
            ..PopDress::default()
        }
    }
}

/// The parameter a pop shader takes the colour of its words in, where the engine gives it one.
pub const TINT: &str = "tint";

fn tinted(color: Rgb) -> (String, ParamValue) {
    let [r, g, b] = color.0;
    (
        TINT.to_owned(),
        ParamValue::Color(Rgba::from([r, g, b, 255])),
    )
}

#[derive(Resource)]
struct Pops {
    live: Vec<LivePop>,
    rng: Rng,
}

impl Default for Pops {
    fn default() -> Pops {
        Pops {
            live: Vec::new(),
            rng: Rng::from_entropy(),
        }
    }
}

impl Pops {
    /// Where a pop that covers `body` around itself starts, off its actor's body, and how it is
    /// thrown, so that it stays clear of the pops already out of `actor`. It flies as any pop
    /// does, on its own; only where it starts and how fast it leaves give way to the others. It
    /// starts where it would alone when that is clear, and else at the nearest place beside or
    /// over another pop, and it never closes on a pop along the side that keeps them apart. When
    /// no such place is clear of them all, it flies as it would alone.
    fn throw(&mut self, actor: Entity, now: Seconds, body: Rect, raised: f32) -> (Vec2, Vec2) {
        let turn = (self.rng.rand_float() * 2.0 - 1.0) * SPREAD;
        let speed = SPEED.0 + self.rng.rand_float() * (SPEED.1 - SPEED.0);
        let scatter = Vec2::new(self.rng.rand_float(), self.rng.rand_float()) * 2.0 - Vec2::ONE;
        let alone = scatter * SCATTER - Vec2::Y * raised;
        let launch = Vec2::new(turn.sin(), turn.cos()) * speed;
        let others: Vec<(Rect, Vec2)> = self
            .live
            .iter()
            .filter(|pop| pop.actor == actor)
            .map(|pop| {
                let age = now.0 - pop.born.0;
                let at = pop.start + pop.flown(age);
                let covers = Rect::from_corners(pop.body.min + at, pop.body.max + at);
                (covers, pop.launch - Vec2::Y * FALL * age)
            })
            .collect();
        let mut starts = vec![alone];
        for (covers, _) in &others {
            starts.extend([
                Vec2::new(covers.max.x + GAP - body.min.x, alone.y),
                Vec2::new(covers.min.x - GAP - body.max.x, alone.y),
                Vec2::new(alone.x, covers.min.y - GAP - body.max.y),
            ]);
        }
        starts.sort_by(|a, b| a.distance(alone).total_cmp(&b.distance(alone)));
        starts
            .into_iter()
            .find_map(|start| Some((start, parting(start, launch, body, &others)?)))
            .unwrap_or((alone, launch))
    }
}

/// How a pop that would be thrown at `launch` from `start` leaves instead, so that it never
/// closes on any of `others`, each the room a pop takes now and how it moves: no slower to the
/// side it starts on of one beside it, and no slower upward than one under it. None when it
/// would start over a pop, or under one.
fn parting(start: Vec2, launch: Vec2, body: Rect, others: &[(Rect, Vec2)]) -> Option<Vec2> {
    let apart = GAP / 2.0;
    let (mut least, mut most) = (Vec2::NEG_INFINITY, Vec2::INFINITY);
    for (covers, moves) in others {
        if body.min.x + start.x >= covers.max.x + apart {
            least.x = least.x.max(moves.x);
        } else if body.max.x + start.x <= covers.min.x - apart {
            most.x = most.x.min(moves.x);
        } else if body.max.y + start.y <= covers.min.y - apart {
            least.y = least.y.max(moves.y);
        } else {
            return None;
        }
    }
    (least.x <= most.x).then(|| launch.max(least).min(most))
}

impl LivePop {
    /// How far it has flown from where it started at `age`, in window pixels.
    fn flown(&self, age: f32) -> Vec2 {
        let risen = self.launch.y * age - 0.5 * FALL * age * age;
        Vec2::new(self.launch.x * age, -risen)
    }
}

struct LivePop {
    words: Entity,
    /// The piece its picture is drawn on, before the words.
    icon: Option<(Entity, ImageRef)>,
    actor: Entity,
    subject: PopSubject,
    texture: TextTexture,
    shader: VfxShaderId,
    params: VfxParams,
    born: Seconds,
    /// The room it takes around where it is, in window pixels.
    body: Rect,
    /// Where it started, off its actor's body, in window pixels.
    start: Vec2,
    /// How it was thrown, in pixels a second: to the right, and upward.
    launch: Vec2,
}

#[derive(Clone)]
struct TextTexture {
    /// The pop in words alone, as it is reported.
    said: String,
    image: Handle<Image>,
    size: Vec2,
    /// The part of the picture its words are drawn on.
    ink: Rect,
}

impl TextTexture {
    /// The room a pop of these words takes around its middle, with a picture before them when
    /// it wears one.
    fn body(&self, pictured: bool) -> Rect {
        let side = self.size.y - 2.0 * PAD as f32;
        let lead = if pictured { side + ICON_GAP } else { 0.0 };
        let corner = Vec2::new((lead - self.size.x) / 2.0, -self.size.y / 2.0);
        let words = Rect::from_corners(self.ink.min + corner, self.ink.max + corner);
        if !pictured {
            return words;
        }
        let left = -(lead + self.size.x) / 2.0;
        words.union(Rect::new(left, -side / 2.0, left + side, side / 2.0))
    }
}

#[derive(Resource, Default)]
struct PopTexts(HashMap<String, TextTexture>);

fn burst(world: &mut World) {
    let now = time::uptime(world);
    let live = std::mem::take(&mut world.resource_mut::<Pops>().live);
    let window = camera::window_size(world);
    let lasts = world.resource::<GameSettings>().notices.pops_last;
    let content = world.resource::<Content>().clone();
    let mut kept = Vec::with_capacity(live.len());
    for pop in live {
        let age = Seconds(now.0 - pop.born.0);
        let pieces = [Some(pop.words), pop.icon.as_ref().map(|(piece, _)| *piece)];
        if age.0 >= lasts.0 || world.get_entity(pop.actor).is_err() {
            for piece in pieces.into_iter().flatten() {
                world.despawn(piece);
            }
            continue;
        }
        let drawn = window
            .zip(origin(world, pop.actor))
            .zip(compiled_shader(world, pop.shader));
        let Some(((window, origin), compiled)) = drawn else {
            for piece in pieces.into_iter().flatten() {
                hide(world, piece);
            }
            kept.push(pop);
            continue;
        };
        let t = age.0;
        let flight = pop.flown(t);
        let punch = 1.0 + PUNCH * (1.0 - (t / PUNCH_SECS).clamp(0.0, 1.0)).powi(2);
        let at = origin + pop.start + flight;
        let words = pop.texture.size * punch;
        let side = (pop.texture.size.y - 2.0 * PAD as f32) * punch;
        let lead = pop.icon.as_ref().map_or(0.0, |_| side + ICON_GAP * punch);
        let left = at.x - (lead + words.x) / 2.0;
        let packed = ParamsUniform::pack(pop.shader.get(&content), |name| {
            pop.params.get(name).map(ShaderValue::from)
        });
        let run = Run {
            progress: t / lasts.0,
            time: age,
        };
        let present = |world: &mut World, piece: Entity, min: Vec2, size: Vec2, texture| {
            let corner = min.round();
            let center = Vec2::new(
                corner.x + size.x / 2.0 - window.x / 2.0,
                window.y / 2.0 - (corner.y + size.y / 2.0),
            );
            let frame = SiteFrame::text(center, size, texture);
            present_shader(world, piece, &frame, compiled.clone(), packed, run);
        };
        let texture = SiteTexture {
            image: pop.texture.image.clone(),
            rect: Rect::from_corners(Vec2::ZERO, Vec2::ONE),
            pixel: Vec2::ONE / pop.texture.size,
            picture: false,
        };
        let min = Vec2::new(left + lead, at.y - words.y / 2.0);
        present(world, pop.words, min, words, texture);
        if let Some((piece, image)) = &pop.icon {
            let picture = gui::kept_image(world, &image.path())
                .and_then(|kept| Some((gui::texture_image(world, kept.texture)?, kept.size)));
            match picture {
                Some((image, size)) => {
                    let texture = SiteTexture {
                        image,
                        rect: Rect::from_corners(Vec2::ZERO, Vec2::ONE),
                        pixel: Vec2::ONE / Vec2::new(size.x, size.y).max(Vec2::ONE),
                        picture: true,
                    };
                    let min = Vec2::new(left, at.y - side / 2.0);
                    present(world, *piece, min, Vec2::splat(side), texture);
                }
                None => hide(world, *piece),
            }
        }
        kept.push(pop);
    }
    world.resource_mut::<Pops>().live = kept;
}

/// Where a pop bursts from, in window pixels: low on the actor's body, toward its feet.
fn origin(world: &mut World, actor: Entity) -> Option<Vec2> {
    let at = world.get::<RenderPosition>(actor)?.0;
    let height = world.get::<Hitbox>(actor)?.0.height;
    window_point(world, at, Meters(height.0 * BODY_SHARE))
}

fn text_texture(world: &mut World, text: &str, dress: &PopDress) -> TextTexture {
    let stretches: Vec<Stretch> = [
        (!text.is_empty()).then_some(Stretch::Words(FACE, text)),
        dress.word.as_deref().map(|word| Stretch::Words(FACE, word)),
    ]
    .into_iter()
    .flatten()
    .collect();
    let key = format!("{stretches:?} {}", dress.scale);
    if let Some(known) = world.resource::<PopTexts>().0.get(&key) {
        return known.clone();
    }
    let drawn = raster_line(SIZE * dress.scale, &stretches, PAD);
    let pixels = drawn
        .coverage
        .iter()
        .flat_map(|&cover| [255, 255, 255, cover])
        .collect();
    let mut image = Image::new(
        Extent3d {
            width: drawn.width.max(1),
            height: drawn.height.max(1),
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        pixels,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::RENDER_WORLD,
    );
    image.sampler = ImageSampler::linear();
    let inked = |x: u32, y: u32| drawn.coverage[(y * drawn.width + x) as usize] > 0;
    let columns: Vec<u32> = (0..drawn.width)
        .filter(|&x| (0..drawn.height).any(|y| inked(x, y)))
        .collect();
    let rows: Vec<u32> = (0..drawn.height)
        .filter(|&y| (0..drawn.width).any(|x| inked(x, y)))
        .collect();
    let ink = match (
        columns.first().zip(columns.last()),
        rows.first().zip(rows.last()),
    ) {
        (Some((&left, &right)), Some((&top, &bottom))) => Rect::new(
            left as f32,
            top as f32,
            right as f32 + 1.0,
            bottom as f32 + 1.0,
        ),
        _ => Rect::new(0.0, 0.0, drawn.width as f32, drawn.height as f32),
    };
    let said: Vec<&str> = [Some(text), dress.word.as_deref()]
        .into_iter()
        .flatten()
        .filter(|words| !words.is_empty())
        .collect();
    let texture = TextTexture {
        said: said.join(" "),
        image: world.resource_mut::<Assets<Image>>().add(image),
        size: Vec2::new(drawn.width as f32, drawn.height as f32),
        ink,
    };
    let mut texts = world.resource_mut::<PopTexts>();
    if texts.0.len() >= TEXTS_KEPT {
        texts.0.clear();
    }
    texts.0.insert(key, texture.clone());
    texture
}

fn burst_out(
    world: &mut World,
    actor: Entity,
    text: String,
    shader: Option<VfxShaderId>,
    params: VfxParams,
    subject: PopSubject,
) {
    let notification = Notification::new(
        NotificationKind::Pop {
            shader,
            params,
            subject,
            at: world.resource::<WallClock>().now,
        },
        LineText::plain(text),
    );
    let sent = NotificationSent::new(world, notification, Some(actor));
    for client in visibility::seen_by(world, actor) {
        visibility::send_to(world, client, sent.clone());
    }
}
