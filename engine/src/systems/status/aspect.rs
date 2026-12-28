use crate::core::script::EventDef;
use crate::core::script::RunnerKind;
use crate::core::script::ScriptFault;
use crate::systems::item::ITEM_RUNNER;
use crate::systems::mount::MOUNT_RUNNER;
use crate::systems::skill::SKILL_RUNNER;
use crate::systems::status::STATUS_EFFECT_RUNNER;
use std::borrow::Cow;
use std::sync::Arc;

use bevy_ecs::prelude::*;
use rayon::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use strum::VariantArray;

use super::{Ban, StatusEffectId, Statuses, Trait, Traits, traits};
use crate::core::audio::playback::SfxId;
use crate::core::content::{Content, ImageRef};
use crate::core::par;
use crate::core::script::{
    EventKind, Instances, Owner, OwnerRow, Procedure, Scripts, Value, ValueType,
};
use crate::core::tick::{Cached, Planner};
use crate::core::time::{UnixMillis, WallClock};
use crate::core::units::Seconds;
use crate::systems::actor::{Actor, BodyId};
use crate::systems::area::vfx;
use crate::systems::combat::damage_type::DamageTypeId;
use crate::systems::equipment::Equipment;
use crate::systems::item::{Inventory, ItemId, ItemKind};
use crate::systems::mount::{self, RiderAct, Riding};
use crate::systems::movement;
use crate::systems::notification;
use crate::systems::npc::NpcId;
use crate::systems::skill::{self, Learned, Rank, SkillId, SkillSet};

/// Where the aspects of an actor or an object come from: a status it carries, an item it wears or
/// carries as a resource, a passive skill it knows, a mount it drives, the npc it is, each a
/// scripted row, and a climb it is going up that is climbed rather than walked, which has no
/// script. Each is active while that holds.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AspectSource {
    Status(StatusEffectId),
    Item(ItemId),
    Skill(SkillId),
    Mount(BodyId),
    Climb,
    /// What an npc holds of its own, from its first tick until it falls.
    Npc(NpcId),
}

impl AspectSource {
    /// The row whose scripts run for it: none for a climb, which has none, nor for an npc, each of
    /// which runs its scripts itself.
    pub fn owner(self) -> Option<Owner> {
        match self {
            AspectSource::Npc(_) => None,
            _ => self.row().map(|row| Owner::Row(row.kind, row.row)),
        }
    }

    /// What the aspect is called, and the picture it is known by where it has one.
    pub fn named(self, content: &Content) -> (Cow<'_, str>, Option<&ImageRef>) {
        match self {
            AspectSource::Status(id) => {
                let def = id.get(content);
                (def.name.as_str().into(), Some(&def.icon))
            }
            AspectSource::Item(id) => {
                let def = id.get(content);
                (def.name.as_str().into(), Some(&def.icon))
            }
            AspectSource::Skill(id) => {
                let def = id.get(content);
                (def.name.as_str().into(), Some(&def.icon))
            }
            AspectSource::Mount(id) => (mount::ridden(content, id).name.as_str().into(), None),
            AspectSource::Climb => (
                crate::systems::messages::of(content)
                    .movement
                    .climb()
                    .into(),
                None,
            ),
            AspectSource::Npc(id) => (id.get(content).name.as_str().into(), None),
        }
    }

    pub fn row(self) -> Option<OwnerRow> {
        match self {
            AspectSource::Status(id) => Some(OwnerRow::of_row(id)),
            AspectSource::Item(id) => Some(OwnerRow::of_row(id)),
            AspectSource::Skill(id) => Some(OwnerRow::of_row(id)),
            AspectSource::Mount(id) => Some(OwnerRow::of_row(id)),
            AspectSource::Npc(id) => Some(OwnerRow::of_row(id)),
            AspectSource::Climb => None,
        }
    }

    /// What `scripts` holds of the scripts that run for it.
    pub(super) fn scripts(self, scripts: &Scripts) -> &[Arc<Procedure>] {
        self.row().map_or(&[], |row| scripts.of(row))
    }
}

/// The aspects active on an actor, with the clocks of their interval nodes and of a status's
/// `during` sound, and the `during` vfx it plays for as long as it holds.
#[derive(Component, Default)]
pub struct ActiveAspects(pub Vec<ActiveAspect>);

pub struct ActiveAspect {
    pub source: AspectSource,
    /// When the status behind it was applied: a status applied again is a fresh aspect.
    since: Option<UnixMillis>,
    cadences: Vec<Cadence>,
    during: Option<Entity>,
    during_next: Option<UnixMillis>,
}

struct Cadence {
    seconds: Seconds,
    next: UnixMillis,
}

/// What the statuses of an actor had under way when it left a world, brought to the one it
/// arrives in: there each is taken up where it was and not applied anew, so what its script does
/// as it is applied does not happen twice and its intervals keep their beat.
#[derive(Component, Clone, Debug, Default, PartialEq)]
pub struct CarriedStatuses(pub Vec<CarriedStatus>);

#[derive(Clone, Debug, PartialEq)]
pub struct CarriedStatus {
    pub effect: StatusEffectId,
    /// When the status it belongs to was applied: a status applied since is another.
    pub since: UnixMillis,
    pub beats: Vec<StatusBeat>,
    /// What its script holds on the actor.
    pub traits: Vec<Trait>,
}

/// An interval of a status's script, and when it next fires.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StatusBeat {
    pub every: Seconds,
    pub next: UnixMillis,
}

/// What every status active on `actor` has under way.
pub fn carried(world: &World, actor: Entity) -> CarriedStatuses {
    let traits = world.get::<Traits>(actor);
    let aspects = world.get::<ActiveAspects>(actor);
    CarriedStatuses(
        aspects
            .iter()
            .flat_map(|aspects| &aspects.0)
            .filter_map(|aspect| {
                let AspectSource::Status(effect) = aspect.source else {
                    return None;
                };
                Some(CarriedStatus {
                    effect,
                    since: aspect.since?,
                    beats: aspect
                        .cadences
                        .iter()
                        .map(|cadence| StatusBeat {
                            every: cadence.seconds,
                            next: cadence.next,
                        })
                        .collect(),
                    traits: traits
                        .iter()
                        .flat_map(|traits| traits.of(aspect.source))
                        .cloned()
                        .collect(),
                })
            })
            .collect(),
    )
}

/// Actors whose aspects may no longer be the ones they should have: those new to the world, and
/// those whose statuses, gear, bag or learning changed.
pub type Stirred = Or<(
    Added<Actor>,
    Changed<Equipment>,
    Changed<Inventory>,
    Changed<Learned>,
    Changed<Statuses>,
)>;

/// Brings every actor whose statuses, gear, bag or learning changed to the aspects it should have:
/// a new one activates, one no longer wanted deactivates, and a status applied again starts over.
/// What each actor wants is worked out on every core from the world as the tick found it, then
/// brought about in the order the actors were found.
#[derive(Default)]
pub struct SettleAspects {
    stirred: Cached<Entity, Stirred>,
    changes: Vec<(Entity, Vec<Wanted>, Vec<Wanted>)>,
}

impl Planner for SettleAspects {
    fn prepare(&mut self, world: &mut World) {
        self.stirred.ready(world);
    }

    fn plan(&mut self, world: &World) {
        let actors: Vec<Entity> = self.stirred.query(world).iter().collect();
        self.changes = actors
            .par_iter()
            .with_min_len(par::grain(world, actors.len()))
            .map(|&actor| (actor, desired(world, actor), active(world, actor)))
            .collect();
    }

    fn apply(&mut self, world: &mut World) {
        for (actor, wanted, active) in self.changes.drain(..) {
            bring_about(world, actor, &wanted, &active);
        }
    }
}

/// Brings `actor` to the aspects it should have at once, as [`SettleAspects`] would on the next
/// tick: what a status newly put on or taken off does takes hold in the very moment it is, so
/// nothing its holder is in the middle of slips past a ban it brings.
pub fn settle_now(world: &mut World, actor: Entity) {
    let (wanted, active) = (desired(world, actor), active(world, actor));
    bring_about(world, actor, &wanted, &active);
}

fn bring_about(world: &mut World, actor: Entity, wanted: &[Wanted], active: &[Wanted]) {
    let renewed = |new: &Wanted| active.iter().any(|old| old.source == new.source);
    for old in active.iter().filter(|aspect| !wanted.contains(aspect)) {
        if wanted.iter().any(|new| new.source == old.source) {
            traits::drop(world, actor, old.source);
        } else {
            deactivate(world, actor, old.source);
        }
    }
    let carried = world
        .get_entity_mut(actor)
        .ok()
        .and_then(|mut actor| actor.take::<CarriedStatuses>())
        .unwrap_or_default();
    for new in wanted.iter().filter(|aspect| !active.contains(aspect)) {
        let under_way = carried.0.iter().find(|carried| {
            new.source == AspectSource::Status(carried.effect) && new.since == Some(carried.since)
        });
        match under_way {
            Some(carried) => take_up(world, actor, carried),
            None if renewed(new) => renew(world, actor, *new),
            None => activate(world, actor, *new),
        }
    }
}

/// Fires the interval nodes whose time came and replays a status's `during` sound.
#[derive(Default)]
pub struct TickAspects {
    active: Cached<(Entity, &'static ActiveAspects), ()>,
    fired: Vec<(Entity, AspectSource, Seconds)>,
    replays: Vec<(Entity, AspectSource)>,
}

impl Planner for TickAspects {
    fn prepare(&mut self, world: &mut World) {
        self.active.ready(world);
    }

    fn plan(&mut self, world: &World) {
        let now = world.resource::<WallClock>().now;
        self.fired.clear();
        self.replays.clear();
        for (actor, aspects) in self.active.query(world).iter() {
            for aspect in &aspects.0 {
                for cadence in &aspect.cadences {
                    if cadence.next <= now {
                        self.fired.push((actor, aspect.source, cadence.seconds));
                    }
                }
                if aspect.during_next.is_some_and(|next| next <= now) {
                    self.replays.push((actor, aspect.source));
                }
            }
        }
    }

    fn apply(&mut self, world: &mut World) {
        let now = world.resource::<WallClock>().now;
        for (actor, source, seconds) in self.fired.drain(..) {
            advance(world, actor, source, seconds, now);
            let Some(owner) = source.owner() else {
                continue;
            };
            world.resource_mut::<Instances>().raise(
                owner,
                EventKind::of::<Interval>(),
                Some(actor),
                Vec::new(),
                move |event| {
                    event
                        .downcast_ref::<Interval>()
                        .is_some_and(|every| every.seconds == seconds)
                },
            );
        }
        for (actor, source) in self.replays.drain(..) {
            sound_during(world, actor, source, now);
        }
    }
}

/// Brings `actor` to the aspects it should have at once: for what gives or takes one outside
/// the components a tick watches for a change, as taking or leaving a mount's seat does.
pub(crate) fn resettle(world: &mut World, actor: Entity) {
    if world.get::<Actor>(actor).is_some() {
        settle_now(world, actor);
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Wanted {
    source: AspectSource,
    since: Option<UnixMillis>,
}

fn active(world: &World, actor: Entity) -> Vec<Wanted> {
    world
        .get::<ActiveAspects>(actor)
        .map(|aspects| {
            aspects
                .0
                .iter()
                .map(|aspect| Wanted {
                    source: aspect.source,
                    since: aspect.since,
                })
                .collect()
        })
        .unwrap_or_default()
}

fn desired(world: &World, actor: Entity) -> Vec<Wanted> {
    let content = world.resource::<Content>();
    let scripts = world.resource::<Scripts>();
    let held = |source: AspectSource| Wanted {
        source,
        since: None,
    };
    let mut wanted = Vec::new();
    if let Some(statuses) = world.get::<Statuses>(actor) {
        wanted.extend(statuses.0.iter().map(|status| Wanted {
            source: AspectSource::Status(status.effect),
            since: Some(status.since),
        }));
    }
    if let Some(equipment) = world.get::<Equipment>(actor) {
        wanted.extend(
            equipment
                .slots
                .values()
                .map(|&item| held(AspectSource::Item(item))),
        );
    }
    if let Some(bag) = world.get::<Inventory>(actor) {
        for (_, stack) in bag.stacks() {
            let carried = held(AspectSource::Item(stack.item));
            if stack.item.kind(content) == ItemKind::Resource && !wanted.contains(&carried) {
                wanted.push(carried);
            }
        }
    }
    for (skill, rank) in skill::known(world, actor) {
        if rank > Rank::NONE && skill.is_passive(content) {
            wanted.push(held(AspectSource::Skill(skill)));
        }
    }
    if let Some(riding) = world.get::<Riding>(actor) {
        wanted.push(held(AspectSource::Mount(riding.mount)));
    }
    if movement::climbing(world, actor) {
        wanted.push(held(AspectSource::Climb));
    }
    wanted.retain(|aspect| {
        matches!(
            aspect.source,
            AspectSource::Status(_) | AspectSource::Mount(_) | AspectSource::Climb
        ) || !aspect.source.scripts(scripts).is_empty()
    });
    wanted
}

/// Whether `actor` is held to the climb that is climbed it is on.
pub fn climbing(world: &World, actor: Entity) -> bool {
    let climb = |aspects: &ActiveAspects| {
        (aspects.0.iter()).any(|aspect| matches!(aspect.source, AspectSource::Climb))
    };
    world.get::<ActiveAspects>(actor).is_some_and(climb)
}

/// What whoever is on a climb that is climbed does nothing of until they step off it: all
/// but going up or down it.
fn kept_from_on_a_climb() -> [Ban; 5] {
    [
        Ban::Skills(SkillSet::All),
        Ban::Items,
        Ban::Gather,
        Ban::Interact,
        Ban::PickUp,
    ]
}

fn activate(world: &mut World, actor: Entity, Wanted { source, since }: Wanted) {
    let now = world.resource::<WallClock>().now;
    hold(world, actor, source, since, &[]);
    if let AspectSource::Status(effect) = source {
        come(world, actor, effect);
        stay(world, actor, effect, now);
    }
    if let AspectSource::Mount(mount) = source {
        let content = world.resource::<Content>().clone();
        let ridden = mount::ridden(&content, mount);
        for act in RiderAct::VARIANTS {
            if !ridden.may.contains(act) {
                traits::hold(world, actor, source, Trait::Ban(Ban::from(*act)));
            }
        }
    }
    if let AspectSource::Climb = source {
        for ban in kept_from_on_a_climb() {
            traits::hold(world, actor, source, Trait::Ban(ban));
        }
    }
    start(world, actor, source);
}

/// Starts a status applied again over: it holds what it holds anew, at its power now, and runs
/// what it runs as it is put on from the top, while what it does and shows for as long as it is
/// on goes on as it was.
fn renew(world: &mut World, actor: Entity, Wanted { source, since }: Wanted) {
    if let Some(mut aspects) = world.get_mut::<ActiveAspects>(actor)
        && let Some(index) = aspects.0.iter().position(|aspect| aspect.source == source)
    {
        let mut aspect = aspects.0.remove(index);
        aspect.since = since;
        aspects.0.push(aspect);
    }
    if let AspectSource::Status(effect) = source {
        come(world, actor, effect);
    }
    if let Some(owner) = source.owner() {
        let started = EventKind::of::<Activated>();
        world.resource_mut::<Instances>().end(owner, started, actor);
    }
    start(world, actor, source);
}

/// Has `source` hold on `actor` what its scripts hold, and sets going what they run as it starts.
fn start(world: &mut World, actor: Entity, source: AspectSource) {
    traits::hold_rows(world, actor, source);
    if let Some(owner) = source.owner() {
        world.resource_mut::<Instances>().raise(
            owner,
            EventKind::of::<Activated>(),
            Some(actor),
            Vec::new(),
            |_| true,
        );
    }
}

/// Shows and sounds a status being put on.
fn come(world: &mut World, actor: Entity, effect: StatusEffectId) {
    let content = world.resource::<Content>().clone();
    let def = effect.get(&content);
    if let Some(shown) = &def.start_effect {
        vfx::show(world, shown, vfx::site_on(world, actor));
    }
    if let Some(heard) = def.start_sound {
        sound(world, actor, heard);
    }
    if let Some(color) = def.pop_colour {
        notification::pop_status(world, actor, def.name.clone(), color);
    }
}

/// Makes the status `carried` describes active on `actor` as it was where the actor came from:
/// with the traits it held and its intervals on the beat they kept, and none of what a status
/// shows, sounds and does as it is applied.
fn take_up(world: &mut World, actor: Entity, carried: &CarriedStatus) {
    let now = world.resource::<WallClock>().now;
    let source = AspectSource::Status(carried.effect);
    hold(world, actor, source, Some(carried.since), &carried.beats);
    for held in &carried.traits {
        traits::hold(world, actor, source, held.clone());
    }
    stay(world, actor, carried.effect, now);
}

/// How many times an interval of `every` comes round while a status lasts `lasts`: one due just as
/// the status ends never does, the status being gone first. None for an interval of no length.
pub fn beats_within(every: Seconds, lasts: Seconds) -> Option<u64> {
    let whole = |span: Seconds| UnixMillis(0).after(span).0;
    whole(lasts).saturating_sub(1).checked_div(whole(every))
}

/// Lists `source` among the aspects active on `actor`, each interval of its scripts due an
/// interval from now, or when `beats` has it due.
fn hold(
    world: &mut World,
    actor: Entity,
    source: AspectSource,
    since: Option<UnixMillis>,
    beats: &[StatusBeat],
) {
    let now = world.resource::<WallClock>().now;
    let scripts = world.resource::<Scripts>().clone();
    let mut cadences: Vec<Cadence> = Vec::new();
    for procedure in source.scripts(&scripts) {
        for (_, event) in procedure.entry(EventKind::of::<Interval>()) {
            let Some(&Interval { seconds }) = event.downcast_ref::<Interval>() else {
                continue;
            };
            if cadences.iter().all(|cadence| cadence.seconds != seconds) {
                let kept = beats.iter().find(|beat| beat.every == seconds);
                cadences.push(Cadence {
                    seconds,
                    next: kept.map_or_else(|| now.after(seconds), |beat| beat.next),
                });
            }
        }
    }
    if let Some(mut aspects) = world.get_mut::<ActiveAspects>(actor) {
        aspects.0.push(ActiveAspect {
            source,
            since,
            cadences,
            during: None,
            during_next: None,
        });
    }
}

/// Shows and sounds what a status does for as long as it holds.
fn stay(world: &mut World, actor: Entity, effect: StatusEffectId, now: UnixMillis) {
    let content = world.resource::<Content>().clone();
    let source = AspectSource::Status(effect);
    let during = effect
        .get(&content)
        .effect
        .as_ref()
        .and_then(|shown| vfx::show_lasting(world, shown, vfx::site_on(world, actor)));
    if let Some(mut aspects) = world.get_mut::<ActiveAspects>(actor)
        && let Some(aspect) = aspects.0.iter_mut().find(|aspect| aspect.source == source)
    {
        aspect.during = during;
    }
    sound_during(world, actor, source, now);
}

fn deactivate(world: &mut World, actor: Entity, source: AspectSource) {
    let taken = world
        .get_mut::<ActiveAspects>(actor)
        .and_then(|mut aspects| {
            let index = aspects
                .0
                .iter()
                .position(|aspect| aspect.source == source)?;
            Some(aspects.0.remove(index))
        });
    let Some(aspect) = taken else {
        return;
    };
    if let Some(during) = aspect.during
        && world.get_entity(during).is_ok()
    {
        world.despawn(during);
    }
    traits::drop(world, actor, source);
    if let AspectSource::Status(effect) = source {
        let content = world.resource::<Content>().clone();
        let def = effect.get(&content);
        if let Some(shown) = &def.end_effect {
            vfx::show(world, shown, vfx::site_on(world, actor));
        }
        if let Some(heard) = def.end_sound {
            sound(world, actor, heard);
        }
    }
    if let Some(owner) = source.owner() {
        world.resource_mut::<Instances>().raise(
            owner,
            EventKind::of::<Deactivated>(),
            Some(actor),
            Vec::new(),
            |_| true,
        );
    }
}

/// Plays a status's `during` sound, to be played again as it ends.
fn sound_during(world: &mut World, actor: Entity, source: AspectSource, now: UnixMillis) {
    let AspectSource::Status(effect) = source else {
        return;
    };
    let content = world.resource::<Content>().clone();
    let heard = effect.get(&content).sound;
    if let Some(heard) = heard {
        sound(world, actor, heard);
    }
    if let Some(mut aspects) = world.get_mut::<ActiveAspects>(actor)
        && let Some(aspect) = aspects.0.iter_mut().find(|aspect| aspect.source == source)
    {
        aspect.during_next = heard.map(|heard| now.after(heard.get(&content).lasts));
    }
}

fn advance(
    world: &mut World,
    actor: Entity,
    source: AspectSource,
    seconds: Seconds,
    now: UnixMillis,
) {
    let Some(mut aspects) = world.get_mut::<ActiveAspects>(actor) else {
        return;
    };
    let Some(aspect) = aspects.0.iter_mut().find(|aspect| aspect.source == source) else {
        return;
    };
    if let Some(cadence) = aspect
        .cadences
        .iter_mut()
        .find(|cadence| cadence.seconds == seconds)
    {
        cadence.next = now.after(seconds);
    }
}

fn sound(world: &mut World, actor: Entity, sfx: SfxId) {
    notification::play_sound(world, actor, sfx);
}

/// The owners whose scripts an aspect event is raised for: what a status, an item, a mount or a
/// passive skill gives while it holds.
pub const ASPECTS: &[RunnerKind] = &[
    ITEM_RUNNER,
    SKILL_RUNNER,
    STATUS_EFFECT_RUNNER,
    MOUNT_RUNNER,
];

/// The aspect began to hold on someone.
#[derive(JsonSchema, PartialEq, Serialize, Deserialize, Clone, Debug)]
pub struct Activated {}

/// The aspect stopped holding on someone.
#[derive(JsonSchema, PartialEq, Serialize, Deserialize, Clone, Debug)]
pub struct Deactivated {}

/// Every `seconds` the aspect holds.
#[derive(JsonSchema, PartialEq, Serialize, Deserialize, Clone, Debug)]
pub struct Interval {
    pub seconds: Seconds,
}

/// An interval fires at most this often, so no script can beat a tick.
pub const SHORTEST_INTERVAL: Seconds = Seconds(0.1);

/// The aspect's actor took a blow that did something to it: one of the damage type named, or
/// any.
#[derive(JsonSchema, PartialEq, Serialize, Deserialize, Clone, Debug)]
pub struct Struck {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub damage: Option<DamageTypeId>,
}

/// The aspect's actor dealt a blow that did something: one of the damage type named, or any.
#[derive(JsonSchema, PartialEq, Serialize, Deserialize, Clone, Debug)]
pub struct Dealt {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub damage: Option<DamageTypeId>,
}

/// The aspect's actor used a skill: one of those named, or any.
#[derive(JsonSchema, PartialEq, Serialize, Deserialize, Clone, Debug)]
pub struct SkillUsed {
    #[schemars(extend("default" = SkillSet::default()))]
    #[serde(default, skip_serializing_if = "SkillSet::is_all")]
    pub skills: SkillSet,
}

/// What a blow hands the flow it starts and the tests judged on it, each by the name a script
/// reads it by: who dealt it and who took it, what it came to (the health it took and the part
/// of it shields took), whether a status's script or a skill's dealt it, the points of shield it
/// took, and whether it spent the last shield its target held. A test judged as the blow lands
/// reads it whole, before shields took any of it.
pub const BLOW_FIELDS: &[(&str, ValueType)] = &[
    ("attacker", ValueType::Actor),
    ("target", ValueType::Actor),
    ("amount", ValueType::Number),
    ("by_status", ValueType::Boolean),
    ("by_skill", ValueType::Boolean),
    ("absorbed", ValueType::Number),
    ("broke_shield", ValueType::Boolean),
];

/// Raises an event of the kind `E` on every aspect active on `actor` whose scripts answer one
/// that `accept` takes.
pub fn raise<E: EventDef>(
    world: &mut World,
    actor: Entity,
    values: Vec<Value>,
    accept: impl Fn(&E) -> bool + Clone + Send + Sync + 'static,
) {
    let Some(aspects) = world.get::<ActiveAspects>(actor) else {
        return;
    };
    let owners: Vec<Owner> = aspects
        .0
        .iter()
        .filter_map(|aspect| aspect.source.owner())
        .collect();
    let kind = EventKind::of::<E>();
    let mut instances = world.resource_mut::<Instances>();
    for owner in owners {
        if !instances.answers(owner, kind) {
            continue;
        }
        let accept = accept.clone();
        instances.raise(owner, kind, Some(actor), values.clone(), move |event| {
            event.downcast_ref::<E>().is_some_and(&accept)
        });
    }
}

impl EventDef for Struck {
    fn owners(&self) -> &'static [RunnerKind] {
        ASPECTS
    }

    fn fields(&self) -> &'static [(&'static str, ValueType)] {
        BLOW_FIELDS
    }

    fn narrowing(&self) -> String {
        format!("{:?}", self.damage)
    }
}

impl EventDef for Dealt {
    fn owners(&self) -> &'static [RunnerKind] {
        ASPECTS
    }

    fn fields(&self) -> &'static [(&'static str, ValueType)] {
        BLOW_FIELDS
    }

    fn narrowing(&self) -> String {
        format!("{:?}", self.damage)
    }
}

impl EventDef for SkillUsed {
    fn owners(&self) -> &'static [RunnerKind] {
        ASPECTS
    }

    fn narrowing(&self) -> String {
        format!("{:?}", self.skills)
    }
}

impl EventDef for Activated {
    fn owners(&self) -> &'static [RunnerKind] {
        ASPECTS
    }

    fn begins(&self) -> bool {
        true
    }
}

impl EventDef for Deactivated {
    fn owners(&self) -> &'static [RunnerKind] {
        ASPECTS
    }
}

impl EventDef for Interval {
    fn owners(&self) -> &'static [RunnerKind] {
        ASPECTS
    }

    fn check(&self) -> Result<(), ScriptFault> {
        if self.seconds < SHORTEST_INTERVAL {
            return Err(ScriptFault::new(
                "interval too short",
                format!(
                    "{} seconds or more, got {}",
                    SHORTEST_INTERVAL.0, self.seconds.0
                ),
            ));
        }
        Ok(())
    }
}
