pub mod bars;
pub mod query;
pub mod steps;
mod vital;
pub mod widget;

pub use vital::{
    Immortal, SettleVitals, apply_damage, begin_full, current, current_health, dead, drain, heal,
    is_dead, max_health, most, refill, restore, revive, stands, whole,
};

use crate::core::content::{RowCheck, SchemaMark};
use crate::core::per_rank::PerRank;
use crate::core::script::Vocabulary;
use std::collections::BTreeMap;

use crate::systems::messages::messages;
use bevy_app::App;
use bevy_ecs::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use strum::{IntoStaticStr, VariantArray};

#[derive(
    JsonSchema,
    Serialize,
    Deserialize,
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    VariantArray,
    IntoStaticStr,
)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum StatKind {
    Health,
    MaxHealth,
    Shield,
    Mana,
    MaxMana,
    Damage,
    AttackSpeed,
    AttackDelay,
    MovementSpeed,
    Range,
    Armor,
    ArmorPenetration,
    GatheringSpeed,
    GatheringEfficiency,
    CraftingSpeed,
}

impl StatKind {
    /// Its name among `words`, the name a game gives each stat.
    pub fn named(self, words: &StatMessages) -> &str {
        match self {
            StatKind::Health => words.health(),
            StatKind::MaxHealth => words.max_health(),
            StatKind::Shield => words.shield(),
            StatKind::Mana => words.mana(),
            StatKind::MaxMana => words.max_mana(),
            StatKind::Damage => words.damage(),
            StatKind::AttackSpeed => words.attack_speed(),
            StatKind::AttackDelay => words.attack_delay(),
            StatKind::MovementSpeed => words.movement_speed(),
            StatKind::Range => words.range(),
            StatKind::Armor => words.armor(),
            StatKind::ArmorPenetration => words.armor_penetration(),
            StatKind::GatheringSpeed => words.gathering_speed(),
            StatKind::GatheringEfficiency => words.gathering_efficiency(),
            StatKind::CraftingSpeed => words.crafting_speed(),
        }
    }

    /// What the stat does for whoever has it, as the editor tells a designer.
    pub const fn about(self) -> &'static str {
        match self {
            StatKind::Health => "The health it comes to life with.",
            StatKind::MaxHealth => "How much harm it takes before it falls.",
            StatKind::Shield => "Harm taken before any health is, held by statuses alone.",
            StatKind::Mana => "The mana it comes to life with.",
            StatKind::MaxMana => "The most mana it holds.",
            StatKind::Damage => "What its blows do before armour weakens them.",
            StatKind::AttackSpeed => "How fast its attacks play: 1 is as they were made.",
            StatKind::AttackDelay => "How long it waits after one act before the next.",
            StatKind::MovementSpeed => "How fast it walks.",
            StatKind::Range => "How far its basic attack reaches.",
            StatKind::Armor => "Weakens the blows armour can weaken.",
            StatKind::ArmorPenetration => {
                "How much of the armour of whoever it strikes its blows pass by."
            }
            StatKind::GatheringSpeed => "How fast it gathers: 1 is as the work was made.",
            StatKind::GatheringEfficiency => "How much more than usual its gathering yields.",
            StatKind::CraftingSpeed => "How fast it crafts: 100 is as the work was made.",
        }
    }

    /// Its name in a file.
    pub fn key(self) -> &'static str {
        self.into()
    }

    pub const fn of(self, value: f32) -> Stat {
        Stat { kind: self, value }
    }

    /// Whether anyone holds the stat of their own, among their base stats: every stat but the
    /// shield, which only statuses hold.
    pub const fn is_own(self) -> bool {
        !matches!(self, StatKind::Shield)
    }

    /// Whether a character has the stat by its settings, its class and its level: every stat of
    /// its own but the health and the mana it holds, which it starts with all of.
    pub const fn is_of_character(self) -> bool {
        self.is_own() && !matches!(self, StatKind::Health | StatKind::Mana)
    }

    pub const fn unit(self) -> Option<&'static str> {
        match self {
            StatKind::AttackDelay => Some("ms"),
            StatKind::MovementSpeed => Some("m/s"),
            StatKind::Range => Some("m"),
            StatKind::GatheringEfficiency | StatKind::CraftingSpeed => Some("%"),
            StatKind::Health
            | StatKind::MaxHealth
            | StatKind::Shield
            | StatKind::Mana
            | StatKind::MaxMana
            | StatKind::Damage
            | StatKind::AttackSpeed
            | StatKind::Armor
            | StatKind::ArmorPenetration
            | StatKind::GatheringSpeed => None,
        }
    }
}

messages! {
    /// What the game calls each stat.
    pub struct StatMessages {
        /// What health is called.
        health,
        /// What max health is called.
        max_health,
        /// What shield is called.
        shield,
        /// What mana is called.
        mana,
        /// What max mana is called.
        max_mana,
        /// What damage is called.
        damage,
        /// What attack speed is called.
        attack_speed,
        /// What attack delay is called.
        attack_delay,
        /// What movement speed is called.
        movement_speed,
        /// What range is called.
        range,
        /// What armor is called.
        armor,
        /// What armor penetration is called.
        armor_penetration,
        /// What gathering speed is called.
        gathering_speed,
        /// What gathering efficiency is called.
        gathering_efficiency,
        /// What crafting speed is called.
        crafting_speed,
        /// The player sheet's row for the player's name.
        name,
        /// The player sheet's row for the player's class.
        class,
        /// The player sheet's row for the player's level.
        level,
        /// A number `{value}` the player sheet shows for a stat or the level.
        figure(value: Number),
        /// A number `{value}` the player sheet shows for a stat measured in a unit, `{unit}`.
        figure_with_unit(unit: Text, value: Number),
        /// What changes the stat `{stat}` by a share of it, `{share}`, says of itself: raising
        /// it or lowering it as `{direction}` is `up` or `down`.
        boost_share(direction: Text, share: Number, stat: Text),
    }
}

/// What an actor spends and regains, each held within a maximum of its own. Out of health an
/// actor falls; out of mana it only goes without.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Vital {
    #[default]
    Health,
    Mana,
}

impl Vital {
    pub const BOTH: [Vital; 2] = [Vital::Health, Vital::Mana];

    pub fn is_health(&self) -> bool {
        *self == Vital::Health
    }

    /// The stat that says how much of it an actor holds.
    pub const fn held(self) -> StatKind {
        match self {
            Vital::Health => StatKind::Health,
            Vital::Mana => StatKind::Mana,
        }
    }

    /// The stat that says how much of it an actor holds at most.
    pub const fn most(self) -> StatKind {
        match self {
            Vital::Health => StatKind::MaxHealth,
            Vital::Mana => StatKind::MaxMana,
        }
    }
}

#[derive(JsonSchema, Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct Stat {
    #[serde(rename = "stat")]
    pub kind: StatKind,
    pub value: f32,
}

#[derive(Component, JsonSchema, Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(transparent)]
#[schemars(transform = base_stats_schema)]
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct Stats(pub BTreeMap<StatKind, f32>);

impl Stats {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Refuses, at `pointer` of a row, base stats that state what nobody has of their own: a
    /// shield.
    pub fn check_base(&self, pointer: &str, check: &mut RowCheck) {
        for (kind, amount) in self.0.iter().filter(|(kind, _)| !kind.is_own()) {
            check.error(
                format!("{pointer}/{}", kind.key()),
                "shield among base stats",
                amount,
                "no shield: nobody has a shield of their own, only statuses hold one",
            );
        }
    }

    pub fn get(&self, kind: StatKind) -> f32 {
        self.0.get(&kind).copied().unwrap_or(0.0)
    }

    pub fn listed(&self) -> impl Iterator<Item = Stat> + '_ {
        self.0.iter().map(|(&kind, &value)| kind.of(value))
    }
}

/// What every character has of each stat before its class adds to it.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(transparent)]
#[schemars(transform = character_stats_schema)]
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct CharacterStats(pub BTreeMap<StatKind, f32>);

impl CharacterStats {
    /// Refuses, at `pointer` of a row, what no character has by being one.
    pub fn check(&self, pointer: &str, check: &mut RowCheck) {
        for &kind in self.0.keys() {
            check_of_character(kind, format!("{pointer}/{}", kind.key()), check);
        }
    }

    pub fn get(&self, kind: StatKind) -> f32 {
        self.0.get(&kind).copied().unwrap_or(0.0)
    }
}

/// What a character has more of each stat at each level, always the whole amount of it: in a file
/// one number for every level, or a list with one a level.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(transparent)]
#[schemars(transform = character_stats_schema)]
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct LevelStats(pub BTreeMap<StatKind, PerRank<f32>>);

impl LevelStats {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// What is had more of at `level`, the first being 1.
    pub fn at(&self, level: u32) -> impl Iterator<Item = Stat> + '_ {
        self.0
            .iter()
            .filter_map(move |(kind, amount)| Some(kind.of(amount.at(level as usize)?)))
    }

    /// Refuses, at `pointer` of a row of `levels` levels, what no level gives, and an amount for
    /// other levels than those.
    pub fn check(&self, pointer: &str, levels: usize, check: &mut RowCheck) {
        for (kind, amount) in &self.0 {
            let at = format!("{pointer}/{}", kind.key());
            check_of_character(*kind, at.clone(), check);
            if let Some(told) = amount.told_apart().filter(|told| *told != levels) {
                check.error(
                    at,
                    "levels don't match",
                    told,
                    format!("one number, or one a level: {levels}"),
                );
            }
        }
    }
}

fn check_of_character(kind: StatKind, at: String, check: &mut RowCheck) {
    if !kind.is_of_character() {
        check.error(
            at,
            "not a character's",
            kind.key(),
            "a stat a character has by its class and level: it starts with all its health and \
             mana, and only statuses hold a shield",
        );
    }
}

/// Points of a stat, or a share of it.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum BoostBy {
    /// A fixed number of points added to the stat.
    Points(f32),
    /// A share of the stat added to it.
    Share(f32),
}

impl BoostBy {
    pub fn is_share(self) -> bool {
        matches!(self, BoostBy::Share(_))
    }

    pub fn amount(self) -> f32 {
        match self {
            BoostBy::Points(amount) | BoostBy::Share(amount) => amount,
        }
    }
}

/// What raises or lowers one of an actor's stats, on top of what the actor has of it.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct StatBoost {
    /// The stat that is raised or lowered.
    pub stat: StatKind,
    /// How much it is raised, or lowered when negative.
    pub by: BoostBy,
}

/// A system's say in an actor's effective stats, on top of its own `Stats`, pushed onto the
/// boosts gathered so far; registered with `source`.
pub type StatSource = fn(&World, Entity, &mut dyn FnMut(StatBoost));

#[derive(Resource, Default)]
pub struct Sources(Vec<StatSource>);

pub fn register(app: &mut App) {
    use bevy_replication::AppReplicationExt;
    app.replicate::<Stats>();
}

pub fn source(world: &mut World, source: StatSource) {
    world.resource_mut::<Sources>().0.push(source);
}

/// Hands `into` every boost of the entity's stats, source by source.
pub fn boosts(world: &World, entity: Entity, into: &mut dyn FnMut(StatBoost)) {
    for source in &world.resource::<Sources>().0 {
        source(world, entity, into);
    }
}

pub fn snapshot(world: &World, entity: Entity) -> Stats {
    world.get::<Stats>(entity).cloned().unwrap_or_default()
}

pub fn base(world: &World, entity: Entity, kind: StatKind) -> f32 {
    world
        .get::<Stats>(entity)
        .map_or(0.0, |stats| stats.get(kind))
}

/// The base plus every boost in points, times one plus every boost that is a share, and never
/// below zero.
pub fn effective(world: &World, entity: Entity, kind: StatKind) -> f32 {
    let mut boosted = Boosted::default();
    boosts(world, entity, &mut |boost| {
        if boost.stat == kind {
            boosted.take(boost.by);
        }
    });
    boosted.of(base(world, entity, kind))
}

pub fn effective_all(world: &World, entity: Entity) -> Stats {
    let mut all = Vec::new();
    boosts(world, entity, &mut |boost| all.push(boost));
    Stats(
        StatKind::VARIANTS
            .iter()
            .map(|&kind| {
                let mut boosted = Boosted::default();
                for boost in all.iter().filter(|boost| boost.stat == kind) {
                    boosted.take(boost.by);
                }
                (kind, boosted.of(base(world, entity, kind)))
            })
            .collect(),
    )
}

/// What `base` of a stat comes to under `boosts` of it.
pub fn boosted(base: f32, boosts: impl IntoIterator<Item = BoostBy>) -> f32 {
    let mut boosted = Boosted::default();
    for by in boosts {
        boosted.take(by);
    }
    boosted.of(base)
}

/// The boosts of one stat, summed kind by kind.
#[derive(Clone, Copy, Default)]
struct Boosted {
    points: f32,
    shares: f32,
}

impl Boosted {
    fn take(&mut self, by: BoostBy) {
        match by {
            BoostBy::Points(points) => self.points += points,
            BoostBy::Share(share) => self.shares += share,
        }
    }

    fn of(self, base: f32) -> f32 {
        ((base + self.points) * (1.0 + self.shares)).max(0.0)
    }
}

/// The stats anyone may hold of their own.
fn base_stats_schema(schema: &mut schemars::Schema) {
    stats_schema(schema, StatKind::is_own);
}

/// The stats a character has by its settings, its class and its level.
fn character_stats_schema(schema: &mut schemars::Schema) {
    stats_schema(schema, StatKind::is_of_character);
}

/// Marks each stat's unit and what it does, puts the stats in the order the map has them, and
/// leaves out those not `listed`. A stat unlisted is one its owner doesn't have, which is not to
/// have none of it, so the schema says that the names are a map's keys rather than fields.
fn stats_schema(schema: &mut schemars::Schema, listed: fn(StatKind) -> bool) {
    let Some(properties) = schema.get_mut("properties").and_then(|v| v.as_object_mut()) else {
        return;
    };
    for &kind in StatKind::VARIANTS {
        let name = kind.key();
        if !listed(kind) {
            properties.remove(name);
            continue;
        }
        let Some(property) = properties.get_mut(name).and_then(|v| v.as_object_mut()) else {
            continue;
        };
        property.insert("description".to_owned(), kind.about().into());
        let begins = match kind {
            StatKind::Health => Some("Starts with health"),
            StatKind::Mana => Some("Starts with mana"),
            _ => None,
        };
        let blank = if begins.is_some() { "full" } else { "none" };
        property.insert(SchemaMark::Blank.key().to_owned(), blank.into());
        if let Some(title) = begins {
            property.insert("title".to_owned(), title.into());
        }
        if let Some(unit) = kind.unit() {
            property.insert(SchemaMark::Unit.key().to_owned(), unit.into());
        }
    }
    let names: Vec<String> = properties.keys().cloned().collect();
    // Files are written in the schema's order, which must be the one the map itself writes.
    let ordered: Vec<_> = StatKind::VARIANTS
        .iter()
        .filter_map(|kind| properties.remove_entry(kind.key()))
        .collect();
    properties.extend(ordered);
    schema.insert(
        "propertyNames".to_owned(),
        serde_json::json!({ "enum": names }),
    );
}

pub fn scripting(vocabulary: &mut Vocabulary) {
    steps::scripting(vocabulary);
    query::scripting(vocabulary);
}
