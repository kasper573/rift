//! The values a grid over the ground can hold, and how a level of the ground is made where no
//! file says what it holds: from the level above it, deterministically, so every reader anywhere
//! makes the same ground.

use super::Relief;
use crate::core::units::Meters;

/// A height over the ground in whole millimetres, from the ground level the area's heights count
/// from: wide enough for any land and fine enough for any step.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GroundHeight(pub i32);

impl GroundHeight {
    pub fn of(height: Meters) -> GroundHeight {
        GroundHeight(
            (height.0 * 1000.0)
                .round()
                .clamp(f64::from(i32::MIN + 2), f64::from(i32::MAX)) as i32,
        )
    }

    pub fn meters(self) -> Meters {
        Meters(f64::from(self.0) / 1000.0)
    }
}

/// The height of the water's surface, as a ground height is kept, or none where the ground is dry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct WaterLevel(pub(super) i32);

impl WaterLevel {
    pub const DRY: WaterLevel = WaterLevel(i32::MIN + 1);

    pub fn of(height: Meters) -> WaterLevel {
        WaterLevel(GroundHeight::of(height).0)
    }

    pub fn is_dry(self) -> bool {
        self == WaterLevel::DRY
    }
}

/// The share of the downpour a pixel of the ground gets, from none to [`RainShare::ALL`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RainShare(pub u8);

impl RainShare {
    pub const ALL: RainShare = RainShare(254);

    pub fn of(share: f64) -> RainShare {
        RainShare((share.clamp(0.0, 1.0) * f64::from(Self::ALL.0)).round() as u8)
    }

    pub fn share(self) -> f64 {
        f64::from(self.0.min(Self::ALL.0)) / f64::from(Self::ALL.0)
    }
}

/// A value that is a height, as a ground height is kept.
pub trait Level: Value {
    fn millimeters(self) -> i32;
    fn from_millimeters(millimeters: i32) -> Self;
    /// The height in metres, none where there is none.
    fn height(self) -> Option<Meters>;
}

impl Level for GroundHeight {
    fn millimeters(self) -> i32 {
        self.0
    }

    fn from_millimeters(millimeters: i32) -> GroundHeight {
        GroundHeight(millimeters)
    }

    fn height(self) -> Option<Meters> {
        Some(self.meters())
    }
}

impl Level for WaterLevel {
    fn millimeters(self) -> i32 {
        self.0
    }

    fn from_millimeters(millimeters: i32) -> WaterLevel {
        WaterLevel(millimeters)
    }

    fn height(self) -> Option<Meters> {
        (!self.is_dry()).then(|| GroundHeight(self.0).meters())
    }
}

/// A value of the ground as its files hold it.
pub trait Value: Copy + Eq + Ord + Send + Sync + std::fmt::Debug + 'static {
    const CHANNELS: Channels;
    /// Whether the values are samples, which lie on the corners of the ground's half-metre cells
    /// and are shared along the seams of tiles, rather than pixels, which fill the cells.
    const SAMPLED: bool;
    /// What the ground is where nothing at all says otherwise.
    const BLANK: Self;
    /// What a tile of a coarser level holds where none of the finer tiles under it says what
    /// lies there, so the level is made there from the level above it.
    const UNSAID: Self;
    fn decode(bytes: Vec<u8>) -> Vec<Self>;
    fn encode(values: &[Self]) -> Vec<u8>;
    /// Which indices `values` name, for values that are indices: worked out where a tile is
    /// read, off the frame, so no frame that first asks waits on every one of its values.
    fn names(_values: &[Self]) -> Option<super::PaintNames> {
        None
    }
    /// Whether the value lies within `relief`, as every height and water level must.
    fn within(self, _relief: Relief) -> bool {
        true
    }
    /// The value at a point of a level made from the level above it, `seed` the point's own
    /// draw, the same wherever it is made. `parents` are the points of the level above round the
    /// point: the four along each way, the point lying between the second and third, or on the
    /// second where `on_x` or `on_y` says it lies on a point of the level above that way.
    fn made(parents: &[[Self; 4]; 4], on_x: bool, on_y: bool, seed: u32, relief: Relief) -> Self;
    /// The value a coarser level holds over `children`, the four values of the level below it
    /// that one of its values stands for: for samples, the one on the same point, `children[0]`.
    fn over(children: [Self; 4]) -> Self;
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Channels {
    /// Two 16-bit channels, high half first: a 32-bit value.
    Wide,
    Grey8,
}

impl Value for GroundHeight {
    const CHANNELS: Channels = Channels::Wide;
    const SAMPLED: bool = true;
    const BLANK: GroundHeight = GroundHeight(0);
    const UNSAID: GroundHeight = GroundHeight(i32::MIN);

    fn decode(bytes: Vec<u8>) -> Vec<GroundHeight> {
        wide_decode(&bytes).map(GroundHeight).collect()
    }

    fn encode(values: &[GroundHeight]) -> Vec<u8> {
        values
            .iter()
            .flat_map(|value| value.0.to_be_bytes())
            .collect()
    }

    fn made(
        parents: &[[GroundHeight; 4]; 4],
        on_x: bool,
        on_y: bool,
        seed: u32,
        relief: Relief,
    ) -> GroundHeight {
        let heights = parents.map(|row| row.map(|value| i64::from(value.0)));
        let between = interpolate(&heights, on_x, on_y);
        if on_x && on_y {
            return GroundHeight(between as i32);
        }
        let (low, high) = stencil(&heights, on_x, on_y)
            .fold((i64::MAX, i64::MIN), |(low, high), value| {
                (low.min(value), high.max(value))
            });
        let spread = high - low;
        let draw = i64::from(seed >> 16) - 32768;
        let lift = draw * spread * i64::from(relief.detail) / (32768 * 1000);
        let (lowest, highest) = (
            i64::from(GroundHeight::of(relief.lowest).0),
            i64::from(GroundHeight::of(relief.highest).0),
        );
        GroundHeight((between + lift).clamp(lowest, highest.max(lowest)) as i32)
    }

    fn over(children: [GroundHeight; 4]) -> GroundHeight {
        children[0]
    }

    fn within(self, relief: Relief) -> bool {
        self == Self::UNSAID || relief.clamp(self.meters()) == self.meters()
    }
}

impl Value for WaterLevel {
    const CHANNELS: Channels = Channels::Wide;
    const SAMPLED: bool = true;
    const BLANK: WaterLevel = WaterLevel::DRY;
    const UNSAID: WaterLevel = WaterLevel(i32::MIN);

    fn decode(bytes: Vec<u8>) -> Vec<WaterLevel> {
        wide_decode(&bytes).map(WaterLevel).collect()
    }

    fn encode(values: &[WaterLevel]) -> Vec<u8> {
        values
            .iter()
            .flat_map(|value| value.0.to_be_bytes())
            .collect()
    }

    /// Between the wet points beside it, evenly; dry where none is wet. Water spreads no further
    /// than the ground lets it lie, so a surface carried on past its shore is never seen.
    fn made(
        parents: &[[WaterLevel; 4]; 4],
        on_x: bool,
        on_y: bool,
        _seed: u32,
        _relief: Relief,
    ) -> WaterLevel {
        let xs: &[usize] = if on_x { &[1] } else { &[1, 2] };
        let ys: &[usize] = if on_y { &[1] } else { &[1, 2] };
        let (sum, wet) = ys
            .iter()
            .flat_map(|&y| xs.iter().map(move |&x| parents[y][x]))
            .filter(|level| !level.is_dry())
            .fold((0i64, 0i64), |(sum, wet), level| {
                (sum + i64::from(level.0), wet + 1)
            });
        if wet == 0 {
            WaterLevel::DRY
        } else {
            WaterLevel((sum / wet) as i32)
        }
    }

    fn over(children: [WaterLevel; 4]) -> WaterLevel {
        children[0]
    }

    fn within(self, relief: Relief) -> bool {
        self == Self::UNSAID
            || self
                .height()
                .is_none_or(|level| relief.clamp(level) == level)
    }
}

impl Value for u8 {
    const CHANNELS: Channels = Channels::Grey8;
    const SAMPLED: bool = false;
    const BLANK: u8 = 0;
    const UNSAID: u8 = u8::MAX;

    fn decode(bytes: Vec<u8>) -> Vec<u8> {
        bytes
    }

    fn encode(values: &[u8]) -> Vec<u8> {
        values.to_vec()
    }

    fn names(values: &[u8]) -> Option<super::PaintNames> {
        Some(super::PaintNames::of(values))
    }

    /// The parent pixel's, or now and then the one beside it the pixel lies toward, so the
    /// borders between indices fray as they are made finer rather than stand as blocks.
    /// `parents[1][1]` is the parent; `on_x` and `on_y` say the pixel is its left or top half.
    fn made(parents: &[[u8; 4]; 4], on_x: bool, on_y: bool, seed: u32, _relief: Relief) -> u8 {
        let toward_x = if on_x { 0 } else { 2 };
        let toward_y = if on_y { 0 } else { 2 };
        match seed % 8 {
            0 | 1 => parents[1][toward_x],
            2 | 3 => parents[toward_y][1],
            _ => parents[1][1],
        }
    }

    /// The index most of them hold; of equals, the first.
    fn over(children: [u8; 4]) -> u8 {
        let count = |index: u8| children.iter().filter(|&&child| child == index).count();
        let mut best = children[0];
        for &child in &children[1..] {
            if count(child) > count(best) {
                best = child;
            }
        }
        best
    }
}

impl Value for RainShare {
    const CHANNELS: Channels = Channels::Grey8;
    const SAMPLED: bool = false;
    const BLANK: RainShare = RainShare::ALL;
    const UNSAID: RainShare = RainShare(u8::MAX);

    fn decode(bytes: Vec<u8>) -> Vec<RainShare> {
        bytes.into_iter().map(RainShare).collect()
    }

    fn encode(values: &[RainShare]) -> Vec<u8> {
        values.iter().map(|share| share.0).collect()
    }

    /// Between the parent pixel and those beside it the pixel lies toward, by how near their
    /// middles lie: rain shares change smoothly, never in blocks.
    fn made(
        parents: &[[RainShare; 4]; 4],
        on_x: bool,
        on_y: bool,
        _seed: u32,
        _relief: Relief,
    ) -> RainShare {
        let toward_x = if on_x { 0 } else { 2 };
        let toward_y = if on_y { 0 } else { 2 };
        let weighed = [
            (parents[1][1], 9),
            (parents[1][toward_x], 3),
            (parents[toward_y][1], 3),
            (parents[toward_y][toward_x], 1),
        ];
        let sum: u32 = weighed
            .iter()
            .map(|(share, weight)| u32::from(share.0) * weight)
            .sum();
        RainShare(((sum + 8) / 16) as u8)
    }

    /// The mean of those said; unsaid where none is.
    fn over(children: [RainShare; 4]) -> RainShare {
        let said: Vec<u32> = children
            .iter()
            .filter(|&&child| child != Self::UNSAID)
            .map(|child| u32::from(child.0))
            .collect();
        if said.is_empty() {
            return Self::UNSAID;
        }
        let count = said.len() as u32;
        RainShare(((said.iter().sum::<u32>() + count / 2) / count) as u8)
    }
}

/// The draw of the point `(column, row)` of `level`: the same on every machine.
pub(super) fn seed(level: u8, column: u32, row: u32) -> u32 {
    let mut hash = u64::from(level) << 56 ^ u64::from(column) << 28 ^ u64::from(row);
    hash ^= hash >> 33;
    hash = hash.wrapping_mul(0xff51_afd7_ed55_8ccd);
    hash ^= hash >> 33;
    hash = hash.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
    hash ^= hash >> 33;
    hash as u32
}

/// The point between the second and third of `heights` along each way that isn't `on` a parent,
/// by the four-point rule that keeps the parents' own points where they lie: `-1, 9, 9, -1`
/// sixteenths, rounded toward the lower.
fn interpolate(heights: &[[i64; 4]; 4], on_x: bool, on_y: bool) -> i64 {
    let along =
        |values: [i64; 4]| (-values[0] + 9 * values[1] + 9 * values[2] - values[3]).div_euclid(16);
    match (on_x, on_y) {
        (true, true) => heights[1][1],
        (true, false) => along([heights[0][1], heights[1][1], heights[2][1], heights[3][1]]),
        (false, true) => along(heights[1]),
        (false, false) => {
            let rows = heights.map(along);
            along(rows)
        }
    }
}

/// The parents the point lies between.
fn stencil(heights: &[[i64; 4]; 4], on_x: bool, on_y: bool) -> impl Iterator<Item = i64> + '_ {
    let xs: &'static [usize] = if on_x { &[1] } else { &[1, 2] };
    let ys: &'static [usize] = if on_y { &[1] } else { &[1, 2] };
    ys.iter()
        .flat_map(move |&y| xs.iter().map(move |&x| heights[y][x]))
}

fn wide_decode(bytes: &[u8]) -> impl Iterator<Item = i32> + '_ {
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|quad| i32::from_be_bytes(*quad))
}
