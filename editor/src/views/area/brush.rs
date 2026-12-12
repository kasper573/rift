//! The brushes that shape an area's terrain: sculpting its heights, painting its materials and
//! moving the water that lies on it, a stroke at a time. A stroke works on a copy of the terrain
//! the viewport shows as it goes, and lands in the area's files as one step when the button comes
//! up. A brush edits the level of the ground its size fits: a small one the finest, and each one
//! twice as wide the level above, so a continent is shaped in as few samples as a hill is.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use bevy::tasks::Task;
use bevy::tasks::futures::check_ready;
use engine::core::ground::{
    GroundGrid, GroundHeight, GroundValue, Heightfield, Level, PaintMap, TileKey, WaterLevel,
    WaterMap, WaterSurface,
};
use engine::core::math::{Pos, Rect, Size};
use engine::core::units::{MeterPos, Meters};
use engine::core::work::{Work, WorkKind, WorkStep};
use engine::systems::area::AreaDef;
use engine::systems::area::TerrainId;
use engine::systems::water::{MAX_WATERS, WaterId};
use serde::{Deserialize, Serialize};
use strum::{AsRefStr, VariantArray};

use super::nodes;
use super::water::WaterMode;
use crate::app::Editor;
use crate::doc::SceneChanges;
use crate::project::{ContentEdit, FileBytes};

pub const SMALLEST_RADIUS: Meters = Meters(0.5);
pub const LARGEST_RADIUS: Meters = Meters(1_048_576.0);
/// The widest a brush is that edits the finest level: each level up takes brushes twice as wide.
const FINEST_RADIUS: Meters = Meters(32.0);
/// How many times bigger or smaller a step of the radius keys makes the brush.
const RADIUS_STEP: f64 = 1.25;
/// Metres a second a full-strength sculpt moves the ground by.
const SCULPT_RATE: f32 = 6.0;
/// How much of the way toward the neighbours' mean a second of full-strength smoothing goes.
const SMOOTH_RATE: f32 = 4.0;
/// How much of the way toward the anchor a second of full-strength flattening goes.
const FLATTEN_RATE: f32 = 4.0;
/// Metres a second a full-strength stroke moves the level of water by.
const LEVEL_RATE: f32 = 2.0;

/// How wide and hard a brush is, and how its strength falls toward its edge: 0 keeps full
/// strength to the rim, 1 falls off from the centre.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Brush {
    pub radius: Meters,
    pub strength: f32,
    pub falloff: f32,
}

impl Default for Brush {
    fn default() -> Brush {
        Brush {
            radius: Meters(4.0),
            strength: 0.5,
            falloff: 0.5,
        }
    }
}

impl Brush {
    pub fn grow(&mut self) {
        self.radius = Meters((self.radius.0 * RADIUS_STEP).min(LARGEST_RADIUS.0));
    }

    pub fn shrink(&mut self) {
        self.radius = Meters((self.radius.0 / RADIUS_STEP).max(SMALLEST_RADIUS.0));
    }

    /// The level of the ground the brush edits: the finest whose samples lie no farther apart
    /// than those of the finest level under the widest brush that edits it.
    pub fn level(&self) -> u8 {
        let over = (self.radius.0 / FINEST_RADIUS.0).log2().ceil();
        over.clamp(0.0, f64::from(u8::MAX)) as u8
    }

    /// How much of the brush's strength lands `distance` from its centre.
    pub fn weight(&self, distance: f64) -> f32 {
        let t = (distance / self.radius.0).clamp(0.0, 1.0) as f32;
        if t >= 1.0 {
            return 0.0;
        }
        let soft = (1.0 - t * t).powi(2);
        (1.0 - self.falloff) + self.falloff * soft
    }
}

/// What a sculpt stroke does to the ground under the brush.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, VariantArray, AsRefStr,
)]
#[strum(serialize_all = "lowercase")]
pub enum SculptMode {
    #[default]
    Raise,
    Lower,
    Smooth,
    /// Toward the height where the stroke began.
    Flatten,
    /// Toward a height set on the brush.
    Level,
}

/// Which ground a paint stroke may lay its terrain on, told by the water over it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, VariantArray, AsRefStr)]
pub enum PaintMask {
    #[default]
    #[strum(serialize = "anywhere")]
    Anywhere,
    #[strum(serialize = "under water")]
    UnderWater,
    #[strum(serialize = "dry ground")]
    DryGround,
}

/// A stroke of a terrain brush in progress: the terrain as the stroke has shaped it so far,
/// numbered anew at every change, the height a flatten stroke pulls toward, and the dabs of the
/// brush still waiting on the ground under them to be read.
pub struct Stroke {
    pub heights: Arc<Heightfield>,
    pub paint: Arc<PaintMap>,
    pub water: Arc<WaterSurface>,
    pub water_map: Arc<WaterMap>,
    /// The area's terrains, with the one a paint stroke lays added when the area lacked it.
    pub terrains: Vec<TerrainId>,
    /// The area's waters, with the one a water stroke lays added when the area lacked it.
    pub waters: Vec<WaterId>,
    /// Unlike that of any other stroke, and of this one before its last change.
    pub revision: u64,
    /// The height under the stroke's first dab, once it is laid.
    pub anchor: Option<Meters>,
    pub what: StrokeKind,
    /// The dabs not yet laid, in the order the brush made them.
    waiting: VecDeque<Dab>,
    /// The run of dabs being laid on the view's task threads, over the ground as it stood.
    laying: Option<Task<Laid>>,
    /// The tiles of ground read off the frame for the dabs.
    reads: GroundReads,
    ended: bool,
    pub(super) work: Work,
}

/// A stroke of the brush before it is laid on the ground: the way a sculpt stroke shapes it, as
/// the keys held when it began turned the brush, its dabs, in the order the brush made them, and
/// whether it has ended.
pub struct HeldStroke {
    pub sculpt: SculptMode,
    dabs: VecDeque<Dab>,
    ended: bool,
}

impl HeldStroke {
    pub fn new(sculpt: SculptMode) -> HeldStroke {
        HeldStroke {
            sculpt,
            dabs: VecDeque::new(),
            ended: false,
        }
    }

    /// Adds the brush at `at` for `seconds` of stroke.
    pub fn dab(&mut self, brush: &Brush, at: Pos<Meters>, seconds: f32, level: Meters) {
        self.dabs.push_back(Dab {
            brush: *brush,
            at,
            seconds,
            level,
        });
    }

    /// Ends the stroke, so no dab comes after those it has.
    pub fn end(&mut self) {
        self.ended = true;
    }

    /// Whether the stroke has ended: no dab comes after those it has.
    pub fn ended(&self) -> bool {
        self.ended
    }

    /// The stroke laying `what` on `area`, its dabs waiting to be laid in order; none when the
    /// area already names every terrain or water it can and `what` lays yet another.
    pub fn begin(self, work: &Work, area: &AreaDef, what: StrokeKind) -> Option<Stroke> {
        let mut stroke = Stroke::begin(work, area, what)?;
        stroke.waiting = self.dabs;
        stroke.ended = self.ended;
        Some(stroke)
    }
}

/// The brush as it stood at a moment of a stroke: where, for how long, and the level a level
/// stroke pulls toward then.
#[derive(Clone, Copy)]
struct Dab {
    brush: Brush,
    at: Pos<Meters>,
    seconds: f32,
    level: Meters,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StrokeKind {
    Sculpt(SculptMode),
    Paint { terrain: TerrainId, mask: PaintMask },
    Water { water: WaterId, mode: WaterMode },
}

impl Stroke {
    /// A stroke starting on `area`'s ground; none when the area already names every terrain or
    /// water it can and `what` lays yet another.
    pub fn begin(work: &Work, area: &AreaDef, what: StrokeKind) -> Option<Stroke> {
        let mut terrains = area.terrains.clone();
        let mut waters = area.waters.clone();
        match what {
            StrokeKind::Paint { terrain, .. } => {
                terrain_index(&mut terrains, terrain)?;
            }
            StrokeKind::Water { water, .. } => {
                water_index(&mut waters, water)?;
            }
            StrokeKind::Sculpt(_) => {}
        }
        Some(Stroke {
            anchor: None,
            heights: Arc::new(area.heights.clone()),
            paint: Arc::new(area.paint.clone()),
            water: Arc::new(area.water.clone()),
            water_map: Arc::new(area.water_map.clone()),
            terrains,
            waters,
            revision: next_revision(),
            what,
            waiting: VecDeque::new(),
            laying: None,
            reads: GroundReads::default(),
            ended: false,
            work: work.clone(),
        })
    }

    /// Adds the brush at `at` for `seconds` of stroke, laid once the ground under it is read,
    /// after every dab before it.
    pub fn dab(&mut self, brush: &Brush, at: Pos<Meters>, seconds: f32, level: Meters) {
        self.waiting.push_back(Dab {
            brush: *brush,
            at,
            seconds,
            level,
        });
    }

    /// Lays the dabs waiting, in order, as far as the ground under them is read, on the view's
    /// task threads: the stroke shows the ground as the last run laid it until the next is laid,
    /// so a dab never costs a frame however wide it is. Whether none is left waiting or being
    /// laid.
    pub fn lay(&mut self) -> bool {
        if let Some(laying) = &mut self.laying {
            let Some(laid) = check_ready(laying) else {
                return false;
            };
            self.laying = None;
            self.heights = laid.heights;
            self.paint = laid.paint;
            self.water = laid.water;
            self.water_map = laid.water_map;
            self.terrains = laid.terrains;
            self.waters = laid.waters;
            self.anchor = laid.anchor;
            self.revision = next_revision();
        }
        let mut ready = Vec::new();
        while let Some(&Dab { brush, at, .. }) = self.waiting.front() {
            if !self.read_under(&brush, at) {
                break;
            }
            ready.extend(self.waiting.pop_front());
        }
        if ready.is_empty() {
            return self.waiting.is_empty();
        }
        let mut laid = Laid {
            heights: self.heights.clone(),
            paint: self.paint.clone(),
            water: self.water.clone(),
            water_map: self.water_map.clone(),
            terrains: self.terrains.clone(),
            waters: self.waters.clone(),
            anchor: self.anchor,
        };
        let what = self.what;
        self.laying = Some(self.work.spawn(&LAYING, async move {
            for dab in ready {
                laid.apply(what, &dab);
            }
            laid
        }));
        false
    }

    /// Ends the stroke, so no dab comes after those it has.
    pub fn end(&mut self) {
        self.ended = true;
    }

    /// Whether the stroke has ended: no dab comes after those it has.
    pub fn ended(&self) -> bool {
        self.ended
    }

    /// Whether the stroke has ended and every dab of it is laid, so it is whole.
    pub fn is_whole(&self) -> bool {
        self.ended && self.waiting.is_empty() && self.laying.is_none()
    }

    /// Whether the ground under the brush at `at` is read from its files, at the level the brush
    /// works on, each tile not yet read set reading off the frame: until then a tile is known by
    /// the levels above it alone, and a stroke would shape what isn't there.
    fn read_under(&mut self, brush: &Brush, at: Pos<Meters>) -> bool {
        let level = brush.level();
        let reach = brush.radius.0 + TileKey::spacing(level).0;
        let under = Rect::new(
            Pos::new(at.x - reach, at.y - reach),
            Size::new(reach * 2.0, reach * 2.0),
        );
        let mut read = true;
        for tile in self.heights.size().keys_within(level, under) {
            let loaded = self.heights.is_read(tile)
                && self.paint.is_read(tile)
                && self.water.is_read(tile)
                && self.water_map.is_read(tile);
            let (heights, paint, water, water_map) = (
                (*self.heights).clone(),
                (*self.paint).clone(),
                (*self.water).clone(),
                (*self.water_map).clone(),
            );
            read &= self.reads.ready(&self.work, tile, loaded, move || {
                let read = [
                    heights.read(tile),
                    paint.read(tile),
                    water.read(tile),
                    water_map.read(tile),
                ];
                let mut whole = true;
                for problem in read.into_iter().filter_map(Result::err) {
                    bevy::log::warn!("ground tile {} doesn't load: {problem}", tile.name());
                    whole = false;
                }
                whole
            });
        }
        read
    }
}

/// A stroke's ground as a run of its dabs lays it, off the frame.
struct Laid {
    heights: Arc<Heightfield>,
    paint: Arc<PaintMap>,
    water: Arc<WaterSurface>,
    water_map: Arc<WaterMap>,
    terrains: Vec<TerrainId>,
    waters: Vec<WaterId>,
    anchor: Option<Meters>,
}

impl Laid {
    /// Applies `dab` of a stroke laying `what`, over ground read already.
    fn apply(&mut self, what: StrokeKind, dab: &Dab) {
        let Dab {
            brush,
            at,
            seconds,
            level,
        } = *dab;
        let brush = &brush;
        let anchor = *self
            .anchor
            .get_or_insert_with(|| self.heights.height_at(at));
        match what {
            StrokeKind::Sculpt(mode) => {
                let anchor = match mode {
                    SculptMode::Level => level,
                    _ => anchor,
                };
                sculpt(
                    Arc::make_mut(&mut self.heights),
                    brush,
                    mode,
                    at,
                    seconds,
                    anchor,
                );
            }
            StrokeKind::Paint { terrain, mask } => {
                let index = terrain_index(&mut self.terrains, terrain).unwrap_or(0);
                let (heights, water) = (&self.heights, &self.water);
                paint(
                    Arc::make_mut(&mut self.paint),
                    brush,
                    index,
                    at,
                    |column, row| {
                        let wet = water.depth_at(heights, PaintMap::pixel_pos(column, row)).0 > 0.0;
                        match mask {
                            PaintMask::Anywhere => true,
                            PaintMask::UnderWater => wet,
                            PaintMask::DryGround => !wet,
                        }
                    },
                );
            }
            StrokeKind::Water { water, mode } => {
                let index = water_index(&mut self.waters, water).unwrap_or(0);
                match mode {
                    WaterMode::Flood => {}
                    WaterMode::Raise | WaterMode::Lower => {
                        let rise = match mode {
                            WaterMode::Lower => -LEVEL_RATE,
                            _ => LEVEL_RATE,
                        };
                        lift(Arc::make_mut(&mut self.water), brush, at, rise * seconds);
                    }
                    WaterMode::Drain => drain(Arc::make_mut(&mut self.water), brush, at),
                    WaterMode::Repaint => {
                        name_water(Arc::make_mut(&mut self.water_map), brush, index, at);
                    }
                }
            }
        }
    }
}

/// The tiles of ground set reading off the frame for a brush or a flood, so a frame never waits
/// on a tile's files or on making it from the levels above.
#[derive(Default)]
pub struct GroundReads(HashMap<TileKey, Arc<OnceLock<bool>>>);

impl GroundReads {
    /// Whether `tile` is read: `loaded` now, or tried off the frame by `read` and found not to
    /// read, so that it is shaped as the levels above say. Where it is neither and no read is
    /// under way, `read` is set off, saying whether it read the tile whole; a tile read whole
    /// that is no longer `loaded` was let go of since, and is read again.
    pub fn ready(
        &mut self,
        work: &Work,
        tile: TileKey,
        loaded: bool,
        read: impl FnOnce() -> bool + Send + 'static,
    ) -> bool {
        if loaded {
            return true;
        }
        match self.0.get(&tile).map(|done| done.get().copied()) {
            Some(Some(false)) => true,
            Some(None) => false,
            Some(Some(true)) | None => {
                let done = Arc::new(OnceLock::new());
                let finished = done.clone();
                work.spawn_on(crate::project::background(), &READING_GROUND, move || {
                    let _ = finished.set(read());
                });
                self.0.insert(tile, done);
                false
            }
        }
    }
}

static LAYING: WorkKind = WorkKind::new("Laying a stroke", WorkStep::Preparing);
static READING_GROUND: WorkKind =
    WorkKind::new("Reading the ground under a brush", WorkStep::Loading);

/// A number no stroke has had yet, so a viewport that drew one stroke's terrain never takes
/// another's for it.
pub fn next_revision() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Moves the heights under the brush at `at` for `seconds` of stroke.
pub fn sculpt(
    heights: &mut Heightfield,
    brush: &Brush,
    mode: SculptMode,
    at: Pos<Meters>,
    seconds: f32,
    anchor: Meters,
) {
    let level = brush.level();
    let Some(reach) = Reach::of(level, true, brush, at) else {
        return;
    };
    let pace = f64::from(1u32 << level);
    let relief = heights.relief();
    // Smoothing reads a value beyond each side of the brush.
    let before = Around::read(heights, level, &reach, 1);
    let height = |column: u32, row: u32| meters(before.at(column, row));
    heights.put_block(
        level,
        reach.first,
        reach.columns,
        reach.rows,
        |column, row| {
            let weight = brush.weight(reach.distance(column, row)?) * brush.strength;
            if weight <= 0.0 {
                return None;
            }
            let here = height(column, row);
            let moved = match mode {
                SculptMode::Raise => here + f64::from(SCULPT_RATE * weight * seconds) * pace,
                SculptMode::Lower => here - f64::from(SCULPT_RATE * weight * seconds) * pace,
                SculptMode::Smooth => {
                    let mean = [
                        height(column.saturating_sub(1), row),
                        height(column + 1, row),
                        height(column, row.saturating_sub(1)),
                        height(column, row + 1),
                    ]
                    .iter()
                    .sum::<f64>()
                        / 4.0;
                    here + (mean - here) * f64::from((SMOOTH_RATE * weight * seconds).min(1.0))
                }
                SculptMode::Flatten | SculptMode::Level => {
                    here + (anchor.0 - here) * f64::from((FLATTEN_RATE * weight * seconds).min(1.0))
                }
            };
            Some(GroundHeight::of(relief.clamp(Meters(moved))))
        },
    );
}

/// Lays the terrain `index` under the brush at `at`, on the pixels `takes` says take it: wholly
/// where the brush is strong, and dithered toward its rim as its falloff weakens, so a painted
/// edge frays instead of cutting.
pub fn paint(
    paint: &mut PaintMap,
    brush: &Brush,
    index: u8,
    at: Pos<Meters>,
    takes: impl Fn(u32, u32) -> bool + Sync,
) {
    let level = brush.level();
    let Some(reach) = Reach::of(level, false, brush, at) else {
        return;
    };
    paint.put_block(
        level,
        reach.first,
        reach.columns,
        reach.rows,
        |column, row| {
            let weight = brush.weight(reach.distance(column, row)?);
            let finest = (column << level, row << level);
            (weight > 0.0 && weight >= dither(column, row) && takes(finest.0, finest.1))
                .then_some(index)
        },
    );
}

/// Moves the level of the water under the brush at `at` by up to `rise` metres, wherever the
/// surface holds a level at all: the dry ground round a water holds the water's level too, so a
/// rising water climbs its shore.
pub fn lift(water: &mut WaterSurface, brush: &Brush, at: Pos<Meters>, rise: f32) {
    let level = brush.level();
    let Some(reach) = Reach::of(level, true, brush, at) else {
        return;
    };
    let pace = f64::from(1u32 << level);
    let relief = water.relief();
    let before = Around::read(water, level, &reach, 0);
    water.put_block(
        level,
        reach.first,
        reach.columns,
        reach.rows,
        |column, row| {
            let weight = brush.weight(reach.distance(column, row)?) * brush.strength;
            if weight <= 0.0 {
                return None;
            }
            let here = before.at(column, row).height()?;
            let moved = relief.clamp(Meters(here.0 + f64::from(rise * weight) * pace));
            Some(WaterLevel::of(moved))
        },
    );
}

/// Leaves the ground under the brush at `at` dry.
pub fn drain(water: &mut WaterSurface, brush: &Brush, at: Pos<Meters>) {
    let level = brush.level();
    let Some(reach) = Reach::of(level, true, brush, at) else {
        return;
    };
    water.put_block(
        level,
        reach.first,
        reach.columns,
        reach.rows,
        |column, row| reach.distance(column, row).map(|_| WaterLevel::DRY),
    );
}

/// Names the water `index` as the one lying under the brush at `at`, whatever its level.
pub fn name_water(waters: &mut WaterMap, brush: &Brush, index: u8, at: Pos<Meters>) {
    let level = brush.level();
    let Some(reach) = Reach::of(level, false, brush, at) else {
        return;
    };
    waters.put_block(
        level,
        reach.first,
        reach.columns,
        reach.rows,
        |column, row| reach.distance(column, row).map(|_| index),
    );
}

/// The index the paint names `terrain` by in `terrains`, listing it when it is new; none when the
/// list is full.
pub fn terrain_index(terrains: &mut Vec<TerrainId>, terrain: TerrainId) -> Option<u8> {
    if let Some(index) = terrains.iter().position(|known| *known == terrain) {
        return u8::try_from(index).ok();
    }
    if terrains.len() >= engine::core::ground::MAX_TERRAINS {
        return None;
    }
    terrains.push(terrain);
    u8::try_from(terrains.len() - 1).ok()
}

/// The index the water map names `water` by in `waters`, listing it when it is new; none when the
/// list is full.
pub fn water_index(waters: &mut Vec<WaterId>, water: WaterId) -> Option<u8> {
    if let Some(index) = waters.iter().position(|known| *known == water) {
        return u8::try_from(index).ok();
    }
    if waters.len() >= MAX_WATERS {
        return None;
    }
    waters.push(water);
    u8::try_from(waters.len() - 1).ok()
}

/// A threshold in 0..1 fixed to the pixel, so a stroke's rim frays the same way however often the
/// brush passes over it.
fn dither(column: u32, row: u32) -> f32 {
    let mut hash = column.wrapping_mul(0x9E37_79B1) ^ row.wrapping_mul(0x85EB_CA77);
    hash ^= hash >> 15;
    hash = hash.wrapping_mul(0x2C1B_3C6D);
    hash ^= hash >> 12;
    (hash & 0xFFFF) as f32 / 65536.0
}

/// The values of `level` within the brush at `at`, each with its distance from the brush's
/// centre: the samples of a sampled grid, which lie on the points between pixels, or else the
/// pixels, each by its middle. What lies past the ground is left to the ground to refuse.
fn under(
    level: u8,
    sampled: bool,
    brush: &Brush,
    at: Pos<Meters>,
) -> impl Iterator<Item = (u32, u32, f64)> {
    let spacing = TileKey::spacing(level).0;
    let shift = if sampled { 0.0 } else { 0.5 };
    let reach = brush.radius.0;
    let first = Heightfield::sample_pos(0, 0);
    let along = move |at: f64, from: f64| (at - from) / spacing - shift;
    let range = move |middle: f64, from: f64| {
        (along(middle - reach, from).floor().max(0.0) as u32)
            ..=(along(middle + reach, from).ceil().max(0.0) as u32)
    };
    let (columns, rows) = (range(at.x, first.x), range(at.y, first.y));
    rows.flat_map(move |row| {
        columns.clone().filter_map(move |column| {
            let place = Pos::new(
                first.x + (f64::from(column) + shift) * spacing,
                first.y + (f64::from(row) + shift) * spacing,
            );
            let distance = place.distance(at).0;
            (distance <= reach).then_some((column, row, distance))
        })
    })
}

/// The values of a level within a brush, as [`under`] gives them, over the block that bounds
/// them: what a dab sets at once.
struct Reach {
    first: (u32, u32),
    columns: u32,
    rows: u32,
    distances: Vec<Option<f64>>,
}

impl Reach {
    /// The values of `level` within the brush at `at`; none when it reaches none.
    fn of(level: u8, sampled: bool, brush: &Brush, at: Pos<Meters>) -> Option<Reach> {
        let within: Vec<(u32, u32, f64)> = under(level, sampled, brush, at).collect();
        let first = (
            within.iter().map(|&(column, ..)| column).min()?,
            within.iter().map(|&(_, row, _)| row).min()?,
        );
        let last = (
            within.iter().map(|&(column, ..)| column).max()?,
            within.iter().map(|&(_, row, _)| row).max()?,
        );
        let (columns, rows) = (last.0 - first.0 + 1, last.1 - first.1 + 1);
        let mut distances = vec![None; (columns * rows) as usize];
        for (column, row, distance) in within {
            distances[((row - first.1) * columns + column - first.0) as usize] = Some(distance);
        }
        Some(Reach {
            first,
            columns,
            rows,
            distances,
        })
    }

    /// How far the value at `(column, row)` lies from the brush's centre; none outside it.
    fn distance(&self, column: u32, row: u32) -> Option<f64> {
        let x = column
            .checked_sub(self.first.0)
            .filter(|x| *x < self.columns)?;
        let y = row.checked_sub(self.first.1).filter(|y| *y < self.rows)?;
        self.distances[(y * self.columns + x) as usize]
    }
}

/// The values of a level over a brush's reach and `margin` beyond each side of it, read at once
/// before a dab changes them.
struct Around<T> {
    first: (i64, i64),
    columns: u32,
    values: Vec<T>,
}

impl<T: GroundValue> Around<T> {
    fn read(ground: &GroundGrid<T>, level: u8, reach: &Reach, margin: u32) -> Around<T> {
        let first = (
            i64::from(reach.first.0) - i64::from(margin),
            i64::from(reach.first.1) - i64::from(margin),
        );
        let (columns, rows) = (reach.columns + 2 * margin, reach.rows + 2 * margin);
        Around {
            first,
            columns,
            values: ground.block_at(level, first, columns, rows),
        }
    }

    /// The value at `(column, row)`, which lies within what was read.
    fn at(&self, column: u32, row: u32) -> T {
        let x = (i64::from(column) - self.first.0) as usize;
        let y = (i64::from(row) - self.first.1) as usize;
        self.values[y * self.columns as usize + x]
    }
}

fn meters(value: GroundHeight) -> f64 {
    f64::from(value.millimeters()) / 1000.0
}

/// Writes the stroke's terrain into the area at `bundle` as one step. Its files are made off the
/// frame, the editor waiting for them, so a large area's ground never holds up a frame; the area's
/// view shows the stroke until they are written, and then the area as the step leaves it, which
/// the editor keeps rather than reading its files again.
pub fn commit(editor: &mut Editor, bundle: &str, stroke: Stroke) {
    let Some(nodes::SceneBundle::Area(before)) = nodes::bundle_of(editor, bundle) else {
        return;
    };
    let Some(project) = editor.project.as_ref() else {
        return;
    };
    let mut area = (*before).clone();
    let label = match stroke.what {
        StrokeKind::Sculpt(mode) => format!("{} the ground of {bundle}", title(mode.as_ref())),
        StrokeKind::Paint { terrain, .. } => format!(
            "Paint {} on {bundle}",
            project
                .reader()
                .path_of(terrain)
                .map(crate::tabs::file_title)
                .unwrap_or("terrain")
        ),
        StrokeKind::Water { water, mode } => {
            let reader = project.reader();
            let water = reader
                .path_of(water)
                .map(crate::tabs::file_title)
                .unwrap_or("water");
            match mode {
                WaterMode::Flood => format!("Flood {bundle} with {water}"),
                WaterMode::Raise => format!("Raise the water of {bundle}"),
                WaterMode::Lower => format!("Lower the water of {bundle}"),
                WaterMode::Drain => format!("Drain {bundle}"),
                WaterMode::Repaint => format!("Lay {water} on the water of {bundle}"),
            }
        }
    };
    area.heights = (*stroke.heights).clone();
    area.paint = (*stroke.paint).clone();
    area.water = (*stroke.water).clone();
    area.water_map = (*stroke.water_map).clone();
    area.terrains = stroke.terrains.clone();
    area.waters = stroke.waters.clone();
    let reader = project.reader();
    let scope = Arc::clone(&reader);
    let (bundle, view, revision) = (bundle.to_owned(), super::view_key(bundle), stroke.revision);
    let shown = crate::tabs::shown_path(&bundle).to_owned();
    if let Some(view) = editor.views.area.views.get_mut(&view) {
        view.committing = Some(stroke);
    }
    let target = bundle.clone();
    editor.run_busy(
        label.clone(),
        move |_| -> std::io::Result<_> {
            let changed = area.ground_files_changed(&before, &target);
            let written = reader.write_only(&target, &area, move |file| changed.contains(file))?;
            let fields = (area.terrains != before.terrains || area.waters != before.waters)
                .then(|| reader.write_fields(&target, &area))
                .transpose()?;
            Ok((area, written, fields))
        },
        move |editor, written| {
            if let Some(view) = editor.views.area.views.get_mut(&view)
                && view
                    .committing
                    .as_ref()
                    .is_some_and(|committing| committing.revision == revision)
            {
                view.committing = None;
            }
            let (area, written, fields) = match written {
                Ok(written) => written,
                Err(error) => {
                    editor.toast(format!("{shown} does not write: {error}"));
                    return;
                }
            };
            let mut edit = ContentEdit::new(label);
            for (file, bytes) in written.files.into_iter().chain(fields) {
                edit.write(file, FileBytes::from(bytes));
            }
            for file in written.removed {
                edit.remove(file);
            }
            edit.change_scene(
                &scope,
                &bundle,
                nodes::SceneBundle::Area(Arc::new(area)),
                SceneChanges::default(),
            );
            editor.apply(edit);
        },
    );
}

fn title(word: &str) -> String {
    let mut chars = word.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}
