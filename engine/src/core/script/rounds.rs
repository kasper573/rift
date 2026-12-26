//! How repeats go round: the steps a round of each goes by, and the most steps a flow takes before
//! it pauses, which the counts of its repeats bound.

use std::collections::VecDeque;

use petgraph::algo::kosaraju_scc;
use petgraph::graph::{DiGraph, NodeIndex};

use super::compile::{Step, StepIndex};
use super::node::MAX_STEPS;

/// The steps of a script by what leads to what.
#[derive(Clone, Copy)]
pub(super) struct Ways<'s> {
    pub(super) steps: &'s [Step],
    pub(super) successors: &'s [Vec<StepIndex>],
    /// Whether a flow pauses at each step.
    pub(super) pauses: &'s [bool],
}

/// The steps a flow in a round of the repeat at `repeat` may stand at, in order, where the script
/// begins at `entries`: those that lead from `each` back to it.
///
/// What a flow also comes to before the repeat is none of them where it leads there through a pause,
/// so coming back by it begins the count anew. Where that is the only way round it is one of them, as
/// the repeat would never be done otherwise, and so is what leads there without a pause, as that
/// would go round for ever.
pub(super) fn round_of(
    ways: Ways,
    entries: &[StepIndex],
    repeat: StepIndex,
    each: StepIndex,
) -> Vec<StepIndex> {
    let mut predecessors = vec![Vec::new(); ways.steps.len()];
    for (step, successors) in ways.successors.iter().enumerate() {
        for next in successors {
            predecessors[next.0].push(StepIndex(step));
        }
    }
    let elsewhere = |step: StepIndex| step != repeat;
    let into = &predecessors[repeat.0];
    let before = reached(entries, ways.successors, elsewhere);
    let comes_back = reached(into, &predecessors, elsewhere);
    let paused: Vec<StepIndex> = every(ways.steps)
        .filter(|step| comes_back[step.0] && ways.pauses[step.0])
        .collect();
    let by_a_pause = reached(&paused, &predecessors, elsewhere);
    let round = |through: &dyn Fn(StepIndex) -> bool| {
        let on = reached(&[each], ways.successors, through);
        let back = reached(into, &predecessors, through);
        let round = every(ways.steps).filter(|step| on[step.0] && back[step.0]);
        round.collect::<Vec<_>>()
    };
    let after_it = round(&|step| elsewhere(step) && !(before[step.0] && by_a_pause[step.0]));
    if after_it.is_empty() {
        round(&elsewhere)
    } else {
        after_it
    }
}

/// Why a flow might hold up the game: it goes on too long without a pause.
pub(super) enum Unpaced {
    /// It goes round these steps, from the last back to the first, for ever.
    ForEver(Vec<StepIndex>),
    /// It takes so many steps on from the step.
    TooLong(StepIndex, usize),
}

/// The most steps a flow takes from one of `starts` until it pauses or ends.
pub(super) fn busiest(ways: Ways, starts: &[StepIndex]) -> Result<usize, Unpaced> {
    let flowing = reached(starts, ways.successors, |step| !ways.pauses[step.0]);
    let flowing: Vec<StepIndex> = every(ways.steps).filter(|step| flowing[step.0]).collect();
    let mut walk = Walk {
        ways,
        counting: Vec::new(),
        longest: vec![Longest::default(); ways.steps.len()],
    };
    walk.settle(&flowing)?;
    let longest = starts.iter().map(|start| walk.on(Some(*start)).to_stop);
    Ok(longest.max().unwrap_or(0))
}

struct Walk<'s> {
    ways: Ways<'s>,
    /// The repeats whose rounds are looked at, the outermost first.
    counting: Vec<StepIndex>,
    /// What is known of each step so far.
    longest: Vec<Longest>,
}

/// The most steps a flow takes on from a step with no pause among them.
#[derive(Clone, Default)]
struct Longest {
    /// Until it pauses or ends.
    to_stop: usize,
    /// Until it is back at each of the repeats whose rounds are looked at, where it comes back.
    back: Vec<Option<usize>>,
}

impl Longest {
    /// The longer of each way on.
    fn or(mut self, other: Longest) -> Longest {
        self.to_stop = self.to_stop.max(other.to_stop);
        if self.back.len() < other.back.len() {
            self.back.resize(other.back.len(), None);
        }
        for (known, other) in self.back.iter_mut().zip(other.back) {
            *known = (*known).max(other);
        }
        self
    }

    fn after(mut self, steps: usize) -> Longest {
        self.to_stop += steps;
        self.back
            .iter_mut()
            .flatten()
            .for_each(|back| *back += steps);
        self
    }

    /// Takes out the way back to the innermost of `repeats` repeats.
    fn take_back(&mut self, repeats: usize) -> Option<usize> {
        self.back.get_mut(repeats - 1).and_then(Option::take)
    }
}

impl Walk<'_> {
    /// Works out the longest way on from each of `steps`, from what those they lead to elsewhere
    /// have.
    fn settle(&mut self, steps: &[StepIndex]) -> Result<(), Unpaced> {
        for ring in rings(steps, self.ways.successors) {
            match ring[..] {
                [step] if !self.ways.successors[step.0].contains(&step) => {
                    let taken = match &self.ways.steps[step.0] {
                        Step::RunPart { callee, .. } => 1 + callee.busiest,
                        _ => 1,
                    };
                    let nexts = self.ways.successors[step.0].iter();
                    let on = nexts
                        .map(|next| self.on(Some(*next)))
                        .fold(Longest::default(), Longest::or);
                    self.keep(step, on.after(taken))?;
                }
                _ => self.settle_ring(&ring)?,
            }
        }
        Ok(())
    }

    /// Works out the longest way on from each step of `ring`, which all lead round to each other: a
    /// repeat among them that counts every way round bounds it.
    fn settle_ring(&mut self, ring: &[StepIndex]) -> Result<(), Unpaced> {
        let counts = ring.iter().find_map(|step| {
            let Step::Repeat {
                at_most,
                each,
                then,
                round,
                ..
            } = &self.ways.steps[step.0]
            else {
                return None;
            };
            let holds = |other: &StepIndex| other == step || round.binary_search(other).is_ok();
            let is_left = then.is_none_or(|then| !ring.contains(&then));
            (is_left && ring.iter().all(holds)).then_some((*step, *at_most, *each, *then))
        });
        let Some((repeat, at_most, each, then)) = counts else {
            return Err(Unpaced::ForEver(self.uncounted(ring)));
        };
        let rest: Vec<StepIndex> = ring
            .iter()
            .copied()
            .filter(|step| *step != repeat)
            .collect();
        self.counting.push(repeat);
        self.settle(&rest)?;
        let repeats = self.counting.len();
        let mut round = self.on(each);
        let after = self.on(then);
        self.counting.pop();
        let rounds = round
            .take_back(repeats)
            .map_or(0, |steps| at_most as usize * (1 + steps));
        let all = round.or(after).after(rounds + 1);
        for step in rest {
            let mut longest = std::mem::take(&mut self.longest[step.0]);
            if let Some(steps) = longest.take_back(repeats) {
                longest = longest.or(all.clone().after(steps));
            }
            self.keep(step, longest)?;
        }
        self.keep(repeat, all)
    }

    fn keep(&mut self, step: StepIndex, longest: Longest) -> Result<(), Unpaced> {
        if longest.to_stop > MAX_STEPS {
            return Err(Unpaced::TooLong(step, longest.to_stop));
        }
        self.longest[step.0] = longest;
        Ok(())
    }

    /// The longest way on by a way that leads to `next`.
    fn on(&self, next: Option<StepIndex>) -> Longest {
        let Some(next) = next else {
            return Longest::default();
        };
        if self.ways.pauses[next.0] {
            return Longest {
                to_stop: 1,
                back: Vec::new(),
            };
        }
        if let Some(depth) = self.counting.iter().position(|repeat| *repeat == next) {
            let mut back = vec![None; depth + 1];
            back[depth] = Some(0);
            return Longest { to_stop: 0, back };
        }
        self.longest[next.0].clone()
    }

    /// A way round some steps of `ring` that no repeat counts.
    fn uncounted(&self, ring: &[StepIndex]) -> Vec<StepIndex> {
        let mut round: Vec<Vec<StepIndex>> = ring
            .iter()
            .filter_map(|step| shortest_round(*step, ring, self.ways.successors))
            .collect();
        let uncounted = round.iter().position(|round| !self.is_counted(round));
        round.swap_remove(uncounted.unwrap_or(0))
    }

    /// Whether a repeat counts how often a flow goes round `way`.
    fn is_counted(&self, way: &[StepIndex]) -> bool {
        way.iter().enumerate().any(|(at, step)| {
            let next = way[(at + 1) % way.len()];
            match &self.ways.steps[step.0] {
                Step::Repeat {
                    each, then, round, ..
                } => {
                    *each == Some(next)
                        && *then != Some(next)
                        && way
                            .iter()
                            .all(|other| other == step || round.binary_search(other).is_ok())
                }
                _ => false,
            }
        })
    }
}

fn every(steps: &[Step]) -> impl Iterator<Item = StepIndex> {
    (0..steps.len()).map(StepIndex)
}

/// Which steps are come to from `starts`, those among them, along `leads` and only `through` some.
fn reached(
    starts: &[StepIndex],
    leads: &[Vec<StepIndex>],
    through: impl Fn(StepIndex) -> bool,
) -> Vec<bool> {
    let mut reached = vec![false; leads.len()];
    let mut coming = starts.to_vec();
    while let Some(step) = coming.pop() {
        if through(step) && !std::mem::replace(&mut reached[step.0], true) {
            coming.extend(&leads[step.0]);
        }
    }
    reached
}

/// `steps` in rings of those that lead round to each other, most of them alone in theirs, each ring
/// after those it leads to.
fn rings(steps: &[StepIndex], successors: &[Vec<StepIndex>]) -> Vec<Vec<StepIndex>> {
    let mut graph = DiGraph::<StepIndex, ()>::with_capacity(steps.len(), steps.len());
    let mut nodes: Vec<Option<NodeIndex>> = vec![None; successors.len()];
    for step in steps {
        nodes[step.0] = Some(graph.add_node(*step));
    }
    for step in steps {
        for next in &successors[step.0] {
            if let (Some(from), Some(to)) = (nodes[step.0], nodes[next.0]) {
                graph.add_edge(from, to, ());
            }
        }
    }
    let rings = kosaraju_scc(&graph).into_iter();
    rings
        .map(|ring| {
            let mut ring: Vec<StepIndex> = ring.into_iter().map(|node| graph[node]).collect();
            ring.sort_unstable();
            ring
        })
        .collect()
}

/// The shortest way from `step` back to it by the steps of `ring`.
fn shortest_round(
    step: StepIndex,
    ring: &[StepIndex],
    successors: &[Vec<StepIndex>],
) -> Option<Vec<StepIndex>> {
    let mut came_by: Vec<Option<StepIndex>> = vec![None; successors.len()];
    let mut coming = VecDeque::from([step]);
    while let Some(at) = coming.pop_front() {
        for next in &successors[at.0] {
            if *next == step {
                let mut way = vec![at];
                while let Some(before) = came_by[way[way.len() - 1].0] {
                    way.push(before);
                }
                way.reverse();
                return Some(way);
            }
            if came_by[next.0].is_none() && ring.binary_search(next).is_ok() {
                came_by[next.0] = Some(at);
                coming.push_back(*next);
            }
        }
    }
    None
}
