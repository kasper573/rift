//! What leads to what in a diagram, by the places of its nodes in the caller's list.

use std::collections::HashMap;

use petgraph::algo::dominators::simple_fast;
use petgraph::graph::{DiGraph, NodeIndex};

use super::{
    DiagramDotPlace, DiagramEnd, DiagramJoin, DiagramKey, DiagramNode, DiagramNodeLook, DiagramWire,
};

/// A wire between two nodes that are both there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Lead {
    pub from: usize,
    pub dot: usize,
    pub to: usize,
    /// The entry it hands a value to, none for one that only leads on.
    pub entry: Option<usize>,
    pub wire: usize,
    pub back: bool,
}

pub(super) struct Wiring<'a, N> {
    place: HashMap<&'a N, usize>,
    pub leads: Vec<Lead>,
}

impl<'a, N: DiagramKey> Wiring<'a, N> {
    pub fn new<D: DiagramKey>(
        nodes: &'a [DiagramNode<'_, N, D>],
        wires: &[DiagramWire<N, D>],
    ) -> Wiring<'a, N> {
        let place: HashMap<&N, usize> = (nodes.iter().enumerate())
            .map(|(index, node)| (&node.key, index))
            .collect();
        let mut leads: Vec<Lead> = (wires.iter().enumerate())
            .filter_map(|(index, wire)| {
                let DiagramJoin {
                    from: leaves,
                    to: end,
                } = &wire.join;
                let from = *place.get(&leaves.node)?;
                let mut dots = nodes[from].dots.iter();
                let dot = dots.position(|dot| dot.key == leaves.dot)?;
                let to = *place.get(end.node())?;
                let hands_value = nodes[from].dots[dot].place == DiagramDotPlace::Value;
                let entry = match end {
                    DiagramEnd::Node(_) if !hands_value => None,
                    DiagramEnd::Entry(_, entry) if hands_value => {
                        let mut entries = nodes[to].entries.iter();
                        Some(entries.position(|own| own.key == *entry)?)
                    }
                    _ => return None,
                };
                Some(Lead {
                    from,
                    dot,
                    to,
                    entry,
                    wire: index,
                    back: false,
                })
            })
            .collect();
        let starts: Vec<bool> = (nodes.iter())
            .map(|node| node.look == DiagramNodeLook::Start)
            .collect();
        mark_ways_back(&starts, &mut leads);
        Wiring { place, leads }
    }

    pub fn place(&self, key: &N) -> Option<usize> {
        self.place.get(key).copied()
    }

    /// The leads the diagram goes on by, without those that hand a value on.
    pub fn ways(&self) -> impl Iterator<Item = &Lead> {
        self.leads.iter().filter(|lead| lead.entry.is_none())
    }

    fn out_of(&self, node: usize) -> impl Iterator<Item = &Lead> {
        self.ways().filter(move |lead| lead.from == node)
    }

    fn into(&self, node: usize) -> impl Iterator<Item = &Lead> {
        self.ways().filter(move |lead| lead.to == node)
    }

    pub fn of_dot(&self, node: usize, dot: usize) -> impl Iterator<Item = &Lead> {
        let own = move |lead: &&Lead| lead.from == node && lead.dot == dot;
        self.leads.iter().filter(own)
    }

    pub fn of_entry(&self, node: usize, entry: usize) -> impl Iterator<Item = &Lead> {
        let own = move |lead: &&Lead| lead.to == node && lead.entry == Some(entry);
        self.leads.iter().filter(own)
    }

    /// The next wire, or the one before, of those that hand on the same value as `lead` or arrive
    /// where it does.
    pub fn beside(&self, lead: &Lead, before: bool) -> Option<&Lead> {
        let kin = |other: &&Lead| {
            let same_value = other.from == lead.from && other.dot == lead.dot;
            let same_entry = other.to == lead.to && other.entry == lead.entry;
            other.entry.is_some() && (same_value || same_entry)
        };
        if before {
            (self.leads.iter().filter(kin)).rfind(|other| other.wire < lead.wire)
        } else {
            (self.leads.iter().filter(kin)).find(|other| other.wire > lead.wire)
        }
    }

    pub fn passes_through(&self, node: usize) -> bool {
        self.way_through(node).is_some()
    }

    fn way_through(&self, node: usize) -> Option<usize> {
        let mut out = self.out_of(node);
        match (self.into(node).count(), out.next(), out.next()) {
            (1, Some(on), None) => Some(on.to),
            _ => None,
        }
    }

    pub fn joins_without<D: DiagramKey>(
        &self,
        nodes: &[DiagramNode<'_, N, D>],
        gone: &[usize],
    ) -> Vec<DiagramJoin<N, D>> {
        let cut = |lead: &&Lead| !gone.contains(&lead.from) && gone.contains(&lead.to);
        let joined = |lead: &Lead| {
            let mut to = lead.to;
            // Nodes that lead only to one another are never left.
            for _ in gone {
                to = self.way_through(to)?;
                if !gone.contains(&to) {
                    break;
                }
            }
            let joins = !gone.contains(&to) && to != lead.from;
            joins.then(|| DiagramJoin {
                from: nodes[lead.from].dot_of(lead.dot),
                to: DiagramEnd::Node(nodes[to].key.clone()),
            })
        };
        self.ways().filter(cut).filter_map(joined).collect()
    }
}

/// Marks every lead that returns to a node which had to be passed to get to it, from whichever
/// start. Where no start leads is judged by itself, from where nothing leads in, so it says nothing
/// of the rest.
fn mark_ways_back(starts: &[bool], leads: &mut [Lead]) {
    let count = starts.len();
    let ways = || leads.iter().filter(|lead| lead.entry.is_none());
    let mut next: Vec<Vec<usize>> = vec![Vec::new(); count];
    let mut led_into = vec![false; count];
    for lead in ways() {
        next[lead.from].push(lead.to);
        led_into[lead.to] = true;
    }
    let every = 0..count;
    let mut rounds: Vec<Vec<usize>> = vec![
        every.clone().filter(|node| starts[*node]).collect(),
        every.clone().filter(|node| !led_into[*node]).collect(),
    ];
    rounds.extend(every.map(|node| vec![node]));

    let mut graph: DiGraph<(), ()> = DiGraph::with_capacity(count + 1, leads.len() + count);
    let places: Vec<NodeIndex> = (0..count).map(|_| graph.add_node(())).collect();
    let root = graph.add_node(());
    let mut round_of: Vec<Option<usize>> = vec![None; count];
    for (round, mut open) in rounds.into_iter().enumerate() {
        open.retain(|node| round_of[*node].is_none());
        for first in &open {
            graph.add_edge(root, places[*first], ());
        }
        while let Some(node) = open.pop() {
            if round_of[node].is_none() {
                round_of[node] = Some(round);
                open.extend(&next[node]);
            }
        }
    }
    let together = |lead: &Lead| round_of[lead.from] == round_of[lead.to];
    for lead in ways().filter(|lead| together(lead)) {
        graph.add_edge(places[lead.from], places[lead.to], ());
    }
    let passed = simple_fast(&graph, root);
    for lead in leads.iter_mut().filter(|lead| lead.entry.is_none()) {
        lead.back = together(lead)
            && passed
                .dominators(places[lead.from])
                .is_some_and(|mut passed| passed.any(|node| node == places[lead.to]));
    }
}
