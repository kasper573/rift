//! *Tidy up*: nodes in columns from left to right by how deep they lie, each on from the dot that
//! leads to it, and wires run through the room between them.

use std::collections::{BTreeMap, HashMap, HashSet};

use egui::{Pos2, Rangef, Rect, Vec2};
use petgraph::algo::astar;
use petgraph::graph::{EdgeIndex, EdgeReference, NodeIndex, UnGraph};
use petgraph::visit::EdgeRef;

use super::HEAD;
use super::path::{Arrival, WirePath};
use super::wiring::Lead;

const COLUMN_GAP: f32 = 80.0;
const ROW_GAP: f32 = 40.0;
const CLEAR: f32 = 10.0;
const LANE: f32 = 10.0;
/// What each turn of a wire weighs, as the length of a longer way without it.
const TURN: f32 = 60.0;
const CROSSING: f32 = 25.0;
/// How many times its length a stretch weighs that another wire runs along.
const SHARED: f32 = 12.0;
/// What arriving at another side weighs than the one a wire of its kind is looked for at: the left
/// for one that goes on, the top or the foot for one that leads back.
const UNLIKELY_SIDE: f32 = 120.0;
/// How many times its length the way back along a trunk weighs where a branch leaves it, so that it
/// leaves where that is short but not far beyond what it leads to.
const TRUNK: f32 = 0.1;

pub(super) struct TidyNode {
    pub size: Vec2,
    /// How far under the node's top each of its dots stands.
    pub dots: Vec<f32>,
    /// How far under the node's top each value it reads arrives.
    pub entries: Vec<f32>,
}

pub(super) fn tidy(nodes: &[TidyNode], leads: &[Lead]) -> (Vec<Pos2>, Vec<Vec<Pos2>>) {
    let at = arranged(nodes, leads);
    let rects: Vec<Rect> = (at.iter().zip(nodes))
        .map(|(at, node)| Rect::from_min_size(*at, node.size))
        .collect();
    let bends = routed(nodes, &rects, leads);
    (at, bends)
}

fn arranged(nodes: &[TidyNode], leads: &[Lead]) -> Vec<Pos2> {
    let on = leading_on(nodes.len(), leads);
    let depths = depths(nodes.len(), &on);
    let mut children: Vec<Vec<&Lead>> = vec![Vec::new(); nodes.len()];
    let mut hung = vec![false; nodes.len()];
    let mut in_order = on.clone();
    in_order.sort_by_key(|lead| (lead.from, lead.dot));
    for lead in in_order {
        if depths[lead.from] + 1 == depths[lead.to] && !hung[lead.to] {
            hung[lead.to] = true;
            children[lead.from].push(lead);
        }
    }

    let mut widths: BTreeMap<usize, f32> = BTreeMap::new();
    for (node, depth) in nodes.iter().zip(&depths) {
        let width = widths.entry(*depth).or_default();
        *width = width.max(node.size.x);
    }
    let mut lefts = HashMap::new();
    let mut left = 0.0;
    for (depth, width) in widths {
        lefts.insert(depth, left);
        left += width + COLUMN_GAP;
    }

    let mut all = Branch::default();
    for root in (0..nodes.len()).filter(|node| !hung[*node]) {
        all.put_under(Branch::from(root, nodes, &children, &depths), 0.0);
    }
    let mut at = vec![Pos2::ZERO; nodes.len()];
    for (node, top) in all.tops {
        at[node] = Pos2::new(lefts[&depths[node]], top).round();
    }
    at
}

/// The leads that go deeper, without any that would close a circle of them.
fn leading_on(count: usize, leads: &[Lead]) -> Vec<&Lead> {
    let mut on: Vec<&Lead> = Vec::new();
    for lead in leads
        .iter()
        .filter(|lead| !lead.back && lead.entry.is_none())
    {
        let mut reached = vec![false; count];
        let mut open = vec![lead.to];
        while let Some(node) = open.pop() {
            if !std::mem::replace(&mut reached[node], true) {
                open.extend(on.iter().filter(|on| on.from == node).map(|on| on.to));
            }
        }
        if !reached[lead.from] {
            on.push(lead);
        }
    }
    on
}

fn depths(count: usize, on: &[&Lead]) -> Vec<usize> {
    let mut depths = vec![0; count];
    // The longest way passes each node once, so this many rounds settle every depth.
    for _ in 0..count {
        let mut settled = true;
        for lead in on {
            let depth = depths[lead.from] + 1;
            if depths[lead.to] < depth {
                depths[lead.to] = depth;
                settled = false;
            }
        }
        if settled {
            break;
        }
    }
    depths
}

/// A node with all that hangs from it, laid out from its top.
#[derive(Default)]
struct Branch {
    tops: Vec<(usize, f32)>,
    /// How far up and down it reaches in each column.
    reach: BTreeMap<usize, Rangef>,
}

impl Branch {
    fn from(node: usize, nodes: &[TidyNode], children: &[Vec<&Lead>], depths: &[usize]) -> Branch {
        let mut below = Branch::default();
        for lead in &children[node] {
            let level = nodes[node].dots[lead.dot] - HEAD;
            below.put_under(Branch::from(lead.to, nodes, children, depths), level);
        }
        below.tops.push((node, 0.0));
        let own = Rangef::new(0.0, nodes[node].size.y);
        below.reach.insert(depths[node], own);
        below
    }

    fn put_under(&mut self, other: Branch, level: f32) {
        let room = |(depth, reach): (&usize, &Rangef)| {
            let above = self.reach.get(depth)?;
            Some(above.max + ROW_GAP - reach.min)
        };
        let down = other.reach.iter().filter_map(room).fold(level, f32::max);
        let moved = other.tops.into_iter().map(|(node, top)| (node, top + down));
        self.tops.extend(moved);
        for (depth, reach) in other.reach {
            let reach = Rangef::new(reach.min + down, reach.max + down);
            self.reach
                .entry(depth)
                .and_modify(|own| {
                    *own = Rangef::new(own.min.min(reach.min), own.max.max(reach.max));
                })
                .or_insert(reach);
        }
    }
}

/// The bends that lead each wire round the nodes in its way: none for one that is clear of them
/// by itself. The wires of one value are one trunk that branches off to each of its readers.
fn routed(nodes: &[TidyNode], rects: &[Rect], leads: &[Lead]) -> Vec<Vec<Pos2>> {
    let dot = |lead: &Lead| {
        let rect = rects[lead.from];
        Pos2::new(rect.right(), rect.top() + nodes[lead.from].dots[lead.dot])
    };
    let arrival = |lead: &Lead| {
        let node = rects[lead.to];
        let level = |entry: usize| node.top() + nodes[lead.to].entries[entry];
        Arrival {
            node,
            entry: lead.entry.map(level),
        }
    };
    let far = |index: &usize| {
        let lead = &leads[*index];
        let across = rects[lead.to].center() - rects[lead.from].center();
        (lead.back, across.length().round() as i64)
    };
    let mut bends = vec![Vec::new(); leads.len()];
    let (mut in_the_way, clear): (Vec<usize>, Vec<usize>) = (0..leads.len()).partition(|index| {
        let lead = &leads[*index];
        let gap = rects[lead.to].left() - rects[lead.from].right();
        let near = gap > 0.0 && (lead.entry.is_none() || gap < 2.0 * COLUMN_GAP);
        let path = WirePath::new(dot(lead), rects[lead.from], arrival(lead), &[]);
        !near || !clears(&path, rects, lead)
    });
    if in_the_way.is_empty() {
        return bends;
    }
    in_the_way.sort_by_key(far);
    let mut lines = Vec::new();
    for lead in in_the_way.iter().map(|index| &leads[*index]) {
        lines.extend([dot(lead).y, arrival(lead).left().y]);
    }
    let mut lanes = Lanes::new(rects, &lines);
    for index in clear {
        let lead = &leads[index];
        lanes.keep_free(dot(lead), arrival(lead).left());
    }
    let (values, ways): (Vec<usize>, Vec<usize>) =
        (in_the_way.into_iter()).partition(|index| leads[*index].entry.is_some());
    for index in ways {
        let lead = &leads[index];
        bends[index] = lanes.lead(dot(lead), rects[lead.to], lead.back);
    }
    let mut of_dots: BTreeMap<(usize, usize), Vec<usize>> = BTreeMap::new();
    for index in values {
        let lead = &leads[index];
        of_dots
            .entry((lead.from, lead.dot))
            .or_default()
            .push(index);
    }
    for readers in of_dots.into_values() {
        let ends: Vec<Pos2> = (readers.iter())
            .map(|index| arrival(&leads[*index]).left())
            .collect();
        let branches = lanes.branched(dot(&leads[readers[0]]), &ends);
        for (index, branch) in readers.into_iter().zip(branches) {
            bends[index] = branch;
        }
    }
    bends
}

fn clears(path: &WirePath, rects: &[Rect], lead: &Lead) -> bool {
    path.points.windows(2).all(|pair| {
        rects.iter().enumerate().all(|(index, rect)| {
            let own = index == lead.from || index == lead.to;
            let kept = rect.expand(if own { -1.0 } else { CLEAR / 2.0 });
            !crosses(kept, pair[0], pair[1])
        })
    })
}

fn crosses(rect: Rect, from: Pos2, to: Pos2) -> bool {
    let along = to - from;
    let (mut enters, mut leaves) = (0.0_f32, 1.0_f32);
    for (start, step, span) in [
        (from.x, along.x, rect.x_range()),
        (from.y, along.y, rect.y_range()),
    ] {
        if step.abs() < f32::EPSILON {
            if !span.contains(start) {
                return false;
            }
        } else {
            let (a, b) = ((span.min - start) / step, (span.max - start) / step);
            enters = enters.max(a.min(b));
            leaves = leaves.min(a.max(b));
        }
    }
    enters <= leaves
}

/// The lines wires may run along between the nodes, as a graph: at each crossing of two lines one
/// place for a wire running across and one for a wire running down, a turn between them.
struct Lanes {
    xs: Vec<f32>,
    ys: Vec<f32>,
    graph: UnGraph<(), f32>,
    run: HashSet<EdgeIndex>,
    crossed: HashSet<NodeIndex>,
}

/// A place on the wires of one value: the place before it, and how far it is from their dot.
#[derive(Default)]
struct Trunk {
    before: Option<NodeIndex>,
    far: f32,
}

impl Lanes {
    /// The lanes round `rects`, and those level with `lines`.
    fn new(rects: &[Rect], lines: &[f32]) -> Lanes {
        let whole = rects.iter().copied().fold(Rect::NOTHING, Rect::union);
        let round = lines.len() as i32 / 2 + 1;
        let mut xs: Vec<f32> = Vec::new();
        let mut ys: Vec<f32> = lines.to_vec();
        for lane in 1..=round {
            let out = CLEAR + LANE * lane as f32;
            xs.extend([whole.left() - out, whole.right() + out]);
            ys.extend([whole.top() - out, whole.bottom() + out]);
        }
        let mut lefts: Vec<f32> = rects.iter().map(Rect::left).collect();
        lefts.sort_by(f32::total_cmp);
        lefts.dedup();
        for left in lefts.iter().skip(1) {
            let lanes = ((COLUMN_GAP - 2.0 * CLEAR) / LANE) as i32;
            xs.extend((0..=lanes).map(|lane| left - CLEAR - LANE * lane as f32));
        }
        for rect in rects {
            ys.extend([
                rect.top() + HEAD,
                rect.top() - CLEAR,
                rect.top() - CLEAR - LANE,
                rect.bottom() + CLEAR,
                rect.bottom() + CLEAR + LANE,
            ]);
            let landings = (rect.width() / (4.0 * LANE)) as i32;
            xs.extend((1..landings).map(|lane| rect.left() + 4.0 * LANE * lane as f32));
        }
        for lines in [&mut xs, &mut ys] {
            for line in lines.iter_mut() {
                *line = line.round();
            }
            lines.sort_by(f32::total_cmp);
            lines.dedup();
        }

        let kept: Vec<Rect> = rects.iter().map(|rect| rect.expand(CLEAR - 1.0)).collect();
        let open = |from: Pos2, to: Pos2| {
            let stretch = Rect::from_two_pos(from, to);
            !kept.iter().any(|rect| rect.intersects(stretch))
        };
        let mut lanes = Lanes {
            graph: UnGraph::with_capacity(2 * xs.len() * ys.len() + 2, 0),
            xs,
            ys,
            run: HashSet::new(),
            crossed: HashSet::new(),
        };
        for _ in 0..2 * lanes.xs.len() * lanes.ys.len() {
            lanes.graph.add_node(());
        }
        for row in 0..lanes.ys.len() {
            for column in 0..lanes.xs.len() {
                let here = lanes.point(column, row);
                if !open(here, here) {
                    continue;
                }
                let [across, down] = lanes.places(column, row);
                lanes.graph.add_edge(across, down, TURN);
                if column + 1 < lanes.xs.len() && open(here, lanes.point(column + 1, row)) {
                    let on = lanes.places(column + 1, row)[0];
                    let long = lanes.xs[column + 1] - here.x;
                    lanes.graph.add_edge(across, on, long);
                }
                if row + 1 < lanes.ys.len() && open(here, lanes.point(column, row + 1)) {
                    let on = lanes.places(column, row + 1)[1];
                    let long = lanes.ys[row + 1] - here.y;
                    lanes.graph.add_edge(down, on, long);
                }
            }
        }
        lanes
    }

    fn point(&self, column: usize, row: usize) -> Pos2 {
        Pos2::new(self.xs[column], self.ys[row])
    }

    fn places(&self, column: usize, row: usize) -> [NodeIndex; 2] {
        let first = 2 * (row * self.xs.len() + column);
        [NodeIndex::new(first), NodeIndex::new(first + 1)]
    }

    fn point_of(&self, place: NodeIndex) -> Pos2 {
        let crossing = place.index() / 2;
        self.point(crossing % self.xs.len(), crossing / self.xs.len())
    }

    fn lead(&mut self, dot: Pos2, target: Rect, back: bool) -> Vec<Pos2> {
        let Some(start) = self.leaving(dot) else {
            return Vec::new();
        };
        // The places a wire arrives from lead into one place more, which goes again once the way
        // is found, so that no other wire passes through it.
        let end = self.graph.add_node(());
        for (place, weight) in self.landings(target, back) {
            self.graph.add_edge(place, end, weight);
        }
        let found = astar(
            &self.graph,
            start,
            |place| place == end,
            |edge| self.weight(edge),
            |place| {
                if place == end {
                    0.0
                } else {
                    let left = target.distance_to_pos(self.point_of(place));
                    (left - CLEAR - LANE).max(0.0)
                }
            },
        );
        self.graph.remove_node(end);
        let Some((_, way)) = found else {
            return Vec::new();
        };
        let way = &way[..way.len() - 1];
        self.take(way);
        self.turns(way)
    }

    /// The bends of the wires from `dot` to each of `ends`, all of which arrive from the left: each
    /// leaves the ones before it where that is shortest.
    fn branched(&mut self, dot: Pos2, ends: &[Pos2]) -> Vec<Vec<Pos2>> {
        let Some(root) = self.leaving(dot) else {
            return vec![Vec::new(); ends.len()];
        };
        let mut trunk: BTreeMap<NodeIndex, Trunk> = BTreeMap::new();
        trunk.insert(root, Trunk::default());
        let mut reach = Rect::from_pos(self.point_of(root));
        let mut ways = Vec::new();
        for end in ends {
            let way = self.branch(*end, &trunk, reach);
            for pair in way.windows(2) {
                let long = self.point_of(pair[0]).distance(self.point_of(pair[1]));
                let far = trunk[&pair[0]].far + long;
                reach.extend_with(self.point_of(pair[1]));
                trunk.entry(pair[1]).or_insert(Trunk {
                    before: Some(pair[0]),
                    far,
                });
            }
            ways.push(way);
        }
        let bends = ways.iter().map(|way| self.turns(way)).collect();
        for way in &ways {
            self.take(way);
        }
        bends
    }

    /// The way along the trunk and off it to `end`, looked for from there.
    fn branch(
        &mut self,
        end: Pos2,
        trunk: &BTreeMap<NodeIndex, Trunk>,
        reach: Rect,
    ) -> Vec<NodeIndex> {
        let row = self.ys.partition_point(|y| *y < end.y.round());
        let column = self.xs.partition_point(|x| *x <= end.x - CLEAR);
        let Some(column) = column.checked_sub(1) else {
            return Vec::new();
        };
        let start = self.places(column, row)[0];
        let any = self.graph.add_node(());
        for (place, Trunk { far, .. }) in trunk {
            self.graph.add_edge(*place, any, far * TRUNK);
        }
        let found = astar(
            &self.graph,
            start,
            |place| place == any,
            |edge| {
                if edge.target() == any {
                    *edge.weight()
                } else {
                    self.weight(edge)
                }
            },
            |place| {
                if place == any {
                    0.0
                } else {
                    reach.distance_to_pos(self.point_of(place))
                }
            },
        );
        self.graph.remove_node(any);
        let Some((_, mut way)) = found else {
            return Vec::new();
        };
        way.pop();
        let mut leaves = way.last().copied();
        while let Some(before) = leaves.and_then(|place| trunk[&place].before) {
            way.push(before);
            leaves = Some(before);
        }
        way.reverse();
        way
    }

    /// The place a wire is at once it has left `dot`.
    fn leaving(&self, dot: Pos2) -> Option<NodeIndex> {
        let row = self.ys.partition_point(|y| *y < dot.y.round());
        let column = self.xs.partition_point(|x| *x < dot.x + CLEAR);
        let there = column < self.xs.len() && row < self.ys.len();
        there.then(|| self.places(column, row)[0])
    }

    fn weight(&self, edge: EdgeReference<'_, f32>) -> f32 {
        let shared = if self.run.contains(&edge.id()) {
            SHARED
        } else {
            1.0
        };
        let ends = [edge.source(), edge.target()];
        let meets = ends.iter().any(|end| self.crossed.contains(end));
        edge.weight() * shared + if meets { CROSSING } else { 0.0 }
    }

    /// Keeps later wires from running where one goes `from` a dot straight `to` where it leads.
    fn keep_free(&mut self, from: Pos2, to: Pos2) {
        if from.y.round() != to.y.round() {
            return;
        }
        let row = self.ys.partition_point(|y| *y < from.y.round());
        if self.ys.get(row) != Some(&from.y.round()) {
            return;
        }
        let columns = (0..self.xs.len()).filter(|column| {
            let x = self.xs[*column];
            from.x < x && x < to.x
        });
        let way: Vec<NodeIndex> = columns.map(|column| self.places(column, row)[0]).collect();
        self.take(&way);
    }

    fn take(&mut self, way: &[NodeIndex]) {
        for pair in way.windows(2) {
            self.run.extend(self.graph.find_edge(pair[0], pair[1]));
        }
        for place in way {
            let first = place.index() / 2 * 2;
            self.crossed
                .extend([NodeIndex::new(first), NodeIndex::new(first + 1)]);
        }
    }

    fn turns(&self, way: &[NodeIndex]) -> Vec<Pos2> {
        let turned = way.windows(2).filter(|pair| {
            let same = |place: NodeIndex| place.index() / 2;
            same(pair[0]) == same(pair[1])
        });
        turned.map(|pair| self.point_of(pair[0])).collect()
    }

    /// The places a wire comes to `target` from, level with its head at its left and plumb with its
    /// top and its foot, and what coming from each weighs.
    fn landings(&self, target: Rect, back: bool) -> Vec<(NodeIndex, f32)> {
        let nearest_under = |lines: &[f32], most: f32| {
            let after = lines.partition_point(|line| *line <= most);
            after.checked_sub(1)
        };
        let (side, ends) = if back {
            (UNLIKELY_SIDE, 0.0)
        } else {
            (0.0, UNLIKELY_SIDE)
        };
        let mut landings = Vec::new();
        let head = (self.ys).partition_point(|y| *y < (target.top() + HEAD).round());
        if let Some(column) = nearest_under(&self.xs, target.left() - CLEAR) {
            landings.push((self.places(column, head)[0], side));
        }
        let above = nearest_under(&self.ys, target.top() - CLEAR);
        let below = Some(self.ys.partition_point(|y| *y < target.bottom() + CLEAR));
        for column in 0..self.xs.len() {
            let x = self.xs[column];
            if x < target.left() + 2.0 * LANE || x > target.right() - 2.0 * LANE {
                continue;
            }
            for row in [above, below].into_iter().flatten() {
                landings.push((self.places(column, row)[1], ends));
            }
        }
        landings
    }
}
