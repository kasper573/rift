//! What a thing does with skills, and what it asks of them.

use std::str::FromStr;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use strum::EnumString;

use super::query::{AimedPoint, SkillArea, SkillRank, SkillStatValue};
use super::reset::{AskSkillReset, ResetSkills};
use super::using::UseSkill;
use super::{SKILL_RUNNER, SkillDef, SkillId, SkillStat, SkillTarget};
use crate::core::content::{Content, SchemaMark};
use crate::core::script::formula::{asking_words, plain_words};
use crate::core::script::steps::{failing_steps, plain_steps};
use crate::core::script::{
    ACCEPTED, Arrow, DECLINED, Dot, Entry, Expr, Failure, Gives, HandedOn, Hands, Lowering, NEXT,
    Node, REFUSED, RunnerKind, Says, ScriptOwner, StepDef, StepGroup, UnableReason, ValueType,
    Vocabulary, Who, WhoOrSpot, WordForm, WordSays, YesNoFormula,
};
use crate::systems::npc::NPC_RUNNER;
use crate::systems::status::STATUS_EFFECT_RUNNER;
use crate::systems::status::query::StatusPower;

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary
        .step::<UseSkillStep>(
            "use_skill",
            StepGroup::Fight,
            Says::new(
                "Use a skill",
                "Has someone use a skill.",
                "*{who|@} uses* {skill}< at {at}><?lent , without knowing it>",
            ),
        )
        .step::<UseSkillsStep>(
            "use_skills",
            StepGroup::Fight,
            Says::new(
                "Use its skills",
                "Uses the first of the creature's skills that can be used.",
                "*use its skills* on {on}",
            ),
        )
        .step::<AskSkillResetStep>(
            "ask_skill_reset",
            StepGroup::Open,
            Says::new(
                "Ask to reset skills",
                "Asks someone whether to take their skill points back.",
                "*ask {who} to reset skills*",
            ),
        )
        .step::<ResetSkillsStep>(
            "reset_skills",
            StepGroup::Open,
            Says::new(
                "Reset skills",
                "Gives someone their skill points back.",
                "*reset skills* of *{who}*",
            ),
        )
        .word::<RankWord>(
            "rank",
            WordSays::new(WordForm::call(&["skill"]), "Someone's rank in a skill"),
        )
        .word::<OwnWord>(
            "own",
            WordSays::new(
                WordForm::OwnWordOfField { field: "own" },
                "The thing's own number at its rank",
            ),
        )
        .word::<AimWord>(
            "aim",
            WordSays::new(WordForm::Bare, "The spot the skill is aimed at"),
        )
        .word::<AreaWord>(
            "area",
            WordSays::new(WordForm::Bare, "The skill's area as it is laid"),
        )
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

impl PreferredSkills {
    /// What the condition of a skill is told: whom the skill would be used on, which `on` names.
    pub fn told(on: Expr) -> Vec<HandedOn> {
        vec![HandedOn::worked("target", ValueType::Actor, move |_| {
            on.clone()
        })]
    }
}

failing_steps! {
    UseSkillStep {
        skill: SkillId,
        at: Option<WhoOrSpot>,
        #[schemars(extend("default" = false))]
        lent: Option<bool>,
        #[schemars(transform = SchemaMark::Blank.with("default"))]
        who: Option<Who>,
    }
        fails [(REFUSED, UnableReason::UnusableSkill)]
        => |step, cx| {
            let who = cx.whom_or_itself(&step.who);
            let at = match &step.at {
                Some(at) => Some(cx.formula(at)),
                None => {
                    if !aims_at_user(cx.content(), step.skill) {
                        cx.lacks("someone or a spot to use it at");
                    }
                    None
                }
            };
            use_skill(who, step.skill, at, step.lent.unwrap_or(false))
        };
}

plain_steps! {
    ResetSkillsStep {
        #[schemars(transform = SchemaMark::Lacked.with("someone"))]
        who: Who,
    } => |step, cx| ResetSkills {
        who: cx.whom(&step.who),
        done: Arrow::default(),
    };
}

#[derive(JsonSchema, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AskSkillResetStep {
    #[schemars(transform = SchemaMark::Lacked.with("someone"))]
    pub who: Who,
}

impl StepDef for AskSkillResetStep {
    fn dots() -> &'static [Dot] {
        &[Dot::Always(ACCEPTED), Dot::Always(DECLINED)]
    }

    fn lower(&self, cx: &mut Lowering) -> Entry {
        let effect = AskSkillReset {
            who: cx.whom(&self.who),
            accepted: Arrow::default(),
            declined: Arrow::default(),
        };
        let accepted = cx.out(ACCEPTED);
        let declined = cx.out(DECLINED);
        cx.answering(effect, accepted, vec![(DECLINED, declined)])
    }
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

fn aims_at_user(content: &Content, skill: SkillId) -> bool {
    skill.get(content).target == SkillTarget::User
}

/// Uses the first of the creature's skills that can be used.
#[derive(JsonSchema, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UseSkillsStep {
    #[schemars(transform = SchemaMark::Lacked.with("someone to use the skills on"))]
    pub on: Who,
}

impl UseSkillsStep {
    const FAILS: &'static [Failure] = &[(REFUSED, UnableReason::UnusableSkill)];
}

impl StepDef for UseSkillsStep {
    fn owners() -> &'static [RunnerKind] {
        &[NPC_RUNNER]
    }

    fn dots() -> &'static [Dot] {
        Dot::ON_OR_UNABLE
    }

    fn hands(_owner: &ScriptOwner) -> Vec<Hands> {
        vec![HandedOn::reason(Self::FAILS).always()]
    }

    fn lower(&self, cx: &mut Lowering) -> Entry {
        let on = cx.formula(&self.on);
        let mut unused = Entry::Through(cx.unable(UnableReason::UnusableSkill));
        let Some(PreferredSkills(skills)) = cx.fact() else {
            return unused;
        };
        let content = cx.content();
        for row in skills.iter().rev() {
            if row.skill.is_passive(content) {
                continue;
            }
            let who = cx.whom_or_itself(&None::<Who>);
            let at = (!aims_at_user(content, row.skill)).then(|| on.clone());
            let effect = use_skill(who, row.skill, at, false);
            let next = cx.out(NEXT);
            let used = cx.answering(effect, next, vec![(REFUSED, unused.arrow())]);
            unused = match &row.when {
                Some(when) => {
                    let told = PreferredSkills::told(on.clone());
                    let test = cx.telling(told, |cx| cx.formula(when));
                    let (yes, no) = (used.arrow(), unused.arrow());
                    cx.emit(Node::If { test, yes, no })
                }
                None => used,
            };
        }
        unused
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
}
