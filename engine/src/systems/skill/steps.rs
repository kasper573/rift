//! What a thing does with skills, and what it asks of them.

use std::str::FromStr;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_with::skip_serializing_none;
use strum::EnumString;

use super::query::{AimedPoint, SkillArea, SkillRank, SkillStatValue};
use super::reset::{AskSkillReset, ResetSkills};
use super::using::UseSkill;
use super::{SKILL_RUNNER, SkillDef, SkillId, SkillStat, SkillTarget};
use crate::core::content::Content;
use crate::core::script::formula::{asking_words, plain_words};
use crate::core::script::steps::{failing_steps, plain_steps};
use crate::core::script::{
    After, Arrow, DECLINED, Expr, FallsOn, Gives, Lowering, Node, REFUSED, RunnerKind, StepDef,
    ValueType, Vocabulary, Who, WhoOrSpot, Why, YesNoFormula,
};
use crate::systems::npc::NPC_RUNNER;
use crate::systems::status::STATUS_EFFECT_RUNNER;
use crate::systems::status::query::StatusPower;

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary
        .step::<UseSkillStep>("use_skill")
        .step::<UseSkillsStep>("use_skills")
        .step::<AskSkillResetStep>("ask_skill_reset")
        .step::<ResetSkillsStep>("reset_skills")
        .word::<RankWord>("rank")
        .word::<OwnWord>("own")
        .word::<AimWord>("aim")
        .word::<AreaWord>("area")
        .word::<UnseenWord>("unseen")
        .takes::<SkillDef>("skill");
}

/// The skills a creature has, in the order it prefers them, but the one it fights with when it
/// uses none.
pub struct PreferredSkills(pub Vec<PreferredSkill>);

pub struct PreferredSkill {
    pub skill: SkillId,
    /// When it may be used: always when nothing is said.
    pub when: Option<YesNoFormula>,
}

failing_steps! {
    UseSkillStep { skill: SkillId, at: Option<WhoOrSpot>, lent: Option<bool>, who: Option<Who> } falls on Me
        fails [(REFUSED, Why::Refused)]
        => |step, cx| {
            let who = cx.who(&step.who);
            let at = aimed_at(cx, step.skill, &step.at);
            use_skill(who, step.skill, at, step.lent.unwrap_or(false))
        };
    AskSkillResetStep { who: Option<Who> } falls on Them fails [(DECLINED, Why::Declined)]
        => |step, cx| AskSkillReset {
            who: cx.who(&step.who),
            accepted: Arrow::default(),
            declined: Arrow::default(),
        };
}

plain_steps! {
    ResetSkillsStep { who: Option<Who> } falls on Them => |step, cx| ResetSkills {
        who: cx.who(&step.who),
        done: Arrow::default(),
    };
}

fn use_skill(who: Option<Expr>, skill: SkillId, at: Option<Expr>, lent: bool) -> UseSkill {
    UseSkill {
        who,
        skill,
        at,
        lent,
        next: Arrow::default(),
        refused: Arrow::default(),
    }
}

/// What a skill is aimed at: at whom the step is about when nothing is said, and at nothing where
/// the skill is aimed at whoever uses it.
fn aimed_at(cx: &mut Lowering, skill: SkillId, at: &Option<WhoOrSpot>) -> Option<Expr> {
    match at {
        Some(at) => Some(cx.formula(at)),
        None if aims_at_user(cx.content(), skill) => None,
        None => Some(cx.someone_or(&None::<Who>, FallsOn::Them)),
    }
}

fn aims_at_user(content: &Content, skill: SkillId) -> bool {
    skill.get(content).target == SkillTarget::User
}

/// Uses the first of the creature's skills that can be used.
#[skip_serializing_none]
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UseSkillsStep {}

impl StepDef for UseSkillsStep {
    fn owners() -> &'static [RunnerKind] {
        &[NPC_RUNNER]
    }

    fn falls_on() -> Option<FallsOn> {
        Some(FallsOn::Me)
    }

    fn lower(&self, cx: &mut Lowering, after: After) -> After {
        let Some(PreferredSkills(skills)) = cx.fact() else {
            return after;
        };
        let content = cx.content();
        let mut next_choice = after.clone();
        for row in skills.iter().rev() {
            if row.skill.is_passive(content) {
                continue;
            }
            let who = cx.who(&None::<Who>);
            let at = aimed_at(cx, row.skill, &None);
            let effect = use_skill(who, row.skill, at, false);
            let refused = vec![(REFUSED, cx.arrow_told(&next_choice))];
            let used = cx.answering(effect, &after, refused);
            next_choice = match &row.when {
                Some(when) => {
                    let test = cx.formula(when);
                    let (yes, no) = (cx.arrow(&used), cx.arrow(&next_choice));
                    cx.emit(Node::If { test, yes, no })
                }
                None => used,
            };
        }
        next_choice
    }
}

asking_words! {
    RankWord { skill: SkillId } gives Integer => |word, _cx, of| Expr::query(SkillRank { of, skill: word.skill });
}

/// The numbers a thing has of its own.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, EnumString)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum OwnNumber {
    Power,
    Rank,
    Range,
    Radius,
    Duration,
    Cooldown,
    Mana,
}

/// What the number `own` gives on an owner of the kind `owner`, where it has it.
fn own_gives(own: &str, owner: RunnerKind) -> Option<ValueType> {
    match OwnNumber::from_str(own).ok()? {
        OwnNumber::Power => Some(ValueType::Number),
        _ if owner != SKILL_RUNNER => None,
        OwnNumber::Rank => Some(ValueType::Integer),
        OwnNumber::Range
        | OwnNumber::Radius
        | OwnNumber::Duration
        | OwnNumber::Cooldown
        | OwnNumber::Mana => Some(ValueType::Number),
    }
}

plain_words! {
    OwnWord { own: OwnNumber }
        gives (Gives::ByWord(own_gives))
        only for [SKILL_RUNNER, STATUS_EFFECT_RUNNER]
        => |word, cx| {
        let owner = cx.owner();
        if owner.kind == STATUS_EFFECT_RUNNER && word.own == OwnNumber::Power {
            return Expr::query(StatusPower {});
        }
        if owner.kind != SKILL_RUNNER {
            return cx.wrong("unknown field", format!("{} has no such number", owner.kind.name()));
        }
        let skill = owner.id::<SkillDef>();
        let stat = match word.own {
            OwnNumber::Rank => return Expr::query(SkillRank { of: None, skill }),
            OwnNumber::Power => SkillStat::Power,
            OwnNumber::Range => SkillStat::Range,
            OwnNumber::Radius => SkillStat::Radius,
            OwnNumber::Duration => SkillStat::Duration,
            OwnNumber::Cooldown => SkillStat::Cooldown,
            OwnNumber::Mana => SkillStat::Mana,
        };
        Expr::query(SkillStatValue { of: None, skill, stat })
    };
    AimWord {} gives Point only for [SKILL_RUNNER] => |_word, _cx| Expr::query(AimedPoint {});
    AreaWord {} gives Area only for [SKILL_RUNNER] => |_word, _cx| Expr::query(SkillArea {});
    UnseenWord {} gives Boolean told as ["concealed"] => |_word, cx| cx.told("concealed", "only a skill is used unseen");
}
