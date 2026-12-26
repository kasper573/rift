//! What a thing does with statuses, what it holds while it lasts, and the headings of that state.

use std::borrow::Cow;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::de::{self, Deserializer};
use serde::ser::Serializer;
use serde::{Deserialize, Serialize};
use serde_with::skip_serializing_none;

use super::aspect::{ASPECTS, BLOW_FIELDS, Deactivated, Dealt, Interval, SkillUsed, Struck};
use super::effects::{
    ApplyStatus, BanActs, Boost, Conceal, Empower, Exempt, Immunity, Perceive, RemoveStatus,
    Resist, ResistBy, WARDED, Ward,
};
use super::query::{HasStatus, StatusSource};
use super::traits::{Ban, Exemption, MightTo};
use super::{StatusCategory, StatusEffectDef, StatusEffectId, StatusFilter, StatusTypeId};
use crate::core::content::SchemaMark;
use crate::core::script::formula::asking_words;
use crate::core::script::steps::{headings, plain_steps};
use crate::core::script::{
    After, Arrow, EventDef, Expr, FallsOn, Formula, Heading, Lowering, Mixed, Named, NoHeading,
    NumberFormula, RowDef, ScriptEffect, ScriptEvent, StepDef, Steps, Them, Vocabulary,
    WhoAllAnywhere, WholeFormula, YesNoFormula, read_mixed,
};
use crate::core::units::{Meters, Seconds};
use crate::systems::area::steps::only;
use crate::systems::combat::damage_type::DamageTypeId;
use crate::systems::shield::effects::ShieldGain;
use crate::systems::skill::skill_type::{SkillSet, SkillTypeId};
use crate::systems::stat::StatKind;

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary
        .step::<ApplyStep>("apply")
        .step::<RemoveStep>("remove")
        .row::<BoostRow>("boost")
        .row::<ResistRow>("resist")
        .row::<EmpowerRow>("empower")
        .row::<WardRow>("ward")
        .row::<BanRow>("ban")
        .row::<ExemptRow>("exempt")
        .row::<PerceiveRow>("perceive")
        .row::<ConcealRow>("conceal")
        .trigger::<WhenEnded>("when_ended")
        .trigger::<Every>("every")
        .trigger::<WhenHit>("when_hit")
        .trigger::<WhenHitting>("when_hitting")
        .trigger::<WhenUsingSkill>("when_using_skill")
        .word::<GiverWord>("giver")
        .word::<HasStatusWord>("has_status")
        .takes::<StatusEffectDef>("status_effect");
}

/// Which statuses are meant: what is set must all hold.
#[skip_serializing_none]
#[derive(JsonSchema, Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StatusesMeant {
    pub status: Option<StatusEffectId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kinds: Vec<StatusTypeId>,
    pub harmful: Option<bool>,
}

impl StatusesMeant {
    pub fn filter(&self) -> StatusFilter {
        StatusFilter {
            effect: self.status,
            types: self.kinds.clone(),
            category: self.harmful.map(|harmful| {
                if harmful {
                    StatusCategory::Debuff
                } else {
                    StatusCategory::Buff
                }
            }),
        }
    }
}

fn meant(statuses: &Option<StatusesMeant>) -> StatusFilter {
    statuses
        .as_ref()
        .map(StatusesMeant::filter)
        .unwrap_or_default()
}

/// How long a status is given for.
#[derive(Clone)]
pub enum LastsFor {
    Seconds(NumberFormula),
    UntilRemoved,
}

const UNTIL_REMOVED: &str = "until_removed";

impl From<Formula> for LastsFor {
    fn from(formula: Formula) -> LastsFor {
        LastsFor::Seconds(formula.into())
    }
}

impl<'de> Mixed<'de> for LastsFor {
    const EXPECTING: &'static str = "a formula, or `until_removed`";

    fn from_text<E: de::Error>(text: &str) -> Result<LastsFor, E> {
        if text == UNTIL_REMOVED {
            Ok(LastsFor::UntilRemoved)
        } else {
            Err(E::unknown_variant(text, &[UNTIL_REMOVED]))
        }
    }
}

impl<'de> Deserialize<'de> for LastsFor {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<LastsFor, D::Error> {
        read_mixed(deserializer)
    }
}

impl Serialize for LastsFor {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            LastsFor::Seconds(seconds) => seconds.serialize(serializer),
            LastsFor::UntilRemoved => serializer.serialize_str(UNTIL_REMOVED),
        }
    }
}

impl JsonSchema for LastsFor {
    fn schema_name() -> Cow<'static, str> {
        Cow::Borrowed("LastsFor")
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        let seconds = generator.subschema_for::<NumberFormula>();
        json_schema!({ "anyOf": [{ "type": "string", "const": UNTIL_REMOVED }, seconds] })
    }
}

#[skip_serializing_none]
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApplyStep {
    pub status: Named<StatusEffectDef>,
    #[schemars(transform = SchemaMark::Lacked.with("a time"))]
    pub r#for: LastsFor,
    pub power: Option<NumberFormula>,
    pub then: Option<Steps>,
    pub r#else: Option<Steps>,
    pub who: Option<WhoAllAnywhere>,
}

impl StepDef for ApplyStep {
    fn falls_on() -> Option<FallsOn> {
        Some(FallsOn::Them)
    }

    fn lower(&self, cx: &mut Lowering, after: After) -> After {
        let effect = ApplyStatus {
            who: cx.who(&self.who),
            effect: self.status.lower(cx),
            power: cx.formula_if(&self.power),
            seconds: match &self.r#for {
                LastsFor::Seconds(seconds) => Some(cx.formula(seconds)),
                LastsFor::UntilRemoved => None,
            },
            next: Arrow::default(),
            warded: Arrow::default(),
        };
        let took = match &self.then {
            Some(steps) => cx.list("then", 0, steps, after.clone()),
            None => after.clone(),
        };
        let kept_off = match (&self.r#else, &self.then) {
            (None, None) => return cx.effect(effect, &took),
            (Some(steps), _) => cx.list("else", 1, steps, after),
            (None, Some(_)) => after,
        };
        // The effect tells that a ward kept it off only where something is to be done about it.
        let answers = vec![(WARDED, cx.arrow_told(&kept_off))];
        cx.answering(effect, &took, answers)
    }

    fn lists(&self) -> Vec<&Steps> {
        self.then.iter().chain(&self.r#else).collect()
    }
}

plain_steps! {
    RemoveStep {
        statuses: Option<StatusesMeant>,
        count: Option<WholeFormula>,
        who: Option<WhoAllAnywhere>,
    } falls on Them => |step, cx| RemoveStatus {
        who: cx.who(&step.who),
        statuses: meant(&step.statuses),
        count: cx.formula_if(&step.count),
        next: Arrow::default(),
    };
}

/// The heading that answers `event` on what holds for as long as its state lasts.
pub fn of_aspect(at: &Heading, event: impl EventDef) -> Result<ScriptEvent, NoHeading> {
    only(at.owner, ASPECTS, event)
}

fn told_of(field: &str) -> Them {
    Them::Someone(Expr::Event {
        event: field.to_owned(),
    })
}

const ATTACKER: &str = "attacker";
const TARGET: &str = "target";

headings! {
    WhenEnded {}
        them |_owner| Them::Nobody;
        answers |_held, at| of_aspect(at, Deactivated {});
    Every {
        #[schemars(transform = SchemaMark::Lacked.with("a time"))]
        seconds: Seconds,
    }
        them |_owner| Them::Nobody;
        answers |held, at| of_aspect(at, Interval { seconds: held.seconds });
    WhenHit { by: Option<DamageTypeId> }
        them |_owner| told_of(ATTACKER);
        answers |held, at| of_aspect(at, Struck { damage: held.by });
    WhenHitting { by: Option<DamageTypeId> }
        them |_owner| told_of(TARGET);
        answers |held, at| of_aspect(at, Dealt { damage: held.by });
    WhenUsingSkill {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        skills: Vec<SkillTypeId>,
    }
        them |_owner| Them::Nobody;
        answers |held, at| of_aspect(at, SkillUsed {
            skills: if held.skills.is_empty() {
                SkillSet::All
            } else {
                SkillSet::Of(held.skills.clone())
            },
        });
}

asking_words! {
    GiverWord { status: Option<StatusEffectId> } gives Actor => |word, _cx, of| Expr::query(StatusSource {
        of,
        effect: word.status,
    });
    HasStatusWord { statuses: StatusesMeant } gives Boolean => |word, _cx, of| Expr::query(HasStatus {
        of,
        statuses: word.statuses.filter(),
    });
}

/// Which number of whoever has it goes up, or down where the amount is below zero.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BoostedStat {
    MaxHealth,
    MaxMana,
    Health,
    Mana,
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
    ShieldsGained,
}

impl BoostedStat {
    /// Whether it is only ever raised by a share, and so never by points.
    pub fn is_always_a_share(self) -> bool {
        self.kind().is_none()
    }

    /// The stat of a character it is, which the share of every shield is not.
    pub fn kind(self) -> Option<StatKind> {
        Some(match self {
            BoostedStat::MaxHealth => StatKind::MaxHealth,
            BoostedStat::MaxMana => StatKind::MaxMana,
            BoostedStat::Health => StatKind::Health,
            BoostedStat::Mana => StatKind::Mana,
            BoostedStat::Damage => StatKind::Damage,
            BoostedStat::AttackSpeed => StatKind::AttackSpeed,
            BoostedStat::AttackDelay => StatKind::AttackDelay,
            BoostedStat::MovementSpeed => StatKind::MovementSpeed,
            BoostedStat::Range => StatKind::Range,
            BoostedStat::Armor => StatKind::Armor,
            BoostedStat::ArmorPenetration => StatKind::ArmorPenetration,
            BoostedStat::GatheringSpeed => StatKind::GatheringSpeed,
            BoostedStat::GatheringEfficiency => StatKind::GatheringEfficiency,
            BoostedStat::CraftingSpeed => StatKind::CraftingSpeed,
            BoostedStat::ShieldsGained => return None,
        })
    }
}

#[skip_serializing_none]
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BoostRow {
    pub stat: BoostedStat,
    #[schemars(transform = SchemaMark::Lacked.with("an amount"))]
    pub by: NumberFormula,
    pub share: Option<bool>,
    pub when: Option<YesNoFormula>,
}

impl RowDef for BoostRow {
    fn lower(&self, cx: &mut Lowering) -> ScriptEffect {
        let by = cx.formula(&self.by);
        let share = self.share.unwrap_or(false);
        let when = cx.formula_if(&self.when);
        match self.stat.kind() {
            Some(stat) => ScriptEffect::new(Boost {
                stat,
                by,
                share,
                when,
                next: Arrow::default(),
            }),
            None => {
                if share || when.is_some() {
                    cx.fault("wrong type", "shields gained are raised by a share, always");
                }
                ScriptEffect::new(ShieldGain {
                    by,
                    next: Arrow::default(),
                })
            }
        }
    }
}

/// How much of a blow a row takes off.
#[derive(Clone)]
pub enum ResistedShare {
    Immune,
    Share(NumberFormula),
}

const IMMUNE: &str = "immune";

impl From<Formula> for ResistedShare {
    fn from(formula: Formula) -> ResistedShare {
        ResistedShare::Share(formula.into())
    }
}

impl<'de> Mixed<'de> for ResistedShare {
    const EXPECTING: &'static str = "a formula, or `immune`";

    fn from_text<E: de::Error>(text: &str) -> Result<ResistedShare, E> {
        if text == IMMUNE {
            Ok(ResistedShare::Immune)
        } else {
            Err(E::unknown_variant(text, &[IMMUNE]))
        }
    }
}

impl<'de> Deserialize<'de> for ResistedShare {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<ResistedShare, D::Error> {
        read_mixed(deserializer)
    }
}

impl Serialize for ResistedShare {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            ResistedShare::Immune => serializer.serialize_str(IMMUNE),
            ResistedShare::Share(share) => share.serialize(serializer),
        }
    }
}

impl JsonSchema for ResistedShare {
    fn schema_name() -> Cow<'static, str> {
        Cow::Borrowed("ResistedShare")
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        let share = generator.subschema_for::<NumberFormula>();
        json_schema!({ "anyOf": [{ "type": "string", "const": IMMUNE }, share] })
    }
}

/// Lowers a test judged on each blow, where *them* is whoever stands at the other end of it.
fn on_blow(cx: &mut Lowering, when: &Option<YesNoFormula>, them: &str) -> Option<Expr> {
    let when = when.as_ref()?;
    let them = Expr::Event {
        event: them.to_owned(),
    };
    Some(cx.happening(BLOW_FIELDS, them, |cx| cx.formula(when)))
}

#[skip_serializing_none]
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResistRow {
    pub damage: Option<DamageTypeId>,
    #[schemars(transform = SchemaMark::Lacked.with("a share"))]
    #[schemars(transform = SchemaMark::Share.with(true))]
    pub by: ResistedShare,
    pub when: Option<YesNoFormula>,
    pub id: Option<String>,
}

impl RowDef for ResistRow {
    fn lower(&self, cx: &mut Lowering) -> ScriptEffect {
        ScriptEffect::new(Resist {
            damage: self.damage,
            by: match &self.by {
                ResistedShare::Immune => ResistBy::Immune(Immunity::Immune),
                ResistedShare::Share(share) => ResistBy::Share(cx.formula(share)),
            },
            when: on_blow(cx, &self.when, ATTACKER),
            next: Arrow::default(),
        })
    }

    fn id(&self) -> Option<&str> {
        self.id.as_deref()
    }
}

/// What an empowered blow counts for more against.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EmpowerAgainst {
    Everything,
    Shields,
}

#[skip_serializing_none]
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EmpowerRow {
    pub damage: Option<DamageTypeId>,
    pub skills: Option<SkillTypeId>,
    pub against: Option<EmpowerAgainst>,
    #[schemars(transform = SchemaMark::Lacked.with("a share"))]
    #[schemars(transform = SchemaMark::Share.with(true))]
    pub by: NumberFormula,
    pub when: Option<YesNoFormula>,
    pub id: Option<String>,
}

impl RowDef for EmpowerRow {
    fn lower(&self, cx: &mut Lowering) -> ScriptEffect {
        ScriptEffect::new(Empower {
            damage: self.damage,
            skill_type: self.skills,
            to: match self.against.unwrap_or(EmpowerAgainst::Everything) {
                EmpowerAgainst::Everything => MightTo::Blows,
                EmpowerAgainst::Shields => MightTo::Shields,
            },
            by: cx.formula(&self.by),
            when: on_blow(cx, &self.when, TARGET),
            next: Arrow::default(),
        })
    }

    fn id(&self) -> Option<&str> {
        self.id.as_deref()
    }
}

#[skip_serializing_none]
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WardRow {
    pub statuses: Option<StatusesMeant>,
    pub when: Option<YesNoFormula>,
}

impl RowDef for WardRow {
    fn lower(&self, cx: &mut Lowering) -> ScriptEffect {
        ScriptEffect::new(Ward {
            statuses: meant(&self.statuses),
            when: cx.formula_if(&self.when),
            next: Arrow::default(),
        })
    }
}

/// What a bearer may not do.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "snake_case")]
pub enum Act {
    Move,
    Items,
    Gather,
    Interact,
    PickUp,
    Skills(ActSkills),
}

/// Which skills are meant: those of some types, or all but those.
#[skip_serializing_none]
#[derive(JsonSchema, Serialize, Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct ActSkills {
    pub of: Option<Vec<SkillTypeId>>,
    pub but: Option<Vec<SkillTypeId>>,
}

#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BanRow {
    pub acts: Vec<Act>,
}

impl RowDef for BanRow {
    fn lower(&self, cx: &mut Lowering) -> ScriptEffect {
        let acts = self.acts.iter().map(|act| match act {
            Act::Move => Ban::Move,
            Act::Items => Ban::Items,
            Act::Gather => Ban::Gather,
            Act::Interact => Ban::Interact,
            Act::PickUp => Ban::PickUp,
            Act::Skills(skills) => Ban::Skills(match (&skills.of, &skills.but) {
                (None, None) => SkillSet::All,
                (Some(of), None) => SkillSet::Of(of.clone()),
                (None, Some(but)) => SkillSet::But(but.clone()),
                (Some(_), Some(_)) => {
                    cx.fault("one of two", "`of` or `but`");
                    SkillSet::All
                }
            }),
        });
        ScriptEffect::new(BanActs {
            acts: acts.collect(),
            next: Arrow::default(),
        })
    }
}

#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExemptRow {
    #[schemars(transform = SchemaMark::Lacked.with("what it is exempt from"))]
    pub from: Vec<Exemption>,
}

impl RowDef for ExemptRow {
    fn lower(&self, _cx: &mut Lowering) -> ScriptEffect {
        ScriptEffect::new(Exempt {
            from: self.from.clone(),
            next: Arrow::default(),
        })
    }
}

#[skip_serializing_none]
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PerceiveRow {
    pub within: Option<Meters>,
}

impl RowDef for PerceiveRow {
    fn lower(&self, _cx: &mut Lowering) -> ScriptEffect {
        ScriptEffect::new(Perceive {
            within: self.within,
            next: Arrow::default(),
        })
    }
}

#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConcealRow {}

impl RowDef for ConcealRow {
    fn lower(&self, _cx: &mut Lowering) -> ScriptEffect {
        ScriptEffect::new(Conceal {
            next: Arrow::default(),
        })
    }
}
