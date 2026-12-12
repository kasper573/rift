//! Outlines as a building's rooms draw them, in the building's own metres east and south of
//! where it stands: joined into the shells its walls go round, moved in by a wall's thickness,
//! and cut into the rectangles its roofs go over.

use bevy::math::DVec2;
use geo::{
    Area, BooleanOps, Contains, Coord, LineString, MultiPolygon, Point, Polygon, unary_union,
};

/// The ground some rooms take together: an outline going round it to the left, and the yards
/// it closes in, each going round to the right, so that what is built always lies to the left of
/// the way an edge runs.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Shell {
    pub outer: Vec<DVec2>,
    pub yards: Vec<Vec<DVec2>>,
}

impl Shell {
    /// Every ring of the shell, its outline first.
    pub fn rings(&self) -> impl Iterator<Item = &Vec<DVec2>> {
        std::iter::once(&self.outer).chain(&self.yards)
    }

    pub fn holds(&self, at: DVec2) -> bool {
        self.polygon().contains(&Point::new(at.x, at.y))
    }

    fn polygon(&self) -> Polygon<f64> {
        Polygon::new(
            line(&self.outer),
            self.yards.iter().map(|yard| line(yard)).collect(),
        )
    }

    /// The box around the shell.
    pub fn bounds(&self) -> (DVec2, DVec2) {
        self.outer.iter().fold(
            (DVec2::splat(f64::MAX), DVec2::splat(f64::MIN)),
            |(low, high), corner| (low.min(*corner), high.max(*corner)),
        )
    }
}

/// The shells `outlines` make where they are joined.
pub(super) fn joined(outlines: &[Vec<DVec2>]) -> Vec<Shell> {
    let rooms: Vec<Polygon<f64>> = outlines
        .iter()
        .filter(|outline| outline.len() >= 3)
        .map(|outline| Polygon::new(line(outline), Vec::new()))
        .collect();
    shells_of(&unary_union(&rooms))
}

/// What of `shells` lies outside every one of `under`.
pub(super) fn outside(shells: &[Shell], under: &[Shell]) -> Vec<Shell> {
    let of = |shells: &[Shell]| MultiPolygon::new(shells.iter().map(Shell::polygon).collect());
    shells_of(&of(shells).difference(&of(under)))
}

fn shells_of(polygons: &MultiPolygon<f64>) -> Vec<Shell> {
    polygons
        .iter()
        .filter(|polygon| polygon.unsigned_area() > SLIVER)
        .map(|polygon| Shell {
            outer: turned(ring(polygon.exterior()), true),
            yards: polygon
                .interiors()
                .iter()
                .map(|yard| turned(ring(yard), false))
                .collect(),
        })
        .collect()
}

/// Less ground than anything is built on: what joining and cutting outlines leaves by rounding.
const SLIVER: f64 = 1e-6;

fn line(corners: &[DVec2]) -> LineString<f64> {
    LineString::from(
        corners
            .iter()
            .map(|corner| Coord {
                x: corner.x,
                y: corner.y,
            })
            .collect::<Vec<_>>(),
    )
}

/// The corners of `line` without the one that closes it, and without those along a straight
/// edge.
fn ring(line: &LineString<f64>) -> Vec<DVec2> {
    let mut corners: Vec<DVec2> = line
        .coords()
        .map(|corner| DVec2::new(corner.x, corner.y))
        .collect();
    if corners.len() > 1 && corners.first() == corners.last() {
        corners.pop();
    }
    let count = corners.len();
    (0..count)
        .filter(|&at| {
            let before = corners[(at + count - 1) % count];
            let after = corners[(at + 1) % count];
            (corners[at] - before).perp_dot(after - corners[at]).abs() > SLIVER
        })
        .map(|at| corners[at])
        .collect()
}

/// `corners` going round to the left when `left`, to the right otherwise.
fn turned(mut corners: Vec<DVec2>, left: bool) -> Vec<DVec2> {
    if (area(&corners) > 0.0) != left {
        corners.reverse();
    }
    corners
}

/// The ground `corners` go round, less than nothing when they go round to the right.
pub(super) fn area(corners: &[DVec2]) -> f64 {
    edges(corners)
        .map(|(from, to)| from.perp_dot(to))
        .sum::<f64>()
        / 2.0
}

/// Each edge of a ring, from each corner to the next round it.
pub(super) fn edges(corners: &[DVec2]) -> impl Iterator<Item = (DVec2, DVec2)> + '_ {
    let count = corners.len();
    (0..count).map(move |at| (corners[at], corners[(at + 1) % count]))
}

/// The way out of what is built across an edge running along `way`.
pub(super) fn outward(way: DVec2) -> DVec2 {
    DVec2::new(way.y, -way.x)
}

/// `corners` moved `by` into what is built, each edge straight in and the corners where the
/// moved edges meet.
pub(super) fn moved_in(corners: &[DVec2], by: f64) -> Vec<DVec2> {
    let count = corners.len();
    (0..count)
        .map(|at| {
            let before = corners[(at + count - 1) % count];
            let after = corners[(at + 1) % count];
            let inward = |from: DVec2, to: DVec2| -outward((to - from).normalize_or_zero());
            let (first, second) = (inward(before, corners[at]), inward(corners[at], after));
            corners[at] + (first + second) * by / (1.0 + first.dot(second)).max(f64::EPSILON)
        })
        .collect()
}

/// A rectangle of a building's ground, its sides running east and south.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Patch {
    pub low: DVec2,
    pub high: DVec2,
}

impl Patch {
    pub fn size(&self) -> DVec2 {
        self.high - self.low
    }

    pub fn middle(&self) -> DVec2 {
        (self.low + self.high) / 2.0
    }
}

/// The rectangles that together cover `shell`, the largest first, each as large as fits in it:
/// they lie over one another where the shell turns a corner, so what is roofed over each meets
/// what is roofed over the next. None for a shell whose edges don't all run east or south.
pub(super) fn patches(shell: &Shell) -> Option<Vec<Patch>> {
    let square = shell.rings().all(|ring| {
        edges(ring).all(|(from, to)| {
            let way = to - from;
            way.x.abs() <= SLIVER || way.y.abs() <= SLIVER
        })
    });
    if !square {
        return None;
    }
    let cuts = |of: fn(&DVec2) -> f64| {
        let mut cuts: Vec<f64> = shell.rings().flatten().map(of).collect();
        cuts.sort_by(f64::total_cmp);
        cuts.dedup_by(|a, b| (*a - *b).abs() <= SLIVER);
        cuts
    };
    let (across, down) = (cuts(|corner| corner.x), cuts(|corner| corner.y));
    let (columns, rows) = (across.len().saturating_sub(1), down.len().saturating_sub(1));
    let cell = |column: usize, row: usize| Patch {
        low: DVec2::new(across[column], down[row]),
        high: DVec2::new(across[column + 1], down[row + 1]),
    };
    let built: Vec<Vec<bool>> = (0..rows)
        .map(|row| {
            (0..columns)
                .map(|column| shell.holds(cell(column, row).middle()))
                .collect()
        })
        .collect();
    let mut covered = vec![vec![false; columns]; rows];
    let mut patches = Vec::new();
    loop {
        // The rectangle of built cells that covers the most ground not yet covered, and of
        // those the largest.
        let mut best: Option<((f64, f64), [usize; 4])> = None;
        for top in 0..rows {
            for left in 0..columns {
                let mut widest = columns;
                for (bottom, cells) in built.iter().enumerate().skip(top) {
                    let run = (left..widest).take_while(|&column| cells[column]).count();
                    widest = left + run;
                    if run == 0 {
                        break;
                    }
                    for right in left..widest {
                        let cells = (top..=bottom)
                            .flat_map(|row| (left..=right).map(move |column| (column, row)));
                        let (mut fresh, mut whole) = (0.0, 0.0);
                        for (column, row) in cells {
                            let size = cell(column, row).size();
                            whole += size.x * size.y;
                            if !covered[row][column] {
                                fresh += size.x * size.y;
                            }
                        }
                        if fresh > SLIVER && best.is_none_or(|(most, _)| (fresh, whole) > most) {
                            best = Some(((fresh, whole), [left, top, right, bottom]));
                        }
                    }
                }
            }
        }
        let Some((_, [left, top, right, bottom])) = best else {
            break;
        };
        for row in covered.iter_mut().take(bottom + 1).skip(top) {
            for cell in row.iter_mut().take(right + 1).skip(left) {
                *cell = true;
            }
        }
        patches.push(Patch {
            low: cell(left, top).low,
            high: cell(right, bottom).high,
        });
    }
    Some(patches)
}
