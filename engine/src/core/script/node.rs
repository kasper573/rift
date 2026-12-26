use std::sync::Arc;

use serde::Serialize;

use super::dialogue::DialogueNode;
use super::expr::Expr;
use super::lower::Lowered;
use super::{Arrow, ScriptEffect, ScriptEvent};
use crate::core::units::Seconds;

pub const MAX_NODES: usize = 2_000;
pub const MAX_SLOTS: usize = 32;
pub const MAX_REPEAT: u32 = 1_000;
pub const MAX_WAIT: Seconds = Seconds(3_600.0);
pub const MAX_STEPS: usize = 10_000;
pub const MAX_CALL_DEPTH: usize = 8;
pub const MAX_TRIGGERS: usize = 32;

#[derive(Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Node {
    /// Starts a flow at an event; its cause is the subject.
    On {
        #[serde(flatten)]
        event: ScriptEvent,
        next: Arrow,
    },
    /// Takes yes when the test holds, else no.
    If { test: Expr, yes: Arrow, no: Arrow },
    /// Picks an output by weight.
    Random {
        weights: Vec<u32>,
        outputs: Vec<Arrow>,
    },
    /// Goes on by each a number of times, once each time it is come back to, then by then.
    Repeat {
        times: Expr,
        at_most: u32,
        each: Arrow,
        then: Arrow,
    },
    /// Pauses for seconds, or one tick at 0.
    Wait {
        seconds: Expr,
        at_most: Seconds,
        next: Arrow,
    },
    /// Writes locals and owner state in order.
    Set {
        values: Vec<Assignment>,
        next: Arrow,
    },
    /// Does a part of a routine and goes on when it ends.
    #[serde(skip)]
    RunPart(RunPart),
    /// Lines and choices spoken to the subject.
    Dialogue(DialogueNode),
    #[serde(untagged)]
    Effect(ScriptEffect),
}

/// A part of a routine, run by another script.
#[derive(Clone)]
pub struct RunPart {
    pub callee: Arc<Lowered>,
    /// What is worked out as the part starts, for the locals of it that wait for it.
    pub hands: Vec<(String, Expr)>,
    /// The locals of the part that become locals of whoever ran it.
    pub keeps: Vec<(String, String)>,
    pub next: Arrow,
}

#[derive(Clone, Serialize)]
pub struct Assignment {
    pub target: Target,
    pub to: Expr,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum Target {
    Local(String),
    State(String),
}

/// Where an arrow leaves a node: an output it names, one of a random node's outputs, or the
/// arrow a dialogue choice takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Exit {
    Named(&'static str),
    Output(usize),
    Choice(usize),
}

pub const NEXT_EXIT: Exit = Exit::Named(super::NEXT);

impl Node {
    /// Every arrow leaving the node, where it leaves.
    pub fn exits(&self) -> Vec<(Exit, &Arrow)> {
        match self {
            Node::On { next, .. }
            | Node::Wait { next, .. }
            | Node::Set { next, .. }
            | Node::RunPart(RunPart { next, .. }) => vec![(NEXT_EXIT, next)],
            Node::If { yes, no, .. } => vec![(Exit::Named("yes"), yes), (Exit::Named("no"), no)],
            Node::Random { outputs, .. } => outputs
                .iter()
                .enumerate()
                .map(|(index, arrow)| (Exit::Output(index), arrow))
                .collect(),
            Node::Repeat { each, then, .. } => {
                vec![(Exit::Named("each"), each), (Exit::Named("then"), then)]
            }
            Node::Dialogue(dialogue) => dialogue
                .choices
                .iter()
                .enumerate()
                .map(|(index, choice)| (Exit::Choice(index), &choice.to))
                .chain(dialogue.goes_on().then_some((NEXT_EXIT, &dialogue.next)))
                .collect(),
            Node::Effect(effect) => effect
                .outputs()
                .into_iter()
                .map(|(name, arrow)| (Exit::Named(name), arrow))
                .collect(),
        }
    }

    pub fn exits_mut(&mut self) -> Vec<(Exit, &mut Arrow)> {
        match self {
            Node::On { next, .. }
            | Node::Wait { next, .. }
            | Node::Set { next, .. }
            | Node::RunPart(RunPart { next, .. }) => vec![(NEXT_EXIT, next)],
            Node::If { yes, no, .. } => vec![(Exit::Named("yes"), yes), (Exit::Named("no"), no)],
            Node::Random { outputs, .. } => outputs
                .iter_mut()
                .enumerate()
                .map(|(index, arrow)| (Exit::Output(index), arrow))
                .collect(),
            Node::Repeat { each, then, .. } => {
                vec![(Exit::Named("each"), each), (Exit::Named("then"), then)]
            }
            Node::Dialogue(dialogue) => {
                let goes_on = dialogue.goes_on();
                dialogue
                    .choices
                    .iter_mut()
                    .enumerate()
                    .map(|(index, choice)| (Exit::Choice(index), &mut choice.to))
                    .chain(goes_on.then_some((NEXT_EXIT, &mut dialogue.next)))
                    .collect()
            }
            Node::Effect(effect) => effect
                .outputs_mut()
                .into_iter()
                .map(|(name, arrow)| (Exit::Named(name), arrow))
                .collect(),
        }
    }

    /// Whether a flow halts at the node until time passes or someone answers, the only way a
    /// loop may come back around.
    pub fn pauses(&self) -> bool {
        match self {
            Node::Wait { .. } | Node::Dialogue(_) => true,
            Node::Effect(effect) => effect.pauses(),
            _ => false,
        }
    }
}
