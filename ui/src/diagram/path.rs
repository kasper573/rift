//! The way a wire takes from its dot to the node it leads to.

use egui::{Pos2, Rect, Vec2};

use super::HEAD;

/// How far a wire runs on from its dot before it first turns.
const STUB: f32 = 16.0;
/// How far from a node a wire of no bends passes it.
const BERTH: f32 = 18.0;
/// The least room ahead of a dot that a wire of no bends crosses in one sweep.
const AHEAD: f32 = 10.0;
/// How far from a node's corners a wire arrives at its top or its foot.
const CORNER: f32 = 12.0;
const SWEEP_STEPS: usize = 20;
const TRUE: f32 = 0.5;

pub(super) struct WirePath {
    pub points: Vec<Pos2>,
    /// Where it turns: its bends, or the turns it takes by itself while it has none.
    pub corners: Vec<Pos2>,
}

impl WirePath {
    pub fn new(dot: Pos2, source: Rect, target: Rect, bends: &[Pos2]) -> WirePath {
        if bends.is_empty() && target.left() >= dot.x + AHEAD {
            return WirePath {
                points: sweep(dot, Pos2::new(target.left(), target.top() + HEAD)),
                corners: Vec::new(),
            };
        }
        let corners = if bends.is_empty() {
            around(dot, source, target)
        } else {
            squared(dot, target, bends)
        };
        let last = corners.last().copied().unwrap_or(dot);
        let mut points = vec![dot];
        points.extend(&corners);
        points.push(arrival(last, target));
        WirePath { points, corners }
    }

    pub fn nearest(&self, from: Pos2) -> (f32, usize) {
        let stretches = self.points.windows(2).enumerate();
        stretches
            .map(|(index, pair)| (off_stretch(from, pair[0], pair[1]), index))
            .min_by(|(a, _), (b, _)| a.total_cmp(b))
            .unwrap_or((f32::INFINITY, 0))
    }

    pub fn middle(&self) -> Pos2 {
        let longest =
            |a: &&[Pos2], b: &&[Pos2]| a[0].distance(a[1]).total_cmp(&b[0].distance(b[1]));
        let stretch = self.points.windows(2).max_by(longest);
        stretch.map_or(Pos2::ZERO, |pair| pair[0].lerp(pair[1], 0.5))
    }
}

pub(super) fn off_stretch(point: Pos2, from: Pos2, to: Pos2) -> f32 {
    let along = to - from;
    let share = ((point - from).dot(along) / along.length_sq().max(f32::EPSILON)).clamp(0.0, 1.0);
    point.distance(from + along * share)
}

/// `bends` without those that no longer bend the wire: each on the line between the two beside it.
pub(super) fn straightened(dot: Pos2, target: Rect, bends: &[Pos2]) -> Vec<Pos2> {
    const FLAT: f32 = 3.0;
    let end = arrival(bends.last().copied().unwrap_or(dot), target);
    let mut kept: Vec<Pos2> = Vec::new();
    for (index, bend) in bends.iter().enumerate() {
        let before = kept.last().copied().unwrap_or(dot);
        let after = bends.get(index + 1).copied().unwrap_or(end);
        if off_stretch(*bend, before, after) > FLAT {
            kept.push(bend.round());
        }
    }
    kept
}

/// Where a wire coming from `from` arrives: at the side of `target` that it comes from, the left
/// one level with the node's head.
pub(super) fn arrival(from: Pos2, target: Rect) -> Pos2 {
    let head = target.top() + HEAD;
    if from.x < target.left() {
        return Pos2::new(target.left(), head);
    }
    let x = from
        .x
        .clamp(target.left() + CORNER, target.right() - CORNER);
    if from.y < head {
        Pos2::new(x, target.top())
    } else {
        Pos2::new(x, target.bottom())
    }
}

fn sweep(from: Pos2, to: Pos2) -> Vec<Pos2> {
    if (from.y - to.y).abs() < TRUE {
        return vec![from, to];
    }
    // The arrow lies level on the last of it.
    let swept = to - Vec2::new(super::ARROW, 0.0);
    let reach = Vec2::new((swept.x - from.x).max(super::ARROW) / 2.0, 0.0);
    let (lead, land) = (from + reach, swept - reach);
    let sweep = (0..=SWEEP_STEPS).map(|step| {
        let t = step as f32 / SWEEP_STEPS as f32;
        let (a, b, c) = (from.lerp(lead, t), lead.lerp(land, t), land.lerp(swept, t));
        a.lerp(b, t).lerp(b.lerp(c, t), t)
    });
    sweep.chain([to]).collect()
}

/// The turns of a wire of no bends to a node that isn't ahead of it: between the two nodes where
/// one stands clear above the other, and under both else.
fn around(dot: Pos2, source: Rect, target: Rect) -> Vec<Pos2> {
    let y = if target.top() >= source.bottom() + BERTH {
        target.top() - BERTH
    } else if target.bottom() + BERTH <= source.top() {
        source.top() - BERTH
    } else {
        source.bottom().max(target.bottom()) + BERTH
    };
    let out = dot.x + STUB;
    vec![
        Pos2::new(out, dot.y),
        Pos2::new(out, y),
        Pos2::new(target.center().x, y),
    ]
}

/// `bends` with the first level with its dot and the last in line with where the wire arrives,
/// where they are square corners: a node that moves or grows leaves its wires square.
fn squared(dot: Pos2, target: Rect, bends: &[Pos2]) -> Vec<Pos2> {
    let mut corners = bends.to_vec();
    let last = corners.len() - 1;
    let plumb = |a: Pos2, b: Pos2| (a.x - b.x).abs() < TRUE;
    let level = |a: Pos2, b: Pos2| (a.y - b.y).abs() < TRUE;
    if last == 0 {
        return corners;
    }
    if bends[0].x > dot.x && plumb(bends[0], bends[1]) {
        corners[0].y = dot.y;
    }
    let end = arrival(bends[last], target);
    if end.x <= target.left() {
        if plumb(bends[last - 1], bends[last]) {
            corners[last].y = end.y;
        }
    } else if level(bends[last - 1], bends[last]) {
        corners[last].x = end.x;
    }
    corners
}
