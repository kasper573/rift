//! Nodes as the tests write them: the notation what steps come to is stated in.

use std::collections::BTreeMap;

use engine::core::content::Content;
use engine::core::script::{
    Arrow, Assignment, Choice, ChoiceLabel, ChoiceReveal, DialogueLine, DialogueNode, Expr, Node,
    ScriptEffect, ScriptEvent, Target,
};
use engine::core::units::Seconds;
use serde::Deserialize;
use serde_json::Value;

use crate::game::parse_in;

/// The nodes `written` tells, by their names.
pub fn read_nodes(content: &Content, written: Value) -> BTreeMap<String, Node> {
    parse_in::<BTreeMap<String, WrittenNode>>(content, written)
        .into_iter()
        .map(|(name, node)| (name, node.into()))
        .collect()
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum WrittenNode {
    On {
        #[serde(flatten)]
        event: ScriptEvent,
        #[serde(default)]
        next: Arrow,
    },
    If {
        test: Expr,
        #[serde(default)]
        yes: Arrow,
        #[serde(default)]
        no: Arrow,
    },
    Random {
        weights: Vec<u32>,
        outputs: Vec<Arrow>,
    },
    Repeat {
        times: Expr,
        at_most: u32,
        #[serde(default)]
        each: Arrow,
        #[serde(default)]
        then: Arrow,
    },
    Wait {
        seconds: Expr,
        at_most: Seconds,
        #[serde(default)]
        next: Arrow,
    },
    Set {
        values: Vec<WrittenAssignment>,
        #[serde(default)]
        next: Arrow,
    },
    Dialogue(WrittenDialogue),
    #[serde(untagged)]
    Effect(ScriptEffect),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WrittenDialogue {
    lines: Vec<DialogueLine>,
    #[serde(default)]
    choices: Vec<WrittenChoice>,
    #[serde(default)]
    next: Arrow,
    #[serde(default)]
    left: Arrow,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WrittenChoice {
    label: ChoiceLabel,
    #[serde(default)]
    requires: Option<Expr>,
    #[serde(default)]
    reveal: Vec<ChoiceReveal>,
    #[serde(default)]
    warn: Option<String>,
    #[serde(default)]
    to: Arrow,
}

#[derive(Deserialize)]
struct WrittenAssignment {
    #[serde(flatten)]
    target: WrittenTarget,
    to: Expr,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum WrittenTarget {
    Local(String),
    State(String),
}

impl From<WrittenNode> for Node {
    fn from(node: WrittenNode) -> Node {
        match node {
            WrittenNode::On { event, next } => Node::On { event, next },
            WrittenNode::If { test, yes, no } => Node::If { test, yes, no },
            WrittenNode::Random { weights, outputs } => Node::Random { weights, outputs },
            WrittenNode::Repeat {
                times,
                at_most,
                each,
                then,
            } => Node::Repeat {
                times,
                at_most,
                each,
                then,
            },
            WrittenNode::Wait {
                seconds,
                at_most,
                next,
            } => Node::Wait {
                seconds,
                at_most,
                next,
            },
            WrittenNode::Set { values, next } => Node::Set {
                values: values.into_iter().map(Assignment::from).collect(),
                next,
            },
            WrittenNode::Dialogue(talk) => Node::Dialogue(DialogueNode {
                lines: talk.lines,
                choices: talk.choices.into_iter().map(Choice::from).collect(),
                next: talk.next,
                left: talk.left,
            }),
            WrittenNode::Effect(effect) => Node::Effect(effect),
        }
    }
}

impl From<WrittenChoice> for Choice {
    fn from(choice: WrittenChoice) -> Choice {
        Choice {
            label: choice.label,
            requires: choice.requires,
            reveal: choice.reveal,
            warn: choice.warn,
            to: choice.to,
            site: None,
        }
    }
}

impl From<WrittenAssignment> for Assignment {
    fn from(assignment: WrittenAssignment) -> Assignment {
        Assignment {
            target: match assignment.target {
                WrittenTarget::Local(name) => Target::Local(name),
                WrittenTarget::State(name) => Target::State(name),
            },
            to: assignment.to,
        }
    }
}
