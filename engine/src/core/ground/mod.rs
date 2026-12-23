//! The grids an area's ground is made of: its size in whole metres, the height of the ground at
//! every half metre, which terrain paints it there and where its liquid lies. Each grid is a
//! pyramid of levels, each level half as fine as the one below it, cut into tiles of the same
//! size at every level, so a tile of a coarser level spans four of the level below it. A tile a
//! file of the area's bundle holds is what its level is there; where no file says, the level is
//! made from the one above it, the same way on every machine, so ground of any size is only as
//! large on disk as what its maker said of it, and a reader reads a window of the level it needs,
//! the same whatever the process holds in memory. The renderer draws each stretch from the level
//! it needs, the loader checks the files, and the server reads slopes and blocking paint from the
//! finest level.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::chunk::CHUNK_SIDE;
use crate::core::content::{ContentProblem, RowCheck};
use crate::core::math::{Pos, Rect, Size};
use crate::core::units::{CellPos, GROUND_ORIGIN, GridSize, Meters};

mod blocks;
mod cache;
mod drawn;
mod fall;
mod frozen;
mod grid;
mod groundwork;
mod groves;
mod laid;
mod painted;
mod ray;
mod shore;
mod stood;
mod tile;
mod values;
mod ways;
mod worked;

pub use blocks::{BLOCK_AGES as GROUND_BLOCK_AGES, BLOCKS as GROUND_BLOCKS};
pub use cache::{DRAWN as GROUND_TILES_DRAWN, SAID as GROUND_TILES};
pub use drawn::{BODY_REACH, BodyHeld, DrawnBody, DrawnLiquid, DrawnLiquids, Hollow, HollowSpill};
pub use fall::{LiquidFalls, fall_margin};
pub use frozen::{FreezingLiquids, WalkedLiquids, frozen_over};
pub use grid::{
    GroundGrid, GroundHeld, GroundReader, GroundWindow, KeptGround, SaidTiles, TileVersion,
};
pub use groundwork::{
    BedPoint, Channel, GROUNDWORK_REACH, Groundwork, Groundworks, LaysGroundwork,
};
pub use groves::{GroveField, Groves, RankedNoise};
pub use laid::{Air, LaidGround, MadeTerrainRule, MadeTerrains};
pub use painted::{LaidPaint, PaintedOver, painted_over};
pub use shore::shore_distances;
pub use stood::{ClimbEnd, ClimbLine, Deck, DeckRamp, StoodOn, UpperFloor};
pub use values::{
    AirWarmth, GroundHeight, Level, LiquidLevel, MadePoint, RainShare, Value as GroundValue,
};
pub use ways::{Ways, WaysNear};
pub use worked::{TileWorker, WorkedFrom};

/// The widest ground: positions on it are `f64` metres snapped to sixteenths, which stay exact far
/// past here, and its half-metre samples are counted in `u32`.
pub const MAX_SIDE: u32 = 1 << 30;
pub const MIN_SIDE: u32 = 8;
/// The terrains one area's paint can name: a byte per half metre, one byte value kept for paint
/// a level leaves to the level above it.
pub const MAX_TERRAINS: usize = 255;
pub const SAMPLES_PER_METER: u32 = 2;
/// The finest tiles are this wide, a whole number of chunks, each a file of its own.
pub const TILE_CHUNKS: u32 = 8;
pub const TILE_SIDE: Meters = Meters(CHUNK_SIDE.0 * TILE_CHUNKS as f64);
/// Values along a tile's side at every level, besides the seam samples share with the next tile.
pub const TILE_PIXELS: u32 = TILE_SIDE.0 as u32 * SAMPLES_PER_METER;
const TILE_SHIFT: u32 = TILE_PIXELS.trailing_zeros();
const _: () = assert!(TILE_PIXELS.is_power_of_two());

/// The height of the ground at every half metre of an area, as its `height/` tiles hold it, in
/// millimetres from ground level. Sample `(2x, 2y)` is the height at the centre of the metre cell
/// `(x, y)`. Tiles share the samples on their seams.
pub type Heightfield = GroundGrid<GroundHeight>;

/// Which terrain paints every half metre of an area, as its `paint/` tiles hold it: a byte per
/// pixel, the index of the terrain in the area's list.
pub type PaintMap = GroundGrid<u8>;

/// The height of the liquid's surface at every half metre of an area, as its `liquid/` tiles hold
/// it, sampled as its heights are: liquid lies wherever its surface stands above the ground, as
/// deep as it stands above it, and the ground is dry wherever it doesn't. With no tile, the whole
/// area is dry.
pub type LiquidSurface = GroundGrid<LiquidLevel>;

/// Which of an area's liquids lies at every half metre of it, as its `liquid_map/` tiles hold it: a
/// byte per pixel, the index of the liquid in the area's list, as the paint names its terrains. It
/// says which liquid, never whether any: liquid lies wherever the [`LiquidSurface`] stands above the
/// ground. With no tile, all of it is the area's first liquid.
pub type LiquidMap = GroundGrid<u8>;

/// The share of the downpour every half metre of an area gets, as its `rain/` tiles hold it, a
/// tile at whatever level its maker likes, the levels under it made smoothly from it. With no
/// tile, rain falls alike everywhere.
pub type RainMap = GroundGrid<RainShare>;

/// How warm the air lies at height zero over every half metre of an area, as its `warmth/`
/// tiles hold it, a tile at whatever level its maker likes, the levels under it made smoothly from
/// it. With no tile, the area's climate's own warmth holds everywhere.
pub type WarmthMap = GroundGrid<AirWarmth>;

/// A stretch of ground in whole metres, as an area's and a blueprint's canvas are measured.
#[derive(JsonSchema, Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_value)]
pub struct GroundSize {
    /// How far it runs from west to east, in metres.
    pub width: u32,
    /// How far it runs from north to south, in metres.
    pub height: u32,
}

impl GroundSize {
    pub fn grid(self) -> GridSize {
        GridSize::new(self.width, self.height)
    }

    pub fn meters(self) -> Size<Meters> {
        Size::new(f64::from(self.width), f64::from(self.height))
    }

    pub fn bounds(self) -> Rect<Meters> {
        Rect::new(GROUND_ORIGIN, self.meters())
    }

    /// Height samples across and down: one every half metre, both edges included.
    pub fn samples(self) -> (u32, u32) {
        (
            self.width * SAMPLES_PER_METER + 1,
            self.height * SAMPLES_PER_METER + 1,
        )
    }

    /// Paint pixels across and down: one every half metre.
    pub fn paint_pixels(self) -> (u32, u32) {
        (
            self.width * SAMPLES_PER_METER,
            self.height * SAMPLES_PER_METER,
        )
    }

    /// The finest tiles across and down, the last ones reaching past the edge.
    pub fn tiles(self) -> (u32, u32) {
        self.tiles_at(0)
    }

    /// The tiles of `level` across and down.
    pub fn tiles_at(self, level: u8) -> (u32, u32) {
        let (columns, rows) = self.paint_pixels();
        let shift = TILE_SHIFT + u32::from(level);
        let along = |values: u32| ((u64::from(values) + (1 << shift) - 1) >> shift).max(1) as u32;
        (along(columns), along(rows))
    }

    /// The coarsest level: the first a single tile of which covers the whole ground.
    pub fn top(self) -> u8 {
        let (columns, rows) = self.paint_pixels();
        let widest = u64::from(columns.max(rows)).max(1);
        let tiles = widest.div_ceil(u64::from(TILE_PIXELS));
        tiles.next_power_of_two().trailing_zeros() as u8
    }

    /// The finest tile under `at`, the nearest one past the edge.
    pub fn tile_at(self, at: Pos<Meters>) -> TileAt {
        let (across, down) = self.tiles();
        let along = |value: f64, origin: f64| ((value - origin) / TILE_SIDE.0).floor().max(0.0);
        TileAt {
            column: (along(at.x, GROUND_ORIGIN.x) as u32).min(across - 1),
            row: (along(at.y, GROUND_ORIGIN.y) as u32).min(down - 1),
        }
    }

    /// Every finest tile holding any ground of `rect`, row by row.
    pub fn tiles_within(self, rect: Rect<Meters>) -> impl Iterator<Item = TileAt> {
        let low = self.tile_at(rect.origin);
        let high = self.tile_at(Pos::new(rect.max_x(), rect.max_y()));
        (low.row..=high.row).flat_map(move |row| {
            (low.column..=high.column).map(move |column| TileAt { column, row })
        })
    }

    /// Every tile of `level` holding any ground of `rect`, row by row.
    pub fn keys_within(self, level: u8, rect: Rect<Meters>) -> impl Iterator<Item = TileKey> {
        let (across, down) = self.tiles_at(level);
        let side = TileKey::side(level).0;
        let along = |value: f64, origin: f64, count: u32| {
            (((value - origin) / side).floor().max(0.0) as u64).min(u64::from(count - 1)) as u32
        };
        let (left, top) = (
            along(rect.min_x(), GROUND_ORIGIN.x, across),
            along(rect.min_y(), GROUND_ORIGIN.y, down),
        );
        let (right, bottom) = (
            along(rect.max_x(), GROUND_ORIGIN.x, across),
            along(rect.max_y(), GROUND_ORIGIN.y, down),
        );
        (top..=bottom)
            .flat_map(move |row| (left..=right).map(move |column| TileKey { level, column, row }))
    }

    /// How many finest tiles the ground spans, past the edge included.
    pub fn tile_count(self) -> u64 {
        let (across, down) = self.tiles();
        u64::from(across) * u64::from(down)
    }

    pub fn check(self, pointer: &str, min_side: u32, cx: &mut RowCheck) {
        cx.range(
            format!("{pointer}/width"),
            self.width,
            min_side,
            MAX_SIDE,
            "m",
        );
        cx.range(
            format!("{pointer}/height"),
            self.height,
            min_side,
            MAX_SIDE,
            "m",
        );
    }
}

/// One of the finest tiles of the ground, counted from its corner.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TileAt {
    pub column: u32,
    pub row: u32,
}

impl TileAt {
    pub fn key(self) -> TileKey {
        TileKey {
            level: 0,
            column: self.column,
            row: self.row,
        }
    }

    /// The ground the tile covers, cut to a ground of `size`.
    pub fn rect(self, size: GroundSize) -> Rect<Meters> {
        self.key().rect(size)
    }
}

/// One tile of one level of the ground: level 0 holds a value every half metre, and each level
/// above one every twice as far as the level below it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TileKey {
    pub level: u8,
    pub column: u32,
    pub row: u32,
}

impl TileKey {
    /// The tile's name in its folder of parts, `<level>_<column>_<row>`.
    pub fn name(self) -> String {
        format!("{}_{}_{}", self.level, self.column, self.row)
    }

    pub fn from_name(name: &str) -> Option<TileKey> {
        let mut parts = name.split('_');
        let key = TileKey {
            level: u8::try_from(plain_number(parts.next()?)?).ok()?,
            column: plain_number(parts.next()?)?,
            row: plain_number(parts.next()?)?,
        };
        parts.next().is_none().then_some(key)
    }

    /// How wide a tile of `level` is.
    pub fn side(level: u8) -> Meters {
        Meters(TILE_SIDE.0 * f64::from(1u32 << level))
    }

    /// The metres between two values of `level`.
    pub fn spacing(level: u8) -> Meters {
        Meters(f64::from(1u32 << level) / f64::from(SAMPLES_PER_METER))
    }

    /// The tile of the level above that this one is a quarter of.
    pub fn parent(self) -> TileKey {
        TileKey {
            level: self.level + 1,
            column: self.column / 2,
            row: self.row / 2,
        }
    }

    /// The four tiles of the level below that make this one.
    pub fn children(self) -> [TileKey; 4] {
        let level = self.level - 1;
        let (column, row) = (self.column * 2, self.row * 2);
        [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(x, y)| TileKey {
            level,
            column: column + x,
            row: row + y,
        })
    }

    /// The ground the tile covers, cut to a ground of `size`.
    pub fn rect(self, size: GroundSize) -> Rect<Meters> {
        let side = TileKey::side(self.level).0;
        let origin = Pos::new(
            GROUND_ORIGIN.x + f64::from(self.column) * side,
            GROUND_ORIGIN.y + f64::from(self.row) * side,
        );
        let bounds = size.bounds();
        Rect::new(
            origin,
            Size::new(
                side.min(bounds.max_x() - origin.x).max(0.0),
                side.min(bounds.max_y() - origin.y).max(0.0),
            ),
        )
    }

    /// The ground the tile covers, past the edge of the ground too.
    pub fn whole_rect(self) -> Rect<Meters> {
        let side = TileKey::side(self.level).0;
        Rect::new(
            Pos::new(
                GROUND_ORIGIN.x + f64::from(self.column) * side,
                GROUND_ORIGIN.y + f64::from(self.row) * side,
            ),
            Size::splat(side),
        )
    }
}

fn plain_number(text: &str) -> Option<u32> {
    let plain = text == "0" || (!text.starts_with('0') && !text.is_empty());
    (plain && text.bytes().all(|b| b.is_ascii_digit()))
        .then(|| text.parse().ok())
        .flatten()
}

/// How the ground's heights stand: the lowest and the highest any of them, or the liquid over
/// them, lies, and how rugged it is made where no tile of it says what lies there. Each height
/// made between others rises or falls by up to `detail` thousandths of how far those others
/// differ, so steep land is made rougher as it is made finer, and by up to `roughness`
/// thousandths of how far apart they lie, so even flat land has bumps of its own at every scale
/// (none at 0: flat land stays flat), and never past the lowest or the highest.
///
/// By default it holds ground level alone, as a ground not read yet does.
#[derive(JsonSchema, Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_value)]
pub struct Relief {
    /// The lowest the ground, or any liquid on it, may lie.
    pub lowest: Meters,
    /// The highest the ground, or any liquid on it, may lie.
    pub highest: Meters,
    /// How much rougher steep land grows as it is seen closer, in thousandths.
    #[schemars(extend("default" = 0))]
    #[serde(default, skip_serializing_if = "is_smooth")]
    pub detail: u16,
    /// How bumpy even flat land is, in thousandths.
    #[schemars(extend("default" = 0))]
    #[serde(default, skip_serializing_if = "is_smooth")]
    pub roughness: u16,
}

impl Relief {
    /// The most rugged ground: past it, made heights would rise beyond the heights they lie
    /// between, or bumps stand steeper than they are wide.
    pub const MOST: u16 = 1000;

    /// Refuses a relief that doesn't hold ground level, holds no height but it, or is more
    /// rugged than the most.
    pub fn check(&self, pointer: &str, cx: &mut RowCheck) {
        if self.lowest.0 > 0.0 {
            cx.error(
                format!("{pointer}/lowest"),
                "above ground level",
                self.lowest.0,
                "meters at or below 0",
            );
        }
        if self.highest.0 < 0.0 {
            cx.error(
                format!("{pointer}/highest"),
                "below ground level",
                self.highest.0,
                "meters at or above 0",
            );
        }
        if self.highest.0 <= self.lowest.0 {
            cx.error(
                pointer,
                "empty range",
                format!("{} to {} m", self.lowest.0, self.highest.0),
                "a lowest height below the highest",
            );
        }
        cx.range(
            format!("{pointer}/detail"),
            self.detail,
            0,
            Relief::MOST,
            "thousandths",
        );
        cx.range(
            format!("{pointer}/roughness"),
            self.roughness,
            0,
            Relief::MOST,
            "thousandths",
        );
    }

    /// `height` held within the lowest and the highest.
    pub fn clamp(&self, height: Meters) -> Meters {
        Meters(
            height
                .0
                .clamp(self.lowest.0, self.highest.0.max(self.lowest.0)),
        )
    }
}

fn is_smooth(thousandths: &u16) -> bool {
    *thousandths == 0
}

/// Which of the indices a paint map can hold a stretch of one names, a bit each.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PaintNames([u64; 4]);

impl PaintNames {
    pub fn with(self, other: PaintNames) -> PaintNames {
        PaintNames(std::array::from_fn(|word| self.0[word] | other.0[word]))
    }

    pub fn contains(self, index: u8) -> bool {
        self.0[usize::from(index / 64)] & (1 << (index % 64)) != 0
    }

    /// The bits naming its indices.
    pub fn words(self) -> [u64; 4] {
        self.0
    }

    /// Whether it names any index `other` names.
    pub fn meets(self, other: PaintNames) -> bool {
        self.0
            .iter()
            .zip(other.0)
            .any(|(mine, theirs)| mine & theirs != 0)
    }

    /// The names of the indices `pixels` hold.
    pub fn of(pixels: &[u8]) -> PaintNames {
        let mut names = PaintNames::default();
        for &index in pixels {
            names.0[usize::from(index / 64)] |= 1 << (index % 64);
        }
        names
    }
}

fn dominant_of(cell: CellPos, pixel: impl Fn(u32, u32) -> u8) -> u8 {
    let (column, row) = (
        cell.x.max(0) as u32 * SAMPLES_PER_METER,
        cell.y.max(0) as u32 * SAMPLES_PER_METER,
    );
    let mut pixels = [0u8; (SAMPLES_PER_METER * SAMPLES_PER_METER) as usize];
    for (index, painted) in (0..).zip(pixels.iter_mut()) {
        *painted = pixel(
            column + index % SAMPLES_PER_METER,
            row + index / SAMPLES_PER_METER,
        );
    }
    let count = |terrain: u8| pixels.iter().filter(|&&painted| painted == terrain).count();
    pixels
        .iter()
        .copied()
        .max_by(|&a, &b| count(a).cmp(&count(b)).then(b.cmp(&a)))
        .unwrap_or(0)
}

/// What a check of a ground's files found: the tiles whose files don't decode, or don't agree
/// with the level above them.
pub struct TilesChecked {
    pub refused: Vec<(TileKey, ContentProblem)>,
}
