//! What leads to what in a diagram, by the places of its nodes in the caller's list.

use std::collections::HashMap;

use petgraph::algo::dominators::simple_fast;
use petgraph::graph::{DiGraph, NodeIndex};

use super::{DiagramJoin, DiagramKey, DiagramNode, DiagramNodeLook, DiagramWire};

/// A wire between two nodes that are both there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Lead {
    pub from: usize,
    pub dot: usize,
    pub to: usize,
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
                let from = *place.get(&wire.from.node)?;
                let dots = &nodes[from].dots;
                Some(Lead {
                    from,
                    dot: dots.iter().position(|dot| dot.key == wire.from.dot)?,
                    to: *place.get(&wire.to)?,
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

    pub fn out_of(&self, node: usize) -> impl Iterator<Item = &Lead> {
        self.leads.iter().filter(move |lead| lead.from == node)
    }

    pub fn into(&self, node: usize) -> impl Iterator<Item = &Lead> {
        self.leads.iter().filter(move |lead| lead.to == node)
    }

    pub fn of_dot(&self, node: usize, dot: usize) -> Option<&Lead> {
        self.out_of(node).find(|lead| lead.dot == dot)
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
                to: nodes[to].key.clone(),
            })
        };
        self.leads.iter().filter(cut).filter_map(joined).collect()
    }
}

/// Marks every lead that returns to a node which had to be passed to get to it, from whichever
/// start. Where no start leads is judged by itself, from where nothing leads in, so it says nothing
/// of the rest.
fn mark_ways_back(starts: &[bool], leads: &mut [Lead]) {
    let count = starts.len();
    let mut next: Vec<Vec<usize>> = vec![Vec::new(); count];
    let mut led_into = vec![false; count];
    for lead in leads.iter() {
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
    for lead in leads.iter().filter(|lead| together(lead)) {
        graph.add_edge(places[lead.from], places[lead.to], ());
    }
    let passed = simple_fast(&graph, root);
    for lead in leads {
        lead.back = together(lead)
            && passed
                .dominators(places[lead.from])
                .is_some_and(|mut passed| passed.any(|node| node == places[lead.to]));
    }
}
