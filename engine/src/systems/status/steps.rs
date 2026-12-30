//! What a thing does with statuses, what it holds while it lasts, and the triggers of that state.

use std::borrow::Cow;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::de::{self, Deserializer};
use serde::ser::Serializer;
use serde::{Deserialize, Serialize};
use serde_with::skip_serializing_none;

use super::aspect::{ASPECTS, Deactivated, Dealt, Interval, SkillUsed, Struck};
use super::effects::{
    ApplyStatus, BanActs, Boost, Conceal, Empower, Exempt, Immunity, Perceive, RemoveStatus,
    Resist, ResistBy, WARDED, Ward,
};
use super::query::{HasStatus, StatusSource};
use super::traits::{Ban, Exemption, MightTo};
use super::{
    STATUS_EFFECT_RUNNER, StatusCategory, StatusEffectDef, StatusEffectId, StatusFilter,
    StatusTypeId,
};
use crate::core::content::{SchemaMark, a_word_is, serial};
use crate::core::script::formula::{asking_words, owner_words};
use crate::core::script::steps::{failing_steps, plain_steps, triggers};
use crate::core::script::{
    Arrow, Expr, Formula, HandedOn, Hands, Lowering, Mixed, Named, NumberFormula, RowDef, Says,
    ScriptEffect, ScriptEvent, StepGroup, UnableReason, ValueType, Vocabulary, WhoAllAnywhere,
    WholeFormula, WordForm, WordSays, YesNoFormula, read_mixed,
};
use crate::core::units::{Meters, Seconds};
use crate::systems::combat::damage_type::DamageTypeId;
use crate::systems::item::ITEM_RUNNER;
use crate::systems::shield::effects::ShieldGain;
use crate::systems::skill::skill_type::{SkillSet, SkillTypeId};
use crate::systems::stat::StatKind;

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary
        .step::<ApplyStep>(
            "apply",
            StepGroup::Fight,
            Says::new(
                "Give a status",
                "Puts a status on someone, for some seconds.",
                "*give* {status} to *{who}* for {for:s}, power {power|1}",
            )
            .words(&[("for", "until_removed", "until removed")]),
        )
        .step::<RemoveStep>(
            "remove",
            StepGroup::Fight,
            Says::new(
                "Remove a status",
                "Takes statuses off someone.",
                "*remove* {statuses|every status} from *{who}*<, {count} at most>",
            )
            .parts(&[(
                "statuses",
                "<{status}><any {kinds}><?harmful any that harm>",
            )]),
        )
        .row::<BoostRow>(
            "boost",
            Says::new(
                "Boost a stat",
                "Adds points, or a share, to a stat.",
                "*boost* {stat} by {by:unit}< when {when}>",
            )
            .counted("by", "boost {stat}< when {when}>"),
        )
        .row::<ResistRow>(
            "resist",
            Says::new(
                "Resist damage",
                "Takes a share off blows.",
                "*resist* {damage|every damage} by {by}< when {when}>",
            )
            .words(&[("by", "immune", "all of it")])
            .counted("by", "resist {damage|every damage}< when {when}>"),
        )
        .row::<EmpowerRow>(
            "empower",
            Says::new(
                "Empower blows",
                "Adds a share to the blows it deals.",
                "*empower* <{skills} ><{damage} >blows by {by}< against {against}>< when {when}>",
            )
            .counted(
                "by",
                "empower <{skills} ><{damage} >blows< against {against}>< when {when}>",
            ),
        )
        .row::<WardRow>(
            "ward",
            Says::new(
                "Ward off statuses",
                "Those statuses can't be put on.",
                "*ward off* {statuses|every status}< when {when}>",
            )
            .parts(&[(
                "statuses",
                "<{status}><any {kinds}><?harmful any that harm>",
            )]),
        )
        .row::<BanRow>(
            "ban",
            Says::new("Ban", "What the bearer may not do.", "*ban* {acts}")
                .parts(&[("skills", "skills< of {of}>< but {but}>")]),
        )
        .row::<ExemptRow>(
            "exempt",
            Says::new(
                "Exempt",
                "Can't be moved, or can't be singled out.",
                "*exempt from* {from}",
            ),
        )
        .row::<PerceiveRow>(
            "perceive",
            Says::new(
                "Perceive",
                "Sees the concealed.",
                "*perceive the concealed*< within {within:m}>",
            ),
        )
        .row::<ConcealRow>(
            "conceal",
            Says::new(
                "Conceal",
                "Unseen by those who don't perceive.",
                "*concealed*",
            ),
        )
        .trigger::<WhenEnded>(
            "when_ended",
            Says::new("When it ends", "What it holds for is over.", "When it ends")
                .on(&[(ITEM_RUNNER, "When taken off")]),
        )
        .trigger::<Every>(
            "every",
            Says::new(
                "Every so often",
                "Again and again, for as long as it lasts.",
                "Every {seconds:s}",
            ),
        )
        .trigger::<WhenHit>(
            "when_hit",
            Says::new(
                "When hit",
                "A blow lands on whoever has it.",
                "When hit< by {by}>",
            ),
        )
        .trigger::<WhenHitting>(
            "when_hitting",
            Says::new(
                "When hitting",
                "Whoever has it lands a blow.",
                "When hitting< with {by}>",
            ),
        )
        .trigger::<WhenUsingSkill>(
            "when_using_skill",
            Says::new(
                "When using a skill",
                "Whoever has it uses a skill.",
                "When using a skill< of type {skills}>",
            ),
        )
        .word::<BearerWord>(
            "bearer",
            WordSays::new(WordForm::Bare, "Whoever carries the status"),
        )
        .word::<GiverWord>(
            "giver",
            WordSays::new(WordForm::call(&["status"]), "Who put the status on someone"),
        )
        .word::<HasStatusWord>(
            "has_status",
            WordSays::new(
                WordForm::call(&["statuses"]),
                "Whether someone carries a status",
            ),
        )
        .takes::<StatusEffectDef>("status_effect");
}

/// Which statuses are meant: what is set must all hold.
#[skip_serializing_none]
#[derive(JsonSchema, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StatusesMeant {
    #[schemars(transform = SchemaMark::Blank.with("any"))]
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
#[derive(Clone, PartialEq)]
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

failing_steps! {
    ApplyStep {
        status: Named<StatusEffectDef>,
        #[schemars(transform = SchemaMark::Lacked.with("a time"))]
        r#for: LastsFor,
        #[schemars(extend("default" = 1))]
        power: Option<NumberFormula>,
        #[schemars(transform = SchemaMark::Lacked.with("someone"))]
        who: WhoAllAnywhere,
    } fails [(WARDED, UnableReason::Ward)] => |step, cx| ApplyStatus {
        who: cx.whom(&step.who),
        effect: step.status.lower(cx),
        power: cx.formula_if(&step.power),
        seconds: match &step.r#for {
            LastsFor::Seconds(seconds) => Some(cx.formula(seconds)),
            LastsFor::UntilRemoved => None,
        },
        next: Arrow::default(),
        warded: Arrow::default(),
    };
}

plain_steps! {
    RemoveStep {
        statuses: Option<StatusesMeant>,
        #[schemars(transform = SchemaMark::Blank.with("every one"))]
        count: Option<WholeFormula>,
        #[schemars(transform = SchemaMark::Lacked.with("someone"))]
        who: WhoAllAnywhere,
    } => |step, cx| RemoveStatus {
        who: cx.whom(&step.who),
        statuses: meant(&step.statuses),
        count: cx.formula_if(&step.count),
        next: Arrow::default(),
    };
}

const ATTACKER: &str = "attacker";
const TARGET: &str = "target";

/// What a blow tells, `other` being whoever stands at the other end of it.
fn of_blow(other: &'static str) -> Vec<HandedOn> {
    vec![
        HandedOn::told(other, other, ValueType::Actor),
        HandedOn::told("harm", "amount", ValueType::Float),
        HandedOn::told("absorbed", "absorbed", ValueType::Float),
        HandedOn::said(
            "blow",
            &[
                ("skill", "by_skill"),
                ("status", "by_status"),
                ("shield", "broke_shield"),
            ],
        ),
    ]
}

fn hands_all(handed: Vec<HandedOn>) -> Vec<Hands> {
    handed.into_iter().map(HandedOn::always).collect()
}

triggers! {
    WhenEnded {}
        of ASPECTS,
        answers |_held, _owner| Ok(ScriptEvent::new(Deactivated {}));
    Every {
        #[schemars(transform = SchemaMark::Lacked.with("a time"))]
        seconds: Seconds,
    }
        of ASPECTS,
        answers |held, _owner| Ok(ScriptEvent::new(Interval { seconds: held.seconds }));
    WhenHit {
        #[schemars(transform = SchemaMark::Blank.with("every type"))]
        by: Option<DamageTypeId>,
    }
        of ASPECTS,
        answers |held, _owner| Ok(ScriptEvent::new(Struck { damage: held.by })),
        hands on |_owner| hands_all(of_blow(ATTACKER));
    WhenHitting {
        #[schemars(transform = SchemaMark::Blank.with("every type"))]
        by: Option<DamageTypeId>,
    }
        of ASPECTS,
        answers |held, _owner| Ok(ScriptEvent::new(Dealt { damage: held.by })),
        hands on |_owner| hands_all(of_blow(TARGET));
    WhenUsingSkill {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        skills: Vec<SkillTypeId>,
    }
        of ASPECTS,
        answers |held, _owner| Ok(ScriptEvent::new(SkillUsed {
            skills: if held.skills.is_empty() {
                SkillSet::All
            } else {
                SkillSet::Of(held.skills.clone())
            },
        }));
}

owner_words! {
    BearerWord for [STATUS_EFFECT_RUNNER];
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
#[derive(JsonSchema, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BoostRow {
    pub stat: BoostedStat,
    #[schemars(transform = SchemaMark::Lacked.with("an amount"))]
    pub by: NumberFormula,
    #[schemars(extend("default" = false))]
    pub share: Option<bool>,
    #[schemars(transform = SchemaMark::Blank.with("always"))]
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
#[derive(Clone, PartialEq)]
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

/// The field of a row that says on which blows it holds, which each of them is told to.
const WHEN: &str = "when";

#[skip_serializing_none]
#[derive(JsonSchema, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResistRow {
    #[schemars(transform = SchemaMark::Blank.with("every type"))]
    pub damage: Option<DamageTypeId>,
    #[schemars(transform = SchemaMark::Lacked.with("a share"))]
    #[schemars(transform = SchemaMark::Share.with(true))]
    pub by: ResistedShare,
    #[schemars(transform = SchemaMark::Blank.with("always"))]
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
            when: cx.telling(self.tells(WHEN), |cx| cx.formula_if(&self.when)),
            next: Arrow::default(),
        })
    }

    fn tells(&self, field: &str) -> Vec<HandedOn> {
        match field {
            WHEN => of_blow(ATTACKER),
            _ => Vec::new(),
        }
    }

    fn id(&self) -> Option<&str> {
        self.id.as_deref()
    }
}

/// What an empowered blow counts for more against.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EmpowerAgainst {
    #[default]
    Everything,
    Shields,
}

#[skip_serializing_none]
#[derive(JsonSchema, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EmpowerRow {
    #[schemars(transform = SchemaMark::Blank.with("every type"))]
    pub damage: Option<DamageTypeId>,
    #[schemars(transform = SchemaMark::Blank.with("every skill"))]
    pub skills: Option<SkillTypeId>,
    #[schemars(extend("default" = "everything"))]
    #[serde(default, skip_serializing_if = "serial::is_default")]
    pub against: EmpowerAgainst,
    #[schemars(transform = SchemaMark::Lacked.with("a share"))]
    #[schemars(transform = SchemaMark::Share.with(true))]
    pub by: NumberFormula,
    #[schemars(transform = SchemaMark::Blank.with("always"))]
    pub when: Option<YesNoFormula>,
    pub id: Option<String>,
}

impl RowDef for EmpowerRow {
    fn lower(&self, cx: &mut Lowering) -> ScriptEffect {
        ScriptEffect::new(Empower {
            damage: self.damage,
            skill_type: self.skills,
            to: match self.against {
                EmpowerAgainst::Everything => MightTo::Blows,
                EmpowerAgainst::Shields => MightTo::Shields,
            },
            by: cx.formula(&self.by),
            when: cx.telling(self.tells(WHEN), |cx| cx.formula_if(&self.when)),
            next: Arrow::default(),
        })
    }

    fn tells(&self, field: &str) -> Vec<HandedOn> {
        match field {
            WHEN => of_blow(TARGET),
            _ => Vec::new(),
        }
    }

    fn id(&self) -> Option<&str> {
        self.id.as_deref()
    }
}

#[skip_serializing_none]
#[derive(JsonSchema, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WardRow {
    pub statuses: Option<StatusesMeant>,
    #[schemars(transform = SchemaMark::Blank.with("always"))]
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
#[derive(JsonSchema, PartialEq, Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "snake_case")]
#[schemars(transform = a_word_is("Action"))]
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
#[derive(JsonSchema, PartialEq, Serialize, Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct ActSkills {
    pub of: Option<Vec<SkillTypeId>>,
    pub but: Option<Vec<SkillTypeId>>,
}

#[derive(JsonSchema, Clone, PartialEq, Serialize, Deserialize)]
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

#[derive(JsonSchema, Clone, PartialEq, Serialize, Deserialize)]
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
#[derive(JsonSchema, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PerceiveRow {
    #[schemars(transform = SchemaMark::Blank.with("any distance"))]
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

#[derive(JsonSchema, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConcealRow {}

impl RowDef for ConcealRow {
    fn lower(&self, _cx: &mut Lowering) -> ScriptEffect {
        ScriptEffect::new(Conceal {
            next: Arrow::default(),
        })
    }
}
