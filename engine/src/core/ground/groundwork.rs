//! Groundwork: how what is laid on an area shapes the ground under it. A floor or a building
//! levels the ground inside its outline, a way grades it along its path, and a liquid's path
//! cuts its bed. The ground as played is the ground its files hold with the groundwork worked
//! in: first the beds, then the grades, then the levels, each kind in the order it was laid, a
//! later one over an earlier. It is worked out a tile at a time, when the tile is first read,
//! from nothing but the files and the groundwork that reaches the tile, by sums that come out
//! the same on every machine, so nothing worked out is ever written into the files, and what
//! laid it can move and leave no scar.

use std::any::Any;
use std::cell::OnceCell;
use std::collections::BTreeSet;
use std::sync::{Arc, OnceLock};

use bevy::math::DVec2;

use super::pieces::{GroundPiece, GroundPieces, PieceApart, PieceOrder, tiles_under};
use super::worked::{TileWindow, TileWorker, WorkedFrom};
use super::{
    GroundHeight, HeightReads, Heightfield, Level, SAMPLES_PER_METER, TILE_PIXELS, TileKey,
};
use crate::core::content::Content;
use crate::core::geometry::{inside_outline, sides_crossing};
use crate::core::math::{Pos, Rect, Size};
use crate::core::units::{Degrees, GROUND_ORIGIN, Meters};

/// The farthest groundwork reaches past what laid it: the widest a skirt, a shoulder or a bank
/// may be, which bounds the tiles a piece of groundwork can touch.
pub const GROUNDWORK_REACH: Meters = Meters(64.0);

/// How something laid on an area shapes the ground under it.
#[derive(Clone, Debug, PartialEq)]
pub enum Groundwork {
    /// The ground inside `outline` lies at `height`. Outside, it comes back to the ground as it
    /// lay over `skirt` metres. Where it `drops`, only ground that lay higher does: ground that
    /// lay lower beside the outline is left as it lay, a sheer drop whatever laid the level
    /// holds with a wall.
    Level {
        outline: Vec<Pos<Meters>>,
        height: Meters,
        skirt: Meters,
        drops: bool,
    },
    /// The ground along `path` runs no steeper than `steepest`, flat across `width`, coming back
    /// to the ground as it lay over `shoulder` metres either side. At each end of the path it
    /// lies as the ground lay there, and nothing before or past the path is shaped.
    Grade {
        path: Vec<Pos<Meters>>,
        width: Meters,
        shoulder: Meters,
        steepest: Degrees,
    },
    /// A bed cut along `path`, as wide and deep as each point says, its liquid's surface never
    /// rising on the way down. Its banks come back to the ground as it lay over `bank` metres
    /// either side. It is cut no deeper than `deepest` under the ground as it lay: where it
    /// would have to be, it ends. A bed that `joins` a liquid lying at that level where it ends
    /// runs down to that level and no lower.
    Bed {
        path: Vec<BedPoint>,
        bank: Meters,
        deepest: Meters,
        joins: Option<Meters>,
    },
}

impl Groundwork {
    /// Whether it sets the ground at `at` itself, whatever the ground lay at: inside a level's
    /// outline, across a grade's width or a bed's, short of the skirt, shoulder or banks that
    /// come back to the ground as it lay.
    pub fn holds(&self, at: Pos<Meters>) -> bool {
        let at = DVec2::new(at.x, at.y);
        let within = |from: Pos<Meters>, to: Pos<Meters>, half: f64| {
            let (from, to) = (DVec2::new(from.x, from.y), DVec2::new(to.x, to.y));
            let along = to - from;
            let share = if along.length_squared() > 0.0 {
                ((at - from).dot(along) / along.length_squared()).clamp(0.0, 1.0)
            } else {
                0.0
            };
            at.distance(from + along * share) <= half
        };
        match self {
            Groundwork::Level { outline, .. } => inside_outline(outline, Pos::new(at.x, at.y)),
            Groundwork::Grade { path, width, .. } => path
                .windows(2)
                .any(|pair| within(pair[0], pair[1], width.0 / 2.0)),
            Groundwork::Bed { path, .. } => path.windows(2).any(|pair| {
                within(
                    pair[0].at,
                    pair[1].at,
                    pair[0].width.0.max(pair[1].width.0) / 2.0,
                )
            }),
        }
    }
}

/// A point of a bed's path: how wide the bed is there, and how deep its liquid stands in it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BedPoint {
    pub at: Pos<Meters>,
    pub width: Meters,
    pub depth: Meters,
}

/// What a module of a scene lays on the ground, given the ground it stands on: as the files
/// hold it, with the floors laid on it worked in.
pub trait LaysGroundwork {
    fn groundwork(&self, content: &Content, floored: HeightReads<'_>) -> Vec<Groundwork>;
}

/// A ground's heights with groundwork worked in, each piece at its place `K` among those of its kind:
/// first the beds, then the grades, then the levels.
pub struct Groundworks<K: PieceOrder = usize> {
    files: Heightfield,
    /// The heights each piece that rises and falls with the ground along itself was graded by.
    graded_by: Heightfield,
    works: GroundPieces<(WorkKind, K), ReadiedWork>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum WorkKind {
    Bed,
    Grade,
    Level,
}

impl WorkKind {
    fn of(work: &Groundwork) -> WorkKind {
        match work {
            Groundwork::Bed { .. } => WorkKind::Bed,
            Groundwork::Grade { .. } => WorkKind::Grade,
            Groundwork::Level { .. } => WorkKind::Level,
        }
    }
}

/// The groundwork that is taken up, and that which is laid, each at its place.
pub struct GroundworkChange<'a, K> {
    pub went: Vec<(K, &'a Groundwork)>,
    pub came: Vec<(K, &'a Groundwork)>,
}

impl Groundworks {
    /// `groundwork` over the ground whose files hold `heights`: none where there is none.
    pub fn over(heights: &Heightfield, groundwork: &[Groundwork]) -> Option<Arc<Groundworks>> {
        let laid = GroundworkChange {
            went: Vec::new(),
            came: groundwork.iter().enumerate().collect(),
        };
        (!groundwork.is_empty()).then(|| Arc::new(Groundworks::laid(heights, laid)))
    }

    /// The bed the groundwork at `index` of those handed in cuts: none for what is no bed.
    pub fn channel(&self, index: usize) -> Option<Arc<Channel>> {
        match &self.works.at((WorkKind::Bed, index))?.work {
            Work::Bed(channel) => Some(channel.clone()),
            _ => None,
        }
    }
}

impl<K: PieceOrder> Groundworks<K> {
    /// The groundwork that comes over the ground whose files hold `heights`.
    pub fn laid(heights: &Heightfield, laid: GroundworkChange<K>) -> Groundworks<K> {
        let none = Groundworks {
            files: heights.clone(),
            graded_by: heights.clone(),
            works: GroundPieces::default(),
        };
        none.after(heights, laid)
    }

    /// The groundwork as `change` leaves it, over the ground whose files hold `heights` now: it costs
    /// what changed of the two.
    pub fn after(&self, heights: &Heightfield, change: GroundworkChange<K>) -> Groundworks<K> {
        let mut works = self.works.clone();
        for (at, work) in change.went {
            works.take_up((WorkKind::of(work), at));
        }
        let said = OnceCell::new();
        let along = |work: &Work| {
            let reach = work.reads_along()?;
            Some(
                said.get_or_init(|| heights.said_tiles())
                    .version_within(reach),
            )
        };
        let ready = |work: Work| {
            let along = along(&work);
            Arc::new(ReadiedWork { work, along })
        };
        for (at, work) in change.came {
            works.lay((WorkKind::of(work), at), ready(Work::of(work, heights)));
        }
        for changed in heights.read_otherwise(&self.files) {
            let under: Vec<_> = (works.near(changed))
                .filter_map(|(at, readied)| Some((at, readied.work.over(heights)?)))
                .collect();
            for (at, work) in under {
                works.lay(at, ready(work));
            }
        }
        Groundworks {
            files: heights.clone(),
            graded_by: heights.clone(),
            works,
        }
    }

    /// The heights as played.
    pub fn heights(self: &Arc<Self>) -> Heightfield {
        let tiles = self.works.tiles(self.files.size()).into_iter();
        let tiles = tiles.map(|key| (key, self.told_on(key).flatten()));
        self.files.worked(tiles, self.clone())
    }

    /// The heights as played, going on from `was` and the heights it made: it costs what changed since.
    pub fn heights_after(
        self: &Arc<Self>,
        (was, heights): (&Groundworks<K>, &Heightfield),
    ) -> Heightfield {
        if self.works.is_empty() {
            return self.files.clone();
        }
        let size = self.files.size();
        let changed = self.works.apart(&was.works).into_iter();
        let changed: BTreeSet<TileKey> = changed
            .flat_map(|piece| match piece {
                PieceApart::Otherwise(piece) => tiles_under(piece.reach(), size),
                PieceApart::Alike { now, .. } => tiles_under(now.reach(), size),
            })
            .collect();
        let told = |key| self.told_on(key);
        (self.files)
            .worked_again((heights, &was.files), changed, told, self.clone())
            .unwrap_or_else(|| self.heights())
    }

    /// What tells the groundwork that reaches the tile at `key` apart, with what the files say along
    /// each piece that reads them all along itself: none where no groundwork does, and none that can
    /// be told where a file's version can't.
    fn told_on(&self, key: TileKey) -> Option<Option<WorkedFrom>> {
        let mut told: Option<Option<(blake3::Hasher, bool)>> = None;
        for (readied, piece) in self.works.on_tile(key) {
            let telling = told.get_or_insert_with(|| Some((blake3::Hasher::new(), true)));
            let Some((hasher, kept)) = telling else {
                continue;
            };
            hasher.update(piece);
            match readied.along {
                None => {}
                Some(Some(files)) => *kept = files.tell(hasher) && *kept,
                Some(None) => *telling = None,
            }
        }
        Some(told?.map(|(hasher, kept)| WorkedFrom::told(&hasher, kept)))
    }
}

impl<K: PieceOrder> TileWorker<GroundHeight> for Groundworks<K> {
    /// The whole tile is said, as a tile a brush touched is: what the files leave to the level
    /// above is made from it first, so the groundwork blends into the very ground it lies in.
    fn work_out(
        &self,
        key: TileKey,
        mut said: Vec<GroundHeight>,
        window: &TileWindow,
    ) -> Vec<GroundHeight> {
        let first = (
            i64::from(key.column * TILE_PIXELS + window.columns.start),
            i64::from(key.row * TILE_PIXELS + window.rows.start),
        );
        let (columns, rows) = (window.columns.len() as u32, window.rows.len() as u32);
        let lay = self.files.block_at(key.level, first, columns, rows);
        let points = TilePoints::samples(key, window);
        let mut heights = vec![0.0; said.len()];
        for (at, lay) in window.places(points.side).zip(lay) {
            heights[at] = f64::from(lay.millimeters()) / 1000.0;
        }
        for (readied, _) in self.works.on_tile(key) {
            readied.work.shape(&points, &mut heights);
        }
        let relief = self.files.relief();
        for at in window.places(points.side) {
            said[at] = GroundHeight::of(relief.clamp(Meters(heights[at])));
        }
        said
    }

    fn says_all(&self) -> bool {
        true
    }

    fn reach(&self) -> Vec<Rect<Meters>> {
        self.works.every().map(GroundPiece::reach).collect()
    }

    fn apart(&self, before: &dyn Any) -> Option<Vec<Rect<Meters>>> {
        let before = before.downcast_ref::<Groundworks<K>>()?;
        let apart = self.works.apart(&before.works);
        let lies = if apart.is_empty() {
            Vec::new()
        } else {
            self.graded_by.differing(&before.graded_by)
        };
        let apart = apart.into_iter().flat_map(|piece| match piece {
            PieceApart::Otherwise(piece) => vec![piece.reach()],
            PieceApart::Alike { now, was } => now.work.lies_apart(&was.work, &lies),
        });
        Some(apart.collect())
    }

    fn over(&self, files: &Heightfield) -> Option<Arc<dyn TileWorker<GroundHeight>>> {
        Some(Arc::new(Groundworks {
            files: files.clone(),
            graded_by: self.graded_by.clone(),
            works: self.works.clone(),
        }))
    }
}

/// A piece of groundwork readied to shape tiles of a ground.
struct ReadiedWork {
    work: Work,
    /// What the ground's files say along it, for one that reads them all along itself: none that can
    /// be told where a file's version can't.
    along: Option<Option<WorkedFrom>>,
}

impl GroundPiece for ReadiedWork {
    fn reach(&self) -> Rect<Meters> {
        self.work.reach()
    }

    fn tell(&self, hasher: &mut blake3::Hasher) {
        self.work.tell(hasher);
    }
}

/// The finest tiles of a ground `across` by `down` of them that `reach` touches.
pub(super) fn tiles_in(reach: Rect<Meters>, (across, down): (u32, u32)) -> Vec<TileKey> {
    let side = f64::from(TILE_PIXELS) / f64::from(SAMPLES_PER_METER);
    let tile = |along: f64, tiles: u32| {
        ((along / side).floor().max(0.0) as u32).min(tiles.saturating_sub(1))
    };
    let (low, high) = (reach.min() - GROUND_ORIGIN, reach.max() - GROUND_ORIGIN);
    let mut tiles = Vec::new();
    for row in tile(low.y, down)..=tile(high.y, down) {
        for column in tile(low.x, across)..=tile(high.x, across) {
            tiles.push(TileKey {
                level: 0,
                column,
                row,
            });
        }
    }
    tiles
}

/// The points of a tile a piece of groundwork is asked about: `side` each way, `step` apart,
/// from `first`.
pub(super) struct TilePoints<'a> {
    first: DVec2,
    step: f64,
    side: u32,
    /// Those asked about.
    window: &'a TileWindow,
}

impl<'a> TilePoints<'a> {
    /// The samples of the tile at `key`.
    pub(super) fn samples(key: TileKey, window: &'a TileWindow) -> TilePoints<'a> {
        TilePoints::of(key, (0.0, TILE_PIXELS + 1), window)
    }

    /// The middles of the pixels of the tile at `key`.
    pub(super) fn pixels(key: TileKey, window: &'a TileWindow) -> TilePoints<'a> {
        TilePoints::of(key, (0.5, TILE_PIXELS), window)
    }

    fn of(key: TileKey, (into, side): (f64, u32), window: &'a TileWindow) -> TilePoints<'a> {
        let step = TileKey::spacing(key.level).0;
        TilePoints {
            first: DVec2::new(
                GROUND_ORIGIN.x + (f64::from(key.column * TILE_PIXELS) + into) * step,
                GROUND_ORIGIN.y + (f64::from(key.row * TILE_PIXELS) + into) * step,
            ),
            step,
            side,
            window,
        }
    }

    fn at(&self, column: u32, row: u32) -> DVec2 {
        self.first + DVec2::new(f64::from(column), f64::from(row)) * self.step
    }

    /// The columns and rows of the lattice whose points lie within `low` to `high`.
    fn within(&self, low: DVec2, high: DVec2) -> (std::ops::Range<u32>, std::ops::Range<u32>) {
        let range = |low: f64, high: f64, first: f64, asked: &std::ops::Range<u32>| {
            let from = ((low - first) / self.step).ceil().max(0.0) as u32;
            let to = ((high - first) / self.step).floor();
            if to < 0.0 {
                return 0..0;
            }
            let from = from.clamp(asked.start, asked.end);
            from..(to as u32 + 1).clamp(from, asked.end)
        };
        (
            range(low.x, high.x, self.first.x, &self.window.columns),
            range(low.y, high.y, self.first.y, &self.window.rows),
        )
    }

    fn index(&self, column: u32, row: u32) -> usize {
        (row * self.side + column) as usize
    }

    /// Calls `visit` with the place among the points of every one inside `outline`.
    pub(super) fn inside(&self, outline: &[Pos<Meters>], mut visit: impl FnMut(usize)) {
        let (low, high) = bounds(outline.iter().map(|at| DVec2::new(at.x, at.y)));
        let (columns, rows) = self.within(low, high);
        for row in rows {
            let crossings = Crossings::at(outline, self.at(0, row).y);
            for column in columns.clone() {
                if crossings.hold(self.at(column, row).x) {
                    visit(self.index(column, row));
                }
            }
        }
    }
}

/// One piece of groundwork readied to shape tiles.
enum Work {
    Level(Levelled),
    Grade(Arc<Graded>),
    Bed(Arc<Channel>),
}

impl Work {
    fn of(work: &Groundwork, files: &Heightfield) -> Work {
        match work {
            Groundwork::Level {
                outline,
                height,
                skirt,
                drops,
            } => Work::Level(Levelled {
                outline: outline.clone(),
                height: height.0,
                skirt: skirt.0.clamp(0.0, GROUNDWORK_REACH.0),
                drops: *drops,
            }),
            Groundwork::Grade {
                path,
                width,
                shoulder,
                steepest,
            } => Work::Grade(Arc::new(Graded {
                line: Line::of(path.iter().map(|at| DVec2::new(at.x, at.y))),
                half: width.0 / 2.0,
                shoulder: shoulder.0.clamp(0.0, GROUNDWORK_REACH.0),
                rises: rise_of(*steepest),
                files: files.clone(),
                profile: OnceLock::new(),
            })),
            Groundwork::Bed {
                path,
                bank,
                deepest,
                joins,
            } => Work::Bed(Arc::new(Channel {
                line: Line::of(path.iter().map(|point| DVec2::new(point.at.x, point.at.y))),
                points: path.clone(),
                bank: bank.0.clamp(0.0, GROUNDWORK_REACH.0),
                deepest: deepest.0,
                joins: joins.map(|level| level.0),
                files: files.clone(),
                profile: OnceLock::new(),
            })),
        }
    }

    /// The stretch of ground the work may shape.
    fn reach(&self) -> Rect<Meters> {
        let (low, high, past) = match self {
            Work::Level(level) => {
                let (low, high) = bounds(level.outline.iter().map(|at| DVec2::new(at.x, at.y)));
                (low, high, level.skirt)
            }
            Work::Grade(grade) => {
                let (low, high) = bounds(grade.line.points.iter().copied());
                (low, high, grade.half + grade.shoulder)
            }
            Work::Bed(channel) => return channel.reach(),
        };
        reach_of(low, high, past)
    }

    /// The stretch of ground whose files the work reads all along itself, wherever it shapes:
    /// none for one that reads them only where it shapes them.
    fn reads_along(&self) -> Option<Rect<Meters>> {
        match self {
            Work::Level(_) => None,
            Work::Grade(_) | Work::Bed(_) => Some(self.reach()),
        }
    }

    /// The same work readied over a ground whose files are `files`: none for one that reads them only
    /// where it shapes them.
    fn over(&self, files: &Heightfield) -> Option<Work> {
        match self {
            Work::Level(_) => None,
            Work::Grade(grade) => Some(Work::Grade(Arc::new(Graded {
                line: grade.line.clone(),
                files: files.clone(),
                profile: OnceLock::new(),
                ..**grade
            }))),
            Work::Bed(channel) => Some(Work::Bed(Arc::new(Channel {
                line: channel.line.clone(),
                points: channel.points.clone(),
                files: files.clone(),
                profile: OnceLock::new(),
                ..**channel
            }))),
        }
    }

    /// Tells `hasher` all the work is worked out from, beside the ground's files.
    fn tell(&self, hasher: &mut blake3::Hasher) {
        let number = |hasher: &mut blake3::Hasher, value: f64| {
            hasher.update(&value.to_le_bytes());
        };
        let points = |hasher: &mut blake3::Hasher, points: &mut dyn Iterator<Item = DVec2>| {
            for point in points {
                number(hasher, point.x);
                number(hasher, point.y);
            }
            hasher.update(&[0xff]);
        };
        match self {
            Work::Level(level) => {
                hasher.update(&[0]);
                points(
                    hasher,
                    &mut level.outline.iter().map(|at| DVec2::new(at.x, at.y)),
                );
                number(hasher, level.height);
                number(hasher, level.skirt);
                hasher.update(&[u8::from(level.drops)]);
            }
            Work::Grade(grade) => {
                hasher.update(&[1]);
                points(hasher, &mut grade.line.points.iter().copied());
                number(hasher, grade.half);
                number(hasher, grade.shoulder);
                number(hasher, grade.rises);
            }
            Work::Bed(channel) => {
                hasher.update(&[2]);
                channel.tell(hasher);
            }
        }
    }

    /// The ground this work shapes otherwise than `was`, the same work on a ground that lies
    /// otherwise under `lies`, beside what it makes of that ground right there.
    fn lies_apart(&self, was: &Work, lies: &[Rect<Meters>]) -> Vec<Rect<Meters>> {
        match (self, was) {
            (Work::Grade(now), Work::Grade(was)) => {
                let reach = now.half + now.shoulder;
                if !now.line.runs_over(lies, reach) {
                    keep_profile(&now.profile, &was.profile);
                    return Vec::new();
                }
                let apart = stations_apart(now.profile(), was.profile());
                now.line.along_stations(apart, reach)
            }
            (Work::Bed(now), Work::Bed(was)) => now.lies_apart(was, lies),
            _ => Vec::new(),
        }
    }

    fn shape(&self, lattice: &TilePoints, heights: &mut [f64]) {
        match self {
            Work::Level(level) => level.shape(lattice, heights),
            Work::Grade(grade) => grade.shape(lattice, heights),
            Work::Bed(channel) => channel.shape(lattice, heights),
        }
    }
}

/// How far along the way from `from` to `to` the ground has come at `share` of it: gently away
/// from both ends.
fn eased(from: f64, to: f64, share: f64) -> f64 {
    let share = share.clamp(0.0, 1.0);
    from + (to - from) * share * share * (3.0 - 2.0 * share)
}

/// How many metres ground as steep as `steepest` rises a metre, kept to the millionth so it
/// comes out the same wherever the tangent is worked out.
fn rise_of(steepest: Degrees) -> f64 {
    (f64::from(steepest.0).to_radians().tan() * 1.0e6).round() / 1.0e6
}

/// The box from `low` to `high`, `past` wider each way.
fn reach_of(low: DVec2, high: DVec2, past: f64) -> Rect<Meters> {
    Rect::new(
        Pos::new(low.x - past, low.y - past),
        Size::new(high.x - low.x + 2.0 * past, high.y - low.y + 2.0 * past),
    )
}

fn bounds(points: impl Iterator<Item = DVec2>) -> (DVec2, DVec2) {
    points.fold(
        (DVec2::splat(f64::MAX), DVec2::splat(f64::MIN)),
        |(low, high), point| (low.min(point), high.max(point)),
    )
}

struct Levelled {
    outline: Vec<Pos<Meters>>,
    height: f64,
    skirt: f64,
    drops: bool,
}

impl Levelled {
    fn shape(&self, lattice: &TilePoints, heights: &mut [f64]) {
        if self.outline.len() < 3 {
            return;
        }
        let corners: Vec<DVec2> = self
            .outline
            .iter()
            .map(|at| DVec2::new(at.x, at.y))
            .collect();
        let (low, high) = bounds(corners.iter().copied());
        let (columns, rows) = lattice.within(
            low - DVec2::splat(self.skirt),
            high + DVec2::splat(self.skirt),
        );
        let near = self.skirt.max(ON_THE_EDGE);
        let mut by_edge = vec![false; lattice.side as usize];
        for row in rows {
            let y = lattice.at(0, row).y;
            let crossings = Crossings::at(&self.outline, y);
            by_edge.fill(false);
            for side in 0..corners.len() {
                let (from, to) = (corners[side], corners[(side + 1) % corners.len()]);
                let (low, high) = (
                    from.min(to) - DVec2::splat(near),
                    from.max(to) + DVec2::splat(near),
                );
                if y < low.y || y > high.y {
                    continue;
                }
                let (spanned, _) = lattice.within(DVec2::new(low.x, y), DVec2::new(high.x, y));
                for column in strip(lattice, from, to, near, row, spanned) {
                    by_edge[column as usize] = true;
                }
            }
            for column in columns.clone() {
                let point = lattice.at(column, row);
                let height = &mut heights[lattice.index(column, row)];
                if crossings.hold(point.x) {
                    *height = self.height;
                    continue;
                }
                if !by_edge[column as usize] {
                    continue;
                }
                let away = distance_to(&corners, point);
                // A sample on the outline is the floor's own edge, on every side alike.
                if away <= ON_THE_EDGE {
                    *height = self.height;
                    continue;
                }
                if away < self.skirt && !(self.drops && *height < self.height) {
                    *height = eased(self.height, *height, away / self.skirt);
                }
            }
        }
    }
}

/// Where an outline's sides cross a line across, from west to east.
struct Crossings(Vec<f64>);

impl Crossings {
    fn at(outline: &[Pos<Meters>], y: f64) -> Crossings {
        let mut crossings: Vec<f64> = sides_crossing(outline, y).collect();
        crossings.sort_by(f64::total_cmp);
        Crossings(crossings)
    }

    /// Whether the point of the line at `x` lies inside the outline, as [`inside_outline`]
    /// tells it.
    fn hold(&self, x: f64) -> bool {
        (self.0.len() - self.0.partition_point(|&cross| cross <= x)) % 2 == 1
    }
}

/// How near its outline, in metres, a sample lies on a levelled floor's edge.
const ON_THE_EDGE: f64 = 1e-6;

/// How far `point` lies from the outline of `corners`.
fn distance_to(corners: &[DVec2], point: DVec2) -> f64 {
    (0..corners.len())
        .map(|side| {
            let (_, away) =
                along_segment(corners[side], corners[(side + 1) % corners.len()], point);
            away
        })
        .fold(f64::MAX, f64::min)
}

/// How far along the segment from `from` to `to` the point of it nearest `point` lies, from 0
/// to 1, and how far from `point` that is.
fn along_segment(from: DVec2, to: DVec2, point: DVec2) -> (f64, f64) {
    let span = to - from;
    let length_squared = span.length_squared();
    let along = if length_squared > 0.0 {
        ((point - from).dot(span) / length_squared).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (along, (from + span * along).distance(point))
}

/// A path over the ground, measured along itself.
#[derive(Clone)]
pub(super) struct Line {
    points: Vec<DVec2>,
    /// How far along the path each point lies.
    along: Vec<f64>,
}

/// How far apart along a path the ground under it is read and its profile kept: as far as the
/// ground's finest samples lie.
const STATION: f64 = 1.0 / SAMPLES_PER_METER as f64;

impl Line {
    pub(super) fn of(points: impl Iterator<Item = DVec2>) -> Line {
        let points: Vec<DVec2> = points.collect();
        let mut along = Vec::with_capacity(points.len());
        let mut length = 0.0;
        for (index, point) in points.iter().enumerate() {
            if index > 0 {
                length += points[index - 1].distance(*point);
            }
            along.push(length);
        }
        Line { points, along }
    }

    pub(super) fn length(&self) -> f64 {
        self.along.last().copied().unwrap_or(0.0)
    }

    /// How many stations the path holds: one at each end and one every [`STATION`] between.
    fn stations(&self) -> usize {
        (self.length() / STATION).ceil() as usize + 1
    }

    /// Whether any of `rects` lies no farther than `reach` from the path, as near as the boxes of
    /// its stretches tell.
    fn runs_over(&self, rects: &[Rect<Meters>], reach: f64) -> bool {
        let whole = 0..self.stations();
        !rects.is_empty()
            && (self.along_stations(vec![whole], reach).iter())
                .any(|under| rects.iter().any(|rect| rect.intersects(under)))
    }

    /// The ground no farther than `reach` from the stretches of the path that read what is kept at
    /// the stations of `runs`.
    fn along_stations(&self, runs: Vec<std::ops::Range<usize>>, reach: f64) -> Vec<Rect<Meters>> {
        let mut under = Vec::new();
        for run in runs {
            let from = self.station_along(run.start.saturating_sub(1));
            let to = self.station_along(run.end);
            let (first, last) = (self.segment_at(from).0, self.segment_at(to).0);
            for segment in first..=last {
                let starts = self.along[segment].max(from);
                let ends = self.along.get(segment + 1).map_or(to, |end| end.min(to));
                // Read where the segment begins and ends rather than by how far along that is,
                // which at a corner is on two segments.
                let point = |along: f64| {
                    let next = self
                        .points
                        .get(segment + 1)
                        .unwrap_or(&self.points[segment]);
                    let span =
                        self.along.get(segment + 1).copied().unwrap_or(0.0) - self.along[segment];
                    let through = if span > 0.0 {
                        ((along - self.along[segment]) / span).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    self.points[segment].lerp(*next, through)
                };
                let (low, high) = bounds([point(starts), point(ends)].into_iter());
                under.push(reach_of(low, high, reach));
            }
        }
        under
    }

    fn station_along(&self, station: usize) -> f64 {
        (station as f64 * STATION).min(self.length())
    }

    /// The segment `along` the path lies on, and how far through it, from 0 to 1.
    fn segment_at(&self, along: f64) -> (usize, f64) {
        let last = self.points.len().saturating_sub(2);
        let segment = self
            .along
            .partition_point(|&reached| reached <= along)
            .saturating_sub(1)
            .min(last);
        let span = self.along.get(segment + 1).copied().unwrap_or(0.0) - self.along[segment];
        let through = if span > 0.0 {
            ((along - self.along[segment]) / span).clamp(0.0, 1.0)
        } else {
            0.0
        };
        (segment, through)
    }

    /// Where `along` the path lies, and the way across it there, a metre long.
    fn at(&self, along: f64) -> (DVec2, DVec2) {
        if self.points.len() < 2 {
            return (
                self.points.first().copied().unwrap_or(DVec2::ZERO),
                DVec2::X,
            );
        }
        let (segment, through) = self.segment_at(along);
        let (from, to) = (self.points[segment], self.points[segment + 1]);
        let way = (to - from).normalize_or_zero();
        (from.lerp(to, through), DVec2::new(-way.y, way.x))
    }

    /// Calls `visit` with every point of `lattice` within `reach` of the path no farther
    /// `along` it than `ends`: the point's place in the lattice, how far along the path the
    /// point of it nearest lies, and how far off. A path that ends `square` reaches no point
    /// lying before where it starts or past where it ends.
    pub(super) fn near(
        &self,
        lattice: &TilePoints,
        reach: f64,
        (ends, square): (f64, bool),
        mut visit: impl FnMut(usize, f64, f64),
    ) {
        if self.points.is_empty() {
            return;
        }
        // Each point within reach of a segment, by its place in the lattice: a path reaches few
        // of a tile's points, so they are gathered rather than kept for every point.
        let mut reached: Vec<(usize, f64, f64)> = Vec::new();
        let segments = self.points.len().max(2) - 1;
        for segment in 0..segments {
            let from = self.points[segment];
            let to = *self.points.get(segment + 1).unwrap_or(&from);
            if self.along[segment] > ends {
                break;
            }
            let (low, high) = (from.min(to), from.max(to));
            let (columns, rows) =
                lattice.within(low - DVec2::splat(reach), high + DVec2::splat(reach));
            if columns.is_empty() || rows.is_empty() {
                continue;
            }
            let span = self.along.get(segment + 1).copied().unwrap_or(0.0) - self.along[segment];
            for row in rows {
                for column in strip(lattice, from, to, reach, row, columns.clone()) {
                    let point = lattice.at(column, row);
                    let ahead = (point - from).dot(to - from);
                    let outside = (segment == 0 && ahead < 0.0)
                        || (segment + 1 == segments && ahead > (to - from).length_squared());
                    if square && outside {
                        continue;
                    }
                    let (through, off) = along_segment(from, to, point);
                    let unended = self.along[segment] + through * span;
                    let (along, away) = if unended <= ends {
                        (unended, off)
                    } else {
                        (ends, self.at(ends).0.distance(point))
                    };
                    if away <= reach {
                        reached.push((lattice.index(column, row), away, along));
                    }
                }
            }
        }
        // Stable, so of a point's equally near reaches the first segment's is kept.
        reached.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
        reached.dedup_by_key(|(index, _, _)| *index);
        for (index, away, along) in reached {
            visit(index, along, away);
        }
    }
}

/// The columns of `row` in `columns` that lie within `reach` of the line through `from` and `to`:
/// all the points within reach of the segment lie among them, and on a slanted segment they are
/// a narrow band of its bounding box.
fn strip(
    lattice: &TilePoints,
    from: DVec2,
    to: DVec2,
    reach: f64,
    row: u32,
    columns: std::ops::Range<u32>,
) -> std::ops::Range<u32> {
    let span = to - from;
    if span.y.abs() <= f64::EPSILON * span.length() {
        return columns;
    }
    let y = lattice.at(0, row).y;
    let middle = from.x + (y - from.y) * span.x / span.y;
    let wide = (reach * span.length() / span.y).abs() + lattice.step;
    let (band, _) = lattice.within(DVec2::new(middle - wide, y), DVec2::new(middle + wide, y));
    band.start.max(columns.start)..band.end.min(columns.end)
}

/// Has `now` be the profile `was` is, worked out over ground that lies alike.
fn keep_profile<P: Clone>(now: &OnceLock<P>, was: &OnceLock<P>) {
    if let Some(profile) = was.get() {
        now.get_or_init(|| profile.clone());
    }
}

/// The runs of stations at which `now` and `was` hold otherwise, or that only one of them holds.
fn stations_apart(now: &[f64], was: &[f64]) -> Vec<std::ops::Range<usize>> {
    let mut runs: Vec<std::ops::Range<usize>> = Vec::new();
    for station in (0..now.len().max(was.len())).filter(|&at| now.get(at) != was.get(at)) {
        match runs.last_mut() {
            Some(run) if run.end == station => run.end += 1,
            _ => runs.push(station..station + 1),
        }
    }
    runs
}

/// A value kept at every station of a path, read anywhere along it.
fn at_station(values: &[f64], along: f64) -> f64 {
    let at = along / STATION;
    let before = (at.floor() as usize).min(values.len().saturating_sub(1));
    let after = (before + 1).min(values.len().saturating_sub(1));
    let through = (at - before as f64).clamp(0.0, 1.0);
    values[before] + (values[after] - values[before]) * through
}

struct Graded {
    line: Line,
    half: f64,
    shoulder: f64,
    rises: f64,
    files: Heightfield,
    /// How high the way lies at each station.
    profile: OnceLock<Arc<[f64]>>,
}

impl Graded {
    /// The way's height at each station: the ground under its middle, filled and cut by as
    /// much each so that it rises and falls no steeper than the grade allows.
    fn profile(&self) -> &[f64] {
        self.profile.get_or_init(|| {
            let lies: Vec<f64> = (0..self.line.stations())
                .map(|station| {
                    let (at, _) = self.line.at(self.line.station_along(station));
                    self.files.read_beneath().height_at(Pos::new(at.x, at.y)).0
                })
                .collect();
            let step = |station: usize| {
                (self.line.station_along(station + 1) - self.line.station_along(station))
                    * self.rises
            };
            let mut filled = lies.clone();
            let mut cut = lies.clone();
            for station in 1..lies.len() {
                let rise = step(station - 1);
                filled[station] = filled[station].max(filled[station - 1] - rise);
                cut[station] = cut[station].min(cut[station - 1] + rise);
            }
            for station in (0..lies.len().saturating_sub(1)).rev() {
                let rise = step(station);
                filled[station] = filled[station].max(filled[station + 1] - rise);
                cut[station] = cut[station].min(cut[station + 1] + rise);
            }
            // At each of its ends the way lies on the ground as it lay, and nears it no
            // steeper than it runs anywhere.
            let length = self.line.length();
            let (Some(&first), Some(&last)) = (lies.first(), lies.last()) else {
                return lies.into();
            };
            filled
                .into_iter()
                .zip(cut)
                .enumerate()
                .map(|(station, (filled, cut))| {
                    let along = self.line.station_along(station);
                    let from_first = along * self.rises;
                    let from_last = (length - along) * self.rises;
                    ((filled + cut) / 2.0)
                        .clamp(first - from_first, first + from_first)
                        .clamp(last - from_last, last + from_last)
                })
                .collect()
        })
    }

    fn shape(&self, lattice: &TilePoints, heights: &mut [f64]) {
        let reach = self.half + self.shoulder;
        self.line.near(
            lattice,
            reach,
            (self.line.length(), true),
            |index, along, away| {
                let graded = at_station(self.profile(), along);
                heights[index] = if away <= self.half {
                    graded
                } else {
                    eased(graded, heights[index], (away - self.half) / self.shoulder)
                };
            },
        );
    }
}

/// A bed cut along a path, and the surface its liquid lies at in it.
pub struct Channel {
    line: Line,
    points: Vec<BedPoint>,
    bank: f64,
    deepest: f64,
    joins: Option<f64>,
    files: Heightfield,
    profile: OnceLock<Arc<ChannelProfile>>,
}

/// A bed as it runs: at each station how high its liquid's surface lies, how deep the liquid
/// stands, and half how wide the bed is; and how far along the path it runs.
struct ChannelProfile {
    surface: Vec<f64>,
    depth: Vec<f64>,
    half: Vec<f64>,
    ends: f64,
    /// Whether it ends before its path does, cut as deep as it may be.
    short: bool,
}

impl Channel {
    fn widest(&self) -> f64 {
        self.points
            .iter()
            .map(|point| point.width.0)
            .fold(0.0, f64::max)
    }

    /// The stretch of ground the bed and its banks may lie on.
    pub(super) fn reach(&self) -> Rect<Meters> {
        let (low, high) = bounds(self.line.points.iter().copied());
        reach_of(low, high, self.widest() / 2.0 + self.bank)
    }

    /// The ground the bed lies on otherwise than `was`, the same bed cut in a ground that lies
    /// otherwise under `lies`.
    pub(super) fn lies_apart(&self, was: &Channel, lies: &[Rect<Meters>]) -> Vec<Rect<Meters>> {
        let reach = self.widest() / 2.0 + self.bank;
        if !self.line.runs_over(lies, reach) {
            keep_profile(&self.profile, &was.profile);
            return Vec::new();
        }
        let (now, was) = (self.profile(), was.profile());
        let mut apart = stations_apart(&now.surface, &was.surface);
        if now.ends != was.ends {
            let shorter = now.surface.len().min(was.surface.len());
            apart.push(shorter.saturating_sub(1)..self.line.stations());
        }
        self.line.along_stations(apart, reach)
    }

    /// Tells `hasher` all the bed is worked out from, beside the ground's files.
    pub(super) fn tell(&self, hasher: &mut blake3::Hasher) {
        for point in &self.points {
            for value in [point.at.x, point.at.y, point.width.0, point.depth.0] {
                hasher.update(&value.to_le_bytes());
            }
        }
        for value in [self.bank, self.deepest, self.joins.unwrap_or(f64::MIN)] {
            hasher.update(&value.to_le_bytes());
        }
    }

    /// Where the bed ends before its path does, having come to ground it would have to be cut
    /// deeper than it may to keep falling: none for a bed that runs its whole path.
    pub fn ends_short(&self) -> Option<Pos<Meters>> {
        let profile = self.profile();
        profile.short.then(|| {
            let (at, _) = self.line.at(profile.ends);
            Pos::new(at.x, at.y)
        })
    }

    /// The bed's width and its liquid's depth `along` the path, as the points either side say.
    fn measures(&self, along: f64) -> (f64, f64) {
        if self.points.len() < 2 {
            let point = self.points.first();
            return (
                point.map_or(0.0, |point| point.width.0),
                point.map_or(0.0, |point| point.depth.0),
            );
        }
        let (segment, through) = self.line.segment_at(along);
        let (from, to) = (self.points[segment], self.points[segment + 1]);
        (
            from.width.0 + (to.width.0 - from.width.0) * through,
            from.depth.0 + (to.depth.0 - from.depth.0) * through,
        )
    }

    /// The surface lies as high as the lowest ground across the bed and its banks, and never
    /// higher than it lay upstream: liquid that stood higher would stand over the ground
    /// beside it, and liquid doesn't run uphill.
    fn profile(&self) -> &ChannelProfile {
        self.profile.get_or_init(|| {
            let stations = self.line.stations();
            let mut profile = ChannelProfile {
                surface: Vec::with_capacity(stations),
                depth: Vec::with_capacity(stations),
                half: Vec::with_capacity(stations),
                ends: self.line.length(),
                short: false,
            };
            let height = |at: DVec2| self.files.read_beneath().height_at(Pos::new(at.x, at.y)).0;
            for station in 0..stations {
                let along = self.line.station_along(station);
                let (at, across) = self.line.at(along);
                let (width, depth) = self.measures(along);
                let half = width / 2.0;
                let reach = half + self.bank;
                let steps = (reach / STATION).ceil() as i32;
                let rim = (-steps..=steps)
                    .map(|step| {
                        let off = (f64::from(step) * STATION).clamp(-reach, reach);
                        height(at + across * off)
                    })
                    .fold(f64::MAX, f64::min);
                let upstream = profile.surface.last().copied().unwrap_or(f64::MAX);
                let surface = match self.joins {
                    Some(level) => rim.min(upstream).max(level),
                    None => rim.min(upstream),
                };
                if height(at) - (surface - depth) > self.deepest {
                    profile.ends = self.line.station_along(station.saturating_sub(1));
                    profile.short = true;
                    break;
                }
                profile.surface.push(surface);
                profile.depth.push(depth);
                profile.half.push(half);
            }
            Arc::new(profile)
        })
    }

    fn shape(&self, lattice: &TilePoints, heights: &mut [f64]) {
        let profile = self.profile();
        if profile.surface.is_empty() {
            return;
        }
        let reach = self.widest() / 2.0 + self.bank;
        self.line.near(
            lattice,
            reach,
            (profile.ends, false),
            |index, along, away| {
                let half = at_station(&profile.half, along);
                if away > half + self.bank {
                    return;
                }
                let floor = at_station(&profile.surface, along) - at_station(&profile.depth, along);
                let cut = if away <= half {
                    floor
                } else {
                    eased(floor, heights[index], (away - half) / self.bank)
                };
                heights[index] = heights[index].min(cut);
            },
        );
    }

    /// Calls `visit` with every point of `lattice` the bed or its banks lie under, and how high
    /// the liquid's surface lies there.
    pub(super) fn surface_over(&self, lattice: &TilePoints, mut visit: impl FnMut(usize, f64)) {
        let profile = self.profile();
        if profile.surface.is_empty() {
            return;
        }
        let reach = self.widest() / 2.0 + self.bank;
        self.line.near(
            lattice,
            reach,
            (profile.ends, false),
            |index, along, away| {
                if away <= at_station(&profile.half, along) + self.bank {
                    visit(index, at_station(&profile.surface, along));
                }
            },
        );
    }
}
