//! What learning a skill of a class asks for.

use std::collections::BTreeMap;

use bevy_ecs::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use strum::EnumDiscriminants;

use super::{ClassDef, NodeKey, SkillTree};
use crate::core::content::{Content, NamedContent, RowCheck, SchemaMark, called, serial};
use crate::core::text::LineText;
use crate::systems::item::{Inventory, ItemId};
use crate::systems::memory::{self, MemoryId, Remembered};
use crate::systems::mention::Mention;
use crate::systems::messages;
use crate::systems::quest::{self, QuestId, QuestResult};
use crate::systems::requirement::ConditionNames;
use crate::systems::skill::{self, Rank, SkillId};
use crate::systems::stat::{self, StatKind};

/// One thing learning a skill asks of whoever learns it: in a file a row of one key, the kind of
/// requirement, holding what it asks.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize, EnumDiscriminants)]
#[schemars(title = "Requirement")]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
#[strum_discriminants(
    name(LearnRequirementKind),
    derive(strum::IntoStaticStr),
    strum(serialize_all = "snake_case")
)]
pub enum LearnRequirement {
    /// Being of a level.
    #[schemars(transform = SchemaMark::Once.with(true))]
    Level {
        /// The level it can be learned from.
        #[schemars(transform = SchemaMark::Unnamed.with(true))]
        #[schemars(transform = SchemaMark::Least.with(1))]
        #[schemars(transform = SchemaMark::Start.with(1))]
        reached: u32,
    },
    /// Having learned another skill of the tree.
    Skill(LearnedFirst),
    /// Having completed a quest.
    QuestDone {
        /// The quest to complete.
        #[schemars(transform = SchemaMark::Unnamed.with(true))]
        quest: QuestId,
    },
    /// Something the game remembers about the character.
    Memory(RememberedFirst),
    /// Having a number of an item in the bag, which stay there.
    Carries {
        /// The item to have.
        item: ItemId,
        /// How many of it.
        #[schemars(transform = SchemaMark::Count.with(true))]
        #[schemars(extend("default" = serial::one()))]
        #[schemars(transform = SchemaMark::Least.with(1))]
        #[serde(default = "serial::one", skip_serializing_if = "serial::is_one")]
        count: u32,
    },
    /// A stat, with all that raises and lowers it.
    Stat {
        /// The stat asked about.
        #[schemars(transform = SchemaMark::Unnamed.with(true))]
        stat: StatKind,
        /// How it compares with the number.
        #[schemars(transform = SchemaMark::Unnamed.with(true))]
        #[schemars(extend("default" = Comparison::AtLeast))]
        #[serde(default, skip_serializing_if = "Comparison::is_at_least")]
        is: Comparison,
        /// The number it is compared with.
        #[schemars(transform = SchemaMark::Unnamed.with(true))]
        #[schemars(transform = SchemaMark::Start.with(1))]
        number: f64,
    },
}

/// A skill learned before another.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LearnedFirst {
    /// The skill to learn, one of the same tree.
    #[schemars(transform = SchemaMark::Unnamed.with(true))]
    pub skill: SkillId,
    /// The rank of it that is enough.
    #[schemars(extend("default" = 1))]
    #[serde(default = "Rank::first", skip_serializing_if = "Rank::is_first")]
    pub rank: Rank,
}

/// What a memory of a character must hold: a yes, or a number that compares with `number` as it
/// says.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RememberedFirst {
    /// The memory asked about, one that is a yes or no, or a number.
    #[schemars(transform = SchemaMark::Unnamed.with(true))]
    pub memory: MemoryId,
    /// How a memory that is a number compares with the number.
    #[schemars(transform = SchemaMark::Unnamed.with(true))]
    #[schemars(extend("default" = Comparison::AtLeast))]
    #[serde(default, skip_serializing_if = "Comparison::is_at_least")]
    pub is: Comparison,
    /// The number a memory that is one is compared with.
    #[schemars(transform = SchemaMark::Unnamed.with(true))]
    #[schemars(transform = SchemaMark::Blank.with("none"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub number: Option<f64>,
}

/// How one number compares with another.
#[derive(JsonSchema, Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[schemars(transform = called(&[("at_least", "at least"), ("at_most", "at most"), ("exactly", "is")]))]
#[serde(rename_all = "snake_case")]
pub enum Comparison {
    #[default]
    AtLeast,
    AtMost,
    Exactly,
}

impl Comparison {
    pub fn is_at_least(&self) -> bool {
        *self == Comparison::AtLeast
    }

    pub fn holds(self, held: f64, number: f64) -> bool {
        match self {
            Comparison::AtLeast => held >= number,
            Comparison::AtMost => held <= number,
            Comparison::Exactly => held == number,
        }
    }
}

/// Whoever would learn a skill.
#[derive(Clone, Copy)]
pub struct Learner<'a> {
    /// The ranks held once all that is learned along with it is.
    pub ranks: &'a BTreeMap<NodeKey, Rank>,
    pub level: u32,
    /// The world they are in, and which of it they are: none for a character no world holds, whose
    /// quests, memories, items and stats are taken to be as asked.
    pub there: Option<(&'a World, Entity)>,
}

impl<'a> Learner<'a> {
    /// The character `actor` of `world`, a `class`, once it holds `ranks`.
    pub fn of(
        world: &'a World,
        actor: Entity,
        class: &ClassDef,
        ranks: &'a BTreeMap<NodeKey, Rank>,
    ) -> Learner<'a> {
        Learner {
            ranks,
            level: class.level_at(super::xp_of(world, actor)),
            there: Some((world, actor)),
        }
    }
}

impl LearnRequirement {
    pub fn kind(&self) -> LearnRequirementKind {
        self.into()
    }

    /// The skill of the same tree to learn first, where it asks for one.
    pub fn first(&self) -> Option<&LearnedFirst> {
        match self {
            LearnRequirement::Skill(first) => Some(first),
            _ => None,
        }
    }

    pub fn level(&self) -> Option<u32> {
        match self {
            LearnRequirement::Level { reached } => Some(*reached),
            _ => None,
        }
    }

    /// The one rule of access: whether `learner` meets it, of a skill of `tree`.
    pub fn met_by(&self, tree: &SkillTree, learner: &Learner) -> bool {
        let there = |asked: &dyn Fn(&World, Entity) -> bool| {
            learner.there.is_none_or(|(world, who)| asked(world, who))
        };
        match self {
            LearnRequirement::Level { reached } => learner.level >= *reached,
            LearnRequirement::Skill(first) => tree
                .node_of(first.skill)
                .and_then(|node| learner.ranks.get(&node.key))
                .is_some_and(|held| *held >= first.rank),
            LearnRequirement::QuestDone { quest } => there(&|world, who| {
                quest::log_of(world, who)
                    .and_then(|log| log.finished(*quest))
                    .is_some_and(|done| done.result == QuestResult::Completed)
            }),
            LearnRequirement::Memory(first) => there(&|world, who| {
                let held = memory::get(world, who, first.memory);
                match first.number {
                    Some(number) => first.is.holds(held.as_num(), number),
                    None => held.truthy(),
                }
            }),
            LearnRequirement::Carries { item, count } => there(&|world, who| {
                let bag = world.get::<Inventory>(who);
                bag.map_or(0, |bag| bag.count(*item)) >= *count
            }),
            LearnRequirement::Stat { stat, is, number } => there(&|world, who| {
                is.holds(f64::from(stat::effective(world, who, *stat)), *number)
            }),
        }
    }

    /// What it asks for, as a player reads it.
    pub fn line(&self, content: &Content) -> LineText {
        let messages = messages::of(content);
        let words = &messages.condition;
        let compared = |name: &str, is: Comparison, number: f64| {
            let (name, number) = (LineText::plain(name), words.number(number));
            match is {
                Comparison::AtLeast => words.at_least(name, number),
                Comparison::AtMost => words.at_most(name, number),
                Comparison::Exactly => words.equal(name, number),
            }
        };
        match self {
            LearnRequirement::Level { reached } => words.level_of(*reached),
            LearnRequirement::Skill(first) => {
                words.skill_rank_of(first.rank.0, Mention::Skill(first.skill).line(content))
            }
            LearnRequirement::QuestDone { quest } => content.mentioned(Mention::Quest(*quest)),
            LearnRequirement::Memory(first) => {
                let name = first.memory.get(content).shown_name();
                match first.number {
                    None => LineText::plain(name),
                    Some(least) if first.is.is_at_least() => words.memory_of(least, name),
                    Some(number) => compared(name, first.is, number),
                }
            }
            LearnRequirement::Carries { item, count } => {
                words.items_counted(*count, content.mentioned(Mention::Item(*item)))
            }
            LearnRequirement::Stat { stat, is, number } => {
                let name = stat.named(&messages.stat);
                if is.is_at_least() {
                    words.stat_of(*number, name)
                } else {
                    compared(name, *is, *number)
                }
            }
        }
    }

    /// Checks what it asks for, in a class of `levels` levels, against the rest of the game.
    pub(super) fn check(&self, content: &Content, levels: u32, at: &str, check: &mut RowCheck) {
        let at = |field: &str| format!("{at}/{}/{field}", <&str>::from(self.kind()));
        match self {
            LearnRequirement::Level { reached } => {
                check.range(at("reached"), *reached, 1, levels, "a level of the class,");
            }
            LearnRequirement::Skill(first) => {
                skill::check_rank(check, at("rank"), content, first.skill, first.rank);
            }
            LearnRequirement::QuestDone { .. } => {}
            LearnRequirement::Memory(first) => first.check(content, &at, check),
            LearnRequirement::Carries { count, .. } => {
                check.at_least(at("count"), *count, 1, "items");
            }
            LearnRequirement::Stat { .. } => {}
        }
    }
}

impl RememberedFirst {
    /// Whether it is a memory of its kind that is asked about, and compared with a number where it
    /// is one.
    fn check(&self, content: &Content, at: &dyn Fn(&str) -> String, check: &mut RowCheck) {
        let memory = self.memory.get(content);
        let name = memory.shown_name();
        match memory.holds {
            Remembered::Boolean => {
                if self.number.is_some() || !self.is.is_at_least() {
                    check.error(
                        at("number"),
                        "nothing to compare",
                        name,
                        "no number: the memory is a boolean",
                    );
                }
            }
            Remembered::Integer | Remembered::Float => {
                if self.number.is_none() {
                    check.gap(at("number"), "no number", "a number to compare it with");
                }
            }
            Remembered::Text => check.error(
                at("memory"),
                "wrong type",
                name,
                "a memory that is a boolean, an integer or a float",
            ),
        }
    }
}
