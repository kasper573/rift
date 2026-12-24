//! What an owner holds for as long as its state lasts, told apart from the steps its flows take.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use bevy_ecs::prelude::World;

use super::Arrow;
use super::expr::Expr;
use super::node::{Node, RunTopic};
use super::run::FlowCx;

/// Puts on whoever the context is about something that is held for as long as a state lasts.
pub type Hold = Arc<dyn Fn(&mut World, &FlowCx) + Send + Sync>;

/// The nodes the flow that starts at the `on` node `entry` comes to once each, in its order,
/// whatever the steps among them wait for or fail at: up to the first that may turn it aside, and
/// up to the first that something else leads to as well. `given` tells whether a variable holds a
/// value, where that is known.
///
/// What lasts and stands among them, past an event that begins a state, is held from the state's
/// start. Anywhere else it is a step like any other, held as often as a flow comes to it.
pub fn in_line<'n>(
    nodes: &'n BTreeMap<String, Node>,
    entry: &str,
    given: impl Fn(&str) -> Option<bool>,
) -> Vec<&'n str> {
    let mut led_to: HashMap<&str, HashSet<&str>> = HashMap::new();
    for (name, node) in nodes {
        for to in ways(node, &given).into_iter().filter_map(Arrow::to) {
            led_to.entry(to).or_default().insert(name);
        }
    }
    if led_to.contains_key(entry) {
        return Vec::new();
    }
    let mut passed = Vec::new();
    let mut way = match nodes.get(entry) {
        Some(Node::On { next, .. }) => Some(next),
        _ => None,
    };
    while let Some(name) = way.and_then(Arrow::to)
        && let Some(node) = nodes.get(name)
        && led_to.get(name).is_some_and(|from| from.len() == 1)
    {
        passed.push(name);
        way = way_on(node, &given);
    }
    passed
}

/// Every way a flow may leave `node`, but past a test of whether a variable is given only the way
/// it goes, where `given` knows.
pub(super) fn ways(node: &Node, given: impl Fn(&str) -> Option<bool>) -> Vec<&Arrow> {
    if let Node::If {
        test: Expr::Given { var },
        yes,
        no,
    } = node
        && let Some(given) = given(var)
    {
        return vec![if given { yes } else { no }];
    }
    node.exits().into_iter().map(|(_, to)| to).collect()
}

/// The way a flow goes on from `node` when all goes as planned there, where that is one way.
fn way_on(node: &Node, given: impl Fn(&str) -> Option<bool>) -> Option<&Arrow> {
    match node {
        Node::Wait { next, .. }
        | Node::Set { next, .. }
        | Node::RunTopic(RunTopic { next, .. }) => Some(next),
        Node::Repeat { then, .. } => Some(then),
        Node::Dialogue(dialogue) => dialogue.choices.is_empty().then_some(&dialogue.next),
        Node::Effect(effect) => effect.outputs().first().map(|(_, to)| *to),
        Node::If { .. } => match ways(node, given)[..] {
            [only] => Some(only),
            _ => None,
        },
        Node::On { .. } | Node::Random { .. } | Node::End { .. } => None,
    }
}
