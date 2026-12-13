//! Liquid drawn on a ground beside what its files hold. A body fills the hollow round a point up
//! to a level: it lies wherever the ground lies under that level and is joined to the point by
//! ground that does, no farther from the point than the body reaches, so its shore is wherever
//! the ground rises over the level. A patch kept dry holds none of the liquid the files lay
//! there. A path lies in the bed cut for it, at the surface the bed gives it. The liquid's
//! surface and its map as played are the files' with these worked in, a tile at a time, each
//! body filled when a tile it may lie on is first read.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap};
use std::sync::{Arc, OnceLock};

use super::groundwork::{Channel, TilePoints, tiles_in};
use super::values::Value;
use super::worked::{TileWorker, WorkedFrom};
use super::{
    GroundGrid, GroundHeight, Heightfield, Level, LiquidLevel, LiquidMap, LiquidSurface,
    SAMPLES_PER_METER, TILE_PIXELS, TileKey,
};
use crate::core::geometry::inside_outline;
use crate::core::math::{Offset, Pos, Rect, Size};
use crate::core::units::Meters;

/// The farthest a drawn body spreads from its point.
pub const BODY_REACH: Meters = Meters(512.0);

/// Liquid drawn on a ground.
#[derive(Clone)]
pub enum DrawnLiquid {
    Body(DrawnBody),
    /// No liquid the files lay lies inside the outline.
    Dry(Vec<Pos<Meters>>),
    /// The liquid at index `liquid` of the ground's list, lying in the bed `channel` cuts.
    Path {
        liquid: u8,
        channel: Arc<Channel>,
    },
}

/// The liquid at index `liquid` of the ground's list, filling the hollow round `at` up to
/// `level`, no farther than `within` of the point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DrawnBody {
    pub liquid: u8,
    pub at: Pos<Meters>,
    pub level: Meters,
    pub within: Meters,
}

/// What became of a body where it was drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BodyHeld {
    /// It lies in a hollow that holds it.
    Held,
    /// The ground at its point lies no lower than its level: no liquid lies.
    Nothing,
    /// The hollow runs on under its level past its reach, where it ends as a wall of liquid.
    Spills,
}

/// The hollow of a ground round a point, as a body drawn there fills it: how high it holds
/// liquid within the farthest a body reaches, and how far the liquid lies at each level under
/// that.
#[derive(Clone, Debug, PartialEq)]
pub struct Hollow {
    /// The ground at the point.
    pub ground: Meters,
    /// The way the ground falls at the point, which liquid laid on it runs: none where it lies
    /// level.
    pub falls: Option<Offset<Meters>>,
    /// Where liquid leaves it: none for a hollow the ground closes at any level.
    pub spill: Option<HollowSpill>,
    /// How far from the point liquid over each height lies, by height rising.
    reaches: Vec<(i32, Meters)>,
}

/// Where a hollow lets liquid out.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HollowSpill {
    /// The highest level the hollow holds: the height of its rim's lowest point.
    pub level: Meters,
    /// The lowest point of its rim.
    pub over: Pos<Meters>,
}

/// How far either side of a point the ground is looked at for the way it falls.
const FALL_LOOK: Meters = Meters(2.0);

impl Hollow {
    /// The hollow of `heights` round `at`.
    pub fn round(heights: &Heightfield, at: Pos<Meters>) -> Hollow {
        let stretch = Stretch::round(heights, at, BODY_REACH);
        let ground = |at: u32| stretch.ground[at as usize].millimeters();
        let middle = stretch.index(stretch.middle.0, stretch.middle.1) as u32;
        let mut seen = vec![false; stretch.ground.len()];
        let mut open = BinaryHeap::from([Reverse((ground(middle), middle))]);
        seen[middle as usize] = true;
        let mut level = ground(middle);
        let mut rim = middle;
        let mut farthest = 0;
        let mut reaches = Vec::new();
        let mut spill = None;
        while let Some(Reverse((height, at))) = open.pop() {
            let (column, row) = (at % stretch.columns, at / stretch.columns);
            if height > level {
                reaches.push((level, stretch.meters(farthest)));
                level = height;
                rim = at;
            }
            let Some(away) = stretch.reached(column, row) else {
                spill = Some(HollowSpill {
                    level: GroundHeight(level).meters(),
                    over: stretch.pos(rim),
                });
                break;
            };
            farthest = farthest.max(away);
            for (next_column, next_row) in stretch.beside(column, row) {
                let next = stretch.index(next_column, next_row);
                if !std::mem::replace(&mut seen[next], true) {
                    open.push(Reverse((ground(next as u32), next as u32)));
                }
            }
        }
        reaches.push((level, stretch.meters(farthest)));
        let look = (FALL_LOOK.0 * f64::from(SAMPLES_PER_METER)) as u32;
        let (column, row) = stretch.middle;
        let height = |column: u32, row: u32| f64::from(ground(stretch.index(column, row) as u32));
        let east = height(column.saturating_sub(look), row)
            - height((column + look).min(stretch.columns - 1), row);
        let south = height(column, row.saturating_sub(look))
            - height(column, (row + look).min(stretch.rows - 1));
        let falls = (east != 0.0 || south != 0.0).then(|| Offset::new(east, south));
        Hollow {
            ground: GroundHeight(ground(middle)).meters(),
            falls,
            spill,
            reaches,
        }
    }

    /// The highest level the hollow holds: none for one the ground closes at any level.
    pub fn rim(&self) -> Option<Meters> {
        self.spill.map(|spill| spill.level)
    }

    /// How far a body at `level` must reach from the point to lie whole: none where the level
    /// lies no higher than the ground at the point, or over the hollow's rim.
    pub fn within(&self, level: Meters) -> Option<Meters> {
        let level = LiquidLevel::of(level).millimeters();
        if self
            .spill
            .is_some_and(|spill| level > GroundHeight::of(spill.level).0)
        {
            return None;
        }
        let (_, farthest) = self.reaches.iter().rfind(|(height, _)| *height < level)?;
        Some(Meters((farthest.0.ceil() + 1.0).min(BODY_REACH.0)))
    }
}

/// A ground's liquid as drawn over what its files hold.
pub struct DrawnLiquids {
    heights: Heightfield,
    surface: LiquidSurface,
    drawn: Vec<DrawnLiquid>,
    /// Each body's basin, by its place among `drawn`, filled when first needed.
    basins: Vec<OnceLock<Basin>>,
    /// What tells the ground drawn over apart from any other.
    from: Option<WorkedFrom>,
}

impl DrawnLiquids {
    /// `drawn` over the ground of `heights`, whose files lay the liquid `surface` and name it
    /// as `map` does: none where nothing is drawn.
    pub fn over(
        heights: &Heightfield,
        surface: &LiquidSurface,
        map: &LiquidMap,
        drawn: Vec<DrawnLiquid>,
    ) -> Option<Arc<DrawnLiquids>> {
        if drawn.is_empty() {
            return None;
        }
        let from = ground_version(heights, surface, map);
        Some(Arc::new(DrawnLiquids {
            heights: heights.clone(),
            surface: surface.clone(),
            basins: drawn.iter().map(|_| OnceLock::new()).collect(),
            drawn,
            from,
        }))
    }

    /// The liquid's surface with what is drawn worked in.
    pub fn surface(self: &Arc<Self>) -> LiquidSurface {
        self.surface.worked(self.tiles(), self.clone())
    }

    /// `map`, the files' own, naming each body's liquid where the body lies.
    pub fn map(self: &Arc<Self>, map: &LiquidMap) -> LiquidMap {
        map.worked(self.tiles(), self.clone())
    }

    /// What became of the body at `index` of what is drawn: none for what is no body.
    pub fn held(&self, index: usize) -> Option<BodyHeld> {
        let basin = self.basin(index)?;
        Some(if basin.wet == 0 {
            BodyHeld::Nothing
        } else if basin.spills {
            BodyHeld::Spills
        } else {
            BodyHeld::Held
        })
    }

    fn basin(&self, index: usize) -> Option<&Basin> {
        let DrawnLiquid::Body(body) = self.drawn.get(index)? else {
            return None;
        };
        Some(self.basins[index].get_or_init(|| Basin::of(body, &self.heights)))
    }

    /// Every finest tile something drawn may lie on, with what tells what may lie on it apart.
    fn tiles(&self) -> Vec<(TileKey, Option<WorkedFrom>)> {
        let tiles = self.heights.size().tiles();
        let mut reached: BTreeMap<TileKey, blake3::Hasher> = BTreeMap::new();
        for drawn in &self.drawn {
            let reach = match drawn {
                DrawnLiquid::Body(body) => {
                    let reach = body.within.0 + 2.0 / f64::from(SAMPLES_PER_METER);
                    Rect::new(body.at, Size::zero()).inflate(reach, reach)
                }
                DrawnLiquid::Dry(outline) => Rect::from_points(outline.iter().copied()),
                DrawnLiquid::Path { channel, .. } => channel.reach(),
            };
            for key in tiles_in(reach, tiles) {
                tell(drawn, reached.entry(key).or_default());
            }
        }
        reached
            .into_iter()
            .map(|(key, hasher)| {
                let from = self.from.map(|ground| {
                    let mut told = blake3::Hasher::new();
                    let kept = ground.tell(&mut told);
                    told.update(hasher.finalize().as_bytes());
                    WorkedFrom::told(&told, kept)
                });
                (key, from)
            })
            .collect()
    }

    /// Whether what the files say of the surface at the finest `(column, row)` is dry.
    fn dry_in_files(&self, column: u32, row: u32) -> bool {
        self.surface.value_at(0, column, row).is_dry()
    }
}

impl TileWorker<LiquidLevel> for DrawnLiquids {
    fn work_out(&self, key: TileKey, mut said: Vec<LiquidLevel>) -> Vec<LiquidLevel> {
        let side = TILE_PIXELS + 1;
        let (last_column, last_row) = self.surface.last_at(0);
        let place = |index: usize| {
            (
                (key.column * TILE_PIXELS + index as u32 % side).min(last_column),
                (key.row * TILE_PIXELS + index as u32 / side).min(last_row),
            )
        };
        // What is kept dry first, so a body drawn inside a dry patch lies in it.
        for drawn in &self.drawn {
            let DrawnLiquid::Dry(outline) = drawn else {
                continue;
            };
            for (index, said) in said.iter_mut().enumerate() {
                let (column, row) = place(index);
                if inside_outline(outline, Heightfield::sample_pos(column, row)) {
                    *said = LiquidLevel::DRY;
                }
            }
        }
        for (drawn_index, drawn) in self.drawn.iter().enumerate() {
            let (DrawnLiquid::Body(body), Some(basin)) = (drawn, self.basin(drawn_index)) else {
                continue;
            };
            let level = LiquidLevel::of(body.level);
            for (index, said) in said.iter_mut().enumerate() {
                let (column, row) = place(index);
                let lies = match basin.at(column, row) {
                    Lies::Wet => true,
                    // The shore holds the level too, so the surface runs level up to where
                    // the ground rises through it, but takes no other liquid's place.
                    Lies::Shore if *said == LiquidLevel::UNSAID => self.dry_in_files(column, row),
                    Lies::Shore => said.is_dry(),
                    Lies::Not => false,
                };
                if lies {
                    *said = level;
                }
            }
        }
        // A path's liquid lies at its bed's surface all the way across its bed and banks, over
        // whatever else lies there, so it runs down into a body it joins without a step.
        for drawn in &self.drawn {
            let DrawnLiquid::Path { channel, .. } = drawn else {
                continue;
            };
            channel.surface_over(&TilePoints::samples(key), |index, surface| {
                said[index] = LiquidLevel::of(Meters(surface));
            });
        }
        said
    }
}

impl TileWorker<u8> for DrawnLiquids {
    fn work_out(&self, key: TileKey, mut said: Vec<u8>) -> Vec<u8> {
        for (drawn_index, drawn) in self.drawn.iter().enumerate() {
            let (DrawnLiquid::Body(body), Some(basin)) = (drawn, self.basin(drawn_index)) else {
                continue;
            };
            for (index, said) in said.iter_mut().enumerate() {
                let column = key.column * TILE_PIXELS + index as u32 % TILE_PIXELS;
                let row = key.row * TILE_PIXELS + index as u32 / TILE_PIXELS;
                // A pixel is the body's where the body lies on any corner of it.
                let wet = (0..4)
                    .any(|corner| basin.at(column + corner % 2, row + corner / 2) == Lies::Wet);
                if wet {
                    *said = body.liquid;
                }
            }
        }
        for drawn in &self.drawn {
            let DrawnLiquid::Path { liquid, channel } = drawn else {
                continue;
            };
            channel.surface_over(&TilePoints::pixels(key), |index, _| {
                said[index] = *liquid;
            });
        }
        said
    }
}

/// How a body lies on a sample of the ground: on it, on its shore, the samples next to those it
/// lies on, or not at all.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Lies {
    Not,
    Shore,
    Wet,
}

/// Where a body lies: each sample of the stretch of ground round its point it may lie on.
struct Basin {
    first: (u32, u32),
    columns: u32,
    rows: u32,
    lies: Vec<Lies>,
    wet: usize,
    spills: bool,
}

impl Basin {
    fn of(body: &DrawnBody, heights: &Heightfield) -> Basin {
        let stretch = Stretch::round(heights, body.at, body.within);
        let level = LiquidLevel::of(body.level).millimeters();
        let under = |column: u32, row: u32| {
            stretch.ground[stretch.index(column, row)].millimeters() < level
        };
        let (columns, rows) = (stretch.columns, stretch.rows);
        let mut lies = vec![Lies::Not; stretch.ground.len()];
        let mut wet = 0;
        let mut spills = false;
        let mut open = Vec::new();
        if under(stretch.middle.0, stretch.middle.1) {
            lies[stretch.index(stretch.middle.0, stretch.middle.1)] = Lies::Wet;
            open.push(stretch.middle);
        }
        while let Some((column, row)) = open.pop() {
            wet += 1;
            for (next_column, next_row) in stretch.beside(column, row) {
                let next = stretch.index(next_column, next_row);
                if !under(next_column, next_row) || lies[next] == Lies::Wet {
                    continue;
                }
                if stretch.reached(next_column, next_row).is_some() {
                    lies[next] = Lies::Wet;
                    open.push((next_column, next_row));
                } else {
                    spills = true;
                }
            }
        }
        for row in 0..rows {
            for column in 0..columns {
                if lies[stretch.index(column, row)] != Lies::Not {
                    continue;
                }
                let beside_wet =
                    (row.saturating_sub(1)..=(row + 1).min(rows - 1)).any(|near_row| {
                        (column.saturating_sub(1)..=(column + 1).min(columns - 1)).any(
                            |near_column| lies[stretch.index(near_column, near_row)] == Lies::Wet,
                        )
                    });
                if beside_wet {
                    lies[stretch.index(column, row)] = Lies::Shore;
                }
            }
        }
        Basin {
            first: stretch.first,
            columns,
            rows,
            lies,
            wet,
            spills,
        }
    }

    fn at(&self, column: u32, row: u32) -> Lies {
        let (Some(column), Some(row)) = (
            column.checked_sub(self.first.0),
            row.checked_sub(self.first.1),
        ) else {
            return Lies::Not;
        };
        if column >= self.columns || row >= self.rows {
            return Lies::Not;
        }
        self.lies[(row * self.columns + column) as usize]
    }
}

/// The stretch of a ground a body at a point may lie on: the samples no farther than its reach
/// from the one nearest the point, and one past that each way, for the shore and to tell a
/// hollow that runs on.
struct Stretch {
    first: (u32, u32),
    columns: u32,
    rows: u32,
    /// The sample nearest the point, counted from the first.
    middle: (u32, u32),
    /// The reach in samples.
    reach: u32,
    ground: Vec<GroundHeight>,
}

impl Stretch {
    fn round(heights: &Heightfield, at: Pos<Meters>, within: Meters) -> Stretch {
        let (columns_in_all, rows_in_all) = heights.samples();
        let middle = heights.sample_near(at);
        let reach = (within.0 * f64::from(SAMPLES_PER_METER)).floor() as u32;
        let low = |middle: u32| middle.saturating_sub(reach + 1);
        let high = |middle: u32, samples: u32| (middle + reach + 1).min(samples - 1);
        let first = (low(middle.0), low(middle.1));
        let columns = high(middle.0, columns_in_all) - first.0 + 1;
        let rows = high(middle.1, rows_in_all) - first.1 + 1;
        Stretch {
            first,
            columns,
            rows,
            middle: (middle.0 - first.0, middle.1 - first.1),
            reach,
            ground: heights.block((i64::from(first.0), i64::from(first.1)), columns, rows),
        }
    }

    fn index(&self, column: u32, row: u32) -> usize {
        (row * self.columns + column) as usize
    }

    /// How far sample `(column, row)` lies from the middle, in samples squared: none past the
    /// reach.
    fn reached(&self, column: u32, row: u32) -> Option<i64> {
        let (dx, dy) = (
            i64::from(column) - i64::from(self.middle.0),
            i64::from(row) - i64::from(self.middle.1),
        );
        let away = dx * dx + dy * dy;
        (away <= i64::from(self.reach) * i64::from(self.reach)).then_some(away)
    }

    /// The samples beside `(column, row)`, across and down.
    fn beside(&self, column: u32, row: u32) -> impl Iterator<Item = (u32, u32)> {
        [
            (column.checked_sub(1), Some(row)),
            (
                Some(column + 1).filter(|next| *next < self.columns),
                Some(row),
            ),
            (Some(column), row.checked_sub(1)),
            (Some(column), Some(row + 1).filter(|next| *next < self.rows)),
        ]
        .into_iter()
        .filter_map(|(column, row)| Some((column?, row?)))
    }

    /// `away`, samples squared, in metres.
    fn meters(&self, away: i64) -> Meters {
        Meters((away as f64).sqrt() / f64::from(SAMPLES_PER_METER))
    }

    /// Where the sample at `index` lies on the ground.
    fn pos(&self, index: u32) -> Pos<Meters> {
        Heightfield::sample_pos(
            self.first.0 + index % self.columns,
            self.first.1 + index / self.columns,
        )
    }
}

/// What tells the ground the liquid is drawn over apart from any other.
fn ground_version(
    heights: &Heightfield,
    surface: &LiquidSurface,
    map: &GroundGrid<u8>,
) -> Option<WorkedFrom> {
    let mut hasher = blake3::Hasher::new();
    let told = [
        heights.said_version()?,
        surface.said_version()?,
        map.said_version()?,
    ]
    .map(|said| said.tell(&mut hasher));
    let kept = told.iter().all(|kept| *kept);
    Some(WorkedFrom::told(&hasher, kept))
}

/// Tells `hasher` all that `drawn` is worked out from, beside the ground.
fn tell(drawn: &DrawnLiquid, hasher: &mut blake3::Hasher) {
    let point = |hasher: &mut blake3::Hasher, at: Pos<Meters>| {
        hasher.update(&at.x.to_le_bytes());
        hasher.update(&at.y.to_le_bytes());
    };
    match drawn {
        DrawnLiquid::Body(body) => {
            hasher.update(&[0, body.liquid]);
            point(hasher, body.at);
            hasher.update(&body.level.0.to_le_bytes());
            hasher.update(&body.within.0.to_le_bytes());
        }
        DrawnLiquid::Dry(outline) => {
            hasher.update(&[1]);
            hasher.update(&(outline.len() as u64).to_le_bytes());
            for at in outline {
                point(hasher, *at);
            }
        }
        DrawnLiquid::Path { liquid, channel } => {
            hasher.update(&[2, *liquid]);
            channel.tell(hasher);
        }
    }
}
