//! The steps that decide what is done, how often and when.

use std::collections::BTreeMap;
use std::ops::RangeInclusive;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_with::skip_serializing_none;

use super::behaviour::{DiagramPos, NodeDoes, NodeKey};
use super::comes_to::{NumberFormula, WholeFormula, YesNoFormula};
use super::formula::Formula;
use super::handed::{HandedBy, HandedOn, Hands};
use super::lower::{Entry, Lowering};
use super::node::{MAX_REPEAT, MAX_WAIT, Node};
use super::routine::{Handed, RoutineId};
use super::says::{Says, StepGroup};
use super::steps::{Dot, HeldWay, NoTrigger, ScriptOwner, StepDef, TriggerDef};
use super::vocabulary::Vocabulary;
use super::written::Stated;
use super::{Run, RunnerKind, ScriptEvent, valid_node_name};
use crate::core::content::SchemaMark;
use crate::core::units::Seconds;

pub const YES: &str = "yes";
pub const NO: &str = "no";
const EACH_TIME: &str = "each_time";
const AFTER: &str = "after";

pub(super) fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary
        .step::<IfStep>(
            "if",
            StepGroup::Order,
            Says::new(
                "If",
                "Goes one way where a condition holds, and another where not.",
                "*if* {holds}",
            ),
        )
        .step::<OneOfStep>(
            "one_of",
            StepGroup::Order,
            Says::new(
                "One of",
                "Goes one of its ways by chance, each as likely as its share.",
                "*one of*",
            )
            .parts(&[("", "*share* {share}")]),
        )
        .step::<RepeatStep>(
            "repeat",
            StepGroup::Order,
            Says::new(
                "Repeat",
                "Does what follows again: a number of times, while a condition holds, or for good.",
                "*repeat*< {times} times>< while {while}><~times,while  for good>",
            ),
        )
        .step::<WaitStep>(
            "wait",
            StepGroup::Order,
            Says::new("Wait", "Goes on after some seconds.", "*wait* {seconds:s}"),
        )
        .step::<KeepStep>(
            "keep",
            StepGroup::Order,
            Says::new(
                "Keep a value",
                "Hands a value on under a name.",
                "*keep* {name} = {value}<?for_good , for good>",
            ),
        )
        .step::<RunStep>(
            "run",
            StepGroup::Order,
            Says::new(
                "Run a part of a routine",
                "Does a part of a routine and comes back.",
                "*run* {routine}: {part}<, {with}>",
            ),
        )
        .trigger::<WhenRun>(
            "when_run",
            Says::new(
                "When run",
                "A step runs this part of the routine.",
                "When run",
            ),
        );
}

#[derive(JsonSchema, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IfStep {
    #[schemars(title = "Condition", transform = SchemaMark::Lacked.with("a condition"))]
    pub holds: YesNoFormula,
}

impl StepDef for IfStep {
    fn dots() -> &'static [Dot] {
        &[Dot::Always(YES), Dot::Always(NO)]
    }

    fn lower(&self, cx: &mut Lowering) -> Entry {
        let test = cx.formula(&self.holds);
        let (yes, no) = (cx.out(YES), cx.out(NO));
        cx.emit(Node::If { test, yes, no })
    }
}

/// How many ways a node that goes one of them by chance has.
pub const CHANCE_WAYS: RangeInclusive<usize> = 2..=8;

/// Goes one of its ways, each as likely as its share.
#[derive(JsonSchema, Clone, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
struct OneOfStep(Vec<ChanceWay>);

#[skip_serializing_none]
#[derive(JsonSchema, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ChanceWay {
    share: u32,
    #[schemars(transform = SchemaMark::Wire.with(true))]
    to: Option<NodeKey>,
    /// The bends of the wire that leaves it, which the game never reads.
    #[schemars(transform = SchemaMark::Wire.with(true))]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    bends: Vec<DiagramPos>,
}

impl StepDef for OneOfStep {
    fn dots() -> &'static [Dot] {
        &[Dot::Each("")]
    }

    fn ways(&self) -> Vec<HeldWay<'_>> {
        self.0
            .iter()
            .enumerate()
            .map(|(index, way)| HeldWay {
                pointer: format!("/{index}"),
                to: way.to.as_ref(),
                bends: &way.bends,
            })
            .collect()
    }

    fn lower(&self, cx: &mut Lowering) -> Entry {
        if !CHANCE_WAYS.contains(&self.0.len()) {
            let (least, most) = (CHANCE_WAYS.start(), CHANCE_WAYS.end());
            cx.fault("out of range", format!("from {least} to {most} ways"));
        }
        if self.0.iter().any(|way| !(1..=1_000).contains(&way.share)) {
            cx.fault("out of range", "a share from 1 to 1,000");
        }
        let outputs = self.0.iter().map(|way| cx.way(&way.to)).collect();
        let weights = self.0.iter().map(|way| way.share).collect();
        cx.emit(Node::Random { weights, outputs })
    }
}

/// Leads to what is repeated each time it is come back to, until it has been often enough.
///
/// Its round goes by what only comes after it, back to it. Where nothing that only comes after it
/// leads back, as where a step is done and then a number of times more, the round takes in what came
/// before it too. A flow that goes anywhere else has left the repeat, and coming to it again begins
/// the count anew.
#[skip_serializing_none]
#[derive(JsonSchema, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RepeatStep {
    times: Option<WholeFormula>,
    r#while: Option<YesNoFormula>,
}

impl StepDef for RepeatStep {
    fn dots() -> &'static [Dot] {
        &[Dot::Always(EACH_TIME), Dot::Sometimes(AFTER)]
    }

    fn has_dot(&self, _dot: &str, _owner: RunnerKind) -> bool {
        self.times.is_some() || self.r#while.is_some()
    }

    fn lower(&self, cx: &mut Lowering) -> Entry {
        let (each, after) = (cx.out(EACH_TIME), cx.out(AFTER));
        if each.is_none() {
            cx.lacks("a step to repeat");
        }
        match (&self.times, &self.r#while) {
            (Some(_), Some(_)) => {
                cx.fault("said twice", "how often or how long, not both");
                Entry::Through(after)
            }
            (Some(times), None) => {
                let at_most = match &**times {
                    Formula::Whole(times) => u32::try_from(*times).unwrap_or(0),
                    _ => MAX_REPEAT,
                };
                if !(1..=MAX_REPEAT).contains(&at_most) {
                    cx.fault("out of range", format!("from 1 to {MAX_REPEAT} times"));
                }
                let times = cx.formula(times);
                cx.emit(Node::Repeat {
                    times,
                    at_most,
                    each,
                    then: after,
                })
            }
            (None, Some(test)) => {
                let test = cx.formula(test);
                cx.emit(Node::If {
                    test,
                    yes: each,
                    no: after,
                })
            }
            (None, None) => Entry::Through(each),
        }
    }
}

#[derive(JsonSchema, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WaitStep {
    /// 0 is a moment: one tick.
    #[schemars(transform = SchemaMark::Lacked.with("a time"))]
    seconds: NumberFormula,
}

impl StepDef for WaitStep {
    fn lower(&self, cx: &mut Lowering) -> Entry {
        let at_most = match self.seconds.as_number() {
            Some(0.0) => Seconds(1.0),
            Some(seconds) => Seconds(seconds as f32),
            None => MAX_WAIT,
        };
        if !(at_most.0 > 0.0 && at_most <= MAX_WAIT) {
            cx.fault("out of range", format!("up to {} seconds", MAX_WAIT.0));
        }
        let seconds = cx.formula(&self.seconds);
        let next = cx.out(super::NEXT);
        cx.emit(Node::Wait {
            seconds,
            at_most,
            next,
        })
    }
}

/// Hands a value on under a name: to the nodes it leads to, or for good to every node.
#[skip_serializing_none]
#[derive(JsonSchema, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct KeepStep {
    name: String,
    value: Formula,
    for_good: Option<bool>,
}

impl StepDef for KeepStep {
    fn hands(_owner: &ScriptOwner) -> Vec<Hands> {
        vec![Hands::ByFields]
    }

    fn hands_by_fields(&self, _owner: &ScriptOwner) -> Vec<HandedOn> {
        let for_good = self.for_good.unwrap_or(false);
        vec![HandedOn::kept(
            self.name.clone(),
            Some(self.value.clone()),
            for_good,
        )]
    }

    fn hands_so_far(stated: &Stated, _owner: &ScriptOwner) -> Vec<HandedOn> {
        let Some(name) = stated.read(field_name!(KeepStep, name)) else {
            return Vec::new();
        };
        let for_good = stated.read(field_name!(KeepStep, for_good));
        vec![HandedOn::kept(
            name,
            stated.read(field_name!(KeepStep, value)),
            for_good.unwrap_or(false),
        )]
    }

    fn lower(&self, cx: &mut Lowering) -> Entry {
        if !valid_node_name(&self.name) || self.name.starts_with('_') {
            cx.fault("invalid name", "letters, digits and underscores, not first");
        }
        cx.keep(&self.name, &self.value, self.for_good.unwrap_or(false))
    }
}

/// Does a part of a routine, and goes on when that has come to an end.
#[derive(JsonSchema, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RunStep {
    routine: RoutineId,
    /// The trigger of the routine that begins the part.
    part: NodeKey,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    with: BTreeMap<String, Handed>,
}

impl StepDef for RunStep {
    fn hands(_owner: &ScriptOwner) -> Vec<Hands> {
        vec![Hands::ByFields]
    }

    fn hands_by_fields(&self, owner: &ScriptOwner) -> Vec<HandedOn> {
        let mut kept = BTreeMap::new();
        self.kept(owner, &mut Vec::new(), &mut kept);
        kept.into_values().collect()
    }

    fn hands_so_far(stated: &Stated, owner: &ScriptOwner) -> Vec<HandedOn> {
        let routine = stated.read(field_name!(RunStep, routine));
        let part = stated.read(field_name!(RunStep, part));
        let run = routine.zip(part).map(|(routine, part)| RunStep {
            routine,
            part,
            with: BTreeMap::new(),
        });
        run.map_or_else(Vec::new, |run| run.hands_by_fields(owner))
    }

    fn lower(&self, cx: &mut Lowering) -> Entry {
        cx.run_part(self.routine, &self.part, &self.with)
    }
}

impl RunStep {
    /// What the steps of the part keep, and those of the parts it runs in turn, by name.
    fn kept(
        &self,
        owner: &ScriptOwner,
        running: &mut Vec<(RoutineId, NodeKey)>,
        kept: &mut BTreeMap<String, HandedOn>,
    ) {
        let part = (self.routine, self.part.clone());
        if running.contains(&part) {
            return;
        }
        running.push(part);
        let Some(script) = &self.routine.get(owner.content).script else {
            return;
        };
        for key in script.reached_from(&self.part) {
            let NodeDoes::Step(step) = &script.nodes[&key].does else {
                continue;
            };
            if let Some(run) = step.downcast_ref::<RunStep>() {
                run.kept(owner, running, kept);
            }
            if let Some(keep) = step.downcast_ref::<KeepStep>() {
                let handed = keep.hands_by_fields(owner);
                let left = handed
                    .into_iter()
                    .filter(|handed| matches!(handed.by, HandedBy::Kept));
                kept.extend(left.map(|handed| (handed.name.to_string(), handed)));
            }
        }
    }
}

/// Begins a part of a routine, which a step runs: nothing that happens does.
#[derive(JsonSchema, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct WhenRun {}

impl TriggerDef for WhenRun {
    fn owners() -> &'static [RunnerKind] {
        &[]
    }

    fn event(&self, _owner: &ScriptOwner) -> Result<ScriptEvent, NoTrigger> {
        Ok(ScriptEvent::new(Run {}))
    }
}
