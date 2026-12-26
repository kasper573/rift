//! *Tidy up*: nodes in columns from left to right by how deep they lie, each on from the dot that
//! leads to it, and wires run through the room between them.

use std::collections::{BTreeMap, HashMap, HashSet};

use egui::{Pos2, Rangef, Rect, Vec2};
use petgraph::algo::astar;
use petgraph::graph::{EdgeIndex, NodeIndex, UnGraph};
use petgraph::visit::EdgeRef;

use super::HEAD;
use super::path::WirePath;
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

pub(super) struct TidyNode {
    pub size: Vec2,
    /// How far under the node's top each of its dots stands.
    pub dots: Vec<f32>,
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
    for lead in leads.iter().filter(|lead| !lead.back) {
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
/// by itself.
fn routed(nodes: &[TidyNode], rects: &[Rect], leads: &[Lead]) -> Vec<Vec<Pos2>> {
    let dot = |lead: &Lead| {
        let rect = rects[lead.from];
        Pos2::new(rect.right(), rect.top() + nodes[lead.from].dots[lead.dot])
    };
    let mut bends = vec![Vec::new(); leads.len()];
    let mut in_the_way: Vec<usize> = (0..leads.len())
        .filter(|index| {
            let lead = &leads[*index];
            let ahead = rects[lead.to].left() > rects[lead.from].right();
            let path = WirePath::new(dot(lead), rects[lead.from], rects[lead.to], &[]);
            !ahead || !clears(&path, rects, lead)
        })
        .collect();
    if in_the_way.is_empty() {
        return bends;
    }
    let far = |index: &usize| {
        let lead = &leads[*index];
        let across = rects[lead.to].center() - rects[lead.from].center();
        (lead.back, across.length().round() as i64)
    };
    in_the_way.sort_by_key(far);
    let dots: Vec<Pos2> = in_the_way.iter().map(|index| dot(&leads[*index])).collect();
    let mut lanes = Lanes::new(rects, &dots);
    for (index, dot) in in_the_way.into_iter().zip(dots) {
        bends[index] = lanes.lead(dot, rects[leads[index].to], leads[index].back);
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

impl Lanes {
    fn new(rects: &[Rect], dots: &[Pos2]) -> Lanes {
        let whole = rects.iter().copied().fold(Rect::NOTHING, Rect::union);
        let round = dots.len() as i32 + 1;
        let mut xs: Vec<f32> = Vec::new();
        let mut ys: Vec<f32> = dots.iter().map(|dot| dot.y).collect();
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
        let row = self.ys.partition_point(|y| *y < dot.y.round());
        let column = self.xs.partition_point(|x| *x < dot.x + CLEAR);
        if column == self.xs.len() || row == self.ys.len() {
            return Vec::new();
        }
        let start = self.places(column, row)[0];
        // The places a wire arrives from lead into one place more, which goes again once the way
        // is found, so that no other wire passes through it.
        let end = self.graph.add_node(());
        for (place, weight) in self.landings(target, back) {
            self.graph.add_edge(place, end, weight);
        }
        let (run, crossed) = (&self.run, &self.crossed);
        let found = astar(
            &self.graph,
            start,
            |place| place == end,
            |edge| {
                let long = *edge.weight();
                let shared = if run.contains(&edge.id()) {
                    SHARED
                } else {
                    1.0
                };
                let meets = crossed.contains(&edge.target()) || crossed.contains(&edge.source());
                long * shared + if meets { CROSSING } else { 0.0 }
            },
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
        for pair in way.windows(2) {
            self.run.extend(self.graph.find_edge(pair[0], pair[1]));
        }
        for place in way {
            let first = place.index() / 2 * 2;
            self.crossed
                .extend([NodeIndex::new(first), NodeIndex::new(first + 1)]);
        }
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
