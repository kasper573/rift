//! Liquid drawn on a ground beside what its files hold. A body fills the hollow round a point up
//! to a level: it lies wherever the ground lies under that level and is joined to the point by
//! ground that does, no farther from the point than the body reaches, so its shore is wherever
//! the ground rises over the level. A patch kept dry holds none of the liquid the files lay
//! there. A path lies in the bed cut for it, at the surface the bed gives it. The liquid's
//! surface and its map as played are the files' with these worked in, a tile at a time, each
//! body filled when a tile it may lie on is first read.

use std::any::Any;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap};
use std::ops::Range;
use std::sync::{Arc, OnceLock};

use super::groundwork::{Channel, TilePoints, tiles_in};
use super::values::Value;
use super::worked::{PieceTold, PiecesApart, TileWindow, TileWorker, WorkedFrom};
use super::{
    GroundHeight, GroundReads, Heightfield, Level, LiquidLevel, LiquidMap, LiquidSurface,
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

impl DrawnLiquid {
    /// The ground it may lie on.
    fn reach(&self) -> Rect<Meters> {
        match self {
            DrawnLiquid::Body(body) => {
                let reach = body.within.0 + 2.0 / f64::from(SAMPLES_PER_METER);
                Rect::new(body.at, Size::zero()).inflate(reach, reach)
            }
            DrawnLiquid::Dry(outline) => Rect::from_points(outline.iter().copied()),
            DrawnLiquid::Path { channel, .. } => channel.reach(),
        }
    }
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
        let mut ground = stretch.ground(heights);
        let middle = stretch.index(stretch.middle.0, stretch.middle.1) as u32;
        let mut seen = vec![false; stretch.samples()];
        let mut open = BinaryHeap::from([Reverse((ground(middle), middle))]);
        // What lies no higher than the level is filled in any order.
        let mut filled = Vec::new();
        seen[middle as usize] = true;
        let mut level = ground(middle);
        let mut rim = middle;
        let mut farthest = 0;
        let mut reaches = Vec::new();
        let mut spill = None;
        while let Some((height, at)) =
            (filled.pop().map(|at| (level, at))).or_else(|| Some(open.pop()?.0))
        {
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
                if std::mem::replace(&mut seen[next], true) {
                    continue;
                }
                let lies = ground(next as u32);
                if lies <= level {
                    filled.push(next as u32);
                } else {
                    open.push(Reverse((lies, next as u32)));
                }
            }
        }
        reaches.push((level, stretch.meters(farthest)));
        let look = (FALL_LOOK.0 * f64::from(SAMPLES_PER_METER)) as u32;
        let (column, row) = stretch.middle;
        let lowest = GroundHeight(ground(middle)).meters();
        let mut height =
            |column: u32, row: u32| f64::from(ground(stretch.index(column, row) as u32));
        let east = height(column.saturating_sub(look), row)
            - height((column + look).min(stretch.columns - 1), row);
        let south = height(column, row.saturating_sub(look))
            - height(column, (row + look).min(stretch.rows - 1));
        let falls = (east != 0.0 || south != 0.0).then(|| Offset::new(east, south));
        Hollow {
            ground: lowest,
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
}

impl DrawnLiquids {
    /// `drawn` over the ground of `heights`, whose files lay the liquid `surface`: none where
    /// nothing is drawn.
    pub fn over(
        heights: &Heightfield,
        surface: &LiquidSurface,
        drawn: Vec<DrawnLiquid>,
    ) -> Option<Arc<DrawnLiquids>> {
        if drawn.is_empty() {
            return None;
        }
        Some(Arc::new(DrawnLiquids {
            heights: heights.clone(),
            surface: surface.clone(),
            basins: drawn.iter().map(|_| OnceLock::new()).collect(),
            drawn,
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

    fn basin(&self, index: usize) -> Option<&Basin> {
        let DrawnLiquid::Body(body) = self.drawn.get(index)? else {
            return None;
        };
        Some(self.basins[index].get_or_init(|| Basin::of(body, &self.heights)))
    }

    /// Every finest tile something drawn may lie on, with what tells what may lie on it apart:
    /// what is drawn there, with the ground all over where a body or a path may lie, which
    /// decides where it lies, beside what the files say round the tile.
    fn tiles(&self) -> Vec<(TileKey, Option<WorkedFrom>)> {
        let tiles = self.heights.size().tiles();
        let mut reached: BTreeMap<TileKey, Option<(blake3::Hasher, bool)>> = BTreeMap::new();
        let said = self.heights.said_tiles();
        for drawn in &self.drawn {
            let reach = drawn.reach();
            let lies_by_ground = !matches!(drawn, DrawnLiquid::Dry(_));
            let ground = lies_by_ground.then(|| said.version_within(reach));
            for key in tiles_in(reach, tiles) {
                let told = reached
                    .entry(key)
                    .or_insert_with(|| Some((blake3::Hasher::new(), true)));
                let Some((hasher, kept)) = told else {
                    continue;
                };
                tell(drawn, hasher);
                match ground {
                    None => {}
                    Some(Some(ground)) => *kept = ground.tell(hasher) && *kept,
                    Some(None) => *told = None,
                }
            }
        }
        reached
            .into_iter()
            .map(|(key, told)| {
                (
                    key,
                    told.map(|(hasher, kept)| WorkedFrom::told(&hasher, kept)),
                )
            })
            .collect()
    }

    /// The ground outside which these lay the same liquid over the same files' as `before` does.
    fn drawn_apart(&self, before: &DrawnLiquids) -> Vec<Rect<Meters>> {
        let told = |liquids: &DrawnLiquids| -> Vec<PieceTold> {
            (liquids.drawn.iter())
                .map(|drawn| {
                    let mut hasher = blake3::Hasher::new();
                    tell(drawn, &mut hasher);
                    *hasher.finalize().as_bytes()
                })
                .collect()
        };
        let PiecesApart { apart, alike } = PiecesApart::between(&told(self), &told(before));
        let mut under: Vec<Rect<Meters>> = Vec::new();
        for (liquids, apart) in [self, before].into_iter().zip(apart) {
            under.extend(apart.into_iter().map(|at| liquids.drawn[at].reach()));
        }
        let lies = self.heights.differing(&before.heights);
        for [now, was] in alike {
            let reach = self.drawn[now].reach();
            if !lies.iter().any(|rect| rect.intersects(&reach)) {
                continue;
            }
            match (&self.drawn[now], &before.drawn[was]) {
                (DrawnLiquid::Path { channel, .. }, DrawnLiquid::Path { channel: was, .. }) => {
                    under.extend(channel.lies_apart(was, &lies));
                }
                _ => {
                    if let (Some(now), Some(was)) = (self.basin(now), before.basin(was)) {
                        under.extend(now.apart(was));
                    }
                }
            }
        }
        under
    }

    /// Whether what the files say of the surface at the finest `(column, row)` is dry.
    fn dry_in_files(&self, column: u32, row: u32) -> bool {
        self.surface
            .read_beneath()
            .value_at(0, column, row)
            .is_dry()
    }
}

impl TileWorker<LiquidLevel> for DrawnLiquids {
    fn work_out(
        &self,
        key: TileKey,
        mut said: Vec<LiquidLevel>,
        window: &TileWindow,
    ) -> Vec<LiquidLevel> {
        let side = (TILE_PIXELS + 1) as usize;
        let (last_column, last_row) = self.surface.last_at(0);
        let columns = finest(key.column, side, last_column);
        let rows = finest(key.row, side, last_row);
        // What is kept dry first, so a body drawn inside a dry patch lies in it.
        for drawn in &self.drawn {
            let DrawnLiquid::Dry(outline) = drawn else {
                continue;
            };
            let bounds = Rect::from_points(outline.iter().copied());
            for (down, &row) in rows.iter().enumerate() {
                if !window.rows.contains(&(down as u32))
                    || !(bounds.min_y()..=bounds.max_y())
                        .contains(&Heightfield::sample_pos(0, row).y)
                {
                    continue;
                }
                for (across, &column) in columns.iter().enumerate() {
                    if inside_outline(outline, Heightfield::sample_pos(column, row)) {
                        said[down * side + across] = LiquidLevel::DRY;
                    }
                }
            }
        }
        for (drawn_index, drawn) in self.drawn.iter().enumerate() {
            let (DrawnLiquid::Body(body), Some(basin)) = (drawn, self.basin(drawn_index)) else {
                continue;
            };
            let level = LiquidLevel::of(body.level);
            let (across, down) = basin.over((&columns, &rows), 0, window);
            for (down, &row) in rows.iter().enumerate().take(down.end).skip(down.start) {
                for (across, &column) in columns
                    .iter()
                    .enumerate()
                    .take(across.end)
                    .skip(across.start)
                {
                    let said = &mut said[down * side + across];
                    let lies = match basin.at(column, row) {
                        Lies::Wet => true,
                        // The shore holds the level too, so the surface runs level up to where
                        // the ground rises through it, but takes no other liquid's place.
                        Lies::Shore if *said == LiquidLevel::UNSAID => {
                            self.dry_in_files(column, row)
                        }
                        Lies::Shore => said.is_dry(),
                        Lies::Not => false,
                    };
                    if lies {
                        *said = level;
                    }
                }
            }
        }
        // A path's liquid lies at its bed's surface all the way across its bed and banks, over
        // whatever else lies there, so it runs down into a body it joins without a step.
        for drawn in &self.drawn {
            let DrawnLiquid::Path { channel, .. } = drawn else {
                continue;
            };
            channel.surface_over(&TilePoints::samples(key, window), |index, surface| {
                said[index] = LiquidLevel::of(Meters(surface));
            });
        }
        said
    }

    fn says_all(&self) -> bool {
        false
    }

    fn reach(&self) -> Vec<Rect<Meters>> {
        self.drawn.iter().map(DrawnLiquid::reach).collect()
    }

    fn apart(&self, before: &dyn Any) -> Option<Vec<Rect<Meters>>> {
        Some(self.drawn_apart(before.downcast_ref::<DrawnLiquids>()?))
    }
}

impl TileWorker<u8> for DrawnLiquids {
    fn work_out(&self, key: TileKey, mut said: Vec<u8>, window: &TileWindow) -> Vec<u8> {
        let side = TILE_PIXELS as usize;
        let columns = finest(key.column, side, u32::MAX);
        let rows = finest(key.row, side, u32::MAX);
        for (drawn_index, drawn) in self.drawn.iter().enumerate() {
            let (DrawnLiquid::Body(body), Some(basin)) = (drawn, self.basin(drawn_index)) else {
                continue;
            };
            // A pixel is the body's where the body lies on any corner of it.
            let (across, down) = basin.over((&columns, &rows), 1, window);
            for (down, &row) in rows.iter().enumerate().take(down.end).skip(down.start) {
                for (across, &column) in columns
                    .iter()
                    .enumerate()
                    .take(across.end)
                    .skip(across.start)
                {
                    let wet = (0..4)
                        .any(|corner| basin.at(column + corner % 2, row + corner / 2) == Lies::Wet);
                    if wet {
                        said[down * side + across] = body.liquid;
                    }
                }
            }
        }
        for drawn in &self.drawn {
            let DrawnLiquid::Path { liquid, channel } = drawn else {
                continue;
            };
            channel.surface_over(&TilePoints::pixels(key, window), |index, _| {
                said[index] = *liquid;
            });
        }
        said
    }

    fn says_all(&self) -> bool {
        false
    }

    fn reach(&self) -> Vec<Rect<Meters>> {
        self.drawn.iter().map(DrawnLiquid::reach).collect()
    }

    fn apart(&self, before: &dyn Any) -> Option<Vec<Rect<Meters>>> {
        Some(self.drawn_apart(before.downcast_ref::<DrawnLiquids>()?))
    }
}

/// The finest column or row of the ground each of a tile's `side` values along an axis lies
/// on, from the tile's `place` along it: none past `last`, where the ground ends.
fn finest(place: u32, side: usize, last: u32) -> Vec<u32> {
    (0..side as u32)
        .map(|along| (place * TILE_PIXELS + along).min(last))
        .collect()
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
}

impl Basin {
    fn of(body: &DrawnBody, heights: &Heightfield) -> Basin {
        let stretch = Stretch::round(heights, body.at, body.within);
        let level = LiquidLevel::of(body.level).millimeters();
        let mut ground = stretch.ground(heights);
        let mut under = |column: u32, row: u32| ground(stretch.index(column, row) as u32) < level;
        let (columns, rows) = (stretch.columns, stretch.rows);
        let mut lies = vec![Lies::Not; stretch.samples()];
        let mut open = Vec::new();
        if under(stretch.middle.0, stretch.middle.1) {
            lies[stretch.index(stretch.middle.0, stretch.middle.1)] = Lies::Wet;
            open.push(stretch.middle);
        }
        while let Some((column, row)) = open.pop() {
            for (next_column, next_row) in stretch.beside(column, row) {
                let next = stretch.index(next_column, next_row);
                if !under(next_column, next_row) || lies[next] == Lies::Wet {
                    continue;
                }
                if stretch.reached(next_column, next_row).is_some() {
                    lies[next] = Lies::Wet;
                    open.push((next_column, next_row));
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
        }
    }

    /// The ground the body lies on otherwise than in `was`, the same body on another ground.
    fn apart(&self, was: &Basin) -> Option<Rect<Meters>> {
        let columns = self.columns as usize;
        let samples = (self.lies.iter().zip(&was.lies).enumerate())
            .filter(|(_, (now, was))| now != was)
            .map(|(at, _)| ((at % columns) as u32, (at / columns) as u32));
        let place =
            |(column, row)| Heightfield::sample_pos(self.first.0 + column, self.first.1 + row);
        let mut samples = samples.map(place).peekable();
        samples.peek()?;
        Some(Rect::from_points(samples))
    }

    /// Which of `columns` and `rows`, the finest each value of a tile lies on, the body may lie
    /// on: those in `window` whose sample, or one up to `beyond` samples east or south of it,
    /// lies within its stretch.
    fn over(
        &self,
        (columns, rows): (&[u32], &[u32]),
        beyond: u32,
        window: &TileWindow,
    ) -> (Range<usize>, Range<usize>) {
        let span = |values: &[u32], (first, count): (u32, u32), asked: &Range<u32>| {
            let from = first.saturating_sub(beyond);
            let low = values.partition_point(|&value| value < from);
            let high = values.partition_point(|&value| value < first + count);
            low.max(asked.start as usize)..high.min(asked.end as usize)
        };
        (
            span(columns, (self.first.0, self.columns), &window.columns),
            span(rows, (self.first.1, self.rows), &window.rows),
        )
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
        }
    }

    fn samples(&self) -> usize {
        self.columns as usize * self.rows as usize
    }

    /// How high the ground of `heights` lies at the sample at each index, in millimetres, read as
    /// it is asked for: a hollow is most often far smaller than the stretch a body may reach.
    fn ground<'g>(&self, heights: &'g Heightfield) -> impl FnMut(u32) -> i32 + use<'g> {
        let mut reader = GroundReads::new(heights, false).reader();
        let (first, columns) = (self.first, self.columns);
        move |at| {
            let sample = reader.index(first.0 + at % columns, first.1 + at / columns);
            sample.millimeters()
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
