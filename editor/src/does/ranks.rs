//! What a formula on a skill's page comes to at each of the skill's ranks, for a new character of
//! the class that teaches the skill, in a scene set for using it.

use std::collections::BTreeMap;

use bevy::prelude::{Entity, World};
use engine::core::content::{Content, ContentFile};
use engine::core::script::{
    Behaving, Facts, Formula, ScriptSite, Stands, ValueType, condition, lower_formula,
};
use engine::core::time::{UnixMillis, UtcHour, WallClock};
use engine::core::work::{WorkKind, WorkStep};
use engine::systems::GameSettings;
use engine::systems::area::Place;
use engine::systems::launch::ServerDay;
use engine::systems::skill::{Learned, Rank, SkillDef};
use serde_json::Value;

use crate::expression;
use crate::forms::FormCx;
use crate::pools::{MadeBeside, drop_in_background};
use crate::stage::live::{self, SkillUsedFrom, SkillUserLevel};
use crate::views::steps::run::{RunOwner, owner_row};

const SEED: u64 = 1;
const NOON: UnixMillis = UnixMillis(12 * 3_600_000);
/// How many ranks are named one by one after the results.
const RANKS_NAMED: usize = 3;

/// The users the formulas of skills were worked out for, by the skill's file: each stands in a
/// scene of the game as it loaded last, and until that stands, of the game before.
#[derive(Default)]
pub(crate) struct RankUsers(BTreeMap<String, MadeBeside<u64, (Content, SkillUser)>>);

pub(super) static STANDING: WorkKind = WorkKind::new("Standing who uses it", WorkStep::Standing);

/// What the formula `tree` at `pointer` of the skill the form is of comes to at each of the
/// skill's ranks, as a line says it after its `=`: nothing where the form is of no skill, where nobody can
/// use it, and where the formula asks what only a use can answer.
pub(super) fn said_at_ranks(cx: &mut FormCx, pointer: &str, tree: &Value) -> Option<String> {
    let results = at_ranks(cx, pointer, tree)?;
    let said: Vec<String> = results
        .iter()
        .map(|result| expression::result_typed(*result))
        .collect();
    let (said, ranks) = by_rank(&said)?;
    Some(match ranks {
        Some(ranks) => format!("{said} {ranks}"),
        None => said,
    })
}

/// `said`, a result a rank, as a line says them: once where they are all the same, or one after
/// the other with the words that name the ranks.
pub(super) fn by_rank(said: &[String]) -> Option<(String, Option<String>)> {
    let first = said.first()?;
    if said.iter().all(|result| result == first) {
        return Some((first.clone(), None));
    }
    let ranks = match said.len() {
        few if few <= RANKS_NAMED => {
            let named: Vec<String> = (1..=few).map(|rank| rank.to_string()).collect();
            named.join(" · ")
        }
        many => format!("1 to {many}"),
    };
    Some((said.join(" · "), Some(format!("at ranks {ranks}"))))
}

/// What the formula `tree` at `pointer` of the skill the form is of comes to at each rank of the
/// skill, as the game loaded it last.
pub(crate) fn at_ranks(cx: &mut FormCx, pointer: &str, tree: &Value) -> Option<Vec<f64>> {
    if cx.row_table.as_deref() != Some(SkillDef::TABLE) || !tree.is_object() {
        return None;
    }
    let content = cx.content.as_ref()?;
    let key = cx.row_key.as_deref()?;
    let generation = cx.project.content_generation;
    let RankUsers(users) = &mut cx.state.at_ranks;
    let left = users.extract_if(.., |other, user| {
        other != key && !user.is_asked(&generation)
    });
    let left: Vec<_> = left.collect();
    if !left.is_empty() {
        drop_in_background(left);
    }
    let user = users.entry(key.to_owned()).or_default();
    let (stands_in, skill) = (content.clone(), key.to_owned());
    let (content, user) = user.of((&cx.project.work, &STANDING), generation, move || {
        let user = SkillUser::in_scene(&stands_in, &skill)?;
        Some((stands_in, user))
    })?;
    let written = tree.to_string();
    if !user.results.contains_key(&written) {
        let formula = cx.project.reader().from_json::<Formula>(tree).ok();
        let results = formula.and_then(|formula| user.at_ranks(content, pointer, &formula));
        user.results.insert(written.clone(), results);
    }
    user.results.get(&written)?.clone()
}

/// A world of the game at noon where a character starts, with where that is.
pub(super) fn scene(content: &Content) -> (World, Place) {
    let spawn = content.built::<GameSettings>().start;
    let clock = WallClock {
        now: NOON,
        reset: UtcHour::MIDNIGHT,
    };
    let world = live::sandbox(content, spawn.area, SEED, clock, ServerDay::TURNING, None);
    (world, spawn)
}

/// Someone who knows a skill, in a world of the game where they could use it.
pub(super) struct SkillUser {
    pub world: World,
    pub actor: Entity,
    /// Whoever stands there for it to be used on, where the skill is aimed at anyone.
    pub target: Option<Entity>,
    skill: RunOwner,
    /// What each formula asked so far comes to at each rank, by how it is written.
    results: BTreeMap<String, Option<Vec<f64>>>,
}

impl SkillUser {
    pub fn in_scene(content: &Content, key: &str) -> Option<SkillUser> {
        let skill = owner_row(content, SkillDef::TABLE, key, "")?;
        let (mut world, spawn) = scene(content);
        let id = skill.row.id();
        let figured = (SkillUserLevel::First, SkillUsedFrom::NearBy);
        let stands = live::skill_scene(&mut world, content, id, spawn, figured).ok()?;
        Some(SkillUser {
            world,
            actor: stands.user.actor,
            target: stands.targets.first().copied(),
            skill,
            results: BTreeMap::new(),
        })
    }

    /// The ranks the user can have the skill at: the first alone where they learned it from
    /// nothing that has ranks.
    pub fn ranks(&self, content: &Content) -> Vec<Rank> {
        let learned = self.world.get::<Learned>(self.actor);
        if learned.is_some_and(|learned| !learned.0.is_empty()) {
            let def = self.skill.row.id::<SkillDef>().get(content);
            def.each_rank().collect()
        } else {
            vec![Rank::FIRST]
        }
    }

    pub fn learn(&mut self, rank: Rank) {
        if let Some(mut learned) = self.world.get_mut::<Learned>(self.actor) {
            learned.0.values_mut().for_each(|at| *at = rank);
        }
    }

    /// What `formula` comes to for the user at each rank of the skill: at the one rank they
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
            site: ScriptSite::of_file(&self.skill.file),
            label: String::new(),
            identity: String::new(),
            inputs: BTreeMap::new(),
            facts: Facts::default(),
        };
        let handed = Vec::new();
        let asked = lower_formula(&behaving, pointer, formula, Stands::AsSubject, handed).ok()?;
        let mut results = Vec::new();
        for rank in self.ranks(content) {
            self.learn(rank);
            let (row, number) = (self.skill.row, ValueType::Float);
            let result = condition::eval_of(&self.world, row, self.actor, &asked, number)?;
            results.push(result.as_num());
        }
        Some(results)
    }
}
