//! Liquid laid over an area's ground at one go: a hollow filled up to a level, a river cut into
//! the ground from where it rises to where it ends, and liquid taken away again. What it lays is
//! written to the area's own ground, the heights, the liquid and what liquid it is together.

use std::collections::BTreeSet;

use engine::core::ground::{
    BODY_REACH, BedPoint, DrawnBody, DrawnLiquid, DrawnLiquids, GroundGrid, GroundHeight,
    GroundValue, Groundwork, Groundworks, Heightfield, LiquidLevel, LiquidMap, LiquidSurface,
    Relief, SAMPLES_PER_METER, TILE_PIXELS, TileKey,
};
use engine::core::math::{Offset, Pos, Rect, Size};
use engine::core::units::Meters;
use engine::core::work::OffFrame;
use engine::systems::liquid::LiquidId;
use ui::words;

use super::brush::widen;
use super::draw::Refused;

/// What is laid over the ground, or taken off it, at the points of a gesture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pour {
    /// `liquid` fills the hollow round the point up to `level`, no farther than `within` of it.
    Body {
        liquid: LiquidId,
        level: Meters,
        within: Meters,
    },
    /// `liquid` runs along the points in a bed cut for it.
    River { liquid: LiquidId, bed: RiverBed },
    /// All the liquid inside the outline is taken away.
    Dry,
    /// The liquid at the point is taken away, with all it is joined to.
    Drain,
}

/// The bed a river is cut into: how wide it is and how deep the liquid stands in it, how far either
/// side the ground comes back to how it lay, and how deep it may be cut to keep falling.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RiverBed {
    pub width: Meters,
    pub depth: Meters,
    pub bank: Meters,
    pub deepest: Meters,
}

impl Pour {
    /// The liquid it lays: none for one that takes liquid away.
    pub fn liquid(&self) -> Option<LiquidId> {
        match *self {
            Pour::Body { liquid, .. } | Pour::River { liquid, .. } => Some(liquid),
            Pour::Dry | Pour::Drain => None,
        }
    }
}

/// The ground a pour changes.
pub struct PouredGround<'a> {
    pub heights: &'a mut Heightfield,
    pub liquid: &'a mut LiquidSurface,
    pub map: &'a mut LiquidMap,
}

impl PouredGround<'_> {
    /// Lays `pour` at `points`, its liquid named `index` on the ground's map.
    pub fn take(
        &mut self,
        pour: Pour,
        index: u8,
        points: &[Pos<Meters>],
        off: &OffFrame,
    ) -> Result<(), Refused> {
        let Some(&at) = points.first() else {
            return Ok(());
        };
        match pour {
            Pour::Body { level, within, .. } => {
                let reach = Rect::new(at, Size::zero()).inflate(within.0 + 1.0, within.0 + 1.0);
                let body = DrawnBody {
                    liquid: index,
                    at,
                    level,
                    within,
                };
                self.lay(DrawnLiquid::Body(body), &tiles_of(self.heights, [reach]));
            }
            Pour::River { bed, .. } => self.run(bed, index, points, off)?,
            Pour::Dry => {
                let outline = Rect::from_points(points.iter().copied());
                let reached = tiles_of(self.heights, [outline]);
                self.lay(DrawnLiquid::Dry(points.to_vec()), &reached);
            }
            Pour::Drain => self.drain(at),
        }
        Ok(())
    }

    fn run(
        &mut self,
        bed: RiverBed,
        index: u8,
        points: &[Pos<Meters>],
        off: &OffFrame,
    ) -> Result<(), Refused> {
        let mouth = points.last().copied();
        let cut = [Groundwork::Bed {
            path: points
                .iter()
                .map(|&at| BedPoint {
                    at,
                    width: bed.width,
                    depth: bed.depth,
                })
                .collect(),
            bank: bed.bank,
            deepest: bed.deepest,
            joins: mouth.and_then(|mouth| {
                (self.liquid.whole(off)).surface_over(self.heights.whole(off), mouth)
            }),
        }];
        // A bed is cut no lower than its own depth under the lowest the ground may lie.
        let relief = self.heights.relief();
        let room = self.heights.with_relief(Relief {
            lowest: Meters(relief.lowest.0 - bed.depth.0),
            ..relief
        });
        let Some(works) = Groundworks::over(&room, &cut) else {
            return Ok(());
        };
        let Some(channel) = works.channel(0) else {
            return Ok(());
        };
        if let Some(ends) = channel.ends_short() {
            return Err(Refused::because(format!(
                "The river can't get past {}, {}: the ground rises more than {} m over its bed \
                 there",
                crate::forms::metres(ends.x),
                crate::forms::metres(ends.y),
                crate::forms::metres(bed.deepest.0)
            )));
        }
        let across = bed.width.0 / 2.0 + bed.bank.0 + 1.0;
        let reached = tiles_of(
            self.heights,
            points
                .windows(2)
                .map(|run| Rect::from_points(run.iter().copied()).inflate(across, across)),
        );
        let heights = works.heights();
        write(self.heights, &heights, &reached);
        let cut_to: Vec<GroundHeight> = reached
            .iter()
            .flat_map(|key| {
                let from = (
                    i64::from(key.column * TILE_PIXELS),
                    i64::from(key.row * TILE_PIXELS),
                );
                self.heights
                    .block_at(0, from, TILE_PIXELS + 1, TILE_PIXELS + 1)
            })
            .collect();
        widen(self.heights, cut_to);
        if self.liquid.relief() != self.heights.relief() {
            *self.liquid = self.liquid.with_relief(self.heights.relief());
        }
        self.lay(
            DrawnLiquid::Path {
                liquid: index,
                channel,
            },
            &reached,
        );
        Ok(())
    }

    /// Writes `drawn` to the liquid where it lies on `reached`.
    fn lay(&mut self, drawn: DrawnLiquid, reached: &BTreeSet<TileKey>) {
        let Some(lying) = DrawnLiquids::over(self.heights, self.liquid, vec![drawn]) else {
            return;
        };
        let (surface, map) = (lying.surface(), lying.map(self.map));
        write(self.liquid, &surface, reached);
        write(self.map, &map, reached);
    }

    /// Takes away the liquid over `at` and what it is joined to by ground it stands over, with the
    /// level it carries on under its shore.
    fn drain(&mut self, at: Pos<Meters>) {
        let (columns, rows) = self.heights.samples();
        let middle = self.heights.sample_near(at);
        let reach = (BODY_REACH.0 * f64::from(SAMPLES_PER_METER)) as u32;
        let first = (
            middle.0.saturating_sub(reach),
            middle.1.saturating_sub(reach),
        );
        let across = (middle.0 + reach + 1).min(columns) - first.0;
        let down = (middle.1 + reach + 1).min(rows) - first.1;
        let from = (i64::from(first.0), i64::from(first.1));
        let ground = self.heights.block_at(0, from, across, down);
        let level = self.liquid.block_at(0, from, across, down);
        let stands =
            |at: usize| !level[at].is_dry() && level[at] > LiquidLevel::of(ground[at].meters());
        let index = |column: u32, row: u32| (row * across + column) as usize;
        let mut drained = vec![false; ground.len()];
        let start = (middle.0 - first.0, middle.1 - first.1);
        let mut open = Vec::new();
        if stands(index(start.0, start.1)) {
            drained[index(start.0, start.1)] = true;
            open.push(start);
        }
        while let Some((column, row)) = open.pop() {
            for near_row in row.saturating_sub(1)..=(row + 1).min(down - 1) {
                for near_column in column.saturating_sub(1)..=(column + 1).min(across - 1) {
                    let near = index(near_column, near_row);
                    if !std::mem::replace(&mut drained[near], true) && stands(near) {
                        open.push((near_column, near_row));
                    }
                }
            }
        }
        self.liquid
            .put_block(0, first, across, down, |column, row| {
                let at = index(column - first.0, row - first.1);
                (drained[at] && !level[at].is_dry()).then_some(LiquidLevel::DRY)
            });
    }
}

/// Why no body stands in a hollow whose ground falls `falls` at the point.
pub fn runs_off(falls: Option<Offset<Meters>>) -> Refused {
    Refused::because(match falls {
        Some(falls) => format!(
            "The ground holds no liquid here: it would run {}",
            words::compass(falls.x, -falls.y)
        ),
        None => "The ground holds no liquid here".to_owned(),
    })
}

fn tiles_of(
    heights: &Heightfield,
    reaches: impl IntoIterator<Item = Rect<Meters>>,
) -> BTreeSet<TileKey> {
    reaches
        .into_iter()
        .flat_map(|reach| heights.size().keys_within(0, reach))
        .collect()
}

/// Writes to `files` what `worked` says otherwise on the finest tiles `reached`.
fn write<T: GroundValue>(
    files: &mut GroundGrid<T>,
    worked: &GroundGrid<T>,
    reached: &BTreeSet<TileKey>,
) {
    let side = TILE_PIXELS + u32::from(T::SAMPLED);
    for key in reached {
        let first = (key.column * TILE_PIXELS, key.row * TILE_PIXELS);
        let from = (i64::from(first.0), i64::from(first.1));
        let before = files.block_at(0, from, side, side);
        let after = worked.block_at(0, from, side, side);
        if before == after {
            continue;
        }
        files.put_block(0, first, side, side, |column, row| {
            let at = ((row - first.1) * side + column - first.0) as usize;
            (before[at] != after[at]).then_some(after[at])
        });
    }
}
