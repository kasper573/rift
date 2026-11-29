pub mod credit;
pub mod damage_type;
pub mod effects;
pub mod query;
pub mod render;

use crate::core::script::Vocabulary;
use bevy_app::App;
use bevy_ecs::entity::{EntityMapper, MapEntities};
use bevy_ecs::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use strum::{IntoStaticStr, VariantArray};

use crate::core::content::{Content, Fixture, Loading, RowCheck, serial};
use crate::core::math::Pos;
use crate::core::render::Pointed;
use crate::core::script::Value;
use crate::core::time;
use crate::core::units::{Meters, Seconds};
use crate::core::vfx::{SiteKind, VfxDef, VfxSite, check_fixtures_played};
use crate::systems::actor::{self, Actor};
use crate::systems::area;
use crate::systems::messages::messages;
use crate::systems::mount;
use crate::systems::notification::pop::{PopShader, PopSubject, PoppedBlow, PoppedPart};
use crate::systems::notification::{self};
use crate::systems::npc::Pack;
use crate::systems::player::RequestNeeds;
use crate::systems::player::{self, PlayedBy, player_requests, session};
use crate::systems::reach;
use crate::systems::shield;
use crate::systems::skill::{self, BasicAttack, CastAim, CastWay, SkillId, SkillTypeId, Targeting};
use crate::systems::stat::{self, StatKind, Stats, Vital};
use crate::systems::status::aspect::{self, Dealt, Struck};
use crate::systems::status::traits::{self, MightTo, Resisted};
use crate::systems::status::{Attempt, Exemption, StatusEffectId};
use crate::systems::visibility;
use crate::systems::{GameSettings, messages};
use damage_type::DamageTypeId;

messages! {
    /// What the game says of blows and of what cannot be done to someone.
    pub struct CombatMessages {
        /// What pops over whoever something could not touch: a blow, or a status a ward kept
        /// off.
        immune,
        /// What a skill's card says of the damage it deals, `{damage}` being its type or types.
        deals(damage: Text),
        /// What a skill's card says of damage it deals that is of no type.
        deals_untyped,
        /// What a card says of the statuses its skill or item may put on someone, `{statuses}`.
        applies(statuses: Text),
        /// The word a skill's card puts before the statuses it may put on someone, where it
        /// shows each by its icon.
        applies_heading,
        /// What a weapon's card says of the damage type its blows are made of, `{damage}`.
        weapon_deals(damage: Text),
        /// What the stats page says Armor does: the share `{share}` it stops of the damage it
        /// lowers.
        armor_stops(share: Number),
        /// What the Armor tooltip says of what every point of it is worth.
        armor_worth,
        /// What the Armor tooltip says over the damage types Armor does nothing against.
        armor_spares,
        /// What the stats page says Armor Penetration does: the share `{share}` it ignores of a
        /// foe's Armor.
        armor_ignored(share: Number),
        /// What the Armor Penetration tooltip says of where it does nothing.
        penetration_spares,
        /// What the Armor Penetration tooltip says it is worth against a foe of `{armor}` Armor:
        /// blows land `{harder}` harder.
        penetration_case(armor: Number, harder: Number),
        /// An amount `{amount}` of Armor Penetration a blow has of its own.
        penetrates(amount: Number),
        /// The heading over a character's resistances on the stats page.
        resistances,
        /// What stands under that heading for a character who resists nothing and is weak to
        /// nothing.
        no_resistances,
        /// A resistance `{share}` to the damage type `{damage}`.
        resistance(damage: Text, share: Number),
        /// A weakness `{share}` to the damage type `{damage}`.
        weakness(damage: Text, share: Number),
        /// Immunity to the damage type `{damage}`.
        immune_to(damage: Text),
        /// A resistance `{share}` to damage of every type.
        resistance_all(share: Number),
        /// A weakness `{share}` to damage of every type.
        weakness_all(share: Number),
        /// Immunity to damage of every type.
        immune_to_all,
        /// The damage of every type, as a row of resistances names what covers them all.
        all_damage,
        /// A share `{share}` of a blow, as a row of resistances says how much is resisted.
        share(share: Number),
        /// A share `{share}` of a blow, as a row of resistances says how much weaker one is.
        weaker(share: Number),
        /// What is held, `{held}`, beside the name of what holds it, `{source}`.
        sourced(held: Text, source: Text),
        /// What a resistance says when no more of it counts.
        capped,
        /// What a capped resistance's tooltip says of all that is held, `{share}`.
        uncapped(share: Number),
        /// What is said of a resistance or a weakness that holds only at times.
        at_times,
        /// The heading over the wards a character holds on the stats page.
        wards,
        /// Might for every blow: raising it or lowering it by `{share}` as `{direction}` is
        /// `up` or `down`.
        might(direction: Text, share: Number),
        /// Might for blows of the damage type `{damage}`.
        might_of(damage: Text, direction: Text, share: Number),
        /// Might for the blows of skills of the type `{kind}`.
        might_with(direction: Text, kind: Text, share: Number),
        /// Might for blows of the damage type `{damage}` from skills of the type `{kind}`.
        might_of_with(damage: Text, direction: Text, kind: Text, share: Number),
        /// Might that counts only against what shields take of a blow: raising it or lowering
        /// it by `{share}` as `{direction}` is `up` or `down`.
        might_to_shields(direction: Text, share: Number),
        /// The word after the number of what shields took of a blow.
        absorbed,
        /// The word after the number of what a strip took of someone's shields.
        stripped,
        /// What a tooltip of the health globe and the Shield stat says a shield is.
        shield_before_health,
        /// What the Shield stat's tooltip says of which shield a blow spends first.
        shield_order,
        /// One shield the player holds, on those tooltips: the status that holds it,
        /// `{source}`, what is left of it, `{left}`, and how long it lasts, `{time}`.
        shield_held(source: Text, left: Number, time: Text),
        /// What a status's tooltip says of the shield it holds, of `{amount}` points.
        shield_of(amount: Number),
        /// The same, of a shield whose size its script works out as it is put on.
        shield_some,
        /// What is left, `{left}`, of the shield a status holds on the player.
        shield_left(left: Number),
        /// What a card says of a blow that lands harder on shields by `{share}`.
        harder_on_shields(share: Number),
        /// What a card says of a strip of a share `{share}` of every shield.
        strips_shields(share: Number),
        /// What a card says of a strip of `{amount}` points of shields.
        strips_shield_points(amount: Number),
        /// What is said of shields gained landing larger or smaller by `{share}`, as
        /// `{direction}` is `up` or `down`.
        shield_gain(direction: Text, share: Number),
    }
}

/// The vfx every game provides, played on an actor where it is defeated.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, VariantArray, IntoStaticStr)]
#[strum(serialize_all = "snake_case")]
pub enum DefeatVfx {
    Defeated,
}

impl Fixture for DefeatVfx {
    type Row = VfxDef;
    const FOLDER: Option<&'static str> = Some("vfx");
}

pub fn check_vfx(loading: &mut Loading) {
    check_fixtures_played::<DefeatVfx>(loading, |_| &[SiteKind::Actor]);
    check_fixtures_played::<VerdictVfx>(loading, |_| &[SiteKind::Actor]);
}

pub fn register(app: &mut App) {
    use bevy_replication::{AppMessageExt, AppReplicationExt};

    app.add_mapped_client_message::<AttackRequest>()
        .replicate::<Attitude>();
}

#[derive(JsonSchema, Component, Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Attitude {
    Friendly,
    Hostile,
}

/// How two actors stand to each other: as the game's relations regard the sides they are on, npcs
/// of one pack always allies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Relation {
    Own,
    Ally,
    Neutral,
    Enemy,
}

impl Relation {
    /// Whether one standing so is regarded as `regard`, oneself counting among one's allies.
    pub fn regarded_as(self, regard: Regard) -> bool {
        matches!(
            (self, regard),
            (Relation::Own | Relation::Ally, Regard::Ally)
                | (Relation::Neutral, Regard::Neutral)
                | (Relation::Enemy, Regard::Enemy)
        )
    }
}

pub fn relation(world: &World, from: Entity, to: Entity) -> Relation {
    if from == to {
        return Relation::Own;
    }
    let relations = &world.resource::<GameSettings>().relations;
    let regard = match (side(world, from), side(world, to)) {
        (Side::Character, Side::Character) => relations.characters,
        (Side::Character, Side::Friendly) | (Side::Friendly, Side::Character) => {
            relations.characters_and_friendly
        }
        (Side::Character, Side::Hostile) | (Side::Hostile, Side::Character) => {
            relations.characters_and_hostile
        }
        (Side::Friendly, Side::Friendly) => relations.friendly,
        _ => {
            let pack = |entity| world.get::<Pack>(entity).copied();
            match (pack(from), pack(to)) {
                (Some(a), Some(b)) if a == b => Regard::Ally,
                _ => relations.npcs_apart,
            }
        }
    };
    match regard {
        Regard::Ally => Relation::Ally,
        Regard::Neutral => Relation::Neutral,
        Regard::Enemy => Relation::Enemy,
    }
}

/// How one side of the game regards another.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Regard {
    Ally,
    Neutral,
    Enemy,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Character,
    Friendly,
    Hostile,
}

fn side(world: &World, entity: Entity) -> Side {
    if world.get::<PlayedBy>(entity).is_some() {
        Side::Character
    } else if world.get::<Attitude>(entity) == Some(&Attitude::Friendly) {
        Side::Friendly
    } else {
        Side::Hostile
    }
}

/// Whether a basic attack may land on the target: what a single-target enemy skill asks.
pub fn attackable(world: &World, attacker: Entity, target: Entity) -> bool {
    skill::casting::fits(
        world,
        attacker,
        target,
        Targeting::Single {
            affects: skill::Affects::Enemy,
            range: None,
        },
    )
}

#[derive(JsonSchema, Message, Serialize, Deserialize, MapEntities, Clone, Debug, PartialEq)]
pub struct AttackRequest {
    #[entities]
    #[schemars(with = "u64")]
    pub target: Entity,
}

pub fn enemy_at(world: &mut World, pointed: &Pointed) -> Option<Entity> {
    let me = session::my_character(world).map(|entity| entity.id())?;
    actor::target_at(world, pointed, Some(me), |world, entity| {
        world.get::<Actor>(entity).is_some() && relation(world, me, entity) == Relation::Enemy
    })
}

#[derive(Component, Clone, Debug, PartialEq)]
#[component(map_entities)]
pub struct Attackers {
    pub ids: Vec<Entity>,
}

impl MapEntities for Attackers {
    fn map_entities<E: EntityMapper>(&mut self, mapper: &mut E) {
        self.ids.retain_mut(|id| {
            *id = mapper.get_mapped(*id);
            *id != Entity::PLACEHOLDER
        });
    }
}

#[derive(Message, Clone, Debug, PartialEq)]
pub struct Died {
    pub entity: Entity,
}

#[derive(Component, Clone, Copy, Debug, PartialEq)]
pub struct Dead {
    pub at: Seconds,
}

/// How much health and mana every character regains, and how often.
#[derive(JsonSchema, Clone, Copy, Serialize, Deserialize)]
pub struct VitalRegen {
    pub every: Seconds,
    pub health: f32,
    #[serde(default, skip_serializing_if = "serial::is_zero_f32")]
    pub mana: f32,
}

#[derive(Resource, Default)]
pub struct RegenAt(Seconds);

pub fn regen(world: &mut World) {
    let Some(regen) = player::def(world.resource::<Content>()).regen() else {
        return;
    };
    let now = time::uptime(world);
    {
        let mut last = world.resource_mut::<RegenAt>();
        if now - last.0 < regen.every {
            return;
        }
        last.0 = now;
    }
    let players: Vec<Entity> = world
        .query_filtered::<Entity, With<PlayedBy>>()
        .iter(world)
        .collect();
    for player in players {
        stat::restore(world, player, Vital::Health, regen.health);
        stat::restore(world, player, Vital::Mana, regen.mana);
    }
}

/// A click on an enemy casts whatever sits in the basic attack slot at it, again and again until
/// it falls.
pub fn request(world: &mut World) {
    player_requests::<AttackRequest>(world, RequestNeeds::Command, |world, player, request| {
        let content = world.resource::<Content>().clone();
        if !visibility::in_sight(world, player, request.target) {
            return Ok(());
        }
        if traits::exempting(world, request.target, Exemption::Targeting).is_some() {
            return Err(messages::of(&content).control.untargetable().into());
        }
        if !attackable(world, player, request.target) {
            return Ok(());
        }
        let skill = world
            .get::<BasicAttack>(player)
            .and_then(|slot| slot.0)
            .ok_or_else(|| {
                messages::of(&content)
                    .skill
                    .nothing_to_attack_with()
                    .to_owned()
            })?;
        mount::seat::act(world, player, Attempt::Skill(skill.get(&content)))?;
        skill::cast(
            world,
            player,
            skill,
            CastAim::Actor(request.target),
            CastWay::Repeated,
        )
    });
}

/// A blow about to land: who takes it, who dealt it and what it is made of.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Blow {
    pub target: Entity,
    pub attacker: Option<Entity>,
    /// The health it would take with nothing in its way.
    pub amount: f32,
    pub of: Option<DamageTypeId>,
    /// The skill or the status whose script dealt it, when one did.
    pub from: Option<BlowSource>,
    /// Armor Penetration this blow has of its own, on top of its attacker's stat.
    pub penetration: f32,
    /// A share the blow lands harder on shields by, on top of its attacker's might against them.
    pub to_shields: f32,
    /// Dealt in answer to a blow struck or dealt: it raises neither event again.
    pub echo: bool,
}

impl Blow {
    /// A blow of no damage type that no skill or status dealt.
    pub fn plain(target: Entity, attacker: Option<Entity>, amount: f32) -> Blow {
        Blow {
            target,
            attacker,
            amount,
            of: None,
            from: None,
            penetration: 0.0,
            to_shields: 0.0,
            echo: false,
        }
    }

    /// The blow as a script reads it through `event`, having come to `amount`, of which shields
    /// took `absorbed` points, spending the last of them as `broke` says.
    fn fields(&self, amount: f32, absorbed: f32, broke: bool) -> Vec<Value> {
        vec![
            Value::Actor(self.attacker),
            Value::Actor(Some(self.target)),
            Value::Num(f64::from(amount)),
            Value::Bool(matches!(self.from, Some(BlowSource::Status(_)))),
            Value::Bool(matches!(self.from, Some(BlowSource::Skill(_)))),
            Value::Num(f64::from(absorbed)),
            Value::Bool(broke),
        ]
    }

    /// The skill types of the skill that dealt it, when one did.
    fn skill_types<'c>(&self, content: &'c Content) -> &'c [SkillTypeId] {
        match self.from {
            Some(BlowSource::Skill(skill)) => &skill.get(content).types,
            _ => &[],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlowSource {
    Skill(SkillId),
    Status(StatusEffectId),
}

/// What a blow came to against what its target holds, as the game tells it.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    #[default]
    Plain,
    Weak,
    Resisted,
    Immune,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Landed {
    /// The health the blow took.
    pub dealt: f32,
    /// The points of shield it took.
    pub absorbed: f32,
    /// Whether it spent the last shield its target held.
    pub broke: bool,
    pub verdict: Verdict,
}

impl Landed {
    fn nothing(verdict: Verdict) -> Landed {
        Landed {
            dealt: 0.0,
            absorbed: 0.0,
            broke: false,
            verdict,
        }
    }
}

/// The vfx every game provides, played on whoever takes a blow that says what it came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, VariantArray, IntoStaticStr)]
#[strum(serialize_all = "snake_case")]
pub enum VerdictVfx {
    StruckWeak,
    StruckResisted,
    StruckImmune,
}

impl Fixture for VerdictVfx {
    type Row = VfxDef;
    const FOLDER: Option<&'static str> = Some("vfx");
}

/// How much of a blow resistances may take off and weaknesses add, and when a blow says so.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResistanceSettings {
    /// The most of a blow that resistances can take off together, as a share of it.
    pub cap: f32,
    /// The most that weaknesses can add to a blow together, as a negative share of it.
    pub floor: f32,
    /// How large a share the resistances or weaknesses a blow met must come to before the blow
    /// says so.
    pub told_from: f32,
}

#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArmorSettings {
    /// The Armor that stops half of a blow of a damage type Armor lowers, when the blow has no
    /// Armor Penetration.
    pub half_at: f32,
}

impl ResistanceSettings {
    pub fn check(&self, check: &mut RowCheck) {
        check.range(
            "/resistance/cap",
            self.cap,
            0.0,
            1.0,
            "a share of the blow,",
        );
        if self.floor > 0.0 {
            let expected = "a negative share of the blow, or none: what weaknesses add at most";
            check.error("/resistance/floor", "out of range", self.floor, expected);
        }
        check.range(
            "/resistance/told_from",
            self.told_from,
            0.0,
            1.0,
            "a share of the blow,",
        );
    }

    /// The shares a blow met, as much of them as counts.
    pub fn clamped(&self, shares: f32) -> f32 {
        shares.clamp(self.floor.min(0.0), self.cap)
    }

    /// What a blow that met `share` of resistance says of it.
    pub fn verdict(&self, share: f32) -> Verdict {
        if share > 0.0 && share >= self.told_from {
            Verdict::Resisted
        } else if share < 0.0 && share <= -self.told_from {
            Verdict::Weak
        } else {
            Verdict::Plain
        }
    }
}

impl ArmorSettings {
    pub fn check(&self, check: &mut RowCheck) {
        if self.half_at <= 0.0 {
            let expected = "more than 0: the Armor that stops half of a blow";
            check.error("/armor/half_at", "out of range", self.half_at, expected);
        }
    }

    /// The share of a blow that `armor` stops when the blow has `penetration`.
    pub fn stopped(&self, armor: f32, penetration: f32) -> f32 {
        let armor = armor.max(0.0);
        armor / (armor + self.half_at + penetration.max(0.0))
    }

    /// The share of any Armor that blows with `penetration` ignore.
    pub fn ignored(&self, penetration: f32) -> f32 {
        let penetration = penetration.max(0.0);
        penetration / (penetration + self.half_at)
    }
}

/// The one way health is taken by a blow: what the attacker's might adds, what the target's
/// Armor and resistances take off, what its shields take of the rest, what the blow says it came
/// to, and what answers it.
pub fn strike(world: &mut World, blow: Blow) -> Landed {
    let Blow {
        target, attacker, ..
    } = blow;
    if !stat::stands(world, target) || player::arriving(world, target) {
        return Landed::nothing(Verdict::Plain);
    }
    let content = world.resource::<Content>().clone();
    let mitigated = mitigated(world, &content, &blow);
    let time = time::uptime(world);
    if let Some(attacker) = attacker {
        for fighter in [attacker, target] {
            world.entity_mut(fighter).insert(Fought { at: time });
        }
        add_attacker(world, target, attacker);
        crate::systems::item::reserve(world, target, attacker, time);
        crate::systems::npc::attacked(world, target, attacker);
        let reason = messages::of(&content).skill.under_attack().to_owned();
        crate::systems::dialogue::interrupt(world, target, &reason);
    }
    let absorbed = match mitigated.verdict {
        Verdict::Immune => shield::Absorbed::default(),
        _ if shield::total(world, target) <= 0.0 => shield::Absorbed::default(),
        _ => {
            let harder = harder_on_shields(world, &content, &blow);
            shield::absorb(world, target, mitigated.dealt, harder)
        }
    };
    let dealt = mitigated.dealt - absorbed.covered;
    stat::apply_damage(world, target, dealt);
    let shielded = shield::total(world, target) > 0.0;
    let landed = Landed {
        dealt,
        absorbed: absorbed.points,
        broke: absorbed.points > 0.0 && !shielded,
        verdict: mitigated.verdict,
    };
    let took = landed.dealt > 0.0 || landed.absorbed > 0.0;
    if took {
        visibility::reveal(world, target);
    }
    if took || landed.verdict == Verdict::Immune {
        let popped = PoppedBlow {
            amount: landed.dealt,
            absorbed: landed.absorbed,
            of: blow.of,
            verdict: landed.verdict,
        };
        let mut untold = world.get_resource_or_init::<UntoldBlows>();
        let dealt_alike = |told: &&mut UntoldBlow| {
            (told.target, told.attacker, told.from) == (target, attacker, blow.from)
        };
        match untold.0.iter_mut().find(dealt_alike) {
            Some(told) => told.blows.push(popped),
            None => untold.0.push(UntoldBlow {
                target,
                attacker,
                from: blow.from,
                blows: vec![popped],
            }),
        }
    }
    let shown = match landed.verdict {
        Verdict::Plain => None,
        Verdict::Weak => Some(VerdictVfx::StruckWeak),
        Verdict::Resisted => Some(VerdictVfx::StruckResisted),
        Verdict::Immune => Some(VerdictVfx::StruckImmune),
    };
    if let Some(shown) = shown {
        area::vfx::play_fixture(world, shown, VfxSite::Actor(target));
    }
    if landed.absorbed > 0.0 && shielded {
        shield::ripple(world, target, attacker);
    }
    if !blow.echo && landed.verdict != Verdict::Immune {
        let fields = blow.fields(dealt + absorbed.covered, landed.absorbed, landed.broke);
        let of = blow.of;
        let narrowed = move |damage: Option<DamageTypeId>| damage.is_none_or(|d| Some(d) == of);
        aspect::raise(world, target, fields.clone(), move |struck: &Struck| {
            narrowed(struck.damage)
        });
        if let Some(attacker) = attacker {
            aspect::raise(world, attacker, fields, move |dealt: &Dealt| {
                narrowed(dealt.damage)
            });
        }
    }
    for status in absorbed.spent {
        shield::end_spent(world, target, status);
    }
    landed
}

/// Pops the blows landed since it last ran: the blows one effect landed on one target as one
/// number, what they took together.
pub fn tell_blows(world: &mut World) {
    let untold = std::mem::take(&mut world.get_resource_or_init::<UntoldBlows>().0);
    for told in untold {
        if world.get_entity(told.target).is_err() {
            continue;
        }
        let tick = match told.from {
            Some(BlowSource::Status(status)) => Some(status),
            _ => None,
        };
        let absorbed: f32 = told.blows.iter().map(|blow| blow.absorbed).sum();
        let took: f32 = told.blows.iter().map(|blow| blow.amount).sum();
        if absorbed > 0.0 {
            let subject = PopSubject::Blows {
                blows: told.blows.clone(),
                tick,
                part: PoppedPart::Shields,
            };
            let number = stat::whole(absorbed).to_string();
            notification::pop_about(world, told.target, number, PopShader::DamagePop, subject);
        }
        if took > 0.0 || absorbed <= 0.0 {
            let (number, look) = if took > 0.0 {
                (stat::whole(took).to_string(), PopShader::DamagePop)
            } else {
                (String::new(), PopShader::ImmunePop)
            };
            let subject = PopSubject::Blows {
                blows: told.blows,
                tick,
                part: PoppedPart::Health,
            };
            notification::pop_about(world, told.target, number, look, subject);
        }
    }
}

/// The blows landed and not popped yet, those of one effect on one target together.
#[derive(Resource, Default)]
struct UntoldBlows(Vec<UntoldBlow>);

struct UntoldBlow {
    target: Entity,
    attacker: Option<Entity>,
    from: Option<BlowSource>,
    blows: Vec<PoppedBlow>,
}

/// What `blow` comes to: raised by its attacker's might, stopped outright by an immunity, and
/// else lowered by its target's Armor where its damage type says so and by its resistances.
fn mitigated(world: &World, content: &Content, blow: &Blow) -> Landed {
    let settings = world.resource::<GameSettings>();
    let fields = blow.fields(blow.amount, 0.0, false);
    let might = blow.attacker.map_or(0.0, |attacker| {
        let skill_types = blow.skill_types(content);
        traits::might(
            world,
            attacker,
            MightTo::Blows,
            blow.of,
            skill_types,
            &fields,
        )
    });
    let amount = (blow.amount * (1.0 + might)).max(0.0);
    let shares = match traits::resisted(world, blow.target, blow.of, &fields) {
        Resisted::Immune => return Landed::nothing(Verdict::Immune),
        Resisted::Share(shares) => settings.resistance.clamped(shares),
    };
    let stopped = match blow.of {
        Some(of) if of.get(content).armor => {
            let armor = stat::effective(world, blow.target, StatKind::Armor);
            let held = blow.attacker.map_or(0.0, |attacker| {
                stat::effective(world, attacker, StatKind::ArmorPenetration)
            });
            let penetration = held + blow.penetration.max(0.0);
            settings.armor.stopped(armor, penetration)
        }
        _ => 0.0,
    };
    Landed {
        dealt: amount * (1.0 - stopped) * (1.0 - shares),
        verdict: settings.resistance.verdict(shares),
        ..Landed::nothing(Verdict::Plain)
    }
}

/// The share `blow` lands harder on shields by: its own, and its attacker's might against
/// shields that matches it, added up, and never below a plain blow.
fn harder_on_shields(world: &World, content: &Content, blow: &Blow) -> f32 {
    let might = blow.attacker.map_or(0.0, |attacker| {
        let fields = blow.fields(blow.amount, 0.0, false);
        let skill_types = blow.skill_types(content);
        traits::might(
            world,
            attacker,
            MightTo::Shields,
            blow.of,
            skill_types,
            &fields,
        )
    });
    (blow.to_shields + might).max(0.0)
}

/// When an actor last struck someone or was struck by someone.
#[derive(Component, Clone, Copy, Debug, PartialEq)]
pub struct Fought {
    pub at: Seconds,
}

/// Whether `actor` is in combat: they struck someone or were struck by someone within the time
/// the game's claims last.
pub fn in_combat(world: &World, actor: Entity) -> bool {
    let lasts = world.resource::<GameSettings>().claims_last;
    let now = time::uptime(world);
    world
        .get::<Fought>(actor)
        .is_some_and(|fought| now - fought.at < lasts)
}

/// The actors still standing whose stats just changed: an entity falls only as its stats change.
pub type Standing = QueryState<(Entity, &'static Stats), (Changed<Stats>, Without<Dead>)>;

/// The one place a fallen actor is declared dead. Every health change lands before this runs, so
/// however health reached zero, the death is recorded and announced exactly once.
pub fn defeats(world: &mut World, standing: &mut Standing) {
    let time = time::uptime(world);
    let fallen: Vec<Entity> = standing
        .iter(world)
        .filter(|(_, stats)| stat::dead(stats))
        .map(|(entity, _)| entity)
        .collect();
    for entity in fallen {
        reach::forget(world, entity);
        world
            .entity_mut(entity)
            .remove::<Attackers>()
            .insert(Dead { at: time });
        area::vfx::play_fixture(world, DefeatVfx::Defeated, VfxSite::Actor(entity));
        world.write_message(Died { entity });
    }
}

pub fn revive(world: &mut World, entity: Entity, at: Pos<Meters>) {
    reach::forget(world, entity);
    stat::revive(world, entity);
    world.entity_mut(entity).remove::<Dead>();
    area::warp::land(world, entity, at);
}

fn add_attacker(world: &mut World, target: Entity, by: Entity) {
    match world.get_mut::<Attackers>(target) {
        Some(mut attackers) => {
            if !attackers.ids.contains(&by) {
                attackers.ids.push(by);
            }
        }
        None => {
            world.entity_mut(target).insert(Attackers { ids: vec![by] });
        }
    }
}

pub fn scripting(vocabulary: &mut Vocabulary) {
    query::scripting(vocabulary);
    effects::scripting(vocabulary);
}
