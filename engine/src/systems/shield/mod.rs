pub mod effects;
pub mod widget;

use bevy_app::App;
use bevy_ecs::prelude::*;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use strum::{IntoStaticStr, VariantArray};

use crate::core::audio::playback::SfxDef;
use crate::core::content::{Content, Fixture, Loading, RowCheck};
use crate::core::par;
use crate::core::script::{OwnerRow, Scripts};
use crate::core::tick::{Cached, Planner};
use crate::core::time::UnixMillis;
use crate::core::vfx::{SiteKind, VfxDef, VfxPlay, VfxSite, check_fixtures_played};
use crate::systems::actor::Actor;
use crate::systems::area::vfx::{self, Delivery};
use crate::systems::combat::Dead;
use crate::systems::notification::{self, Audience};
use crate::systems::stat::{BoostBy, StatBoost, StatKind};
use crate::systems::status::aspect::Stirred;
use crate::systems::status::traits::{self, Trait, Traits};
use crate::systems::status::{self, AspectSource, StatusEffectDef, StatusEffectId};
use effects::Shields;

pub fn register(app: &mut App) {
    use bevy_replication::AppReplicationExt;
    app.replicate::<Shielded>()
        .replicate_trusted::<ShieldShown>();
}

/// Whether the actor holds any shield: all anyone outside its party is told.
#[derive(Component, Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shielded;

/// How much shield the actor holds in all: what its owner's client and its party's are told.
#[derive(Component, Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq)]
pub struct ShieldShown(pub f32);

/// The look a shielded actor wears for as long as it is shielded.
#[derive(Component, Clone, Copy, Debug)]
struct ShieldSheen(Entity);

/// The vfx every game provides for a shielded actor: the look it wears while shielded, and the
/// moments it becomes shielded, its shields take part of a blow, and it stops being shielded.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, VariantArray, IntoStaticStr)]
#[strum(serialize_all = "snake_case")]
pub enum ShieldVfx {
    Shielded,
    ShieldGained,
    ShieldAbsorbed,
    ShieldLost,
}

impl Fixture for ShieldVfx {
    type Row = VfxDef;
    const FOLDER: Option<&'static str> = Some("vfx");
}

/// The sounds every game provides for an actor becoming shielded and stopping being it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, VariantArray, IntoStaticStr)]
#[strum(serialize_all = "snake_case")]
pub enum ShieldSound {
    ShieldGained,
    ShieldLost,
}

impl Fixture for ShieldSound {
    type Row = SfxDef;
    const FOLDER: Option<&'static str> = Some("sfx");
}

pub fn check_vfx(loading: &mut Loading) {
    check_fixtures_played::<ShieldVfx>(loading, |_| &[SiteKind::Actor]);
}

/// Refuses a status whose scripts hold more than one shield: a status is one shield.
pub fn check_all(loading: &mut Loading) {
    let content = loading.content();
    let scripts = content.built::<Scripts>();
    for (id, _) in loading.rows::<StatusEffectDef>(&content) {
        let held = scripts
            .may_do(OwnerRow::of_row(id))
            .reaching::<Shields>()
            .count();
        if held > 1 {
            let mut check = RowCheck::default();
            check.error(
                "/modules",
                "two shields in one status",
                format!("{held} shield nodes"),
                "one shield: a status is one shield, and two statuses are two",
            );
            loading.row_errors(id, check);
        }
    }
}

/// A shield an actor holds: the status that holds it, what is left of it and when it ends.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HeldShield {
    pub status: StatusEffectId,
    pub left: f32,
    pub until: Option<UnixMillis>,
}

/// The shields `actor` holds in the order blows spend them: soonest to end first, those with no
/// end last, and among those ending alike, the one taken first.
pub fn held(world: &World, actor: Entity) -> Vec<HeldShield> {
    let Some(traits) = world.get::<Traits>(actor) else {
        return Vec::new();
    };
    let mut held: Vec<HeldShield> = traits
        .0
        .iter()
        .filter_map(|held| match (held.source, &held.held) {
            (AspectSource::Status(status), &Trait::Shield { left }) => Some(HeldShield {
                status,
                left,
                until: traits::lifts(world, actor, held.source),
            }),
            _ => None,
        })
        .collect();
    held.sort_by_key(|shield| shield.until.unwrap_or(UnixMillis(u64::MAX)));
    held
}

/// How much shield `actor` holds in all.
pub fn total(world: &World, actor: Entity) -> f32 {
    world.get::<Traits>(actor).map_or(0.0, |traits| {
        traits
            .0
            .iter()
            .map(|held| match held.held {
                Trait::Shield { left } => left,
                _ => 0.0,
            })
            .sum()
    })
}

/// The share shields `actor` gains are larger by, or smaller by when negative: every shield gain
/// it holds added up, and never below losing them whole.
pub fn gain(world: &World, actor: Entity) -> f32 {
    world
        .get::<Traits>(actor)
        .map_or(0.0, |traits| {
            traits
                .0
                .iter()
                .map(|held| match held.held {
                    Trait::ShieldGain { by } => by,
                    _ => 0.0,
                })
                .sum()
        })
        .max(-1.0)
}

/// What shields took of a blow, or what a strip took of them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Absorbed {
    /// Points of shield that went.
    pub points: f32,
    /// How much of the blow those points covered: the same, unless the blow lands harder on
    /// shields.
    pub covered: f32,
    /// The statuses whose shields were spent.
    pub spent: Vec<StatusEffectId>,
}

/// Takes what `target`'s shields can of a blow of `amount` that lands harder on shields by the
/// share `harder`, soonest to end first: each point of the blow takes one point of shield and
/// `harder` more, and what passes a spent shield goes on at its plain strength.
pub fn absorb(world: &mut World, target: Entity, amount: f32, harder: f32) -> Absorbed {
    let rate = 1.0 + harder.max(0.0);
    let mut absorbed = Absorbed::default();
    let mut blow = amount.max(0.0);
    for shield in held(world, target) {
        if blow <= 0.0 {
            break;
        }
        if shield.left <= 0.0 {
            continue;
        }
        let takes = blow * rate;
        let taken = if shield.left > takes {
            blow = 0.0;
            takes
        } else {
            blow -= shield.left / rate;
            absorbed.spent.push(shield.status);
            shield.left
        };
        absorbed.points += taken;
        set_left(world, target, shield.status, shield.left - taken);
    }
    absorbed.covered = amount.max(0.0) - blow;
    absorbed
}

/// Takes `by` of every shield `actor` holds, or `by` points of them in the order blows spend
/// them. It is not a blow: nothing lowers it, and it takes no health.
pub fn strip(world: &mut World, actor: Entity, by: BoostBy) -> Absorbed {
    let mut absorbed = Absorbed::default();
    let mut points = match by {
        BoostBy::Points(points) => points.max(0.0),
        BoostBy::Share(_) => f32::INFINITY,
    };
    for shield in held(world, actor) {
        if shield.left <= 0.0 || points <= 0.0 {
            continue;
        }
        let taken = match by {
            BoostBy::Share(share) => shield.left * share.clamp(0.0, 1.0),
            BoostBy::Points(_) => shield.left.min(points),
        };
        points -= taken;
        absorbed.points += taken;
        if taken >= shield.left {
            absorbed.spent.push(shield.status);
        }
        set_left(world, actor, shield.status, shield.left - taken);
    }
    absorbed.covered = absorbed.points;
    absorbed
}

/// Ends the status whose shield on `actor` was spent, unless its script keeps it on for the
/// rest of its time.
pub fn end_spent(world: &mut World, actor: Entity, status: StatusEffectId) {
    let scripts = world.resource::<Scripts>();
    let stays = scripts
        .may_do(OwnerRow::of_row(status))
        .reaching::<Shields>()
        .any(|shields| shields.stays);
    if !stays {
        status::remove(world, actor, status);
    }
}

/// The Shield stat: every shield an actor holds, as points of it.
pub fn source(world: &World, entity: Entity, into: &mut dyn FnMut(StatBoost)) {
    if let Some(traits) = world.get::<Traits>(entity) {
        for held in &traits.0 {
            if let Trait::Shield { left } = held.held {
                into(StatBoost {
                    stat: StatKind::Shield,
                    by: BoostBy::Points(left),
                });
            }
        }
    }
}

/// Plays the ripple of a blow its shields took part of on `target`, from where `attacker`
/// stands.
pub fn ripple(world: &mut World, target: Entity, attacker: Option<Entity>) {
    let id = ShieldVfx::ShieldAbsorbed.id(world.resource::<Content>());
    let delivery = Delivery {
        dealer: attacker,
        ..Delivery::default()
    };
    vfx::spawn(world, &VfxPlay::of(id), VfxSite::Actor(target), delivery);
}

/// The one place an actor becomes shielded or stops being it, and where its total is kept for its
/// party: found among the actors whose traits changed, the shielded who fell, and the fallen who
/// rose holding a shield. An actor whose aspects settle this tick is judged once they have, so
/// that a shield's status applied again, or a spent one replaced by another, never shows it
/// unshielded in between; and one new to this world wears its shield from the start, without the
/// moment of gaining it.
#[derive(Default)]
pub struct SettleShields {
    moved: Cached<Entity, (With<Traits>, Changed<Traits>)>,
    fell: Cached<Entity, (With<Shielded>, Added<Dead>)>,
    rose: Cached<Entity, (With<UnshownShield>, Without<Dead>)>,
    settling: Cached<Entity, (With<Traits>, Stirred)>,
    arrived: Cached<Entity, (With<Traits>, Added<Actor>)>,
    /// The actors left to judge once their aspects settle, and whether each is new to this world.
    waiting: Vec<(Entity, bool)>,
    judged: Vec<Judged>,
}

/// A shield a fallen actor still holds, kept from sight until it rises.
#[derive(Component, Clone, Copy, Debug)]
struct UnshownShield;

/// What an actor comes to: the shield it shows, whether it shows one now, whether it holds one
/// it may not show, and whether that is news to show.
struct Judged {
    actor: Entity,
    total: f32,
    shielded: bool,
    unshown: bool,
    /// New to this world, fallen, or risen: it gains or loses its look without the moment.
    quietly: bool,
}

impl Planner for SettleShields {
    fn prepare(&mut self, world: &mut World) {
        self.moved.ready(world);
        self.fell.ready(world);
        self.rose.ready(world);
        self.settling.ready(world);
        self.arrived.ready(world);
    }

    fn plan(&mut self, world: &World) {
        let mut asked: Vec<(Entity, bool)> = std::mem::take(&mut self.waiting);
        asked.extend(self.moved.query(world).iter().map(|actor| (actor, false)));
        asked.extend(self.fell.query(world).iter().map(|actor| (actor, false)));
        asked.extend(self.rose.query(world).iter().map(|actor| (actor, false)));
        let arrived = self.arrived.query(world);
        for (actor, new) in &mut asked {
            *new |= arrived.contains(*actor);
        }
        asked.sort_unstable_by_key(|&(actor, new)| (actor, std::cmp::Reverse(new)));
        asked.dedup_by_key(|(actor, _)| *actor);
        let settling = self.settling.query(world);
        let (waiting, judging): (Vec<_>, Vec<_>) = asked
            .into_iter()
            .filter(|(actor, _)| world.get_entity(*actor).is_ok())
            .partition(|(actor, _)| settling.contains(*actor));
        self.waiting = waiting;
        self.judged = judging
            .par_iter()
            .with_min_len(par::grain(judging.len()))
            .filter_map(|&(actor, new)| judge(world, actor, new))
            .collect();
    }

    fn apply(&mut self, world: &mut World) {
        for judged in self.judged.drain(..) {
            settle(world, judged);
        }
    }
}

/// What `actor` comes to, when that differs from what it shows.
fn judge(world: &World, actor: Entity, new: bool) -> Option<Judged> {
    let fallen = world.get::<Dead>(actor).is_some();
    let held = total(world, actor);
    let total = if fallen { 0.0 } else { held };
    let shown = (total > 0.0).then_some(total);
    let shielded = world.get::<Shielded>(actor).is_some();
    let unshown = fallen && held > 0.0;
    let marked = world.get::<UnshownShield>(actor).is_some();
    let settled = shielded == shown.is_some()
        && world.get::<ShieldShown>(actor).map(|shown| shown.0) == shown
        && marked == unshown;
    (!settled).then_some(Judged {
        actor,
        total,
        shielded,
        unshown,
        quietly: new || fallen || marked,
    })
}

fn settle(world: &mut World, judged: Judged) {
    let Judged {
        actor,
        total,
        shielded,
        unshown,
        quietly,
    } = judged;
    let Ok(mut entity) = world.get_entity_mut(actor) else {
        return;
    };
    if total > 0.0 {
        if entity.get::<ShieldShown>() != Some(&ShieldShown(total)) {
            entity.insert(ShieldShown(total));
        }
    } else {
        entity.remove::<ShieldShown>();
    }
    if unshown {
        entity.insert(UnshownShield);
    } else {
        entity.remove::<UnshownShield>();
    }
    match (total > 0.0, shielded) {
        (true, false) => {
            world.entity_mut(actor).insert(Shielded);
            let content = world.resource::<Content>().clone();
            let lasting = VfxPlay::of(ShieldVfx::Shielded.id(&content));
            if let Some(sheen) = vfx::show_lasting(world, &lasting, VfxSite::Actor(actor)) {
                world.entity_mut(actor).insert(ShieldSheen(sheen));
            }
            if !quietly {
                vfx::play_fixture(world, ShieldVfx::ShieldGained, VfxSite::Actor(actor));
                sound(world, actor, ShieldSound::ShieldGained);
            }
        }
        (false, true) => {
            let sheen = world.entity_mut(actor).take::<ShieldSheen>();
            world.entity_mut(actor).remove::<Shielded>();
            if let Some(ShieldSheen(sheen)) = sheen
                && world.get_entity(sheen).is_ok()
            {
                world.despawn(sheen);
            }
            if !quietly {
                vfx::play_fixture(world, ShieldVfx::ShieldLost, VfxSite::Actor(actor));
                sound(world, actor, ShieldSound::ShieldLost);
            }
        }
        _ => {}
    }
}

fn sound(world: &mut World, actor: Entity, sound: ShieldSound) {
    let sfx = sound.id(world.resource::<Content>());
    notification::play_sound(world, Some(actor), Some(actor), sfx, Audience::Everyone);
}

/// Sets what is left of the shield `status` holds on `actor`.
fn set_left(world: &mut World, actor: Entity, status: StatusEffectId, left: f32) {
    if let Some(mut traits) = world.get_mut::<Traits>(actor)
        && let Some(held) = traits.0.iter_mut().find(|held| {
            held.source == AspectSource::Status(status) && matches!(held.held, Trait::Shield { .. })
        })
    {
        held.held = Trait::Shield {
            left: left.max(0.0),
        };
    }
}
