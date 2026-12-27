use bevy::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ui::egui;
use ui::egui::Stroke;
use ui::egui::emath::TSTransform;
use ui::face::{self, Face, TextRole};
use ui::{dialog, dusk, ink};

use super::{Rank, SkillAim, SkillId, Targeting, UseSkillRequest, using};
use crate::core::content::Content;
use crate::core::geometry::{PlacedShape, Shape};
use crate::core::math::Pos;
use crate::core::render::Pointed;
use crate::core::text::LineText;
use crate::core::text::{self, StyledLine, TextLook};
use crate::core::time::{self, UnixMillis};
use crate::core::units::{MeterPos, Meters, Radians, Storey, StoreyPos};
use crate::core::vfx::{ParamValue, VfxId, VfxInstance, VfxParams, VfxPart, VfxSite};
use crate::core::{gui, render};
use crate::systems::actor::{self, Actor, BodyId, Hitbox};
use crate::systems::input::claims::{Claimant, ClickClaim, Cursor};
use crate::systems::input::escape::{self, Dismissal};
use crate::systems::input::map::{self, InputAction};
use crate::systems::interface::{CursorShape, InterfaceEffect, InterfaceSound};
use crate::systems::mention::Mention;
use crate::systems::messages;
use crate::systems::mount::seat::MountRequest;
use crate::systems::mount::{self, Travels};
use crate::systems::movement::RenderPosition;
use crate::systems::movement::displace;
use crate::systems::player::session;
use crate::systems::{area, movement, notification};

/// The parameters the engine fills in the vfx it shows while a skill is aimed: whether the skill
/// hurts whom it lands on, and whether it is swung from where the character stands.
pub const HOSTILE: &str = "hostile";
pub const MELEE: &str = "melee";

/// What a press armed, waiting for the click that aims it, and the vfx shown for it.
#[derive(Resource, Default)]
pub struct Aiming {
    armed: Option<Aimed>,
    shown: Vec<(AimMark, Entity)>,
}

/// A vfx shown while a skill is aimed, and what it is on: the ground an area skill would land on,
/// the ring of its reach, or an actor it would land on.
#[derive(Clone, Debug, PartialEq)]
pub struct AimMark {
    pub vfx: VfxId,
    pub site: VfxSite,
    pub params: VfxParams,
}

impl AimMark {
    /// Whether `now` is this one moved on: the area and the ring are each one that follows the
    /// aim, where every actor has a mark of its own.
    fn becomes(&self, now: &AimMark) -> bool {
        self.vfx == now.vfx
            && match (&self.site, &now.site) {
                (VfxSite::Actor(was), VfxSite::Actor(now)) => was == now,
                (VfxSite::Area(_), VfxSite::Area(_)) => true,
                _ => false,
            }
    }

    /// The mark playing since `started`, on the ground, until it is taken away.
    pub fn playing_from(&self, started: UnixMillis) -> VfxInstance {
        VfxInstance {
            vfx: self.vfx,
            site: self.site.clone(),
            part: VfxPart::Whole,
            params: self.params.clone(),
            dealer: None,
            heading: None,
            started,
            until: None,
            storey: Storey::GROUND,
        }
    }
}

/// What waits on a click to aim it: a skill, or the ground to step off a mount for.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Aimed {
    Skill { skill: SkillId, rank: Rank },
    Landing,
}

impl Aimed {
    pub fn skill(self) -> Option<SkillId> {
        match self {
            Aimed::Skill { skill, .. } => Some(skill),
            Aimed::Landing => None,
        }
    }

    fn used(self) -> Option<(SkillId, Rank)> {
        match self {
            Aimed::Skill { skill, rank } => Some((skill, rank)),
            Aimed::Landing => None,
        }
    }

    fn targeting(self, content: &Content) -> Targeting {
        match self {
            Aimed::Skill { skill, .. } => skill.targeting(content),
            Aimed::Landing => Targeting::Spot,
        }
    }
}

/// The spot an armed aim would take where the pointer points, how far around the character it
/// reaches, where a skill that takes the character there would land them, and what the spot has
/// against it, in the game's words.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
pub struct SpotAim {
    pub aimed: Aimed,
    pub at: StoreyPos,
    pub reach: Meters,
    pub landing: Option<StoreyPos>,
    pub refused: Option<String>,
}

pub fn arm(world: &mut World, skill: SkillId, rank: Rank) {
    world.resource_mut::<Aiming>().armed = Some(Aimed::Skill { skill, rank });
    InterfaceSound::UiMove.play(world);
}

/// Arms the aim for the ground to step off what the character rides for.
pub fn arm_landing(world: &mut World) {
    world.resource_mut::<Aiming>().armed = Some(Aimed::Landing);
    InterfaceSound::UiMove.play(world);
}

/// The spot the armed aim would take under the pointer, while what is armed takes a spot.
pub fn spot_aim(world: &mut World) -> Option<SpotAim> {
    let aimed = aiming(world)?;
    let me = session::me(world)?;
    if !matches!(
        aimed.targeting(world.resource::<Content>()),
        Targeting::Spot
    ) {
        return None;
    }
    let pointed = render::pointed(world)?;
    let at = brought_in(world, me, aimed, pointed.spot?);
    let landing = aimed.skill().and_then(|skill| {
        let way = using::displaces(world.resource::<Content>(), skill)?;
        displace::landing(world, me, at, &way)
    });
    Some(SpotAim {
        aimed,
        at,
        reach: reach_of(world, me, aimed)?,
        landing,
        refused: spot_refusal(world, me, aimed, at)
            .map(|why| why.plain_words(world.resource::<Content>())),
    })
}

/// Quick use: the skill is used on what the pointer rests on, with no arming in between. Whether
/// anything fitting was there to use it on.
pub fn use_at_pointer(world: &mut World, skill: SkillId) -> bool {
    let content = world.resource::<Content>().clone();
    let targeting = skill.targeting(&content);
    let aim = render::pointed(world).and_then(|pointed| aim_at(world, &pointed, targeting));
    let me = session::me(world);
    let aim = match (aim, me) {
        (Some(SkillAim::Point(spot)), Some(me)) if targeting == Targeting::Spot => {
            let rank = super::rank_of(world, me, skill);
            let aimed = Aimed::Skill { skill, rank };
            Some(SkillAim::Point(brought_in(world, me, aimed, spot)))
        }
        (aim, _) => aim,
    };
    let refusal = match (aim, me) {
        (Some(SkillAim::Point(spot)), Some(me)) if targeting == Targeting::Spot => {
            using::spot_refused(world, me, skill, spot)
        }
        _ => None,
    };
    if let Some(refusal) = refusal {
        notification::local_error(world, refusal);
        return false;
    }
    match aim {
        Some(aim) => {
            world.write_message(UseSkillRequest { skill, aim });
            true
        }
        None => {
            let said = messages::of(&content)
                .skill
                .nothing_to_aim_at(Mention::Skill(skill).line(&content));
            notification::local_error(world, said);
            false
        }
    }
}

pub fn disarm(world: &mut World) -> bool {
    world.resource_mut::<Aiming>().armed.take().is_some()
}

pub fn aiming(world: &World) -> Option<Aimed> {
    world.resource::<Aiming>().armed
}

pub fn forget(world: &mut World) {
    disarm(world);
    let shown = std::mem::take(&mut *world.resource_mut::<Aiming>()).shown;
    for (_, entity) in shown {
        if let Ok(entity) = world.get_entity_mut(entity) {
            entity.despawn();
        }
    }
}

/// What is armed forgets itself once the character could no longer do it: a skill they stopped
/// knowing, a landing with nothing to step off.
pub fn settle(world: &mut World) {
    let Some(aimed) = aiming(world) else {
        return;
    };
    let holds = session::me(world).is_some_and(|me| match aimed {
        Aimed::Skill { skill, .. } => super::rank_of(world, me, skill) > Rank::NONE,
        Aimed::Landing => mount::rides(world, me),
    });
    if !holds {
        disarm(world);
    }
}

/// Shows what is armed while it is aimed, each mark through the game's own vfx, and takes the
/// marks away as the aim ends.
pub fn surface(world: &mut World) {
    let armed = aiming(world).zip(session::me(world));
    let wanted = armed.map_or_else(Vec::new, |(aimed, me)| {
        let point = render::cursor_ground(world);
        let reach = reach_of(world, me, aimed);
        marks(world, me, aimed.used(), reach, point)
    });
    let mut was = std::mem::take(&mut world.resource_mut::<Aiming>().shown);
    let mut shown = Vec::with_capacity(wanted.len());
    for mark in wanted {
        let kept = was.iter().position(|(was, _)| was.becomes(&mark));
        let kept = kept.map(|at| was.swap_remove(at).1);
        if let Some(entity) = show(world, kept, &mark) {
            shown.push((mark, entity));
        }
    }
    for (_, gone) in was {
        if let Ok(gone) = world.get_entity_mut(gone) {
            gone.despawn();
        }
    }
    world.resource_mut::<Aiming>().shown = shown;
}

/// The marks shown while `user` aims the skill `used` at its rank, or steps off a mount with
/// none, as far as `reach`, at `point`: the ground an area skill would cover there, the ring of
/// the reach round them, and a mark on each actor the area would land on.
pub fn marks(
    world: &mut World,
    user: Entity,
    used: Option<(SkillId, Rank)>,
    reach: Option<Meters>,
    point: Option<Pos<Meters>>,
) -> Vec<AimMark> {
    let content = world.resource::<Content>().clone();
    let Some(from) = movement::position(world, user) else {
        return Vec::new();
    };
    let mark = |effect: InterfaceEffect, site, params: &[(&str, bool)]| AimMark {
        vfx: effect.id(&content),
        site,
        params: VfxParams(
            params
                .iter()
                .map(|&(name, flag)| (name.to_owned(), ParamValue::Bool(flag)))
                .collect(),
        ),
    };
    let mut marks = Vec::new();
    if let Some(radius) = reach.filter(|reach| reach.0 > 0.0) {
        let ring = PlacedShape::centred(Shape::Circle { radius }, from, Radians::default());
        marks.push(mark(InterfaceEffect::SkillReach, VfxSite::Area(ring), &[]));
    }
    let area = used.zip(point).and_then(|((skill, rank), point)| {
        let targeting = skill.targeting(&content);
        let shape = skill.shape_at(&content, rank)?;
        Some((targeting, targeting.place(shape, from, point)))
    });
    let Some((targeting, footprint)) = area else {
        return marks;
    };
    let hostile = targeting.hostile();
    let melee = matches!(targeting, Targeting::MeleeArea { .. });
    marks.push(mark(
        InterfaceEffect::SkillArea,
        VfxSite::Area(footprint),
        &[(HOSTILE, hostile), (MELEE, melee)],
    ));
    let actors: Vec<Entity> = world
        .query_filtered::<Entity, With<Actor>>()
        .iter(world)
        .collect();
    marks.extend(
        actors
            .into_iter()
            .filter(|actor| *actor != user)
            .filter(|actor| {
                movement::position(world, *actor).is_some_and(|at| footprint.contains(at))
            })
            .map(|actor| {
                mark(
                    InterfaceEffect::SkillTarget,
                    VfxSite::Actor(actor),
                    &[(HOSTILE, hostile)],
                )
            }),
    );
    marks
}

/// Keeps `mark` playing, as `shown` already does: what the client shows of its own accord, which
/// no server sends.
fn show(world: &mut World, shown: Option<Entity>, mark: &AimMark) -> Option<Entity> {
    let shown = shown.filter(|entity| world.get_entity(*entity).is_ok());
    let started = shown
        .and_then(|entity| world.get::<VfxInstance>(entity))
        .map(|instance| instance.started)
        .or_else(|| time::shown_now(world))?;
    let storey = session::me(world).map_or(Storey::GROUND, |me| movement::storey(world, me));
    let instance = VfxInstance {
        storey,
        ..mark.playing_from(started)
    };
    match shown {
        Some(entity) => {
            if world.get::<VfxInstance>(entity) != Some(&instance) {
                world.entity_mut(entity).insert(instance);
            }
            Some(entity)
        }
        None => Some(world.spawn(instance).id()),
    }
}

/// Takes the click while a skill is armed: an actor the skill fits, a point for an area, and the
/// bare ground for a single-target skill, which puts the skill away.
pub struct AimClaimant;

impl Claimant for AimClaimant {
    fn claim(&self, world: &mut World, pointed: Option<&Pointed>) -> Option<ClickClaim> {
        let aimed = aiming(world)?;
        if !session::is_alive(world) {
            return None;
        }
        let pointed = pointed?;
        let targeting = aimed.targeting(world.resource::<Content>());
        if targeting == Targeting::User {
            return None;
        }
        Some(match aim_at(world, pointed, targeting) {
            Some(SkillAim::Actor(target)) => ClickClaim::Aim(target),
            Some(SkillAim::Point(point)) => ClickClaim::AimAt(point),
            Some(SkillAim::None) | None => {
                ClickClaim::AimAt(StoreyPos::new(pointed.ground?, pointed.storey))
            }
        })
    }

    fn drive(&self, world: &mut World, claim: Option<ClickClaim>, start: bool) {
        if !start {
            return;
        }
        let Some(aimed) = aiming(world) else {
            return;
        };
        let targeting = aimed.targeting(world.resource::<Content>());
        let aim = match (claim, session::me(world)) {
            (Some(ClickClaim::Aim(target)), _) => SkillAim::Actor(target),
            (Some(ClickClaim::AimAt(point)), Some(me)) if matches!(targeting, Targeting::Spot) => {
                SkillAim::Point(brought_in(world, me, aimed, point))
            }
            (Some(ClickClaim::AimAt(point)), _) if targeting.aimed_at_point() => {
                SkillAim::Point(point)
            }
            _ => {
                disarm(world);
                return;
            }
        };
        // A click on a spot that will not do says why and leaves the aim armed for a better one.
        let refusal = match (targeting, aim, session::me(world)) {
            (Targeting::Spot, SkillAim::Point(spot), Some(me)) => {
                spot_refusal(world, me, aimed, spot)
            }
            _ => None,
        };
        if let Some(refusal) = refusal {
            notification::local_error(world, refusal);
            return;
        }
        disarm(world);
        match (aimed, aim) {
            (Aimed::Skill { skill, .. }, aim) => {
                world.write_message(UseSkillRequest { skill, aim });
            }
            (Aimed::Landing, SkillAim::Point(at)) => {
                world.write_message(MountRequest::StepOff { at: Some(at.pos) });
            }
            (Aimed::Landing, SkillAim::Actor(_) | SkillAim::None) => {}
        }
    }

    fn cursor(&self, world: &mut World, _claim: ClickClaim) -> Option<Cursor> {
        aiming(world).map(|_| Cursor::fixed(CursorShape::Target))
    }
}

/// A spot is marked where the pointer points, washed gold where it will do and red with what it
/// has against it where it will not, under a prompt that names what is being picked. The ring of
/// what is armed's reach and the ground an area would cover are vfx, kept by `surface`.
pub fn draw_aim(world: &mut World) {
    let Some(aimed) = aiming(world) else {
        return;
    };
    let Some(gui) = gui::context(world) else {
        return;
    };
    let Some(me) = session::me(world) else {
        return;
    };
    let spot = spot_aim(world);
    let landing = spot
        .as_ref()
        .and_then(|spot| LandingMark::of(world, me, spot));
    let mark = spot.as_ref().and_then(|spot| {
        let shape = Shape::Circle {
            radius: SPOT_RADIUS,
        };
        let ring = outline(
            world,
            &PlacedShape::centred(shape, spot.at.pos, Radians::default()),
            spot.at.storey,
        )?;
        let said = spot.refused.clone().or_else(|| good_spot(world, me, aimed));
        Some((ring, spot.refused.is_some(), said))
    });
    let displaces = aimed
        .skill()
        .is_some_and(|skill| using::displaces(world.resource::<Content>(), skill).is_some());
    let screen = gui.content_rect();
    let area = gui::world_area(world, "aim preview");
    area.fixed_pos(screen.min).show(&gui, |ui| {
        let painter = ui.painter();
        if let Some(landing) = &landing {
            landing.draw(painter);
        }
        let Some((ring, refused, said)) = mark else {
            return;
        };
        let (ground, words) = if refused {
            (ink::VERMILION, dusk::DANGER)
        } else {
            (ink::GOLD2, ink::GOLD2)
        };
        let middle = egui::Rect::from_points(&ring);
        // The pointer is the one crosshair of an aim: the spot under it is only washed.
        painter.add(egui::Shape::convex_polygon(
            ring,
            ink::wash(ground, SPOT_WASH),
            Stroke::NONE,
        ));
        if refused && displaces {
            let stroke = Stroke::new(LANDING_STROKE, ground);
            painter.line_segment([middle.left_top(), middle.right_bottom()], stroke);
            painter.line_segment([middle.right_top(), middle.left_bottom()], stroke);
        }
        if let Some(said) = said {
            let galley =
                painter.layout_no_wrap(said, Face::BookBold.id(TextRole::Body.size()), words);
            let at = egui::Align2::CENTER_TOP
                .anchor_size(middle.center_bottom() + SPOT_WORDS_BELOW, galley.size());
            dusk::lettering(painter, at.min, galley, dusk::EDGED, TSTransform::IDENTITY);
        }
    });
    if matches!(
        aimed.targeting(world.resource::<Content>()),
        Targeting::Spot
    ) {
        prompt(world, &gui, me, aimed);
    }
}

/// Where a skill that takes the character to the spot it is aimed at would land them, as the
/// window shows it: the ring of their footprint there, the line from where they stand to it, and
/// the line on to the spot aimed at where they would land short of it.
struct LandingMark {
    ring: Vec<egui::Pos2>,
    way: [egui::Pos2; 2],
    short_of: Option<egui::Pos2>,
}

impl LandingMark {
    fn of(world: &mut World, me: Entity, spot: &SpotAim) -> Option<LandingMark> {
        let at = spot.landing?;
        let radius = world
            .get::<Hitbox>(me)
            .map_or(SPOT_RADIUS, |hitbox| hitbox.0.radius);
        let shape = Shape::Circle { radius };
        let ring = outline(
            world,
            &PlacedShape::centred(shape, at.pos, Radians::default()),
            at.storey,
        )?;
        let stands = movement::standing(world, me)?;
        let from = world
            .get::<RenderPosition>(me)
            .map_or(stands, |drawn| StoreyPos::new(drawn.0, stands.storey));
        let view = render::view_of(world)?;
        let seen = |world: &World, point: StoreyPos| {
            let height = height_of(world, point);
            let origin = world.resource::<render::RenderOrigin>();
            view.project(origin.world_point(point.pos, height))
                .map(|at| egui::Pos2::new(at.x, at.y))
        };
        let short = at.pos.distance(spot.at.pos) > radius || at.storey != spot.at.storey;
        Some(LandingMark {
            ring,
            way: [seen(world, from)?, seen(world, at)?],
            short_of: short.then(|| seen(world, spot.at)).flatten(),
        })
    }

    fn draw(&self, painter: &egui::Painter) {
        painter.line_segment(self.way, Stroke::new(LANDING_STROKE, ink::GOLD2));
        if let Some(pointed) = self.short_of {
            let thin = Stroke::new(1.0, ink::wash(ink::GOLD2, SPOT_WASH));
            painter.line_segment([self.way[1], pointed], thin);
        }
        painter.add(egui::Shape::closed_line(
            self.ring.clone(),
            Stroke::new(LANDING_STROKE, ink::GOLD2),
        ));
    }
}

/// The spot the pointer picks at `at` for what is armed: no farther from the character than a
/// skill that takes them there reaches, as an area's aim stops at its range.
fn brought_in(world: &World, me: Entity, aimed: Aimed, at: StoreyPos) -> StoreyPos {
    let Aimed::Skill { skill, rank } = aimed else {
        return at;
    };
    if using::displaces(world.resource::<Content>(), skill).is_none() {
        return at;
    }
    let (Some(from), Some(range)) = (
        movement::position(world, me),
        super::range_of(world, me, skill, rank),
    ) else {
        return at;
    };
    if from.distance(at.pos) <= range {
        at
    } else {
        // A hair inside, so the server's own measure of the range holds the spot too.
        StoreyPos::new(from.toward(at.pos, Meters(range.0 * WITHIN)), at.storey)
    }
}

const WITHIN: f64 = 0.999;
const LANDING_STROKE: f32 = 2.0;
/// How wide a spot is marked.
const SPOT_RADIUS: Meters = Meters(0.6);
const SPOT_WASH: f32 = 0.45;
/// Under the spot and clear of the pointer resting on it.
const SPOT_WORDS_BELOW: egui::Vec2 = egui::Vec2::new(0.0, 14.0);
/// How far over the bottom of the window the prompt of an aim stands, clear of the bar.
const PROMPT_FROM_BOTTOM: f32 = 140.0;
const PROMPT_WIDTH: f32 = 380.0;

/// Names what a spot is being picked for, and what a click and stepping out of the aim do.
fn prompt(world: &mut World, gui: &egui::Context, me: Entity, aimed: Aimed) {
    let content = world.resource::<Content>().clone();
    let floats = |mount: BodyId| {
        matches!(
            mount::ridden(&content, mount).travels,
            Travels::Floating { .. }
        )
    };
    let words = &messages::of(&content).skill;
    let (asks, click, leaves) = match aimed {
        Aimed::Landing => (words.pick_shore(), words.step_off(), words.stay_aboard()),
        Aimed::Skill { skill, .. } if mount::left_by(world, me, skill) => {
            (words.pick_shore(), words.step_off(), words.stay_aboard())
        }
        Aimed::Skill { skill, .. } if mount::called_by(world, skill).is_some_and(floats) => {
            (words.pick_liquid(), words.launch(), words.put_away())
        }
        Aimed::Skill { .. } => (words.pick_spot(), words.use_there(), words.put_away()),
    };
    let puts_away = (escape::dismisses(world) == Some(Dismissal::Aim))
        .then_some((InputAction::Dismiss, leaves));
    let hints = StyledLine::new(map::hints(
        [(InputAction::Interact, click)]
            .into_iter()
            .chain(puts_away),
    ));
    let area = gui::world_area(world, "aim prompt");
    area.anchor(
        egui::Align2::CENTER_BOTTOM,
        egui::Vec2::new(0.0, -PROMPT_FROM_BOTTOM),
    )
    .show(gui, |ui| {
        dialog::note(ui, PROMPT_WIDTH, |ui| {
            ui.label(face::body(asks).color(ink::INK));
            let look = TextLook::new(TextRole::Small.size(), ink::INK3);
            text::show(ui, world, &hints, look, None);
        });
    });
}

/// What a good spot is marked as: what would stand there.
fn good_spot(world: &World, me: Entity, aimed: Aimed) -> Option<String> {
    let content = world.resource::<Content>();
    let words = &messages::of(content).skill;
    match aimed {
        Aimed::Skill { skill, .. } if !mount::left_by(world, me, skill) => {
            let mount = mount::called_by(world, skill)?;
            Some(words.mount_here(&mount::ridden(content, mount).name))
        }
        Aimed::Skill { .. } | Aimed::Landing => Some(words.step_off_here().to_owned()),
    }
}

/// How far from the character what is armed may be aimed: a skill's range, none for a skill used
/// where the character stands, or for a rider leaving their mount how far the mount lets them
/// step.
fn reach_of(world: &World, me: Entity, aimed: Aimed) -> Option<Meters> {
    match aimed {
        Aimed::Skill { skill, rank } if !mount::left_by(world, me, skill) => {
            super::range_of(world, me, skill, rank)
        }
        Aimed::Skill { .. } | Aimed::Landing => {
            Some(mount::reach_of(world, me).unwrap_or_default())
        }
    }
}

/// What the spot `at` has against being taken by what is armed, in the game's words.
fn spot_refusal(world: &World, me: Entity, aimed: Aimed, at: StoreyPos) -> Option<LineText> {
    match aimed {
        Aimed::Skill { skill, .. } => using::spot_refused(world, me, skill, at),
        Aimed::Landing => mount::landing(world, me, Some(at.pos)).err(),
    }
}

/// The outline of `shape` as the window shows it, lying on the ground or the liquid over it, or
/// on a floor of `storey`: none while any of it is out of the camera's sight.
fn outline(world: &mut World, shape: &PlacedShape, storey: Storey) -> Option<Vec<egui::Pos2>> {
    let view = render::view_of(world)?;
    shape
        .outline()
        .iter()
        .map(|point| {
            let height = height_of(world, StoreyPos::new(*point, storey));
            let origin = world.resource::<render::RenderOrigin>();
            view.project(origin.world_point(*point, height))
                .map(|at| egui::Pos2::new(at.x, at.y))
        })
        .collect()
}

/// What a skill of the targeting used where the pointer points lands on: the fitting actor there,
/// the ground point for an area, the point on the ground or the liquid over it for a spot, or
/// nothing fitting.
fn aim_at(world: &mut World, pointed: &Pointed, targeting: Targeting) -> Option<SkillAim> {
    match targeting {
        Targeting::Single { .. } => {
            let me = session::me(world)?;
            actor::target_at(world, pointed, None, |world, entity| {
                world.get::<Actor>(entity).is_some() && using::fits(world, me, entity, targeting)
            })
            .map(SkillAim::Actor)
        }
        Targeting::RangedArea { .. } | Targeting::MeleeArea { .. } => Some(SkillAim::Point(
            StoreyPos::new(pointed.ground?, pointed.storey),
        )),
        Targeting::Spot => Some(SkillAim::Point(pointed.spot?)),
        Targeting::User => None,
    }
}

/// How high what is stood on at `at` lies as the window shows it: the ground or the liquid over
/// it on the ground's storey, a floor on one above.
fn height_of(world: &World, at: StoreyPos) -> Meters {
    if at.storey.is_ground() {
        return render::surface_height(world, at.pos);
    }
    session::me(world)
        .and_then(|me| area::of(world, me))
        .map_or_else(
            || render::surface_height(world, at.pos),
            |area| area.at_hand().height_at(at.pos, at.storey),
        )
}
