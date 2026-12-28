//! The values a grid over the ground can hold, and how a level of the ground is made where no
//! file says what it holds: from the level above it, deterministically, so every reader anywhere
//! makes the same ground.

use super::{Relief, SAMPLES_PER_METER};
use crate::core::units::{Celsius, Meters};

/// A height over the ground in whole millimetres, from the ground level the area's heights count
/// from: wide enough for any land and fine enough for any step.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, bytemuck::NoUninit)]
#[repr(transparent)]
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

/// The height of the liquid's surface, as a ground height is kept, or none where the ground is dry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, bytemuck::NoUninit)]
#[repr(transparent)]
pub struct LiquidLevel(pub(super) i32);

impl LiquidLevel {
    pub const DRY: LiquidLevel = LiquidLevel(i32::MIN + 1);

    pub fn of(height: Meters) -> LiquidLevel {
        LiquidLevel(GroundHeight::of(height).0)
    }

    pub fn is_dry(self) -> bool {
        self == LiquidLevel::DRY
    }
}

/// The share of the downpour a pixel of the ground gets, from none to [`RainShare::ALL`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, bytemuck::NoUninit)]
#[repr(transparent)]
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

/// How warm the air lies over a pixel of the ground at height zero, in half degrees up from
/// [`AirWarmth::COLDEST`]; or the climate's own warmth, where nothing says otherwise.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, bytemuck::NoUninit)]
#[repr(transparent)]
pub struct AirWarmth(pub u8);

impl AirWarmth {
    pub const COLDEST: Celsius = Celsius(-63.5);
    /// The climate's own warmth, where nothing says otherwise.
    pub const CLIMATES: AirWarmth = AirWarmth(254);
    const WARMEST: u8 = 253;

    pub fn of(warmth: Celsius) -> AirWarmth {
        AirWarmth(
            ((warmth.0 - Self::COLDEST.0) * 2.0)
                .round()
                .clamp(0.0, f32::from(Self::WARMEST)) as u8,
        )
    }

    /// How warm the air lies at height zero, none where the climate's own warmth holds.
    pub fn celsius(self) -> Option<Celsius> {
        (self.0 <= Self::WARMEST).then(|| Celsius(Self::COLDEST.0 + f32::from(self.0) / 2.0))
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

impl Level for LiquidLevel {
    fn millimeters(self) -> i32 {
        self.0
    }

    fn from_millimeters(millimeters: i32) -> LiquidLevel {
        LiquidLevel(millimeters)
    }

    fn height(self) -> Option<Meters> {
        (!self.is_dry()).then(|| GroundHeight(self.0).meters())
    }
}

/// A value of the ground as its files hold it.
pub trait Value:
    Copy + Eq + Ord + Send + Sync + std::fmt::Debug + bytemuck::NoUninit + 'static
{
    const CHANNELS: Channels;
    /// Whether the values are samples, which lie on the corners of the ground's half-metre cells
    /// and are shared along the seams of tiles, rather than pixels, which fill the cells.
    const SAMPLED: bool;
    /// Whether ground is made of what a level reads alone, whoever says it: where a level over a
    /// finer one that says the ground holds just what it would hold of its own. Else ground beside
    /// a tile that comes or goes may be made otherwise though the tile itself reads the same.
    const MADE_BY_READING: bool = false;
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
    /// Whether the value lies within `relief`, as every height and liquid level must.
    fn within(self, _relief: Relief) -> bool {
        true
    }
    /// The value at the point `at` of a level made from the level above it, the same wherever it
    /// is made. `parents` are the points of the level above round the point: the four along each
    /// way, the point lying between the second and third, or on the second where it lies on a
    /// point of the level above that way.
    fn made(parents: &[[Self; 4]; 4], at: MadePoint, relief: Relief) -> Self;
    /// The lowest and the highest value that is made or worked out within `relief`, where that
    /// holds them: what lies at one may lie past it once it lies farther out.
    fn limits(_relief: Relief) -> Option<[Self; 2]> {
        None
    }
    /// The value a coarser level holds over `children`, the four values of the level below it
    /// that one of its values stands for: for samples, the one on the same point, `children[0]`.
    fn over(children: [Self; 4]) -> Self;
    /// Whether a level made from the level above where it holds one value all over holds that
    /// value all over too, under `relief`.
    fn made_alike(_relief: Relief) -> bool {
        true
    }
    /// What a level gives of a value a finer level says there to the ground made beside it: the
    /// value itself, but for one that holds only on the ground it is said on.
    fn lent(self) -> Self {
        self
    }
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
    const MADE_BY_READING: bool = true;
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

    /// By the four-point rule between the points of the level above, lifted or lowered by up to
    /// the relief's detail of how far those points lie apart in height and its roughness of how
    /// far apart they lie. On gentle ground the point is drawn from a little beside where it
    /// lies, by the level's drift there, so banks, shores and ridges wander and a river laid on
    /// the level above keeps meandering, and its own draw roughens it a little. The steeper the ground, the more the lift follows gullies running
    /// down the slope instead, so every level made finer carves the slopes of the level above it
    /// as liquid would.
    fn made(parents: &[[GroundHeight; 4]; 4], at: MadePoint, relief: Relief) -> GroundHeight {
        let height = |y: usize, x: usize| i64::from(parents[y][x].0);
        let row = |y: usize| along(height(y, 0), height(y, 1), height(y, 2), height(y, 3));
        let between = match (at.on_x(), at.on_y()) {
            (true, true) => return parents[1][1],
            (true, false) => along(height(0, 1), height(1, 1), height(2, 1), height(3, 1)),
            (false, true) => row(1),
            (false, false) => along(row(0), row(1), row(2), row(3)),
        };
        let (mut low, mut high) = (i64::MAX, i64::MIN);
        for y in 1..=2 {
            for x in 1..=2 {
                low = low.min(height(y, x));
                high = high.max(height(y, x));
            }
        }
        let spread = high - low;
        let fall = [1, 2].map(|i| {
            [
                height(i, 2) - height(i, 1),
                height(i, 3) - height(i, 0),
                height(2, i) - height(1, i),
                height(3, i) - height(0, i),
            ]
        });
        let east = (fall[0][0] + fall[1][0]) as f64 / 2.0 + (fall[0][1] + fall[1][1]) as f64 / 6.0;
        let south = (fall[0][2] + fall[1][2]) as f64 / 2.0 + (fall[0][3] + fall[1][3]) as f64 / 6.0;
        let step = f64::from(1000 / SAMPLES_PER_METER) * f64::from(2u32 << at.level.min(30));
        let steepness = ((east * east + south * south).sqrt() / 2.0 / step).min(4.0);
        let gullied = smoothstep(GENTLE_SLOPE, STEEP_SLOPE, steepness);
        let own = (f64::from(at.draw() >> 16) / 32768.0 - 1.0) * OWN_SHARE;
        let shape = if gullied > 0.0 {
            own * (1.0 - gullied) + gullies(at, (east, south)) * gullied
        } else {
            own
        };
        let detail = f64::from(relief.detail) / 1000.0;
        let most = spread as f64 * detail + f64::from(relief.roughness) / 1000.0 * step;
        let drifted = if most > 0.0 && gullied < 1.0 {
            // Ground drawn from `drift` points beside where it lies stands as much lower as it
            // falls that way; `east` and `south` are twice the fall over one point.
            let (drift_east, drift_south) = drift(at);
            let fall = (drift_east * east + drift_south * south) / 2.0;
            -fall * DRIFT_MOST * detail * (1.0 - gullied)
        } else {
            0.0
        };
        let lift = (shape * most + drifted).clamp(-most, most) as i64;
        let (lowest, highest) = (
            i64::from(GroundHeight::of(relief.lowest).0),
            i64::from(GroundHeight::of(relief.highest).0),
        );
        GroundHeight((between + lift).clamp(lowest, highest.max(lowest)) as i32)
    }

    fn limits(relief: Relief) -> Option<[GroundHeight; 2]> {
        Some([relief.lowest, relief.highest].map(GroundHeight::of))
    }

    fn over(children: [GroundHeight; 4]) -> GroundHeight {
        children[0]
    }

    /// Unless the ground is rough: then flat ground made finer has bumps of its own.
    fn made_alike(relief: Relief) -> bool {
        relief.roughness == 0
    }

    fn within(self, relief: Relief) -> bool {
        self == Self::UNSAID || relief.clamp(self.meters()) == self.meters()
    }
}

impl Value for LiquidLevel {
    const CHANNELS: Channels = Channels::Wide;
    const SAMPLED: bool = true;
    const BLANK: LiquidLevel = LiquidLevel::DRY;
    const UNSAID: LiquidLevel = LiquidLevel(i32::MIN);

    fn decode(bytes: Vec<u8>) -> Vec<LiquidLevel> {
        wide_decode(&bytes).map(LiquidLevel).collect()
    }

    fn encode(values: &[LiquidLevel]) -> Vec<u8> {
        values
            .iter()
            .flat_map(|value| value.0.to_be_bytes())
            .collect()
    }

    /// Between the wet points beside it, evenly; dry where none is wet. Liquid spreads no further
    /// than the ground lets it lie, so a surface carried on past its shore is never seen.
    fn made(parents: &[[LiquidLevel; 4]; 4], at: MadePoint, _relief: Relief) -> LiquidLevel {
        let (last_x, last_y) = (if at.on_x() { 1 } else { 2 }, if at.on_y() { 1 } else { 2 });
        let (mut sum, mut wet) = (0i64, 0i64);
        for row in &parents[1..=last_y] {
            for level in &row[1..=last_x] {
                if !level.is_dry() {
                    sum += i64::from(level.0);
                    wet += 1;
                }
            }
        }
        if wet == 0 {
            LiquidLevel::DRY
        } else {
            LiquidLevel((sum / wet) as i32)
        }
    }

    fn over(children: [LiquidLevel; 4]) -> LiquidLevel {
        children[0]
    }

    /// Dry: liquid a finer level says stays on the ground it is said on. A coarser level holds it
    /// only where its own points fall, a brook as readily as a lake, and ground made beside it
    /// from that would lie under a sheet of that liquid as wide as those points lie apart.
    fn lent(self) -> LiquidLevel {
        LiquidLevel::DRY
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
    /// `parents[1][1]` is the parent; `at` on an even column or row lies in its left or top half.
    fn made(parents: &[[u8; 4]; 4], at: MadePoint, _relief: Relief) -> u8 {
        let toward_x = if at.on_x() { 0 } else { 2 };
        let toward_y = if at.on_y() { 0 } else { 2 };
        match at.draw() % 8 {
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
    fn made(parents: &[[RainShare; 4]; 4], at: MadePoint, _relief: Relief) -> RainShare {
        let toward_x = if at.on_x() { 0 } else { 2 };
        let toward_y = if at.on_y() { 0 } else { 2 };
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
        RainShare(dithered(sum, 16, at) as u8)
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

impl Value for AirWarmth {
    const CHANNELS: Channels = Channels::Grey8;
    const SAMPLED: bool = false;
    const BLANK: AirWarmth = AirWarmth::CLIMATES;
    const UNSAID: AirWarmth = AirWarmth(u8::MAX);

    fn decode(bytes: Vec<u8>) -> Vec<AirWarmth> {
        bytes.into_iter().map(AirWarmth).collect()
    }

    fn encode(values: &[AirWarmth]) -> Vec<u8> {
        values.iter().map(|warmth| warmth.0).collect()
    }

    /// Between the parent pixel and those beside it the pixel lies toward, by how near their
    /// middles lie, of those that say a warmth: the air warms and cools smoothly, never in blocks.
    fn made(parents: &[[AirWarmth; 4]; 4], at: MadePoint, _relief: Relief) -> AirWarmth {
        if parents[1][1].celsius().is_none() {
            return parents[1][1];
        }
        let toward_x = if at.on_x() { 0 } else { 2 };
        let toward_y = if at.on_y() { 0 } else { 2 };
        let (sum, weight) = [
            (parents[1][1], 9),
            (parents[1][toward_x], 3),
            (parents[toward_y][1], 3),
            (parents[toward_y][toward_x], 1),
        ]
        .iter()
        .filter(|(warmth, _)| warmth.celsius().is_some())
        .fold((0, 0), |(sum, weight), (warmth, by)| {
            (sum + u32::from(warmth.0) * by, weight + by)
        });
        AirWarmth(dithered(sum, weight, at) as u8)
    }

    /// The mean of those that say a warmth; the climate's own where only it holds, unsaid where
    /// none is said.
    fn over(children: [AirWarmth; 4]) -> AirWarmth {
        let warm: Vec<u32> = children
            .iter()
            .filter(|child| child.celsius().is_some())
            .map(|child| u32::from(child.0))
            .collect();
        if warm.is_empty() {
            return if children.contains(&AirWarmth::CLIMATES) {
                AirWarmth::CLIMATES
            } else {
                Self::UNSAID
            };
        }
        let count = warm.len() as u32;
        AirWarmth(((warm.iter().sum::<u32>() + count / 2) / count) as u8)
    }
}

/// A point of a level being made from the level above it.
#[derive(Clone, Copy, Debug)]
pub struct MadePoint {
    pub(super) level: u8,
    pub(super) column: u32,
    pub(super) row: u32,
}

impl MadePoint {
    /// Whether the point lies on a column of the level above.
    pub fn on_x(self) -> bool {
        self.column.is_multiple_of(2)
    }

    /// Whether the point lies on a row of the level above.
    pub fn on_y(self) -> bool {
        self.row.is_multiple_of(2)
    }

    /// The point's own draw: the same on every machine.
    pub fn draw(self) -> u32 {
        seed(self.level, self.column, self.row)
    }
}

/// How steep ground must be, in height over distance, before a made level carves gullies into
/// it, and how steep before it carves nothing else.
const GENTLE_SLOPE: f64 = 0.05;
const STEEP_SLOPE: f64 = 0.5;

/// How many of the level above's points apart a made level's gullies lie.
const GULLY_SPACING: f64 = 1.5;

/// Gullies round `at` running down the fall `(east, south)`, from -1 in a gully's bed to 1 on the
/// ridge between two: waves across the fall from scattered points, each at its own point's place
/// so the waves of points near each other line up into gullies, blended by how near each lies.
/// Plain arithmetic only, so every machine carves the same gullies.
fn gullies(at: MadePoint, (east, south): (f64, f64)) -> f64 {
    let length = (east * east + south * south).sqrt();
    if length == 0.0 {
        return 0.0;
    }
    let across = (-south / length, east / length);
    let (x, y) = (f64::from(at.column) / 2.0, f64::from(at.row) / 2.0);
    let (cell_x, cell_y) = (x.floor(), y.floor());
    let (mut sum, mut weight) = (0.0, 0.0);
    for dy in -1..=1 {
        for dx in -1..=1 {
            let (column, row) = (cell_x as i64 + dx, cell_y as i64 + dy);
            let draw = seed(at.level | 0x80, column as u32, row as u32);
            let jitter = |bits: u32| f64::from(bits & 0xff) / 512.0 + 0.25;
            let off = (
                x - (column as f64 + jitter(draw)),
                y - (row as f64 + jitter(draw >> 8)),
            );
            let near = (1.0 - (off.0 * off.0 + off.1 * off.1) / 1.5625).max(0.0);
            let near = near * near * near;
            sum += near * wave((off.0 * across.0 + off.1 * across.1) / GULLY_SPACING);
            weight += near;
        }
    }
    if weight == 0.0 { 0.0 } else { sum / weight }
}

/// How far apart, in points of the level above, the draws lie that a made level's drift is
/// blended between, and the furthest it draws a point from beside where it lies, in points of the
/// level above at the relief's whole detail.
const DRIFT_SPACING: f64 = 4.0;
const DRIFT_MOST: f64 = 1.0;

/// The share of the relief's detail a made point's own draw may lift or lower it by: little, so
/// the drift moves the lines of gentle ground without the draws breaking them up.
const OWN_SHARE: f64 = 0.3;

/// The drift of a made level at `at`: how far east and south of where it lies, each from -1 to 1
/// of the furthest, the ground there is drawn from. Blended smoothly between draws scattered
/// [`DRIFT_SPACING`] apart, so points near each other drift together, and whatever runs between
/// them, a bank or a shore or a ridge, runs on as a wandering line. Plain arithmetic only, so
/// every machine drifts alike.
fn drift(at: MadePoint) -> (f64, f64) {
    let cell = 2.0 * DRIFT_SPACING;
    let (x, y) = (f64::from(at.column) / cell, f64::from(at.row) / cell);
    let (cell_x, cell_y) = (x.floor(), y.floor());
    let (u, v) = (
        smoothstep(0.0, 1.0, x - cell_x),
        smoothstep(0.0, 1.0, y - cell_y),
    );
    let draw = |dx: u32, dy: u32| {
        let draw = seed(at.level | 0x40, cell_x as u32 + dx, cell_y as u32 + dy);
        (
            f64::from(draw & 0xffff) / 32767.5 - 1.0,
            f64::from(draw >> 16) / 32767.5 - 1.0,
        )
    };
    let blend = |from: (f64, f64), to: (f64, f64), t: f64| {
        (from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t)
    };
    blend(
        blend(draw(0, 0), draw(1, 0), u),
        blend(draw(0, 1), draw(1, 1), u),
        v,
    )
}

/// A smooth wave of period one: 1 at whole numbers, -1 halfway between.
fn wave(turns: f64) -> f64 {
    let along = 2.0 * (turns - turns.round()).abs();
    1.0 - 2.0 * smoothstep(0.0, 1.0, along)
}

fn smoothstep(from: f64, to: f64, value: f64) -> f64 {
    let t = ((value - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The draw of the point `(column, row)` of `level`: the same on every machine.
fn seed(level: u8, column: u32, row: u32) -> u32 {
    let mut hash = u64::from(level) << 56 ^ u64::from(column) << 28 ^ u64::from(row);
    hash ^= hash >> 33;
    hash = hash.wrapping_mul(0xff51_afd7_ed55_8ccd);
    hash ^= hash >> 33;
    hash = hash.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
    hash ^= hash >> 33;
    hash as u32
}

/// `sum` over `weight`, rounded up at as many points as the share of a step it lies past the
/// lower: a blend rounded to the nearest returns its parent's value wherever its neighbours differ
/// from it by one step, so a gentle change would stop being made finer and stand in blocks.
fn dithered(sum: u32, weight: u32, at: MadePoint) -> u32 {
    let draw = (at.draw() >> 8) & 0xFF;
    (sum + draw * weight / 256) / weight
}

/// The point between the second and third of four values, by the four-point rule that keeps the
/// parents' own points where they lie: `-1, 9, 9, -1` sixteenths, rounded toward the lower.
#[inline(always)]
fn along(first: i64, second: i64, third: i64, fourth: i64) -> i64 {
    (-first + 9 * second + 9 * third - fourth).div_euclid(16)
}

fn wide_decode(bytes: &[u8]) -> impl Iterator<Item = i32> + '_ {
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|quad| i32::from_be_bytes(*quad))
}
