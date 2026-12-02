//! The grids an area's ground is made of: its size in whole metres, the height of the ground at
//! every half metre, which terrain paints it there and where its water lies. Each grid is a
//! pyramid of levels, each level half as fine as the one below it, cut into tiles of the same
//! size at every level, so a tile of a coarser level spans four of the level below it. A tile a
//! file of the area's bundle holds is what its level is there; where no file says, the level is
//! made from the one above it, the same way on every machine, so ground of any size is only as
//! large on disk as what its maker said of it, and a reader holds only the tiles it reads, at the
//! level it reads them. The renderer draws each stretch from the level it needs, the loader
//! checks the files, and the server reads slopes and blocking paint from the finest level.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::chunk::CHUNK_SIDE;
use crate::core::content::{ContentProblem, RowCheck};
use crate::core::math::{Pos, Rect, Size};
use crate::core::units::{CellPos, GROUND_ORIGIN, GridSize, Meters};

mod cache;
mod fall;
mod grid;
mod peaks;
mod ray;
mod shore;
mod tile;
mod values;

pub use cache::RESIDENT_BUDGET;
pub use fall::{WaterFalls, fall_margin};
pub use grid::{GroundGrid, GroundReader, TileHold, TileVersion, UnreadTile};
pub use shore::shore_distances;
pub use values::{GroundHeight, Level, Value as GroundValue, WaterLevel};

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

/// The height of the water's surface at every half metre of an area, as its `water/` tiles hold
/// it, sampled as its heights are: water lies wherever its surface stands above the ground, as
/// deep as it stands above it, and the ground is dry wherever it doesn't. With no tile, the whole
/// area is dry.
pub type WaterSurface = GroundGrid<WaterLevel>;

/// Which of an area's waters lies at every half metre of it, as its `water_map/` tiles hold it: a
/// byte per pixel, the index of the water in the area's list, as the paint names its terrains. It
/// says which water, never whether any: water lies wherever the [`WaterSurface`] stands above the
/// ground. With no tile, all of it is the area's first water.
pub type WaterMap = GroundGrid<u8>;

/// A stretch of ground in whole metres, as an area's and a blueprint's canvas are measured.
#[derive(JsonSchema, Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GroundSize {
    pub width: u32,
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
        let along = |values: u32| {
            (u64::from(values).div_ceil(u64::from(TILE_PIXELS) << level)).max(1) as u32
        };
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

/// How the ground's heights stand: the lowest and the highest any of them, or the water over
/// them, lies, and how rugged it is made where no tile of it says what lies there. Each height
/// made between others rises or falls by up to `detail` thousandths of how far those others
/// differ, so steep land is made rougher as it is made finer and flat land stays flat, and
/// never past the lowest or the highest.
///
/// By default it holds ground level alone, as a ground not read yet does.
#[derive(JsonSchema, Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Relief {
    pub lowest: Meters,
    pub highest: Meters,
    #[serde(default, skip_serializing_if = "is_smooth")]
    pub detail: u16,
}

impl Relief {
    /// The most rugged ground: past it, made heights would rise beyond the heights they lie
    /// between.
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

fn is_smooth(detail: &u16) -> bool {
    *detail == 0
}

impl GroundGrid<u8> {
    /// The terrain painting most of the metre cell `cell`; of equals, the first.
    pub fn dominant(&self, cell: CellPos) -> u8 {
        dominant_of(cell, |column, row| self.index(column, row))
    }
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

    fn of(pixels: &[u8]) -> PaintNames {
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
/// A share, 0 to 1, of something over the whole of a ground, as coarse as its maker likes: a byte
/// a pixel, the pixels spread evenly over the ground whatever its size, read between them. An
/// area's rain map is one, the share of the downpour that falls on each stretch of it.
#[derive(Clone, Debug, PartialEq)]
pub struct ShareMap {
    columns: u32,
    rows: u32,
    shares: Vec<u8>,
}

impl ShareMap {
    /// The map `columns` × `rows` pixels, each the share `share` says of the pixel's centre in
    /// the ground's own measure, 0 to 1 each way.
    pub fn from_fn(columns: u32, rows: u32, share: impl Fn(f64, f64) -> f64) -> ShareMap {
        let columns = columns.max(1);
        let rows = rows.max(1);
        let shares = (0..rows)
            .flat_map(|row| (0..columns).map(move |column| (column, row)))
            .map(|(column, row)| {
                let across = (column as f64 + 0.5) / columns as f64;
                let down = (row as f64 + 0.5) / rows as f64;
                (share(across, down).clamp(0.0, 1.0) * 255.0).round() as u8
            })
            .collect();
        ShareMap {
            columns,
            rows,
            shares,
        }
    }

    pub fn columns(&self) -> u32 {
        self.columns
    }

    pub fn rows(&self) -> u32 {
        self.rows
    }

    /// The share at `at` on a ground spanning `bounds`, read between the pixels round it and held
    /// at the edge's past the ground.
    pub fn share_at(&self, bounds: Rect<Meters>, at: Pos<Meters>) -> f64 {
        let x = (at.x - bounds.origin.x) / bounds.size.width.max(f64::EPSILON)
            * self.columns as f64
            - 0.5;
        let y = (at.y - bounds.origin.y) / bounds.size.height.max(f64::EPSILON) * self.rows as f64
            - 0.5;
        let (left, top) = (x.floor(), y.floor());
        let (tx, ty) = (x - left, y - top);
        let pixel = |column: f64, row: f64| {
            let column = (column as i64).clamp(0, i64::from(self.columns) - 1) as usize;
            let row = (row as i64).clamp(0, i64::from(self.rows) - 1) as usize;
            f64::from(self.shares[row * self.columns as usize + column]) / 255.0
        };
        let upper = pixel(left, top) * (1.0 - tx) + pixel(left + 1.0, top) * tx;
        let lower = pixel(left, top + 1.0) * (1.0 - tx) + pixel(left + 1.0, top + 1.0) * tx;
        upper * (1.0 - ty) + lower * ty
    }

    /// The map of a ground of `from` metres as it lies over a ground of `to`, kept from the
    /// top-left corner at its own pixels to the metre, the ground it gains taking the share at
    /// its edge.
    pub fn resized(&self, from: Size<Meters>, to: Size<Meters>) -> ShareMap {
        let per_metre_x = self.columns as f64 / from.width.max(f64::EPSILON);
        let per_metre_y = self.rows as f64 / from.height.max(f64::EPSILON);
        let columns = (to.width * per_metre_x).round().max(1.0) as u32;
        let rows = (to.height * per_metre_y).round().max(1.0) as u32;
        let shares = (0..rows)
            .flat_map(|row| (0..columns).map(move |column| (column, row)))
            .map(|(column, row)| {
                let column = column.min(self.columns - 1) as usize;
                let row = row.min(self.rows - 1) as usize;
                self.shares[row * self.columns as usize + column]
            })
            .collect();
        ShareMap {
            columns,
            rows,
            shares,
        }
    }

    /// The map an 8-bit greyscale PNG of any size holds.
    pub fn decode(bytes: &[u8]) -> Result<ShareMap, ContentProblem> {
        let ((columns, rows), shares) = tile::read_png(bytes, values::Channels::Grey8, None)?;
        if columns == 0 || rows == 0 {
            return Err(ContentProblem::new(
                "empty image",
                "0 px",
                "a pixel or more each way",
            ));
        }
        Ok(ShareMap {
            columns,
            rows,
            shares,
        })
    }

    pub fn encode(&self) -> Vec<u8> {
        tile::encode_png(
            &self.shares,
            self.columns,
            self.rows,
            values::Channels::Grey8,
            png::Compression::Balanced,
        )
    }
}
