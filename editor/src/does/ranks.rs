//! What a formula on a skill's page comes to at each of the skill's ranks, for a new character of
//! the class that teaches the skill, in a scene set for casting it.

use std::collections::BTreeMap;

use bevy::prelude::{Entity, World};
use engine::core::content::{Content, ContentFile};
use engine::core::script::{
    Behaving, Facts, Formula, Me, ScriptSite, Them, ValueType, condition, lower_formula,
};
use engine::core::time::{UnixMillis, UtcHour, WallClock};
use engine::systems::GameSettings;
use engine::systems::launch::ServerDay;
use engine::systems::skill::{Learned, Rank, SkillDef};
use serde_json::Value;

use super::formula;
use crate::forms::FormCx;
use crate::stage::live::{self, CasterLevel};
use crate::views::script::run::{RunOwner, owner_row};

const SEED: u64 = 1;
const NOON: UnixMillis = UnixMillis(12 * 3_600_000);
/// How many ranks are named one by one after the results.
const RANKS_NAMED: usize = 3;

/// The casters the formulas of skills were worked out for, by the skill's file: each stands in a
/// scene of the game as it loaded last.
#[derive(Default)]
pub(crate) struct RankCasters {
    generation: u64,
    of: BTreeMap<String, Option<Caster>>,
}

/// What the formula `tree` at `pointer` of the skill the form is of comes to at each of the
/// skill's ranks, as a line says it after its `=`: nothing where the form is of no skill, where nobody can
/// cast it, and where the formula asks what only a cast can answer.
pub(super) fn said_at_ranks(cx: &mut FormCx, pointer: &str, tree: &Value) -> Option<String> {
    let results = at_ranks(cx, pointer, tree)?;
    let said: Vec<String> = results
        .iter()
        .map(|result| formula::result_typed(*result))
        .collect();
    let first = said.first()?;
    if said.iter().all(|result| result == first) {
        return Some(first.clone());
    }
    let ranks = match said.len() {
        few if few <= RANKS_NAMED => {
            let named: Vec<String> = (1..=few).map(|rank| rank.to_string()).collect();
            named.join(" · ")
        }
        many => format!("1 to {many}"),
    };
    Some(format!("{} at ranks {ranks}", said.join(" · ")))
}

/// What the formula `tree` at `pointer` of the skill the form is of comes to at each rank of the
/// skill, as the game loaded it last.
pub(crate) fn at_ranks(cx: &mut FormCx, pointer: &str, tree: &Value) -> Option<Vec<f64>> {
    if cx.row_table.as_deref() != Some(SkillDef::TABLE) || !tree.is_object() {
        return None;
    }
    let content = cx.content.as_ref()?;
    let key = cx.row_key.as_deref()?;
    let casters = &mut cx.state.at_ranks;
    if casters.generation != cx.project.generation {
        *casters = RankCasters {
            generation: cx.project.generation,
            of: BTreeMap::new(),
        };
    }
    let caster = casters
        .of
        .entry(key.to_owned())
        .or_insert_with(|| Caster::in_scene(content, key))
        .as_mut()?;
    let written = tree.to_string();
    if !caster.results.contains_key(&written) {
        let formula = cx.project.reader().from_json::<Formula>(tree).ok();
        let results = formula.and_then(|formula| caster.at_ranks(content, pointer, &formula));
        caster.results.insert(written.clone(), results);
    }
    caster.results.get(&written)?.clone()
}

/// Someone who knows a skill, in a world of the game where they could cast it.
struct Caster {
    world: World,
    actor: Entity,
    skill: RunOwner,
    /// What each formula asked so far comes to at each rank, by how it is written.
    results: BTreeMap<String, Option<Vec<f64>>>,
}

impl Caster {
    fn in_scene(content: &Content, key: &str) -> Option<Caster> {
        let skill = owner_row(content, SkillDef::TABLE, key, "")?;
        let spawn = content.built::<GameSettings>().start;
        let clock = WallClock {
            now: NOON,
            reset: UtcHour::MIDNIGHT,
        };
        let mut world = live::sandbox(content, spawn.area, SEED, clock, ServerDay::TURNING);
        let scene = live::cast_scene(
            &mut world,
            content,
            skill.row.id(),
            spawn,
            CasterLevel::First,
        )
        .ok()?;
        Some(Caster {
            world,
            actor: scene.caster.actor,
            skill,
            results: BTreeMap::new(),
        })
    }

    /// What `formula` comes to for the caster at each rank of the skill: at the one rank they
    /// have it at where they learned it from nothing that has ranks.
    fn at_ranks(
        &mut self,
        content: &Content,
        pointer: &str,
        formula: &Formula,
    ) -> Option<Vec<f64>> {
        let behaving = Behaving {
            content,
            row: self.skill.row,
            site: ScriptSite {
                file: self.skill.file.clone(),
                pointer: String::new(),
            },
            label: String::new(),
            identity: String::new(),
            inputs: BTreeMap::new(),
            facts: Facts::default(),
        };
        let asked = lower_formula(&behaving, pointer, formula, Me::Subject, Them::Nobody).ok()?;
        let def = self.skill.row.id::<SkillDef>().get(content);
        let has_ranks = self
            .world
            .get::<Learned>(self.actor)
            .is_some_and(|learned| !learned.0.is_empty());
        let ranks: Vec<Rank> = if has_ranks {
            def.each_rank().collect()
        } else {
            vec![Rank::FIRST]
        };
        let mut results = Vec::new();
        for rank in ranks {
            if let Some(mut learned) = self.world.get_mut::<Learned>(self.actor) {
                learned.0.values_mut().for_each(|at| *at = rank);
            }
            let result = condition::eval(&self.world, self.actor, &asked, ValueType::Number);
            results.push(result.as_num());
        }
        Some(results)
    }
}
