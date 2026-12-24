//! Where bodies walk in an area, as its overlay draws it: the line between the ground a body
//! stands on and the ground it doesn't, traced a chunk of the walk field at a time over the
//! chunks the view shows closely enough to tell the field's points apart, so the overlay costs
//! what the view shows however wide the area; and the stretches of that ground a climb joins,
//! which the overlay tints as one.

use std::collections::HashMap;
use std::sync::{Arc, Weak};

use engine::core::math::{Offset, Pos, Rect, Size};
use engine::core::units::{Degrees, MeterSize, Meters};
use engine::systems::area::{Area, WalkReach};
use engine::systems::movement::field::{CELL, WalkChunkAt};

use super::camera::AreaCanvas;
use super::contours;

/// How many pixels across the screen a chunk shows at least before its outline is drawn: two for
/// each of its points.
const CHUNK_PIXELS: f32 = 2.0 * WalkChunkAt::POINTS as f32;
/// The most chunks traced in one frame, so turning the view never stalls a frame on them: the
/// rest come in the frames after.
const TRACED_PER_FRAME: usize = 4;

/// What a chunk shows of where bodies walk: the line segments round the ground they walk on, and
/// the squares of ground steeper than the area lets them climb, each with how much steeper.
pub struct WalkTrace {
    pub outline: Vec<[Pos<Meters>; 2]>,
    pub steep: Vec<(Rect<Meters>, Degrees)>,
}

pub type WalkOutline = Arc<WalkTrace>;

/// How wide a square of ground the walk overlay tells the slope of.
pub const STEEP_SQUARE: Meters = Meters(2.0);

/// What the walk overlay draws of the ground the view shows closely: each chunk's trace, and
/// the squares of ground a climb joins.
pub struct ShownWalk {
    pub traces: Vec<WalkOutline>,
    pub joined: Arc<[Rect<Meters>]>,
}

/// The outline of each chunk last traced, with the load of the area it was traced from, and the
/// ground climbs join over the chunks last shown.
#[derive(Default)]
pub struct WalkOutlines {
    /// The area the latest outlines were traced from, as it was loaded then.
    of: Weak<Area>,
    load: u64,
    traced: HashMap<WalkChunkAt, (u64, WalkOutline)>,
    joined: Option<Joined>,
}

/// The ground climbs join over the chunks shown, as found from a load of the area.
struct Joined {
    load: u64,
    chunks: Vec<WalkChunkAt>,
    squares: Arc<[Rect<Meters>]>,
}

impl WalkOutlines {
    /// The outlines over the ground `canvas` shows closely: each chunk's traced anew where the
    /// area was loaded again since, as many as a frame allows, and those it no longer shows let
    /// go; and the ground climbs join over them, found anew whenever the chunks shown or the
    /// area change.
    pub fn shown(&mut self, canvas: &AreaCanvas) -> ShownWalk {
        let area = canvas.area();
        if !std::ptr::eq(self.of.as_ptr(), Arc::as_ptr(area)) {
            self.of = Arc::downgrade(area);
            self.load += 1;
        }
        let shown = shown_chunks(canvas);
        self.traced.retain(|at, _| shown.contains(at));
        let joined = match &self.joined {
            Some(joined) if joined.load == self.load && joined.chunks == shown => {
                joined.squares.clone()
            }
            _ => {
                let squares: Arc<[Rect<Meters>]> = climbs_join(area, &shown).into();
                self.joined = Some(Joined {
                    load: self.load,
                    chunks: shown.clone(),
                    squares: squares.clone(),
                });
                squares
            }
        };
        let mut budget = TRACED_PER_FRAME;
        let mut outlines = Vec::with_capacity(shown.len());
        for at in shown {
            let kept = self.traced.get(&at);
            if let Some((load, outline)) = kept
                && (*load == self.load || budget == 0)
            {
                outlines.push(outline.clone());
                continue;
            }
            if budget == 0 {
                continue;
            }
            budget -= 1;
            let outline = Arc::new(trace_chunk(area, at));
            self.traced.insert(at, (self.load, outline.clone()));
            outlines.push(outline);
        }
        ShownWalk {
            traces: outlines,
            joined,
        }
    }
}

/// The chunks `canvas` shows at least [`CHUNK_PIXELS`] across: none from far enough off.
fn shown_chunks(canvas: &AreaCanvas) -> Vec<WalkChunkAt> {
    if canvas.scale() * (WalkChunkAt::SIDE.0 as f32) < CHUNK_PIXELS {
        return Vec::new();
    }
    // Ground farther from where the camera looks than its screen is wide there shows smaller.
    let reach = f64::from(canvas.screen.width().max(canvas.screen.height()) / canvas.scale());
    let around = Rect::new(canvas.camera.target, Size::zero()).inflate(reach, reach);
    WalkChunkAt::within(around)
        .filter(|at| {
            let rect = at.rect();
            canvas.sees(rect)
                && canvas
                    .glance(rect)
                    .is_some_and(|(_, across)| across >= CHUNK_PIXELS)
        })
        .collect()
}

fn trace_chunk(area: &Area, at: WalkChunkAt) -> WalkTrace {
    let clear = area.walk().clear_points(at);
    let side = WalkChunkAt::POINTS as u32 + 1;
    let first = at.rect().origin;
    let outline = contours::outline(side, &|x, y| clear[(y * side + x) as usize], &|x, y| {
        first + Offset::new(x * CELL.0, y * CELL.0)
    });
    WalkTrace {
        outline,
        steep: steep_squares(area, at.rect()),
    }
}

/// The squares of ground within `chunks` that a climb makes one: the stretches round both its
/// ends where it joins two of the ground no walk leads between, as rectangles of whole lattice
/// squares no wider nor taller than [`TINT_BLOCK`] of them.
fn climbs_join(area: &Area, chunks: &[WalkChunkAt]) -> Vec<Rect<Meters>> {
    let Some(window) = chunks
        .iter()
        .map(|at| at.rect())
        .reduce(|joined, rect| joined.union(&rect))
    else {
        return Vec::new();
    };
    let walk = area.walk();
    let reaches: Vec<WalkReach> = area
        .storeys
        .climbs
        .iter()
        .map(|climb| [climb.line.foot, climb.line.top])
        .filter(|[foot, top]| {
            foot.storey.is_ground()
                && top.storey.is_ground()
                && (window.contains(foot.at) || window.contains(top.at))
                && !walk.connects(foot.at, top.at)
        })
        .flatten()
        .map(|end| walk.reach_around(end.at, window))
        .collect();
    if reaches.is_empty() {
        return Vec::new();
    }
    let side = WalkChunkAt::POINTS + 1;
    let mut squares = Vec::new();
    for &at in chunks {
        let mut reached = vec![false; side * side];
        for reach in &reaches {
            for (point, led) in reached.iter_mut().zip(reach.points(&walk, at)) {
                *point |= led;
            }
        }
        let whole = |x: usize, y: usize| {
            reached[y * side + x]
                && reached[y * side + x + 1]
                && reached[(y + 1) * side + x]
                && reached[(y + 1) * side + x + 1]
        };
        let first = at.rect().origin;
        let square = |from: usize, to: usize, top: usize, bottom: usize| {
            Rect::new(
                first + Offset::new(from as f64 * CELL.0, top as f64 * CELL.0),
                Size::new((to - from) as f64 * CELL.0, (bottom - top) as f64 * CELL.0),
            )
        };
        for block_y in (0..WalkChunkAt::POINTS).step_by(TINT_BLOCK) {
            for block_x in (0..WalkChunkAt::POINTS).step_by(TINT_BLOCK) {
                let columns = block_x..block_x + TINT_BLOCK;
                let mut open: Vec<(usize, usize, usize)> = Vec::new();
                for y in block_y..block_y + TINT_BLOCK {
                    let runs = runs(columns.clone(), |x| whole(x, y));
                    let mut going = Vec::with_capacity(runs.len());
                    for (from, to, top) in open {
                        if runs.contains(&(from, to)) {
                            going.push((from, to, top));
                        } else {
                            squares.push(square(from, to, top, y));
                        }
                    }
                    for (from, to) in runs {
                        if !going.iter().any(|&(f, t, _)| (f, t) == (from, to)) {
                            going.push((from, to, y));
                        }
                    }
                    open = going;
                }
                for (from, to, top) in open {
                    squares.push(square(from, to, top, block_y + TINT_BLOCK));
                }
            }
        }
    }
    squares
}

/// The stretches of `columns` where `whole` holds, each as its first column and the one past
/// its last.
fn runs(columns: std::ops::Range<usize>, whole: impl Fn(usize) -> bool) -> Vec<(usize, usize)> {
    let mut runs: Vec<(usize, usize)> = Vec::new();
    for x in columns {
        if !whole(x) {
            continue;
        }
        match runs.last_mut() {
            Some((_, to)) if *to == x => *to = x + 1,
            _ => runs.push((x, x + 1)),
        }
    }
    runs
}

/// How many lattice squares a side of a tinted square spans at most: small enough that it lies
/// close over the terrain where it is drawn, large enough that open ground takes few of them.
const TINT_BLOCK: usize = 8;

/// The squares of `rect` whose ground runs steeper than `area`'s bodies climb, by how much: the
/// steepest of the square's two diagonals and its sides.
fn steep_squares(area: &Area, rect: Rect<Meters>) -> Vec<(Rect<Meters>, Degrees)> {
    let mut ground = area.heights.reader();
    let square = STEEP_SQUARE.0;
    let across = (rect.size.width / square).round() as u32;
    let down = (rect.size.height / square).round() as u32;
    let bounds = area.size.bounds();
    let mut steep = Vec::new();
    for row in 0..down {
        for column in 0..across {
            let corner =
                rect.origin + Offset::new(f64::from(column) * square, f64::from(row) * square);
            let within = Rect::new(corner, Size::new(square, square)).intersection(&bounds);
            let Some(within) = within else {
                continue;
            };
            let [low_left, low_right, high_left, high_right] = [
                corner,
                corner + Offset::new(square, 0.0),
                corner + Offset::new(0.0, square),
                corner + Offset::new(square, square),
            ]
            .map(|at| ground.height_at(at).0);
            let rise = [
                (low_right - low_left).abs() / square,
                (high_left - low_left).abs() / square,
                (high_right - low_left).abs() / (square * std::f64::consts::SQRT_2),
                (low_right - high_left).abs() / (square * std::f64::consts::SQRT_2),
            ]
            .into_iter()
            .fold(0.0, f64::max);
            let slope = rise.atan().to_degrees() as f32;
            if slope > area.max_slope.0 {
                steep.push((within, Degrees(slope - area.max_slope.0)));
            }
        }
    }
    steep
}
