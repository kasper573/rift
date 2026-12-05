//! How far a view sees the ground, answered by the clipmap as it is drawn: every piece drawn
//! tells how low and how high its ground lies, so an answer costs a walk over the pieces a ray
//! crosses, the same on any ground, and reads none of the ground's files.

use bevy::math::DVec2;

use super::clipmap::{ClipmapLayout, ClipmapShown, ShownLevel, WINDOW_PIECES};
use crate::core::render::WorldRay;
use crate::core::units::{GROUND_ORIGIN, Meters};

impl ClipmapShown {
    /// How far along `ray` it can show the ground, no farther than `reach` along it: to where it
    /// comes down to the lowest of the piece it is over, or where a ray that never does passes
    /// out over the ground's edge. Never nearer than the ground itself, and at the most a piece
    /// farther, of pieces the smaller the nearer the sight they lie. None for a ray that never
    /// runs over the ground, and while nothing of the ground is drawn.
    pub fn sight(&self, ray: WorldRay, reach: Meters) -> Option<f64> {
        let piece = i64::from(self.layout?.piece());
        let (origin, heading) = (
            DVec2::new(ray.origin.x, ray.origin.z),
            DVec2::new(ray.direction.x, ray.direction.z),
        );
        let (enters, leaves) = Stretch::drawn(self.levels.last()?).crossed(origin, heading)?;
        let leaves = leaves.min(reach.0);
        let height = |along: f64| ray.origin.y + ray.direction.y * along;
        let highest = f64::from(self.highest);
        let (mut along, mut to) = (enters, leaves);
        if ray.direction.y < 0.0 {
            along = along.max((highest - ray.origin.y) / ray.direction.y);
        } else if ray.direction.y > 0.0 {
            to = to.min((highest - ray.origin.y) / ray.direction.y);
        } else if ray.origin.y > highest {
            return Some(leaves);
        }
        let mut level = self.levels.len() - 1;
        for _ in 0..self.levels.len() * PIECES_A_LEVEL {
            if along >= to {
                break;
            }
            let at = origin + heading * (along + INTO_A_PIECE.0);
            while level > 0 && Stretch::drawn(&self.levels[level - 1]).holds(at) {
                level -= 1;
            }
            while level + 1 < self.levels.len() && !Stretch::drawn(&self.levels[level]).holds(at) {
                level += 1;
            }
            let shown = &self.levels[level];
            let place = piece_at(shown, at, piece);
            let within = Stretch::piece(shown, place, piece);
            let mut exit = (within.crossed(origin, heading)).map_or(along, |(_, exit)| exit);
            if let Some(finer) = level.checked_sub(1)
                && let Some((enters, _)) =
                    Stretch::drawn(&self.levels[finer]).crossed(origin, heading)
                && enters > along
            {
                exit = exit.min(enters);
            }
            let exit = exit.min(to);
            if let Some(told) = shown.pieces.at(place) {
                let low = f64::from(told.low);
                if height(along) <= low {
                    return Some(along);
                }
                let down = (low - ray.origin.y) / ray.direction.y;
                if ray.direction.y < 0.0 && down <= exit {
                    return Some(down);
                }
            }
            along = exit.max(along + INTO_A_PIECE.0);
        }
        Some(leaves)
    }
}

/// How far into the next piece a ray is taken to tell which piece it has come to.
const INTO_A_PIECE: Meters = Meters(0.001);

/// How many pieces of a level a ray is followed over at the most: more than a straight line
/// crosses of a window's, going in and coming out.
const PIECES_A_LEVEL: usize = 4 * WINDOW_PIECES as usize;

/// The piece of the level `shown` that `at` lies on, of those with any of what it draws on them,
/// a piece `piece` samples across.
fn piece_at(shown: &ShownLevel, at: DVec2, piece: i64) -> (i64, i64) {
    let spacing = ClipmapLayout::spacing(shown.level).0;
    let along = |at: f64, origin: f64, low: i64, high: i64| {
        let sample = ((at - origin) / spacing).floor() as i64;
        sample.clamp(low, (high - 1).max(low)).div_euclid(piece)
    };
    (
        along(at.x, GROUND_ORIGIN.x, shown.drawn.low.0, shown.drawn.high.0),
        along(at.y, GROUND_ORIGIN.y, shown.drawn.low.1, shown.drawn.high.1),
    )
}

/// A stretch of the ground, east and south, in metres.
#[derive(Clone, Copy)]
struct Stretch {
    low: DVec2,
    high: DVec2,
}

impl Stretch {
    /// The ground a level draws.
    fn drawn(shown: &ShownLevel) -> Stretch {
        Stretch::of(shown.level, shown.drawn.low, shown.drawn.high)
    }

    /// As much of the piece at `place` among the pieces of the level `shown` as it draws, a
    /// piece `piece` samples across.
    fn piece(shown: &ShownLevel, place: (i64, i64), piece: i64) -> Stretch {
        let drawn = shown.drawn;
        Stretch::of(
            shown.level,
            (
                (place.0 * piece).max(drawn.low.0),
                (place.1 * piece).max(drawn.low.1),
            ),
            (
                ((place.0 + 1) * piece).min(drawn.high.0),
                ((place.1 + 1) * piece).min(drawn.high.1),
            ),
        )
    }

    fn of(level: u8, low: (i64, i64), high: (i64, i64)) -> Stretch {
        let spacing = ClipmapLayout::spacing(level).0;
        let origin = DVec2::new(GROUND_ORIGIN.x, GROUND_ORIGIN.y);
        let place =
            |sample: (i64, i64)| origin + DVec2::new(sample.0 as f64, sample.1 as f64) * spacing;
        Stretch {
            low: place(low),
            high: place(high),
        }
    }

    fn holds(self, at: DVec2) -> bool {
        at.cmpge(self.low).all() && at.cmplt(self.high).all()
    }

    /// From where to where along the line from `origin` heading `heading` it runs over the
    /// stretch, none for one that never does.
    fn crossed(self, origin: DVec2, heading: DVec2) -> Option<(f64, f64)> {
        let mut span = (0.0f64, f64::INFINITY);
        for axis in 0..2 {
            let (from, way) = (origin[axis], heading[axis]);
            let (low, high) = (self.low[axis], self.high[axis]);
            if way == 0.0 {
                if from < low || from > high {
                    return None;
                }
                continue;
            }
            let (one, other) = ((low - from) / way, (high - from) / way);
            span = (span.0.max(one.min(other)), span.1.min(one.max(other)));
        }
        (span.0 <= span.1).then_some(span)
    }
}
