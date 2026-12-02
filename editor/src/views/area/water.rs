//! Laying water over an area's ground. A flood fills the basin under the pointer up to a level,
//! stopping at its rim the way poured water would, a tile of ground at a time so a wide basin
//! floods over the frames it takes, and no farther than its reach, so a flood on ground of any
//! size costs at most the ground within it; the other modes are strokes of the brush over water
//! that already lies.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

use engine::core::ground::{
    GroundHeight, Heightfield, SAMPLES_PER_METER, TILE_PIXELS, TileAt, WaterSurface,
};
use engine::core::math::Pos;
use engine::core::units::Meters;
use engine::systems::area::AreaDef;
use engine::systems::water::WaterId;
use strum::{AsRefStr, VariantArray};

use super::brush::{Stroke, StrokeKind, next_revision, water_index};

/// How far over the ground under the pointer a flood's level stands until one is set.
pub const OVER_THE_GROUND: Meters = Meters(1.0);

/// How many tiles of ground a flood reaches out from the one it starts on, each way.
pub const FLOOD_REACH_TILES: u32 = 8;

/// What the Water tool does where it is used.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, VariantArray, AsRefStr)]
#[strum(serialize_all = "lowercase")]
pub enum WaterMode {
    /// Fills the basin under the pointer up to the level.
    #[default]
    Flood,
    /// Lifts the level of the water under the brush.
    Raise,
    /// Sinks it.
    Lower,
    /// Leaves the ground under the brush dry.
    Drain,
    /// Lays another water where water lies under the brush, at the level it has.
    Repaint,
}

impl WaterMode {
    /// What the mode does, for whoever picks it.
    pub fn hint(self) -> &'static str {
        match self {
            WaterMode::Flood => "Fills the basin under the pointer up to the level.",
            WaterMode::Raise => "Lifts the level of the water under the brush.",
            WaterMode::Lower => "Sinks the level of the water under the brush.",
            WaterMode::Drain => "Leaves the ground under the brush dry.",
            WaterMode::Repaint => "Lays this water where water lies under the brush, at its level.",
        }
    }
}

/// What the Water tool is set to in a view, and the flood it shows or lays.
#[derive(Default)]
pub struct WaterTool {
    /// The water file the tool lays, once one is picked.
    pub file: Option<String>,
    pub mode: WaterMode,
    /// The level a flood fills to, once one is set: until then a flood stands
    /// [`OVER_THE_GROUND`] over what lies under the pointer.
    pub level: Option<Meters>,
    /// Whether the next click takes the level of the water it lands on.
    pub picking_level: bool,
    /// The flood shown from under the pointer before it is laid, and spreading once it is.
    pub flood: Option<Flood>,
    /// Why nothing floods where the pointer is.
    pub refused: Option<FloodRefused>,
    /// Whether the flood shown is being laid: it lands in the area's files once it stands whole.
    pub laying: bool,
}

impl WaterTool {
    /// Lets go of the flood and of a level being picked: whether there was either.
    pub fn cancel(&mut self) -> bool {
        self.refused = None;
        self.flood.take().is_some()
            | std::mem::take(&mut self.laying)
            | std::mem::take(&mut self.picking_level)
    }
}

/// Why a flood has nothing to fill.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FloodRefused {
    /// The ground where it would start stands at `ground`, at or above the level.
    AboveTheLevel { ground: Meters },
    /// Water already stands where it would start, its surface at `surface`, at or above the
    /// level.
    AlreadyUnder { surface: Meters },
    /// The area already names every water it can.
    NoRoomForAWater,
}

/// The sides of an area a flood ran out over, where its basin has no rim.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OpenSides {
    pub north: bool,
    pub east: bool,
    pub south: bool,
    pub west: bool,
}

impl OpenSides {
    /// The sides the flood left the area by, as a designer names them.
    pub fn names(self) -> Vec<&'static str> {
        [
            (self.north, "north"),
            (self.east, "east"),
            (self.south, "south"),
            (self.west, "west"),
        ]
        .into_iter()
        .filter_map(|(open, name)| open.then_some(name))
        .collect()
    }
}

/// A flood spreading from where it began: the ground as it has flooded it so far, what is left
/// to flood, and how much water it has laid.
pub struct Flood {
    pub stroke: Stroke,
    pub water: WaterId,
    pub from: Pos<Meters>,
    /// The level asked for.
    pub level: Meters,
    /// The level as the area's files hold it: within its relief, to the millimetre.
    held: Meters,
    /// The ground flooded so far, in square metres.
    pub flooded: f32,
    pub deepest: Meters,
    pub open: OpenSides,
    /// The sides its reach ends on where its basin has no rim yet.
    pub past_reach: OpenSides,
    /// The tile it starts on.
    start: TileAt,
    /// The water as the area held it before the flood: what the flood writes reaches the samples
    /// around it through the levels above, which must not read as water already standing.
    before: Arc<WaterSurface>,
    index: u8,
    /// The samples it has come to, a bit each, by the tile of ground whose turn floods them.
    seen: HashMap<TileAt, Vec<u64>>,
    seeds: HashMap<TileAt, Vec<(u32, u32)>>,
    waiting: VecDeque<TileAt>,
    reached: HashSet<TileAt>,
}

impl Flood {
    /// A flood of `water` up to `level`, from the ground of `area` at `at`.
    pub fn begin(
        area: &AreaDef,
        at: Pos<Meters>,
        water: WaterId,
        level: Meters,
    ) -> Result<Flood, FloodRefused> {
        let what = StrokeKind::Water {
            water,
            mode: WaterMode::Flood,
        };
        let mut stroke = Stroke::begin(area, at, what).ok_or(FloodRefused::NoRoomForAWater)?;
        let index = water_index(&mut stroke.waters, water).ok_or(FloodRefused::NoRoomForAWater)?;
        let from = stroke.heights.sample_near(at);
        let held = GroundHeight::of(stroke.water.relief().clamp(level)).meters();
        let start = tile_holding(&stroke.heights, from);
        let before = stroke.water.clone();
        let mut flood = Flood {
            stroke,
            water,
            from: at,
            level,
            held,
            flooded: 0.0,
            deepest: Meters(0.0),
            open: OpenSides::default(),
            past_reach: OpenSides::default(),
            start,
            before,
            index,
            seen: HashMap::new(),
            seeds: HashMap::new(),
            waiting: VecDeque::new(),
            reached: HashSet::new(),
        };
        let tile = flood.tile_of(from);
        flood.load(tile);
        let ground = flood.stroke.heights.sample(from.0, from.1);
        if ground >= flood.held {
            return Err(FloodRefused::AboveTheLevel { ground });
        }
        let surface = flood.stroke.water.sample(from.0, from.1);
        if surface >= flood.held {
            return Err(FloodRefused::AlreadyUnder { surface });
        }
        flood.seed(from);
        Ok(flood)
    }

    /// Whether the flood stands whole, with nothing left to spread to.
    pub fn is_whole(&self) -> bool {
        self.waiting.is_empty()
    }

    /// Whether the flood has laid its water over the ground at `at`.
    pub fn floods(&self, at: Pos<Meters>) -> bool {
        let sample = self.stroke.heights.sample_near(at);
        self.saw(sample)
            && self.stroke.heights.sample(sample.0, sample.1) < self.held
            && self.stroke.water.sample(sample.0, sample.1) == self.held
    }

    /// The tiles of ground the flood is done with, of those it has reached.
    pub fn tiles(&self) -> (usize, usize) {
        let waiting: HashSet<&TileAt> = self.waiting.iter().collect();
        (self.reached.len() - waiting.len(), self.reached.len())
    }

    /// Spreads on, a tile of ground at a time for as long as `go_on` says after each, until
    /// nothing is left to flood: whether the flood stands whole.
    pub fn spread(&mut self, mut go_on: impl FnMut() -> bool) -> bool {
        while let Some(tile) = self.waiting.pop_front() {
            self.flood_tile(tile);
            self.stroke.revision = next_revision();
            if !go_on() {
                break;
            }
        }
        self.is_whole()
    }

    /// Floods all of `tile` the flood has come to, and leaves what it comes to beyond the tile
    /// for that ground's turn.
    fn flood_tile(&mut self, tile: TileAt) {
        self.load(tile);
        let Some(mut reach) = self.seeds.remove(&tile) else {
            return;
        };
        let (columns, rows) = self.stroke.heights.samples();
        let (pixels_across, pixels_down) = self.stroke.water_map.pixels();
        let level = self.held;
        let heights = self.stroke.heights.clone();
        let mut ground = heights.reader();
        let mut standing = self.before.reader();
        let water = Arc::make_mut(&mut self.stroke.water);
        let named = Arc::make_mut(&mut self.stroke.water_map);
        let cell = 1.0 / (SAMPLES_PER_METER * SAMPLES_PER_METER) as f32;
        let seen = self.seen.entry(tile).or_insert_with(|| vec![0; SEEN_WORDS]);
        while let Some((column, row)) = reach.pop() {
            let bit = seen_bit(tile, (column, row));
            if seen[bit / 64] & (1 << (bit % 64)) != 0 {
                continue;
            }
            seen[bit / 64] |= 1 << (bit % 64);
            let stands = ground.sample(column, row);
            let surface = standing.sample(column, row);
            if surface >= level && surface > stands {
                continue;
            }
            if surface < level {
                water.set_sample(column, row, level);
            }
            if stands >= level {
                continue;
            }
            self.flooded += cell;
            self.deepest = Meters(self.deepest.0.max(level.0 - stands.0));
            for (across, down) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                if let (Some(across), Some(down)) =
                    (column.checked_sub(across), row.checked_sub(down))
                    && across < pixels_across
                    && down < pixels_down
                {
                    named.set(across, down, self.index);
                }
            }
            self.open.west |= column == 0;
            self.open.north |= row == 0;
            self.open.east |= column + 1 == columns;
            self.open.south |= row + 1 == rows;
            let neighbours = [
                column.checked_sub(1).map(|column| (column, row)),
                (column + 1 < columns).then_some((column + 1, row)),
                row.checked_sub(1).map(|row| (column, row)),
                (row + 1 < rows).then_some((column, row + 1)),
            ];
            for next in neighbours.into_iter().flatten() {
                let holding = tile_holding(&heights, next);
                if holding == tile {
                    let bit = seen_bit(tile, next);
                    if seen[bit / 64] & (1 << (bit % 64)) == 0 {
                        reach.push(next);
                    }
                } else if let Some(side) = past_reach_toward(self.start, holding) {
                    side(&mut self.past_reach);
                } else {
                    self.seeds.entry(holding).or_default().push(next);
                    if !self.waiting.contains(&holding) {
                        self.waiting.push_back(holding);
                    }
                    self.reached.insert(holding);
                }
            }
        }
    }

    fn seed(&mut self, from: (u32, u32)) {
        let tile = self.tile_of(from);
        self.seeds.entry(tile).or_default().push(from);
        self.waiting.push_back(tile);
        self.reached.insert(tile);
    }

    fn saw(&self, sample: (u32, u32)) -> bool {
        let tile = self.tile_of(sample);
        let bit = seen_bit(tile, sample);
        self.seen
            .get(&tile)
            .is_some_and(|seen| seen[bit / 64] & (1 << (bit % 64)) != 0)
    }

    fn tile_of(&self, sample: (u32, u32)) -> TileAt {
        tile_holding(&self.stroke.heights, sample)
    }

    /// Reads the ground and the water of `tile` from their files, where they haven't been: a
    /// flood told of ground by the levels above would stop at rims that aren't there.
    fn load(&self, tile: TileAt) {
        for problem in [
            self.stroke.heights.load(tile).err(),
            self.stroke.water.load(tile).err(),
        ]
        .into_iter()
        .flatten()
        {
            bevy::log::warn!("ground tile {} doesn't load: {problem}", tile.key().name());
        }
    }
}

/// The samples along a tile's side, the ground's far edge among them, a seen bit each across its
/// square.
const SEEN_SIDE: usize = TILE_PIXELS as usize + 1;
const SEEN_WORDS: usize = (SEEN_SIDE * SEEN_SIDE).div_ceil(64);

/// The bit telling whether sample `(column, row)` was seen, of those of `tile`, whose turn floods
/// it.
fn seen_bit(tile: TileAt, (column, row): (u32, u32)) -> usize {
    let local = |at: u32, first: u32| (at - first * TILE_PIXELS) as usize;
    local(row, tile.row) * SEEN_SIDE + local(column, tile.column)
}

/// The tile of `heights` whose turn floods sample `(column, row)`.
fn tile_holding(heights: &Heightfield, (column, row): (u32, u32)) -> TileAt {
    heights.size().tile_at(Heightfield::sample_pos(column, row))
}

/// The side of the reach of a flood from `start` that `tile` lies past, where it does.
fn past_reach_toward(start: TileAt, tile: TileAt) -> Option<fn(&mut OpenSides)> {
    if tile.column + FLOOD_REACH_TILES < start.column {
        Some(|sides| sides.west = true)
    } else if tile.column > start.column + FLOOD_REACH_TILES {
        Some(|sides| sides.east = true)
    } else if tile.row + FLOOD_REACH_TILES < start.row {
        Some(|sides| sides.north = true)
    } else if tile.row > start.row + FLOOD_REACH_TILES {
        Some(|sides| sides.south = true)
    } else {
        None
    }
}
