//! The steps that decide what is done, how often and when.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_with::skip_serializing_none;
use std::collections::BTreeMap;

use super::comes_to::{NumberFormula, WholeFormula, YesNoFormula};
use super::expr::Expr;
use super::formula::Formula;
use super::lower::{After, Lowering};
use super::node::{Assignment, MAX_REPEAT, MAX_WAIT, Node, Target};
use super::routine::{Handed, RoutineId};
use super::steps::{KeptName, StepDef, Steps, Topic};
use super::vocabulary::Vocabulary;
use crate::core::content::SchemaMark;
use crate::core::units::Seconds;

pub(super) fn steps(vocabulary: &mut Vocabulary) {
    vocabulary
        .step::<IfStep>("if")
        .step::<RandomStep>("random")
        .step::<RepeatStep>("repeat")
        .step::<WaitStep>("wait")
        .step::<KeepStep>("keep")
        .step::<RunStep>("run")
        .step::<GoToStep>("go_to");
}

/// Does one list or another by a test.
#[skip_serializing_none]
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct IfStep {
    #[schemars(transform = SchemaMark::Lacked.with("a condition"))]
    holds: YesNoFormula,
    then: Option<Steps>,
    r#else: Option<Steps>,
}

impl StepDef for IfStep {
    fn lower(&self, cx: &mut Lowering, after: After) -> After {
        let (test, settled) = cx.test(&self.holds);
        let way = |cx: &mut Lowering, holds: bool| {
            let (key, nth, steps) = if holds {
                ("then", 0, &self.then)
            } else {
                ("else", 1, &self.r#else)
            };
            match steps {
                Some(steps) => cx.list(key, nth, steps, after.clone()),
                None => after.clone(),
            }
        };
        if let Some(holds) = settled {
            return way(cx, holds);
        }
        let no = way(cx, false);
        let yes = way(cx, true);
        let (yes, no) = (cx.arrow(&yes), cx.arrow(&no));
        cx.emit(Node::If { test, yes, no })
    }

    fn lists(&self) -> Vec<&Steps> {
        self.then.iter().chain(&self.r#else).collect()
    }
}

/// Does one of its rows, each as likely as its share.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(transparent)]
struct RandomStep(Vec<RandomRow>);

#[skip_serializing_none]
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RandomRow {
    share: u32,
    r#do: Option<Steps>,
}

impl StepDef for RandomStep {
    fn lower(&self, cx: &mut Lowering, after: After) -> After {
        if !(2..=8).contains(&self.0.len()) {
            cx.fault("out of range", "from 2 to 8 rows");
        }
        let mut outputs = Vec::new();
        for (index, row) in self.0.iter().enumerate().rev() {
            if !(1..=1_000).contains(&row.share) {
                cx.fault("out of range", "a share from 1 to 1,000");
            }
            let entry = match &row.r#do {
                Some(steps) => cx.list(&format!("{index}/do"), index as u32, steps, after.clone()),
                None => after.clone(),
            };
            outputs.push(cx.arrow(&entry));
        }
        outputs.reverse();
        cx.emit(Node::Random {
            weights: self.0.iter().map(|row| row.share).collect(),
            outputs,
        })
    }

    fn lists(&self) -> Vec<&Steps> {
        self.0.iter().filter_map(|row| row.r#do.as_ref()).collect()
    }
}

/// Does its list again and again: a number of times, while a test holds after each, or for good.
#[skip_serializing_none]
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RepeatStep {
    r#do: Steps,
    times: Option<WholeFormula>,
    r#while: Option<YesNoFormula>,
}

impl StepDef for RepeatStep {
    fn lower(&self, cx: &mut Lowering, after: After) -> After {
        if self.r#do.is_empty() {
            cx.lacks("a step to repeat");
            return after;
        }
        match (&self.times, &self.r#while) {
            (Some(_), Some(_)) => {
                cx.fault("said twice", "how often or how long, not both");
                after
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
                let then = cx.arrow(&after);
                let each = cx.counted(&self.r#do);
                let each = cx.arrow(&each);
                cx.emit(Node::Repeat {
                    times,
                    at_most,
                    each,
                    then,
                })
            }
            (None, Some(test)) => {
                let again = cx.open();
                let test = cx.after_list(&self.r#do, |cx| cx.formula(test));
                let (yes, no) = (cx.arrow(&After::Open(again)), cx.arrow(&after));
                let test = cx.emit(Node::If { test, yes, no });
                let entry = cx.list("do", 0, &self.r#do, test);
                cx.close(again, entry.clone());
                entry
            }
            (None, None) => {
                let again = cx.open();
                let entry = cx.list("do", 0, &self.r#do, After::Open(again));
                cx.close(again, entry.clone());
                entry
            }
        }
    }

    fn lists(&self) -> Vec<&Steps> {
        vec![&self.r#do]
    }

    fn never_goes_on(&self) -> bool {
        self.times.is_none() && self.r#while.is_none()
    }
}

#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WaitStep {
    /// 0 is a moment: one tick.
    #[schemars(transform = SchemaMark::Lacked.with("a time"))]
    seconds: NumberFormula,
}

impl StepDef for WaitStep {
    fn lower(&self, cx: &mut Lowering, after: After) -> After {
        let at_most = match self.seconds.as_number() {
            Some(0.0) => Seconds(1.0),
            Some(seconds) => Seconds(seconds as f32),
            None => MAX_WAIT,
        };
        if !(at_most.0 > 0.0 && at_most <= MAX_WAIT) {
            cx.fault("out of range", format!("up to {} seconds", MAX_WAIT.0));
        }
        let seconds = cx.formula(&self.seconds);
        let next = cx.arrow(&after);
        cx.emit(Node::Wait {
            seconds,
            at_most,
            next,
        })
    }
}

/// Keeps a value under a name, until the list ends or for good.
#[skip_serializing_none]
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct KeepStep {
    name: String,
    value: Formula,
    for_good: Option<bool>,
}

impl KeepStep {
    fn for_good(&self) -> bool {
        self.for_good.unwrap_or(false)
    }
}

impl StepDef for KeepStep {
    fn lower(&self, cx: &mut Lowering, after: After) -> After {
        match self.assignment(cx) {
            Some(value) => cx.write(vec![value], &after),
            None => after,
        }
    }

    fn assignment(&self, cx: &mut Lowering) -> Option<Assignment> {
        if !super::valid_node_name(&self.name) || self.name.starts_with('_') {
            cx.fault("invalid name", "letters, digits and underscores, not first");
        }
        let name = self.name.clone();
        let to: Expr = cx.formula(&self.value);
        Some(Assignment {
            target: if self.for_good() {
                Target::State(name)
            } else {
                Target::Local(name)
            },
            to,
        })
    }

    fn keeps(&self) -> Vec<KeptName<'_>> {
        vec![KeptName {
            name: &self.name,
            for_good: self.for_good(),
            value: Some(&self.value),
        }]
    }
}

/// Does a topic of a routine as part of the list.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RunStep {
    routine: RoutineId,
    topic: Topic,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    with: BTreeMap<String, Handed>,
    /// The names the topic keeps that what follows may read.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    keeps: Vec<String>,
}

impl StepDef for RunStep {
    fn lower(&self, cx: &mut Lowering, after: After) -> After {
        cx.run_topic(self.routine, &self.topic.0, &self.with, &self.keeps, &after)
    }

    fn keeps(&self) -> Vec<KeptName<'_>> {
        self.keeps
            .iter()
            .map(|name| KeptName {
                name,
                for_good: false,
                value: None,
            })
            .collect()
    }
}

#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct GoToStep {
    #[schemars(transform = SchemaMark::Lacked.with("a topic"))]
    topic: Topic,
}

impl StepDef for GoToStep {
    fn lower(&self, cx: &mut Lowering, _: After) -> After {
        cx.go_to(&self.topic.0)
    }

    fn never_goes_on(&self) -> bool {
        true
    }
}
