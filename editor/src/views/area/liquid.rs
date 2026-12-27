//! Laying liquid over an area's ground. A flood fills the basin under the pointer up to a level,
//! stopping at its rim the way poured liquid would, a tile of ground at a time on the view's task
//! threads so a wide basin floods over the frames it takes without costing them, and no farther
//! than its reach, so a flood on ground of any size costs at most the ground within it.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use bevy::tasks::futures::check_ready;
use engine::core::ground::{
    GroundHeight, Heightfield, Hollow, LiquidMap, LiquidSurface, SAMPLES_PER_METER, TILE_PIXELS,
    TileAt,
};
use engine::core::math::Pos;
use engine::core::units::Meters;
use engine::core::work::{Work, WorkKind, WorkStep, WorkTask, off_frame};
use engine::systems::area::{AreaDef, PlayedGround};
use engine::systems::liquid::LiquidId;

use super::brush::{GroundReads, PlayedOn, Stroke, StrokeKind, next_revision};

/// How many tiles of ground a flood reaches out from the one it starts on, each way.
pub const FLOOD_REACH_TILES: u32 = 8;
/// How many samples a flood comes to between asking whether to go on.
const SAMPLES_BETWEEN_ASKS: u32 = 4096;

/// The flood an armed liquid shows from under the pointer: the shore a body laid there would
/// reach, before it is laid.
#[derive(Default)]
pub struct FloodGhost {
    pub flood: Option<Flood>,
    /// The tiles of ground read off the frame for floods to begin on.
    pub reads: GroundReads,
    /// The revision of the files the flood shown was begun on: one begun on an earlier one is
    /// begun again, on the ground as it stands now.
    pub flood_on: Option<u64>,
    /// Where the pointer last took liquid away: nothing is shown filled again under it until it
    /// moves on, or what was just dried would look as wet as before.
    pub dried: Option<Pos<Meters>>,
    /// The hollow round where a body would be laid.
    hollow: Option<HollowSought>,
    /// Where the pointer was a frame ago: a hollow is looked for once it rests.
    rested: Option<HollowOf>,
}

impl FloodGhost {
    /// The hollow of `heights` round `at`, looked for off the frame once the pointer has rested
    /// there a frame, since the ground a body may reach is wide: none until it is found. `made`
    /// tells the ground apart from any other.
    pub fn hollow(
        &mut self,
        work: &Work,
        made: u64,
        heights: &Heightfield,
        at: Pos<Meters>,
    ) -> Option<Arc<Hollow>> {
        let of = HollowOf::at(made, heights, at);
        if self.hollow.as_ref().is_none_or(|sought| sought.of != of) {
            let rested = self.rested.replace(of) == Some(of);
            self.hollow = rested.then(|| {
                let heights = heights.clone();
                let finding = async move { Arc::new(Hollow::round(&heights, at)) };
                HollowSought {
                    of,
                    hollow: Sought::Finding(work.spawn(&FINDING_THE_RIM, finding)),
                }
            });
        }
        let sought = self.hollow.as_mut()?;
        if let Sought::Finding(finding) = &mut sought.hollow {
            sought.hollow = Sought::Found(check_ready(finding)?);
        }
        self.hollow_found(made, heights, at)
    }

    /// The hollow of `heights` round `at`, found now where it isn't yet.
    pub fn hollow_now(&mut self, made: u64, heights: &Heightfield, at: Pos<Meters>) -> Arc<Hollow> {
        if let Some(found) = self.hollow_found(made, heights, at) {
            return found;
        }
        let hollow = Arc::new(Hollow::round(heights, at));
        self.hollow = Some(HollowSought {
            of: HollowOf::at(made, heights, at),
            hollow: Sought::Found(hollow.clone()),
        });
        hollow
    }

    /// The hollow of `heights` round `at`, where it is found.
    pub fn hollow_found(
        &self,
        made: u64,
        heights: &Heightfield,
        at: Pos<Meters>,
    ) -> Option<Arc<Hollow>> {
        match self.hollow.as_ref()? {
            HollowSought {
                of,
                hollow: Sought::Found(hollow),
            } if *of == HollowOf::at(made, heights, at) => Some(hollow.clone()),
            _ => None,
        }
    }

    /// Lets go of the flood.
    pub fn cancel(&mut self) {
        self.flood_on = None;
        self.flood = None;
    }
}

/// The ground a hollow is of, and the sample of it the hollow lies round.
#[derive(Clone, Copy, PartialEq, Eq)]
struct HollowOf {
    made: u64,
    sample: (u32, u32),
}

impl HollowOf {
    fn at(made: u64, heights: &Heightfield, at: Pos<Meters>) -> HollowOf {
        HollowOf {
            made,
            sample: heights.sample_near(at),
        }
    }
}

struct HollowSought {
    of: HollowOf,
    hollow: Sought,
}

enum Sought {
    Finding(WorkTask<Arc<Hollow>>),
    Found(Arc<Hollow>),
}

/// Why a flood has nothing to fill.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FloodRefused {
    /// The ground where it would start stands at `ground`, at or above the level.
    AboveTheLevel { ground: Meters },
    /// Liquid already stands where it would start, its surface at `surface`, at or above the
    /// level.
    AlreadyUnder { surface: Meters },
    /// The area already names every liquid it can.
    NoRoomForALiquid,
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
/// to flood, and how much liquid it has laid. It spreads off the frame on the view's task threads
/// a run at a time, and shows the ground as the last run left it until the next is done.
pub struct Flood {
    pub stroke: Stroke,
    pub liquid: LiquidId,
    pub from: Pos<Meters>,
    /// The level asked for.
    pub level: Meters,
    /// The level as the area's files hold it: within its relief, to the millimetre.
    held: Meters,
    /// The sample it begins on.
    start: (u32, u32),
    /// The liquid as the area held it before the flood.
    before: Arc<LiquidSurface>,
    /// The samples of ground flooded so far.
    flooded: u64,
    pub deepest: Meters,
    pub open: OpenSides,
    /// The sides its reach ends on where its basin has no rim yet.
    pub past_reach: OpenSides,
    /// The tiles of ground it is done with, of those it has reached.
    tiles: (usize, usize),
    whole: bool,
    /// Where it goes on spreading from, while no run has it.
    front: Option<Box<Front>>,
    running: Option<WorkTask<(Box<Front>, Option<PlayedGround>)>>,
}

impl Flood {
    /// A flood of `liquid` from the ground of `area` at `at`, up to `level`, as its files say:
    /// the levels above tell the ground only roughly.
    pub fn begin(
        work: &Work,
        area: &AreaDef,
        on: Arc<PlayedOn>,
        at: Pos<Meters>,
        liquid: LiquidId,
        level: Meters,
    ) -> Result<Flood, FloodRefused> {
        let what = StrokeKind::Flood { liquid };
        let mut stroke =
            Stroke::begin(work, area, on, what).ok_or(FloodRefused::NoRoomForALiquid)?;
        let index = (stroke.liquids.number(liquid)).ok_or(FloodRefused::NoRoomForALiquid)?;
        let from = stroke.heights.sample_near(at);
        let tiles = stroke.heights.size().tiles();
        let start = tile_holding(tiles, from);
        let before = stroke.liquid.clone();
        load(&stroke.heights, &before, start);
        let ground = stroke.heights.sample(from.0, from.1);
        let surface = before.sample(from.0, from.1);
        let held = GroundHeight::of(before.relief().clamp(level)).meters();
        if ground >= held {
            return Err(FloodRefused::AboveTheLevel { ground });
        }
        if surface >= held {
            return Err(FloodRefused::AlreadyUnder { surface });
        }
        let mut front = Front {
            heights: stroke.heights.clone(),
            liquid: stroke.liquid.clone(),
            liquid_map: stroke.liquid_map.clone(),
            before: before.clone(),
            held,
            index,
            start,
            tiles,
            flooded: 0,
            deepest: Meters(0.0),
            open: OpenSides::default(),
            past_reach: OpenSides::default(),
            seen: HashMap::new(),
            seeds: HashMap::new(),
            waiting: VecDeque::new(),
            reached: HashSet::new(),
        };
        front.seed(from);
        Ok(Flood {
            stroke,
            liquid,
            from: at,
            level,
            held,
            start: from,
            before,
            flooded: 0,
            deepest: Meters(0.0),
            open: OpenSides::default(),
            past_reach: OpenSides::default(),
            tiles: front.tiles(),
            whole: false,
            front: Some(Box::new(front)),
            running: None,
        })
    }

    /// The ground flooded so far, in square metres.
    pub fn flooded(&self) -> f64 {
        self.flooded as f64 / f64::from(SAMPLES_PER_METER * SAMPLES_PER_METER)
    }

    /// Whether the flood stands whole, with nothing left to flood.
    pub fn is_whole(&self) -> bool {
        self.whole
    }

    /// Whether the flood has laid its liquid over the ground at `at`, as far as it has spread: where
    /// both the ground and the liquid that stood before lie under its level, and it began there or
    /// has laid its level over it.
    pub fn floods(&self, at: Pos<Meters>) -> bool {
        let sample = self.stroke.heights.sample_near(at);
        let (column, row) = sample;
        self.stroke.heights.sample(column, row) < self.held
            && self.before.sample(column, row) < self.held
            && (sample == self.start || self.stroke.liquid.sample(column, row) == self.held)
    }

    /// The tiles of ground the flood is done with, of those it has reached.
    pub fn tiles(&self) -> (usize, usize) {
        self.tiles
    }

    /// Spreads on, a run at a time off the frame, taking in each run once it is done: whether the
    /// flood stands whole, with nothing left to flood.
    pub fn spread(&mut self) -> bool {
        if let Some(running) = &mut self.running {
            let Some((front, shown)) = check_ready(running) else {
                return false;
            };
            self.running = None;
            self.take_in(front, shown);
        }
        if self.whole {
            return true;
        }
        let Some(mut front) = self.front.take() else {
            return false;
        };
        let mut laid = self.stroke.laid();
        self.running = Some(self.stroke.work.spawn(
            &FLOODING,
            off_frame(move |off| {
                let until = Instant::now() + A_RUN;
                front.spread(|| Instant::now() < until);
                laid.liquid = front.liquid.clone();
                laid.liquid_map = front.liquid_map.clone();
                let shown = laid.played(off);
                (front, shown)
            }),
        ));
        false
    }

    fn take_in(&mut self, front: Box<Front>, shown: Option<PlayedGround>) {
        if let Some(shown) = shown {
            self.stroke.shown = Arc::new(shown);
        }
        self.stroke.liquid = front.liquid.clone();
        self.stroke.liquid_map = front.liquid_map.clone();
        self.stroke.revision = next_revision();
        self.flooded = front.flooded;
        self.deepest = front.deepest;
        self.open = front.open;
        self.past_reach = front.past_reach;
        self.tiles = front.tiles();
        self.whole = front.waiting.is_empty();
        self.front = Some(front);
    }
}

/// How long a run of a flood's spreading works before the view shows what it laid.
const A_RUN: Duration = Duration::from_millis(16);

/// Where a flood goes on spreading from: the ground as it has flooded it so far, the samples it
/// has come to, a bit each, by the tile of ground whose turn floods them, and the tiles it has
/// yet to flood.
struct Front {
    heights: Arc<Heightfield>,
    liquid: Arc<LiquidSurface>,
    liquid_map: Arc<LiquidMap>,
    /// The liquid as the area held it before the flood: what the flood writes reaches the samples
    /// around it through the levels above, which must not read as liquid already standing.
    before: Arc<LiquidSurface>,
    held: Meters,
    index: u8,
    /// The tile it starts on.
    start: TileAt,
    /// How many tiles of ground across and down.
    tiles: (u32, u32),
    flooded: u64,
    deepest: Meters,
    open: OpenSides,
    past_reach: OpenSides,
    seen: HashMap<TileAt, Vec<u64>>,
    seeds: HashMap<TileAt, Vec<(u32, u32)>>,
    waiting: VecDeque<TileAt>,
    reached: HashSet<TileAt>,
}

impl Front {
    /// Spreads on, a tile of ground at a time, for as long as `go_on` says, asked as it goes,
    /// reading each tile of ground as it comes to it.
    fn spread(&mut self, mut go_on: impl FnMut() -> bool) {
        while let Some(&tile) = self.waiting.front() {
            load(&self.heights, &self.before, tile);
            if self.flood_tile(tile, &mut go_on) {
                self.waiting.pop_front();
            }
            if !go_on() {
                break;
            }
        }
    }

    /// The tiles of ground the flood is done with, of those it has reached.
    fn tiles(&self) -> (usize, usize) {
        let waiting: HashSet<&TileAt> = self.waiting.iter().collect();
        (self.reached.len() - waiting.len(), self.reached.len())
    }
    /// Floods what of `tile` the flood has come to, for as long as `go_on` says, and leaves what
    /// it comes to beyond the tile for that ground's turn: what it lays is written to the ground
    /// as it stops. Whether it came to the end of the tile.
    fn flood_tile(&mut self, tile: TileAt, go_on: &mut impl FnMut() -> bool) -> bool {
        let Some(mut reach) = self.seeds.remove(&tile) else {
            return true;
        };
        let (columns, rows) = self.heights.samples();
        let (pixels_across, pixels_down) = self.liquid_map.pixels();
        let tiles = self.tiles;
        let level = self.held;
        let first = (tile.column * TILE_PIXELS, tile.row * TILE_PIXELS);
        let pixels_first = (first.0.saturating_sub(1), first.1.saturating_sub(1));
        let mut laid = Block::new(first, TILE_PIXELS);
        let mut named = Block::new(pixels_first, TILE_PIXELS + 1);
        let heights = self.heights.clone();
        let mut ground = heights.reader();
        let mut standing = self.before.reader();
        let seen = self.seen.entry(tile).or_insert_with(|| vec![0; SEEN_WORDS]);
        let mut done = true;
        let mut since_asked = 0;
        while let Some((column, row)) = reach.pop() {
            since_asked += 1;
            if since_asked == SAMPLES_BETWEEN_ASKS {
                since_asked = 0;
                if !go_on() {
                    reach.push((column, row));
                    done = false;
                    break;
                }
            }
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
                laid.mark(column, row);
            }
            if stands >= level {
                continue;
            }
            self.flooded += 1;
            self.deepest = Meters(self.deepest.0.max(level.0 - stands.0));
            for (across, down) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                if let (Some(across), Some(down)) =
                    (column.checked_sub(across), row.checked_sub(down))
                    && across < pixels_across
                    && down < pixels_down
                {
                    named.mark(across, down);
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
                let holding = tile_holding(tiles, next);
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
        if !done {
            self.seeds.insert(tile, reach);
        }
        if let Some((first, columns, rows)) = laid.span() {
            Arc::make_mut(&mut self.liquid).set_samples(first, columns, rows, |column, row| {
                laid.marked(column, row).then_some(level)
            });
        }
        if let Some((first, columns, rows)) = named.span() {
            let index = self.index;
            Arc::make_mut(&mut self.liquid_map).put_block(
                0,
                first,
                columns,
                rows,
                |column, row| named.marked(column, row).then_some(index),
            );
        }
        done
    }

    fn seed(&mut self, from: (u32, u32)) {
        let tile = tile_holding(self.tiles, from);
        self.seeds.entry(tile).or_default().push(from);
        self.waiting.push_back(tile);
        self.reached.insert(tile);
    }
}

/// The tile of `area`'s ground a flood from `at` begins on.
pub fn start_tile(area: &AreaDef, at: Pos<Meters>) -> TileAt {
    tile_holding(area.heights.size().tiles(), area.heights.sample_near(at))
}

/// Whether the ground of `tile` and the liquid standing on it are read from their files, setting
/// them reading off the frame with `reads` where they aren't.
pub fn read(
    work: &Work,
    reads: &mut GroundReads,
    heights: &Heightfield,
    liquid: &LiquidSurface,
    tile: TileAt,
) -> bool {
    let key = tile.key();
    let loaded = heights.is_read(key) && liquid.is_read(key);
    let (heights, liquid) = (heights.clone(), liquid.clone());
    reads.ready(work, key, loaded, move || load(&heights, &liquid, tile))
}

static FLOODING: WorkKind = WorkKind::new("Spreading a flood", WorkStep::Preparing);
static FINDING_THE_RIM: WorkKind = WorkKind::new("Finding a hollow's rim", WorkStep::Preparing);

/// Reads the ground of `tile` and the liquid standing on it from their files, where they haven't
/// been.
fn load(heights: &Heightfield, liquid: &LiquidSurface, tile: TileAt) -> bool {
    let mut whole = true;
    for problem in [
        heights.read(tile.key()).err(),
        liquid.read(tile.key()).err(),
    ]
    .into_iter()
    .flatten()
    {
        bevy::log::warn!("ground tile {} doesn't load: {problem}", tile.key().name());
        whole = false;
    }
    whole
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

/// The tile, of a ground `tiles` across and down, whose turn floods sample `(column, row)`: the
/// one it lies in, the ground's far edge in the last.
fn tile_holding(tiles: (u32, u32), (column, row): (u32, u32)) -> TileAt {
    TileAt {
        column: (column / TILE_PIXELS).min(tiles.0 - 1),
        row: (row / TILE_PIXELS).min(tiles.1 - 1),
    }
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

/// The values of a square of the ground a flood lays in one turn, marked as it lays them, to be
/// written to the ground at once.
struct Block {
    first: (u32, u32),
    side: u32,
    marked: Vec<bool>,
    /// The first and the last of the values marked, across and down.
    span: Option<((u32, u32), (u32, u32))>,
}

impl Block {
    fn new(first: (u32, u32), side: u32) -> Block {
        Block {
            first,
            side,
            marked: vec![false; (side * side) as usize],
            span: None,
        }
    }

    fn mark(&mut self, column: u32, row: u32) {
        let index = self.index(column, row);
        self.marked[index] = true;
        self.span = Some(match self.span {
            None => ((column, row), (column, row)),
            Some((low, high)) => (
                (low.0.min(column), low.1.min(row)),
                (high.0.max(column), high.1.max(row)),
            ),
        });
    }

    fn marked(&self, column: u32, row: u32) -> bool {
        self.marked[self.index(column, row)]
    }

    /// The first of the values marked and how many across and down hold them all, where any is.
    fn span(&self) -> Option<((u32, u32), u32, u32)> {
        let (low, high) = self.span?;
        Some((low, high.0 - low.0 + 1, high.1 - low.1 + 1))
    }

    fn index(&self, column: u32, row: u32) -> usize {
        ((row - self.first.1) * self.side + (column - self.first.0)) as usize
    }
}
