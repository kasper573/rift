//! Where a body can go, sampled on a lattice: the quarter-metre grid through the ground's samples.
//! A lattice point is clear when a body centred on it keeps its radius from everything that
//! blocks. A way is made of legs safe by construction, each along a lattice line between clear
//! neighbours or anywhere through squares whose four corners are clear, so it strays into what
//! blocks by no more than a few centimetres ([`slack`]). Any other point is judged exactly, by the
//! same rule at that point less what a body gives ([`give`]), and joins the lattice at the clear
//! points a short step from it.
//!
//! The lattice is kept a chunk at a time, each chunk a pure function of what blocks on and round
//! it, built when a question first reaches it. A chunk's clear points fall into pieces, each
//! connected within the chunk, that meet the pieces of the chunks beside it across their shared
//! edges: a question about a way walks the pieces first, so a goal nothing leads to is known
//! without searching for a way there.
//!
//! A way is never searched point by point. A chunk marks its free blocks, the aligned squares of
//! two, four, … points a side whose points are all clear, and a search steps from the largest
//! free block at a place to the ones beside it: open ground is a few steps however wide, and only
//! the edges of what blocks cost more. The blocks found are then pulled taut through the stretches
//! they share. Every line within a block, and across the squares between two blocks that share
//! two points or more, is a safe leg.

use std::cmp::Ordering;
use std::collections::BinaryHeap;
use std::sync::Arc;

use bevy_platform::collections::{HashMap, HashSet};

use crate::core::aged::{Ages, Kept};
use crate::core::budget::{Held, Pool};
use crate::core::geometry::nearest_on;
use crate::core::math::{Offset, Pos, Rect, Rng, Size};
use crate::core::units::{Bytes, GROUND_ORIGIN, MeterPos, Meters};

/// How far apart the lattice's points lie: half the ground's samples apart, which keeps a body
/// half a metre across or wider from what blocks to a tenth of its radius. A thinner body is
/// kept from it less exactly.
pub const CELL: Meters = Meters(0.25);

/// The fields every area of the process keeps between them.
pub static WALK_FIELDS: Pool = Pool::new("walk fields", Held::Memory);

pub static WALK_FIELD_AGES: Ages = Ages::new(&WALK_FIELDS);

/// How far into what blocks a safe leg may stray for a body of `radius`: a leg's ends keep the
/// radius, and between two points half a cell from its middle it can bulge in by this much.
pub fn slack(radius: Meters) -> Meters {
    let half = CELL.0 / 2.0;
    Meters(radius.0 - (radius.0 * radius.0 - half * half).max(0.0).sqrt())
}

/// How far into what blocks a body may stand: a tenth of its radius, so a place asked for a hair
/// past where bodies stand is stood on rather than refused, and no less than the slack of a safe
/// leg, so every point of one is a place to stand.
pub fn give(radius: Meters) -> Meters {
    Meters((radius.0 * GIVE_SHARE).max(slack(radius).0))
}

const GIVE_SHARE: f64 = 0.1;

/// One chunk of a field, counted in chunks from the ground's origin.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct WalkChunkAt {
    pub column: i32,
    pub row: i32,
}

impl WalkChunkAt {
    /// How far a chunk reaches along each side.
    pub const SIDE: Meters = Meters(SIDE as f64 * CELL.0);

    /// How many lattice points a chunk holds along each side.
    pub const POINTS: usize = SIDE as usize;

    /// The chunk holding the ground at `at`.
    pub fn holding(at: Pos<Meters>) -> WalkChunkAt {
        let along = |at: f64, origin: f64| ((at - origin) / Self::SIDE.0).floor() as i32;
        WalkChunkAt {
            column: along(at.x, GROUND_ORIGIN.x),
            row: along(at.y, GROUND_ORIGIN.y),
        }
    }

    /// The ground the chunk holds.
    pub fn rect(self) -> Rect<Meters> {
        Rect::new(
            GROUND_ORIGIN
                + Offset::new(
                    f64::from(self.column) * Self::SIDE.0,
                    f64::from(self.row) * Self::SIDE.0,
                ),
            Size::new(Self::SIDE.0, Self::SIDE.0),
        )
    }

    /// The chunks holding any ground of `rect`.
    pub fn within(rect: Rect<Meters>) -> impl Iterator<Item = WalkChunkAt> + use<> {
        let first = WalkChunkAt::holding(rect.min());
        let last = WalkChunkAt::holding(rect.max());
        (first.row..=last.row).flat_map(move |row| {
            (first.column..=last.column).map(move |column| WalkChunkAt { column, row })
        })
    }

    fn first(self) -> Node {
        Node {
            x: i64::from(self.column) * SIDE,
            y: i64::from(self.row) * SIDE,
        }
    }

    fn beside(self, edge: usize) -> WalkChunkAt {
        let (dx, dy) = EDGES[edge];
        WalkChunkAt {
            column: self.column + dx,
            row: self.row + dy,
        }
    }
}

/// The line round an obstacle of `outline` that bodies of `radius` keep their middles outside
/// of: the outline grown by the radius, round at the corners that turn outward. For showing what
/// a field keeps clear; the field itself measures from the outline.
pub fn kept_clear(outline: &[Pos<Meters>], radius: Meters) -> Vec<Pos<Meters>> {
    let mut points = outline.to_vec();
    points.dedup();
    if points.len() > 1 && points.first() == points.last() {
        points.pop();
    }
    let count = points.len();
    if count < 3 {
        return Vec::new();
    }
    let turns: f64 = (0..count)
        .map(|at| {
            points[at]
                .to_vector()
                .cross(points[(at + 1) % count].to_vector())
        })
        .sum();
    if turns < 0.0 {
        points.reverse();
    }
    let outward = |from: Pos<Meters>, to: Pos<Meters>| {
        let along = (to - from).normalize();
        Offset::new(along.y, -along.x)
    };
    let mut line = Vec::new();
    for at in 0..count {
        let (before, corner, after) = (
            points[(at + count - 1) % count],
            points[at],
            points[(at + 1) % count],
        );
        let (from, to) = (outward(before, corner), outward(corner, after));
        let turn = from.cross(to).atan2(from.dot(to));
        if turn > 0.0 {
            let steps = (turn / ARC_STEP).ceil() as usize;
            let start = from.y.atan2(from.x);
            line.extend((0..=steps).map(|step| {
                let angle = start + turn * step as f64 / steps as f64;
                corner + Offset::new(angle.cos(), angle.sin()) * radius.0
            }));
        } else if 1.0 + from.dot(to) > SPIKE {
            // A corner turning inward: where the lines along its two edges cross.
            line.push(corner + (from + to) * (radius.0 / (1.0 + from.dot(to))));
        }
    }
    line
}

/// The widest turn a stretch of a rounded corner takes, in radians.
const ARC_STEP: f64 = 0.4;
/// How near turning straight back on itself an inward corner may be and still be drawn.
const SPIKE: f64 = 1.0e-3;

/// What keeps bodies off the ground of a chunk and the ground round it, as far as a body's radius
/// reaches into the chunk.
#[derive(Default, PartialEq)]
pub struct WalkBlocking {
    /// The ground bodies keep within.
    pub bounds: Option<Rect<Meters>>,
    /// Rectangles of ground no body stands on.
    pub patches: Vec<Rect<Meters>>,
    /// Outlines no body stands within.
    pub outlines: Vec<BlockedOutline>,
    /// Stretches bodies stand on whatever lies under them.
    pub decks: Vec<WalkDeck>,
    /// The only stretches bodies stand on, for a field laid over floors alone: no body stands
    /// outside all of them.
    pub floors: Option<Vec<BlockedOutline>>,
    /// Stretches no body reaches over, from either side.
    pub rails: Vec<[Pos<Meters>; 2]>,
}

/// A stretch bodies stand on whatever lies under it: no patch blocks within its outline, and
/// no body reaches over the `rails` along its edge, from either side.
#[derive(PartialEq)]
pub struct WalkDeck {
    outline: BlockedOutline,
    rails: Vec<[Pos<Meters>; 2]>,
}

impl WalkDeck {
    pub fn new(outline: Vec<Pos<Meters>>, rails: Vec<[Pos<Meters>; 2]>) -> WalkDeck {
        WalkDeck {
            outline: BlockedOutline::new(outline),
            rails,
        }
    }

    fn holds(&self, at: Pos<Meters>) -> bool {
        self.outline.bounds.contains(at)
            && crate::core::geometry::inside_outline(&self.outline.points, at)
    }

    /// Whether a body of `radius` centred on `at` reaches over a rail.
    fn railed(&self, at: Pos<Meters>, radius: f64) -> bool {
        within_reach(self.outline.bounds, at, radius)
            && self
                .rails
                .iter()
                .any(|[from, to]| distance_to_segment(*from, *to, at) < radius)
    }
}

/// A closed outline with the rectangle that holds it.
#[derive(PartialEq)]
pub struct BlockedOutline {
    points: Vec<Pos<Meters>>,
    bounds: Rect<Meters>,
}

impl BlockedOutline {
    pub fn new(points: Vec<Pos<Meters>>) -> BlockedOutline {
        let bounds = Rect::from_points(points.iter().copied());
        BlockedOutline { points, bounds }
    }

    /// Whether `at` lies inside the outline.
    fn holds(&self, at: Pos<Meters>) -> bool {
        self.bounds.contains(at) && crate::core::geometry::inside_outline(&self.points, at)
    }

    /// Whether a body of `radius` centred on `at` reaches into the outline.
    fn keeps_off(&self, at: Pos<Meters>, radius: f64) -> bool {
        if !within_reach(self.bounds, at, radius) {
            return false;
        }
        let mut inside = false;
        let mut from = match self.points.last() {
            Some(last) => *last,
            None => return false,
        };
        for &to in &self.points {
            if (from.y > at.y) != (to.y > at.y)
                && at.x < from.x + (to.x - from.x) * (at.y - from.y) / (to.y - from.y)
            {
                inside = !inside;
            }
            if distance_to_segment(from, to, at) < radius {
                return true;
            }
            from = to;
        }
        inside
    }
}

impl WalkBlocking {
    /// Whether nothing blocks at all: no body is kept off anything of the chunk.
    fn is_empty(&self) -> bool {
        self.bounds.is_none()
            && self.patches.is_empty()
            && self.outlines.is_empty()
            && self.decks.is_empty()
            && self.floors.is_none()
            && self.rails.is_empty()
    }

    /// Whether `at` lies on no floor of a field laid over floors alone.
    fn unfloored(&self, at: Pos<Meters>) -> bool {
        self.floors
            .as_ref()
            .is_some_and(|floors| !floors.iter().any(|floor| floor.holds(at)))
    }

    /// Whether a body of `radius` centred on `at` reaches over a rail.
    fn railed(&self, at: Pos<Meters>, radius: f64) -> bool {
        self.rails
            .iter()
            .any(|[from, to]| distance_to_segment(*from, *to, at) < radius)
    }

    /// Whether `at` lies on a deck, where no patch blocks.
    fn decked(&self, at: Pos<Meters>) -> bool {
        self.decks.iter().any(|deck| deck.holds(at))
    }

    /// Whether a body of `radius` centred on `at` reaches into anything that blocks.
    fn keeps_off(&self, at: Pos<Meters>, radius: f64) -> bool {
        if let Some(bounds) = self.bounds
            && (at.x < bounds.min_x() + radius
                || at.y < bounds.min_y() + radius
                || at.x > bounds.max_x() - radius
                || at.y > bounds.max_y() - radius)
        {
            return true;
        }
        let patched = self
            .patches
            .iter()
            .any(|patch| distance_to_rect(*patch, at) < radius);
        (patched && !self.decked(at))
            || self.unfloored(at)
            || self.railed(at, radius)
            || self
                .outlines
                .iter()
                .any(|outline| outline.keeps_off(at, radius))
            || self.decks.iter().any(|deck| deck.railed(at, radius))
    }

    fn bytes(&self) -> usize {
        self.patches.len() * size_of::<Rect<Meters>>()
            + self
                .outlines
                .iter()
                .map(|outline| {
                    size_of::<BlockedOutline>() + outline.points.len() * size_of::<Pos<Meters>>()
                })
                .sum::<usize>()
            + self
                .decks
                .iter()
                .map(|deck| {
                    size_of::<WalkDeck>()
                        + deck.outline.points.len() * size_of::<Pos<Meters>>()
                        + deck.rails.len() * size_of::<[Pos<Meters>; 2]>()
                })
                .sum::<usize>()
            + self
                .floors
                .iter()
                .flatten()
                .map(|floor| {
                    size_of::<BlockedOutline>() + floor.points.len() * size_of::<Pos<Meters>>()
                })
                .sum::<usize>()
            + self.rails.len() * size_of::<[Pos<Meters>; 2]>()
    }
}

/// One chunk of a field: which of its lattice points are clear, the pieces they fall into, and
/// what it was built from.
#[derive(PartialEq)]
pub struct WalkChunk {
    at: WalkChunkAt,
    points: Points,
    /// The piece each clear point lies in, where the chunk has more than one.
    labels: Option<Box<[u16]>>,
    passes: Arc<WalkPasses>,
    blocking: WalkBlocking,
    radius: f64,
    bytes: Bytes,
}

/// How walks pass through one chunk of a field: the pieces it falls into and where each comes to an edge.
/// Whatever stands in a chunk leaves that as it is, but for what cuts a way through it or closes one.
#[derive(Clone, PartialEq)]
pub struct WalkPasses {
    at: WalkChunkAt,
    pieces: Vec<PieceReach>,
    /// Along each edge, the runs of clear points with the piece they lie in.
    edges: [Vec<EdgeRun>; 4],
}

impl WalkPasses {
    /// Whether `piece` comes to `edge`.
    fn comes_to(&self, piece: u16, edge: usize) -> bool {
        self.edges[edge].iter().any(|run| run.piece == piece)
    }
}

impl Kept for WalkPasses {
    fn bytes(&self) -> Bytes {
        let runs: usize = self.edges.iter().map(Vec::len).sum();
        let of_pieces = self.pieces.len() * size_of::<PieceReach>();
        Bytes((size_of::<WalkPasses>() + of_pieces + runs * size_of::<EdgeRun>()) as u64)
    }
}

#[derive(PartialEq)]
enum Points {
    Open,
    Blocked,
    /// Which points are clear, a bit each row by row, and which aligned squares of them are
    /// free: for each level from two points a side to half the chunk's, a bit a square.
    Each(Box<[u64; WORDS]>, Box<[u64; BLOCK_WORDS]>),
}

/// The lattice points a piece reaches from and to, both included.
#[derive(Clone, Copy, PartialEq)]
struct PieceReach {
    low: Node,
    high: Node,
}

/// Clear points `from..=to` along an edge of a chunk, all of one piece.
#[derive(Clone, Copy, PartialEq)]
struct EdgeRun {
    from: u8,
    to: u8,
    piece: u16,
}

impl Kept for WalkChunk {
    fn bytes(&self) -> Bytes {
        self.bytes
    }
}

impl WalkChunk {
    /// The chunk at `at` of a field for bodies of `radius`, with `blocking` on and round it.
    pub fn build(at: WalkChunkAt, blocking: WalkBlocking, radius: Meters) -> WalkChunk {
        let radius = radius.0;
        let first = at.first();
        let mut bits = Box::new([u64::MAX; WORDS]);
        let mut any_blocked = false;
        let mut block =
            |low: Pos<Meters>, high: Pos<Meters>, blocks: &dyn Fn(Pos<Meters>) -> bool| {
                let span = |low: f64, high: f64, origin: f64, first: i64| {
                    let from = (((low - origin) / CELL.0).floor() as i64 - first).max(0);
                    let to = (((high - origin) / CELL.0).ceil() as i64 - first).min(SIDE - 1);
                    from..=to
                };
                for y in span(low.y, high.y, GROUND_ORIGIN.y, first.y) {
                    for x in span(low.x, high.x, GROUND_ORIGIN.x, first.x) {
                        let index = (y * SIDE + x) as usize;
                        if bits[index / 64] & (1 << (index % 64)) != 0
                            && blocks(
                                Node {
                                    x: first.x + x,
                                    y: first.y + y,
                                }
                                .pos(),
                            )
                        {
                            bits[index / 64] &= !(1 << (index % 64));
                            any_blocked = true;
                        }
                    }
                }
            };
        let whole = at.rect();
        if let Some(bounds) = blocking.bounds {
            let inside = bounds.inflate(-radius, -radius);
            if !inside.contains_rect(&whole) {
                block(whole.min(), whole.max(), &|point| {
                    point.x < inside.min_x()
                        || point.y < inside.min_y()
                        || point.x > inside.max_x()
                        || point.y > inside.max_y()
                });
            }
        }
        for patch in &blocking.patches {
            let reach = patch.inflate(radius, radius);
            block(reach.min(), reach.max(), &|point| {
                distance_to_rect(*patch, point) < radius && !blocking.decked(point)
            });
        }
        for deck in &blocking.decks {
            let reach = deck.outline.bounds.inflate(radius, radius);
            block(reach.min(), reach.max(), &|point| {
                deck.railed(point, radius)
            });
        }
        if blocking.floors.is_some() {
            block(whole.min(), whole.max(), &|point| blocking.unfloored(point));
        }
        for rail in &blocking.rails {
            let reach = Rect::from_points(*rail).inflate(radius, radius);
            block(reach.min(), reach.max(), &|point| {
                distance_to_segment(rail[0], rail[1], point) < radius
            });
        }
        for outline in &blocking.outlines {
            let reach = outline.bounds.inflate(radius, radius);
            block(reach.min(), reach.max(), &|point| {
                outline.keeps_off(point, radius)
            });
        }
        let points = if !any_blocked {
            Points::Open
        } else if bits.iter().all(|word| *word == 0) {
            Points::Blocked
        } else {
            let blocks = free_blocks(&bits);
            Points::Each(bits, blocks)
        };
        let (labels, pieces) = match &points {
            Points::Open => (
                None,
                vec![PieceReach {
                    low: first,
                    high: Node {
                        x: first.x + SIDE - 1,
                        y: first.y + SIDE - 1,
                    },
                }],
            ),
            Points::Blocked => (None, Vec::new()),
            Points::Each(bits, _) => pieces(first, bits),
        };
        let edges = [0, 1, 2, 3].map(|edge| edge_runs(&points, labels.as_deref(), edge));
        let mut chunk = WalkChunk {
            at,
            points,
            labels,
            passes: Arc::new(WalkPasses { at, pieces, edges }),
            blocking,
            radius,
            bytes: Bytes(0),
        };
        let bytes = size_of::<WalkChunk>()
            + match &chunk.points {
                Points::Each(..) => (WORDS + BLOCK_WORDS) * 8,
                Points::Open | Points::Blocked => 0,
            }
            + chunk.labels.as_ref().map_or(0, |labels| labels.len() * 2)
            + chunk.passes.bytes().0 as usize
            + chunk.blocking.bytes();
        chunk.bytes = Bytes(bytes as u64);
        chunk
    }

    /// The chunk at `at` while nobody has worked it out: one no body is known to stand in.
    pub fn unknown(at: WalkChunkAt) -> WalkChunk {
        WalkChunk {
            at,
            points: Points::Blocked,
            labels: None,
            passes: Arc::new(WalkPasses {
                at,
                pieces: Vec::new(),
                edges: Default::default(),
            }),
            blocking: WalkBlocking {
                floors: Some(Vec::new()),
                ..WalkBlocking::default()
            },
            radius: 0.0,
            bytes: Bytes(size_of::<WalkChunk>() as u64),
        }
    }

    pub fn passes(&self) -> &Arc<WalkPasses> {
        &self.passes
    }

    /// Whether every lattice point of the chunk is clear, with nothing blocking near it.
    pub fn is_open(&self) -> bool {
        matches!(self.points, Points::Open) && self.blocking.is_empty()
    }

    /// Whether a body centred on `at`, a point of the chunk's ground, keeps clear of what blocks,
    /// give or take what a body gives.
    fn admits(&self, at: Pos<Meters>) -> bool {
        let radius = self.radius - give(Meters(self.radius)).0 - ROUNDING;
        !self.blocking.keeps_off(at, radius)
    }

    /// Whether the chunk's lattice point `index` is clear.
    fn clear(&self, index: usize) -> bool {
        match &self.points {
            Points::Open => true,
            Points::Blocked => false,
            Points::Each(bits, _) => bit(&bits[..], index),
        }
    }

    /// The level of the largest free block holding the chunk's lattice point at `x`, `y`: none
    /// where the point isn't clear.
    fn block_level(&self, x: usize, y: usize) -> Option<u8> {
        match &self.points {
            Points::Open => Some(LEVELS),
            Points::Blocked => None,
            Points::Each(bits, blocks) => bit(&bits[..], y * SIDE as usize + x).then(|| {
                (1..LEVELS)
                    .rev()
                    .find(|&level| {
                        let side = SIDE as usize >> level;
                        bit(
                            &blocks[block_words_before(level)..],
                            (y >> level) * side + (x >> level),
                        )
                    })
                    .unwrap_or(0)
            }),
        }
    }

    /// How many of the chunk's lattice points are clear among the columns `across` of the rows
    /// `down`, each from its first to its last.
    fn clear_among(&self, across: (usize, usize), down: (usize, usize)) -> usize {
        match &self.points {
            Points::Open => (across.1 - across.0 + 1) * (down.1 - down.0 + 1),
            Points::Blocked => 0,
            Points::Each(bits, _) => (down.0..=down.1)
                .map(|row| row_among(bits, row, across).count_ones() as usize)
                .sum(),
        }
    }

    /// The `nth` of the clear points [`WalkChunk::clear_among`] counts, row by row: its column
    /// and row.
    fn nth_clear_among(
        &self,
        across: (usize, usize),
        down: (usize, usize),
        nth: usize,
    ) -> Option<(usize, usize)> {
        match &self.points {
            Points::Open => {
                let wide = across.1 - across.0 + 1;
                let row = down.0 + nth / wide;
                (row <= down.1).then_some((across.0 + nth % wide, row))
            }
            Points::Blocked => None,
            Points::Each(bits, _) => {
                let mut before = nth;
                for row in down.0..=down.1 {
                    let mut clear = row_among(bits, row, across);
                    let count = clear.count_ones() as usize;
                    if before >= count {
                        before -= count;
                        continue;
                    }
                    for _ in 0..before {
                        clear &= clear - 1;
                    }
                    return Some((clear.trailing_zeros() as usize, row));
                }
                None
            }
        }
    }

    /// The piece the clear lattice point `index` lies in.
    fn piece_of(&self, index: usize) -> u16 {
        self.labels.as_ref().map_or(0, |labels| labels[index])
    }
}

/// Whoever keeps a field's chunks: an area's layer, which builds each from its ground.
pub trait WalkChunkSource {
    /// The chunk at `at`, built where it isn't at hand.
    fn chunk(&self, at: WalkChunkAt) -> Arc<WalkChunk>;

    /// How walks pass through the chunk at `at`, for what asks no more of it.
    fn passes(&self, at: WalkChunkAt) -> Arc<WalkPasses> {
        self.chunk(at).passes.clone()
    }
}

/// A field to ask where bodies go.
pub struct WalkField<'a, S: WalkChunkSource> {
    source: &'a S,
}

impl<S: WalkChunkSource> Clone for WalkField<'_, S> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<S: WalkChunkSource> Copy for WalkField<'_, S> {}

impl<'a, S: WalkChunkSource> WalkField<'a, S> {
    pub fn of(source: &'a S) -> WalkField<'a, S> {
        WalkField { source }
    }

    /// Whether a body stands at `at`, with a way on from there.
    pub fn walkable(&self, at: Pos<Meters>) -> bool {
        Chunks::of(self.source).walkable(at)
    }

    /// Whether a walk leads from `from`, or from a step beside it where no body stands there, to
    /// `to` without leaving `within`.
    pub fn connects(&self, from: Pos<Meters>, to: Pos<Meters>, within: Rect<Meters>) -> bool {
        let mut chunks = Chunks::of(self.source);
        let (Some(from), Some(to)) = (chunks.footing(from), chunks.stood(to)) else {
            return false;
        };
        chunks.safe_leg(from.at, to.at) || chunks.leads(&from, &to, within)
    }

    /// The corners of a short walk from `from` to `to` that keeps within `within`, `to` last, or
    /// none when no walk leads there. Each corner is a point to walk straight to from the one
    /// before. A walk from where no body stands begins with a step onto the ground beside it.
    pub fn route(
        &self,
        from: Pos<Meters>,
        to: Pos<Meters>,
        within: Rect<Meters>,
    ) -> Option<Vec<Pos<Meters>>> {
        let mut chunks = Chunks::of(self.source);
        let (stands, to) = (chunks.footing(from)?, chunks.stood(to)?);
        let mut corners = if chunks.safe_leg(stands.at, to.at) {
            vec![to.at]
        } else {
            if !chunks.leads(&stands, &to, within) {
                return None;
            }
            let way = chunks.search(&stands, &to, within)?;
            chunks.straightened(stands.at, way, to.at)
        };
        if stands.at != from {
            corners.insert(0, stands.at);
        }
        Some(corners)
    }

    /// The point a body stands at nearest `at`: `at` itself where one stands there. None within
    /// `reach` of it where nothing is.
    pub fn nearest(&self, at: Pos<Meters>, reach: Meters) -> Option<Pos<Meters>> {
        if self.walkable(at) {
            return Some(at);
        }
        let mut chunks = Chunks::of(self.source);
        let home = WalkChunkAt::holding(at);
        let rings = (reach.0 / WalkChunkAt::SIDE.0).ceil() as i32 + 1;
        let mut best: Option<(f64, Pos<Meters>)> = None;
        let nearer = |best: Option<(f64, Pos<Meters>)>, off: f64| {
            off <= reach.0 && best.is_none_or(|(least, _)| off < least)
        };
        for ring in 0..=rings {
            // No chunk of this ring lies nearer than the edge of the chunks within it.
            let least = if ring == 0 {
                0.0
            } else {
                let grown = f64::from(ring - 1) * WalkChunkAt::SIDE.0;
                let within = home.rect().inflate(grown, grown);
                (at.x - within.min_x())
                    .min(within.max_x() - at.x)
                    .min(at.y - within.min_y())
                    .min(within.max_y() - at.y)
            };
            if !nearer(best, least) {
                break;
            }
            for chunk in ring_of(home, ring) {
                if !nearer(best, distance_to_rect(chunk.rect(), at)) {
                    continue;
                }
                let Some(found) = chunks.nearest_in(chunk, at) else {
                    continue;
                };
                let distance = found.distance(at).0;
                if nearer(best, distance) {
                    best = Some((distance, found));
                }
            }
        }
        best.map(|(_, found)| found)
    }

    /// The nearest point a body stands at that `fits`, searched along rings `step` apart around
    /// `at` out to `reach`, so a body of radius `step / 2` finds a place that fits between those
    /// already taken.
    pub fn nearest_where(
        &self,
        at: Pos<Meters>,
        step: Meters,
        reach: Meters,
        fits: impl Fn(Pos<Meters>) -> bool,
    ) -> Option<Pos<Meters>> {
        if let Some(nearest) = self.nearest(at, reach)
            && fits(nearest)
        {
            return Some(nearest);
        }
        let mut chunks = Chunks::of(self.source);
        let mut ring = 1;
        loop {
            let radius = step.0 * f64::from(ring);
            if radius > reach.0 {
                return None;
            }
            let count = ((std::f64::consts::TAU * radius / step.0).ceil() as usize).max(8);
            let found = (0..count)
                .map(|index| {
                    let angle = std::f64::consts::TAU * index as f64 / count as f64;
                    at + Offset::new(angle.cos() * radius, angle.sin() * radius)
                })
                .find(|&point| chunks.walkable(point) && fits(point));
            if found.is_some() {
                return found;
            }
            ring += 1;
        }
    }

    /// A point within `bounds` a body stands at that `fits`, each spot as likely as any other of
    /// the same size: drawn over the bounds and kept where a body stands, which costs next to
    /// nothing where bodies stand on much of them. Where no draw finds a body standing, drawn
    /// from the clear points of the first chunk, from one picked at random on, that has one
    /// that fits.
    pub fn random_point_within(
        &self,
        rng: &mut Rng,
        bounds: Rect<Meters>,
        fits: impl Fn(Pos<Meters>) -> bool,
    ) -> Option<Pos<Meters>> {
        let mut chunks = Chunks::of(self.source);
        let mut stood = false;
        for _ in 0..DRAWS {
            let at = bounds.origin
                + Offset::new(
                    f64::from(rng.rand_float()) * bounds.width(),
                    f64::from(rng.rand_float()) * bounds.height(),
                );
            if chunks.walkable(at) {
                if fits(at) {
                    return Some(at);
                }
                stood = true;
            }
        }
        // Draws that found ground found none that fits: going through the chunks would find
        // the same ground.
        if stood {
            return None;
        }
        let (first, last) = (
            WalkChunkAt::holding(bounds.min()),
            WalkChunkAt::holding(bounds.max()),
        );
        let (columns, rows) = (
            i64::from(last.column - first.column) + 1,
            i64::from(last.row - first.row) + 1,
        );
        let count = columns * rows;
        let start = (f64::from(rng.rand_float()) * count as f64) as i64;
        let (low, high) = lattice_span(bounds);
        // Chunks with points to draw that none of fits are few to go through: where nothing fits
        // on the first of them, nothing is likely to on the rest.
        let mut unfit = 0;
        for index in 0..count.min(SCANNED_AT_MOST) {
            let nth = (start + index) % count;
            let at = WalkChunkAt {
                column: first.column + (nth % columns) as i32,
                row: first.row + (nth / columns) as i32,
            };
            let corner = at.first();
            let (Some(across), Some(down)) = (
                span_within(low.x, high.x, corner.x),
                span_within(low.y, high.y, corner.y),
            ) else {
                continue;
            };
            let chunk = chunks.at(at);
            let clear = chunk.clear_among(across, down);
            if clear == 0 {
                continue;
            }
            for _ in 0..PICKED_AT_MOST.min(clear) {
                let pick = ((f64::from(rng.rand_float()) * clear as f64) as usize).min(clear - 1);
                let Some((x, y)) = chunk.nth_clear_among(across, down, pick) else {
                    break;
                };
                let point = Node {
                    x: corner.x + x as i64,
                    y: corner.y + y as i64,
                }
                .pos();
                if fits(point) {
                    return Some(point);
                }
            }
            unfit += 1;
            if unfit == UNFIT_AT_MOST {
                break;
            }
        }
        None
    }

    /// Whether a body stands anywhere within `bounds`.
    pub fn covers(&self, bounds: Rect<Meters>) -> bool {
        self.ground_within(bounds).is_some()
    }

    /// A point within `bounds` that a body stands on, where there is one.
    pub fn ground_within(&self, bounds: Rect<Meters>) -> Option<Pos<Meters>> {
        let mut chunks = Chunks::of(self.source);
        let (low, high) = lattice_span(bounds);
        WalkChunkAt::within(bounds).find_map(|at| {
            let corner = at.first();
            let across = span_within(low.x, high.x, corner.x)?;
            let down = span_within(low.y, high.y, corner.y)?;
            let (x, y) = chunks.at(at).nth_clear_among(across, down, 0)?;
            Some(
                Node {
                    x: corner.x + x as i64,
                    y: corner.y + y as i64,
                }
                .pos(),
            )
        })
    }

    /// The ground a walk from `from` leads over without leaving `window`, or as much of it as
    /// was gone over before the walk was found to lead out.
    pub fn reach(&self, from: Pos<Meters>, window: Rect<Meters>) -> WalkFieldReach {
        self.flood(from, window, true)
    }

    /// All the ground of the chunks `window` reaches into that a walk from `from` leads over
    /// through them.
    pub fn reach_within(&self, from: Pos<Meters>, window: Rect<Meters>) -> WalkFieldReach {
        self.flood(from, window, false)
    }

    fn flood(&self, from: Pos<Meters>, window: Rect<Meters>, until_out: bool) -> WalkFieldReach {
        let mut chunks = Chunks::of(self.source);
        let mut reach = WalkFieldReach {
            pieces: HashSet::new(),
            leaves: false,
        };
        let Some(from) = chunks.footing(from) else {
            return reach;
        };
        // The side whose chunk lies farthest from where the walk set out is crossed first, and a
        // chunk is built only once the walk crosses into it: a walk that leads out is known by
        // the chunks on its way there, before the ground round it is gone over.
        let home = from.at;
        let far = |chunk: WalkChunkAt| (chunk.rect().center().distance(home).0 * 16.0) as i64;
        let mut open: BinaryHeap<(i64, Piece, usize)> = BinaryHeap::new();
        let mut met = chunks.pieces_stood(&from);
        loop {
            for piece in met.drain(..) {
                if !reach.pieces.insert(piece) {
                    continue;
                }
                let passes = chunks.passes(piece.chunk);
                let stretch = passes.pieces[usize::from(piece.index)];
                if !(window.contains(stretch.low.pos()) && window.contains(stretch.high.pos())) {
                    reach.leaves = true;
                    if until_out {
                        return reach;
                    }
                }
                for edge in 0..EDGES.len() {
                    if passes.comes_to(piece.index, edge) {
                        open.push((far(piece.chunk.beside(edge)), piece, edge));
                    }
                }
            }
            let Some((_, piece, edge)) = open.pop() else {
                return reach;
            };
            for across in chunks.across(piece, edge) {
                if across.chunk.rect().intersects(&window) {
                    met.push(across);
                } else {
                    reach.leaves = true;
                    if until_out {
                        return reach;
                    }
                }
            }
        }
    }

    /// Which lattice points of the chunk at `at` are clear, row by row, with the first row and
    /// column of the chunks after it: [`WalkChunkAt::POINTS`] and one a side, so the lines drawn
    /// round them meet across chunks.
    pub fn clear_points(&self, at: WalkChunkAt) -> Vec<bool> {
        let mut chunks = Chunks::of(self.source);
        let first = at.first();
        (0..=SIDE)
            .flat_map(|y| (0..=SIDE).map(move |x| (x, y)))
            .map(|(x, y)| {
                chunks.clear(Node {
                    x: first.x + x,
                    y: first.y + y,
                })
            })
            .collect()
    }
}

/// The ground a walk leads over from where it set out, as [`WalkField::reach`] finds it.
pub struct WalkFieldReach {
    pieces: HashSet<Piece>,
    leaves: bool,
}

impl WalkFieldReach {
    /// Whether the walk leads out of the window it was held to.
    pub fn leaves(&self) -> bool {
        self.leaves
    }

    /// Whether the walk was found to lead to `at`.
    pub fn holds<S: WalkChunkSource>(&self, field: &WalkField<S>, at: Pos<Meters>) -> bool {
        Chunks::of(field.source).stands_on(at, &self.pieces)
    }

    /// Whether the walk was found to lead to anything within `bounds`.
    pub fn touches<S: WalkChunkSource>(&self, field: &WalkField<S>, bounds: Rect<Meters>) -> bool {
        // A point stands by lattice points a step off, which may lie in the chunk beside its own.
        let round = bounds.inflate(JOIN_REACH + CELL.0, JOIN_REACH + CELL.0);
        let led_to: Vec<WalkChunkAt> = WalkChunkAt::within(round)
            .filter(|at| self.pieces.iter().any(|piece| piece.chunk == *at))
            .collect();
        if led_to.is_empty() {
            return false;
        }
        if bounds.is_empty() {
            return self.holds(field, bounds.origin);
        }
        let mut chunks = Chunks::of(field.source);
        let (low, high) = lattice_span(bounds);
        (low.y..=high.y).any(|y| {
            (low.x..=high.x).any(|x| {
                let node = Node { x, y };
                led_to.contains(&node.chunk())
                    && chunks
                        .piece(node)
                        .is_some_and(|piece| self.pieces.contains(&piece))
            })
        })
    }

    /// Which lattice points of the chunk at `at` the walk was found to lead to, laid out as
    /// [`WalkField::clear_points`] lays them.
    pub fn points<S: WalkChunkSource>(&self, field: &WalkField<S>, at: WalkChunkAt) -> Vec<bool> {
        let mut chunks = Chunks::of(field.source);
        let first = at.first();
        (0..=SIDE)
            .flat_map(|y| (0..=SIDE).map(move |x| (x, y)))
            .map(|(x, y)| {
                chunks
                    .piece(Node {
                        x: first.x + x,
                        y: first.y + y,
                    })
                    .is_some_and(|piece| self.pieces.contains(&piece))
            })
            .collect()
    }
}

/// Lattice points along a chunk's side.
const SIDE: i64 = 128;
const WORDS: usize = (SIDE * SIDE / 64) as usize;

/// How many times a chunk's side halves down to a point: the level of the block a whole chunk is.
const LEVELS: u8 = 7;
const _: () = assert!(SIDE == 1 << LEVELS && SIDE == u128::BITS as i64);
const BLOCK_WORDS: usize = block_words_before(LEVELS);

/// The words the free blocks of the levels below `level` take, from two points a side on.
const fn block_words_before(level: u8) -> usize {
    let mut words = 0;
    let mut below = 1;
    while below < level {
        let side = (SIDE >> below) as usize;
        words += (side * side).div_ceil(64);
        below += 1;
    }
    words
}

/// How many times a random point is drawn over its bounds before the chunks are gone through.
const DRAWS: usize = 32;

/// The most chunks gone through for a point to draw where the draws kept missing, the most
/// points picked of each, and the most chunks whose picks all failed to fit.
const SCANNED_AT_MOST: i64 = 4096;
const PICKED_AT_MOST: usize = 8;
const UNFIT_AT_MOST: usize = 4;

/// The most blocks a search for a way steps through before it gives up: far more than any way
/// within a game's walk limits takes.
const SEARCHED_AT_MOST: usize = 1 << 18;

/// The chunk beside each edge: west, east, north, south.
const EDGES: [(i32, i32); 4] = [(-1, 0), (1, 0), (0, -1), (0, 1)];

/// A point of the lattice, counted from the ground's origin.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct Node {
    x: i64,
    y: i64,
}

impl Node {
    fn pos(self) -> Pos<Meters> {
        GROUND_ORIGIN + Offset::new(self.x as f64 * CELL.0, self.y as f64 * CELL.0)
    }

    fn chunk(self) -> WalkChunkAt {
        WalkChunkAt {
            column: self.x.div_euclid(SIDE) as i32,
            row: self.y.div_euclid(SIDE) as i32,
        }
    }

    /// The point's index within its chunk.
    fn within(self) -> usize {
        (self.y.rem_euclid(SIDE) * SIDE + self.x.rem_euclid(SIDE)) as usize
    }
}

/// The index of the point `along` the edge `edge`: west, east, north, south.
fn edge_index(edge: usize, along: usize) -> usize {
    let side = SIDE as usize;
    match edge {
        0 => along * side,
        1 => along * side + side - 1,
        2 => along,
        _ => (side - 1) * side + along,
    }
}

/// Along the edge `edge` of a chunk of `points`, the runs of clear ones with the piece `labels` says each
/// lies in.
fn edge_runs(points: &Points, labels: Option<&[u16]>, edge: usize) -> Vec<EdgeRun> {
    let bits = match points {
        Points::Open => {
            return vec![EdgeRun {
                from: 0,
                to: (SIDE - 1) as u8,
                piece: 0,
            }];
        }
        Points::Blocked => return Vec::new(),
        Points::Each(bits, _) => bits,
    };
    let mut runs: Vec<EdgeRun> = Vec::new();
    for along in 0..SIDE as usize {
        let index = edge_index(edge, along);
        if !bit(&bits[..], index) {
            continue;
        }
        let piece = labels.map_or(0, |labels| labels[index]);
        match runs.last_mut() {
            Some(run) if usize::from(run.to) + 1 == along && run.piece == piece => {
                run.to = along as u8;
            }
            _ => runs.push(EdgeRun {
                from: along as u8,
                to: along as u8,
                piece,
            }),
        }
    }
    runs
}

/// One piece of one chunk.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct Piece {
    chunk: WalkChunkAt,
    index: u16,
}

/// A point a body stands at, with the clear lattice points it joins the lattice at and how far
/// off each lies.
struct Stood {
    at: Pos<Meters>,
    joins: Vec<(Node, f64)>,
}

/// A square of clear lattice points a search steps through as one: `1 << level` points a side from
/// `low`, aligned to its side, and the largest such square at its place that is free.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct Block {
    low: Node,
    level: u8,
}

impl Block {
    fn side(self) -> i64 {
        1 << self.level
    }
}

/// Where two blocks beside each other meet: the stretch of points along the first's edge that
/// face points of the second's a cell away. The squares between the two edges are free wherever
/// the stretch is longer than a point.
#[derive(Clone, Copy)]
struct Gate {
    /// Whether the edges run along y, the blocks lying side by side along x.
    upright: bool,
    /// Where the first block's edge lies across the two, and the second's.
    near: i64,
    far: i64,
    /// The stretch along the edges, both ends included.
    low: i64,
    high: i64,
}

impl Gate {
    /// The point of the second block's edge that the shortest way from `from`, on the first's
    /// side, to `to` passes through, in cells.
    fn crossed(&self, from: (f64, f64), to: (f64, f64)) -> (f64, f64) {
        let turned = |at: (f64, f64)| if self.upright { (at.1, at.0) } else { at };
        let ((from_along, from_across), (to_along, to_across)) = (turned(from), turned(to));
        let line = self.far as f64;
        // A goal on the side the way comes from is headed for as its picture in the edge.
        let to_across = if (to_across - line) * (from_across - line) > 0.0 {
            2.0 * line - to_across
        } else {
            to_across
        };
        let along =
            from_along + (to_along - from_along) * (line - from_across) / (to_across - from_across);
        turned((along.clamp(self.low as f64, self.high as f64), line))
    }

    /// The ends of the stretch on the edge lying at `across`, in cells: first the one to the left
    /// of whoever goes through from the first block to the second.
    fn ends(&self, across: i64) -> [(f64, f64); 2] {
        let point = |along: i64| {
            if self.upright {
                (across as f64, along as f64)
            } else {
                (along as f64, across as f64)
            }
        };
        if self.upright == (self.far > self.near) {
            [point(self.high), point(self.low)]
        } else {
            [point(self.low), point(self.high)]
        }
    }
}

/// How a search came to a block: how far it walked to get there, where it entered, in cells, and
/// the block it came from with where the two meet.
#[derive(Clone, Copy)]
struct Entered {
    walked: f64,
    at: (f64, f64),
    /// How long a way through there is at the least.
    total: f64,
    through: Option<(Block, Gate)>,
}

/// The chunks a question has read so far, at hand without asking their keeper again.
struct Chunks<'a, S: WalkChunkSource> {
    source: &'a S,
    /// The chunk read last, and those read before it: most questions read one chunk alone.
    last: Option<Arc<WalkChunk>>,
    read: HashMap<WalkChunkAt, Arc<WalkChunk>>,
    passed: HashMap<WalkChunkAt, Arc<WalkPasses>>,
}

impl<'a, S: WalkChunkSource> Chunks<'a, S> {
    fn of(source: &'a S) -> Chunks<'a, S> {
        Chunks {
            source,
            last: None,
            read: HashMap::new(),
            passed: HashMap::new(),
        }
    }

    fn get(&mut self, at: WalkChunkAt) -> Arc<WalkChunk> {
        if let Some(last) = &self.last
            && last.at == at
        {
            return last.clone();
        }
        if let Some(last) = self.last.take() {
            self.read.entry(last.at).or_insert(last);
        }
        let chunk = match self.read.get(&at) {
            Some(chunk) => chunk.clone(),
            None => self.source.chunk(at),
        };
        self.last = Some(chunk.clone());
        chunk
    }

    fn passes(&mut self, at: WalkChunkAt) -> Arc<WalkPasses> {
        let passed = self.passed.entry(at);
        passed.or_insert_with(|| self.source.passes(at)).clone()
    }

    /// The chunk at `at`, read without another hold on it: every hold taken and let go touches a
    /// count that all who ask about the same ground share.
    fn at(&mut self, at: WalkChunkAt) -> &WalkChunk {
        if self.last.as_ref().is_none_or(|last| last.at != at) {
            self.get(at);
        }
        self.last.as_deref().expect("the chunk just read")
    }

    fn clear(&mut self, node: Node) -> bool {
        self.at(node.chunk()).clear(node.within())
    }

    /// Whether a body stands at `at`, with a way on from there.
    fn walkable(&mut self, at: Pos<Meters>) -> bool {
        self.at(WalkChunkAt::holding(at)).is_open() || self.stood(at).is_some()
    }

    /// The largest free block holding `node`: none where the point isn't clear.
    fn block(&mut self, node: Node) -> Option<Block> {
        let level = self.at(node.chunk()).block_level(
            node.x.rem_euclid(SIDE) as usize,
            node.y.rem_euclid(SIDE) as usize,
        )?;
        let side = 1 << level;
        Some(Block {
            low: Node {
                x: node.x.div_euclid(side) * side,
                y: node.y.div_euclid(side) * side,
            },
            level,
        })
    }

    /// The blocks beside `block` in the chunks `within` reaches into, each with where the two
    /// meet.
    fn gates(&mut self, block: Block, within: Rect<Meters>) -> Vec<(Block, Gate)> {
        let low = block.low;
        let high = Node {
            x: low.x + block.side() - 1,
            y: low.y + block.side() - 1,
        };
        let mut gates = Vec::new();
        for (upright, near, far) in [
            (true, low.x, low.x - 1),
            (true, high.x, high.x + 1),
            (false, low.y, low.y - 1),
            (false, high.y, high.y + 1),
        ] {
            let (first, last) = if upright {
                (low.y, high.y)
            } else {
                (low.x, high.x)
            };
            let facing = |along: i64| {
                if upright {
                    Node { x: far, y: along }
                } else {
                    Node { x: along, y: far }
                }
            };
            // A block lies within one chunk, so what faces one edge of it does too.
            if !facing(first).chunk().rect().intersects(&within) {
                continue;
            }
            let mut along = first;
            while along <= last {
                let Some(beside) = self.block(facing(along)) else {
                    along += 1;
                    continue;
                };
                let end = if upright { beside.low.y } else { beside.low.x } + beside.side() - 1;
                gates.push((
                    beside,
                    Gate {
                        upright,
                        near,
                        far,
                        low: along,
                        high: end.min(last),
                    },
                ));
                along = end + 1;
            }
        }
        gates
    }

    /// Whether the square whose first corner is `corner` has all four corners clear, so a body
    /// goes anywhere within it.
    fn free(&mut self, corner: Node) -> bool {
        let Node { x, y } = corner;
        self.clear(corner)
            && self.clear(Node { x: x + 1, y })
            && self.clear(Node { x, y: y + 1 })
            && self.clear(Node { x: x + 1, y: y + 1 })
    }

    fn piece(&mut self, node: Node) -> Option<Piece> {
        let chunk = self.at(node.chunk());
        let index = node.within();
        chunk.clear(index).then(|| Piece {
            chunk: chunk.at,
            index: chunk.piece_of(index),
        })
    }

    /// `at` as a body stands there, joined to the lattice: none where none stands, or where no
    /// clear lattice point is a short step off. A point of a free square stands by the square's
    /// corners alone: nothing that keeps a radius from all four comes nearer any point between
    /// them than a safe leg's slack. Any other is measured, and nothing stands between a place
    /// a body stands and a clear point a short step off, so the step is one a body takes.
    fn stood(&mut self, at: Pos<Meters>) -> Option<Stood> {
        let (x, y) = lattice(at);
        let corner = Node {
            x: x.floor() as i64,
            y: y.floor() as i64,
        };
        if self.free(corner) {
            let joins = [(0, 0), (1, 0), (0, 1), (1, 1)]
                .into_iter()
                .map(|(dx, dy)| Node {
                    x: corner.x + dx,
                    y: corner.y + dy,
                })
                .map(|node| (node, node.pos().distance(at).0))
                .collect();
            return Some(Stood { at, joins });
        }
        if !self.at(WalkChunkAt::holding(at)).admits(at) {
            return None;
        }
        let joins = self.clear_near(at, JOIN_REACH);
        (!joins.is_empty()).then_some(Stood { at, joins })
    }

    /// Whether a body stands at `at` on one of `pieces`.
    fn stands_on(&mut self, at: Pos<Meters>, pieces: &HashSet<Piece>) -> bool {
        let (x, y) = lattice(at);
        let corner = Node {
            x: x.floor() as i64,
            y: y.floor() as i64,
        };
        // The corners of a free square are of one piece, or of pieces that meet.
        if self.free(corner) {
            return self
                .piece(corner)
                .is_some_and(|piece| pieces.contains(&piece));
        }
        self.stood(at).is_some_and(|stood| {
            stood.joins.iter().any(|(node, _)| {
                self.piece(*node)
                    .is_some_and(|piece| pieces.contains(&piece))
            })
        })
    }

    /// `at` as a body stands there, or the clear lattice point nearest it within a step where
    /// none does: where a body that was put, pushed or rounded off the ground steps back onto
    /// it.
    fn footing(&mut self, at: Pos<Meters>) -> Option<Stood> {
        self.stood(at).or_else(|| {
            let (node, _) = self
                .clear_near(at, STEP_BACK)
                .into_iter()
                .min_by(|a, b| a.1.total_cmp(&b.1))?;
            Some(Stood {
                at: node.pos(),
                joins: vec![(node, 0.0)],
            })
        })
    }

    /// The clear lattice points within `reach` of `at`, with how far off each lies.
    fn clear_near(&mut self, at: Pos<Meters>, reach: f64) -> Vec<(Node, f64)> {
        let (x, y) = lattice(at);
        let span = reach / CELL.0;
        let mut near = Vec::new();
        for node_y in (y - span).ceil() as i64..=(y + span).floor() as i64 {
            for node_x in (x - span).ceil() as i64..=(x + span).floor() as i64 {
                let node = Node {
                    x: node_x,
                    y: node_y,
                };
                let distance = node.pos().distance(at).0;
                if distance <= reach && self.clear(node) {
                    near.push((node, distance));
                }
            }
        }
        near
    }

    fn pieces_stood(&mut self, stood: &Stood) -> Vec<Piece> {
        let mut pieces: Vec<Piece> = stood
            .joins
            .iter()
            .filter_map(|(node, _)| self.piece(*node))
            .collect();
        pieces.sort();
        pieces.dedup();
        pieces
    }

    /// The pieces of the chunks beside `piece`'s that it meets across their shared edge.
    fn beside(&mut self, piece: Piece) -> Vec<Piece> {
        (0..EDGES.len())
            .flat_map(|edge| self.across(piece, edge))
            .collect()
    }

    /// The pieces of the chunk across `edge` of `piece`'s that it meets there. The chunk across
    /// is looked at only where the piece comes to that edge.
    fn across(&mut self, piece: Piece, edge: usize) -> Vec<Piece> {
        let passes = self.passes(piece.chunk);
        if !passes.comes_to(piece.index, edge) {
            return Vec::new();
        }
        let runs = &passes.edges[edge];
        let other_at = piece.chunk.beside(edge);
        let other = self.passes(other_at);
        let mut across = Vec::new();
        for theirs in &other.edges[edge ^ 1] {
            let meets = runs.iter().any(|run| {
                run.piece == piece.index && run.from <= theirs.to && theirs.from <= run.to
            });
            let met = Piece {
                chunk: other_at,
                index: theirs.piece,
            };
            if meets && !across.contains(&met) {
                across.push(met);
            }
        }
        across
    }

    /// Whether a walk leads from `from` to `to` through the pieces of the chunks `within` reaches
    /// into: what a way is searched for only once it is known. The pieces are walked from both
    /// ends at once, each toward the other, so a place shut in is known once the ground round it
    /// is gone over, however wide the ground round the other end.
    fn leads(&mut self, from: &Stood, to: &Stood, within: Rect<Meters>) -> bool {
        let ends = [
            (from, WalkChunkAt::holding(to.at)),
            (to, WalkChunkAt::holding(from.at)),
        ];
        let ahead = |piece: Piece, toward: WalkChunkAt| {
            i64::from(
                (piece.chunk.column - toward.column).abs() + (piece.chunk.row - toward.row).abs(),
            )
        };
        let mut seen: [HashSet<Piece>; 2] = Default::default();
        let mut open: [BinaryHeap<(std::cmp::Reverse<i64>, i64, Piece)>; 2] = Default::default();
        for (side, &(end, toward)) in ends.iter().enumerate() {
            for piece in self.pieces_stood(end) {
                seen[side].insert(piece);
                open[side].push((std::cmp::Reverse(ahead(piece, toward)), 0, piece));
            }
        }
        if seen[0].iter().any(|piece| seen[1].contains(piece)) {
            return true;
        }
        loop {
            for side in 0..2 {
                let Some((_, walked, piece)) = open[side].pop() else {
                    return false;
                };
                let walked = walked + 1;
                for beside in self.beside(piece) {
                    if !beside.chunk.rect().intersects(&within) {
                        continue;
                    }
                    if seen[1 - side].contains(&beside) {
                        return true;
                    }
                    if seen[side].insert(beside) {
                        let total = walked + ahead(beside, ends[side].1);
                        open[side].push((std::cmp::Reverse(total), walked, beside));
                    }
                }
            }
        }
    }

    /// A short way from `from` to `to` through the free blocks of the chunks `within` reaches
    /// into, pulled taut: its corners, from the lattice point the way leaves `from` by to the one
    /// it comes to `to` by.
    fn search(
        &mut self,
        from: &Stood,
        to: &Stood,
        within: Rect<Meters>,
    ) -> Option<Vec<Pos<Meters>>> {
        let goal = lattice(to.at);
        let apart = |a: (f64, f64), b: (f64, f64)| (a.0 - b.0).hypot(a.1 - b.1) * CELL.0;
        let cells = |node: Node| (node.x as f64, node.y as f64);
        let ends: Vec<(Block, Node, f64)> = to
            .joins
            .iter()
            .filter_map(|&(node, off)| Some((self.block(node)?, node, off)))
            .collect();
        let mut found: HashMap<Block, Entered> = HashMap::new();
        let mut open: BinaryHeap<Sought> = BinaryHeap::new();
        for &(node, walked) in &from.joins {
            if let Some(block) = self.block(node) {
                let at = cells(node);
                enter(
                    &mut found,
                    &mut open,
                    block,
                    Entered {
                        walked,
                        at,
                        total: walked + apart(at, goal),
                        through: None,
                    },
                );
            }
        }
        let mut searched = 0;
        let mut last = None;
        while let Some(Sought { total, block, .. }) = open.pop() {
            let entered = found[&block];
            if entered.total < total {
                continue;
            }
            let end = ends
                .iter()
                .filter(|(ends_in, ..)| *ends_in == block)
                .map(|&(_, node, off)| (node, apart(entered.at, cells(node)) + off))
                .min_by(|a, b| a.1.total_cmp(&b.1));
            if let Some((node, _)) = end {
                last = Some((block, node));
                break;
            }
            searched += 1;
            if searched > SEARCHED_AT_MOST {
                return None;
            }
            for (beside, gate) in self.gates(block, within) {
                let at = gate.crossed(entered.at, goal);
                let walked = entered.walked + apart(entered.at, at);
                enter(
                    &mut found,
                    &mut open,
                    beside,
                    Entered {
                        walked,
                        at,
                        total: walked + apart(at, goal),
                        through: Some((block, gate)),
                    },
                );
            }
        }
        let (mut block, end) = last?;
        let mut gates = Vec::new();
        let start = loop {
            let entered = found[&block];
            match entered.through {
                Some((before, gate)) => {
                    gates.push(gate);
                    block = before;
                }
                None => break entered.at,
            }
        };
        gates.reverse();
        Some(
            pulled(start, &gates, cells(end))
                .into_iter()
                .map(|(x, y)| GROUND_ORIGIN + Offset::new(x * CELL.0, y * CELL.0))
                .collect(),
        )
    }

    /// The corners of the walk from `from` by the corners of `way` to `to`, `to` last: each leg as
    /// long as stays safe, so the walk leaves `from` and comes to `to` straight wherever nothing
    /// is in its way.
    fn straightened(
        &mut self,
        from: Pos<Meters>,
        way: Vec<Pos<Meters>>,
        to: Pos<Meters>,
    ) -> Vec<Pos<Meters>> {
        let mut turns = way;
        if turns.last() != Some(&to) {
            turns.push(to);
        }
        let mut corners = Vec::new();
        let mut stands = from;
        let mut next = 0;
        while next < turns.len() {
            let mut reached = next;
            while reached + 1 < turns.len() && self.safe_leg(stands, turns[reached + 1]) {
                reached += 1;
            }
            stands = turns[reached];
            if corners.last() != Some(&stands) && stands != from {
                corners.push(stands);
            }
            next = reached + 1;
        }
        if corners.last() != Some(&to) {
            corners.push(to);
        }
        corners
    }

    /// Whether a body walks straight from `from` to `to`: along a lattice line whose points are
    /// all clear, or through squares that are all free.
    fn safe_leg(&mut self, from: Pos<Meters>, to: Pos<Meters>) -> bool {
        let (from, to) = (lattice(from), lattice(to));
        let on_line = |value: f64| (value - value.round()).abs() < ON_LATTICE;
        if (from.0 - to.0).abs() < ON_LATTICE && on_line(from.0) {
            let x = from.0.round() as i64;
            let (low, high) = (from.1.min(to.1), from.1.max(to.1));
            return ((low + ON_LATTICE).floor() as i64..=(high - ON_LATTICE).ceil() as i64)
                .all(|y| self.clear(Node { x, y }));
        }
        if (from.1 - to.1).abs() < ON_LATTICE && on_line(from.1) {
            let y = from.1.round() as i64;
            let (low, high) = (from.0.min(to.0), from.0.max(to.0));
            return ((low + ON_LATTICE).floor() as i64..=(high - ON_LATTICE).ceil() as i64)
                .all(|x| self.clear(Node { x, y }));
        }
        squares_crossed(from, to, |x, y| self.free(Node { x, y }))
    }

    /// The point of the chunk at `chunk` a body stands at nearest `at`.
    fn nearest_in(&mut self, chunk: WalkChunkAt, at: Pos<Meters>) -> Option<Pos<Meters>> {
        let held = self.get(chunk);
        let first = chunk.first();
        let (x, y) = lattice(at);
        let (x, y) = (x.round() as i64, y.round() as i64);
        match &held.points {
            Points::Blocked => None,
            Points::Open => Some(
                Node {
                    x: x.clamp(first.x, first.x + SIDE - 1),
                    y: y.clamp(first.y, first.y + SIDE - 1),
                }
                .pos(),
            ),
            Points::Each(..) => {
                let mut best: Option<(i64, Node)> = None;
                for row in 0..SIDE {
                    let down = first.y + row - y;
                    if best.is_some_and(|(least, _)| down * down >= least) {
                        continue;
                    }
                    for column in 0..SIDE {
                        if !held.clear((row * SIDE + column) as usize) {
                            continue;
                        }
                        let across = first.x + column - x;
                        let distance = across * across + down * down;
                        if best.is_none_or(|(least, _)| distance < least) {
                            best = Some((
                                distance,
                                Node {
                                    x: first.x + column,
                                    y: first.y + row,
                                },
                            ));
                        }
                    }
                }
                best.map(|(_, node)| node.pos())
            }
        }
    }
}

/// Has a search come to `block` as `entered`, unless it knows a better way into it. Two ways into
/// a block enter it at different points: the better is the one a shorter way to the goal can
/// still come of, not the one that walked less to get there.
fn enter(
    found: &mut HashMap<Block, Entered>,
    open: &mut BinaryHeap<Sought>,
    block: Block,
    entered: Entered,
) {
    if found
        .get(&block)
        .is_none_or(|known| entered.total < known.total)
    {
        found.insert(block, entered);
        open.push(Sought {
            total: entered.total,
            walked: entered.walked,
            block,
        });
    }
}

/// A block a search has come to, the nearest to its goal first.
struct Sought {
    total: f64,
    walked: f64,
    block: Block,
}

impl PartialEq for Sought {
    fn eq(&self, other: &Sought) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Sought {}

impl PartialOrd for Sought {
    fn partial_cmp(&self, other: &Sought) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Sought {
    /// The least way in all first; of equals, the one walked farthest, so a search over open
    /// ground heads for its goal rather than widening.
    fn cmp(&self, other: &Sought) -> Ordering {
        other
            .total
            .total_cmp(&self.total)
            .then(self.walked.total_cmp(&other.walked))
            .then(self.block.cmp(&other.block))
    }
}

/// How near a lattice line a point lies on it, in cells.
const ON_LATTICE: f64 = 1.0e-6;

/// How far a body steps from where it stands to a clear lattice point: far enough that a place
/// stood on by what a body gives, beside something that blocks, has one, and no farther than a
/// body half a metre across is wide, so nothing that blocks lies between the two.
const JOIN_REACH: f64 = CELL.0 * 1.5;

/// How far off the ground a body is put back onto it from.
const STEP_BACK: f64 = CELL.0 * 2.0;

/// How near a body's edge may come to what blocks before rounding says it touches.
const ROUNDING: f64 = 1.0e-9;

/// `at` in cells from the lattice's first point.
fn lattice(at: Pos<Meters>) -> (f64, f64) {
    (
        (at.x - GROUND_ORIGIN.x) / CELL.0,
        (at.y - GROUND_ORIGIN.y) / CELL.0,
    )
}

/// The lattice points within `bounds`, from the first to the last.
fn lattice_span(bounds: Rect<Meters>) -> (Node, Node) {
    let (low, high) = (lattice(bounds.min()), lattice(bounds.max()));
    (
        Node {
            x: low.0.ceil() as i64,
            y: low.1.ceil() as i64,
        },
        Node {
            x: high.0.floor() as i64,
            y: high.1.floor() as i64,
        },
    )
}

/// The columns or rows of the chunk whose first lattice point is `corner` that lie from `low` to
/// `high`, counted from the chunk's first: none where the chunk lies outside them.
fn span_within(low: i64, high: i64, corner: i64) -> Option<(usize, usize)> {
    let (from, to) = (
        low.max(corner) - corner,
        high.min(corner + SIDE - 1) - corner,
    );
    (from <= to).then_some((from as usize, to as usize))
}

/// Calls `open` with each unit square the line from `from` to `to` passes through, by its first
/// corner, in order, until one isn't open: whether all were. A line through a corner passes
/// through the squares it leaves and enters alone, never the two beside them.
fn squares_crossed(
    from: (f64, f64),
    to: (f64, f64),
    mut open: impl FnMut(i64, i64) -> bool,
) -> bool {
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    let length = (dx * dx + dy * dy).sqrt();
    if length < ON_LATTICE {
        return true;
    }
    // Where the line starts and ends on a lattice line, the square it runs into or out of.
    let inside = |at: f64, heading: f64| {
        if (at - at.round()).abs() < ON_LATTICE {
            at.round() as i64 - i64::from(heading < 0.0)
        } else {
            at.floor() as i64
        }
    };
    let (mut x, mut y) = (inside(from.0, dx), inside(from.1, dy));
    let (last_x, last_y) = (inside(to.0, -dx), inside(to.1, -dy));
    let (step_x, step_y) = (dx.signum() as i64, dy.signum() as i64);
    let next = |at: f64, cell: i64, heading: f64| {
        if heading > 0.0 {
            ((cell + 1) as f64 - at) / heading
        } else if heading < 0.0 {
            (cell as f64 - at) / heading
        } else {
            f64::INFINITY
        }
    };
    let (mut next_x, mut next_y) = (next(from.0, x, dx), next(from.1, y, dy));
    let (turn_x, turn_y) = (
        if dx == 0.0 {
            f64::INFINITY
        } else {
            1.0 / dx.abs()
        },
        if dy == 0.0 {
            f64::INFINITY
        } else {
            1.0 / dy.abs()
        },
    );
    let corner = ON_LATTICE / length;
    loop {
        if !open(x, y) {
            return false;
        }
        if (x == last_x && y == last_y) || (next_x > 1.0 && next_y > 1.0) {
            return true;
        }
        if (next_x - next_y).abs() < corner {
            x += step_x;
            y += step_y;
            next_x += turn_x;
            next_y += turn_y;
        } else if next_x < next_y {
            x += step_x;
            next_x += turn_x;
        } else {
            y += step_y;
            next_y += turn_y;
        }
    }
}

/// The corners of the shortest way from `start` to `end` through `gates` in turn, both ends among
/// them, in cells: the way pulled taut within the blocks and the squares between them, turning
/// only at the ends of the stretches it squeezes by.
fn pulled(start: (f64, f64), gates: &[Gate], end: (f64, f64)) -> Vec<(f64, f64)> {
    let mut doors: Vec<[(f64, f64); 2]> = Vec::with_capacity(gates.len() * 2 + 2);
    doors.push([start, start]);
    for gate in gates {
        doors.push(gate.ends(gate.near));
        doors.push(gate.ends(gate.far));
    }
    doors.push([end, end]);
    // How far `c` lies to the left of the line from `a` through `b`.
    let turn = |a: (f64, f64), b: (f64, f64), c: (f64, f64)| {
        (b.0 - a.0) * (c.1 - a.1) - (b.1 - a.1) * (c.0 - a.0)
    };
    let mut corners = vec![start];
    let turn_at = |corners: &mut Vec<(f64, f64)>, corner: (f64, f64)| {
        if corners.last() != Some(&corner) {
            corners.push(corner);
        }
    };
    // The way so far ends at the apex, and goes on between the lines from it through the
    // narrowest left and right ends seen since.
    let (mut apex, mut left, mut right) = (start, start, start);
    let (mut left_at, mut right_at) = (0, 0);
    let mut at = 1;
    while at < doors.len() {
        let [next_left, next_right] = doors[at];
        if turn(apex, right, next_right) >= 0.0 {
            if apex == right || turn(apex, left, next_right) < 0.0 {
                (right, right_at) = (next_right, at);
            } else {
                // The right side crossed over the left: the way turns at the left end.
                turn_at(&mut corners, left);
                apex = left;
                (right, right_at) = (left, left_at);
                at = left_at + 1;
                continue;
            }
        }
        if turn(apex, left, next_left) <= 0.0 {
            if apex == left || turn(apex, right, next_left) > 0.0 {
                (left, left_at) = (next_left, at);
            } else {
                turn_at(&mut corners, right);
                apex = right;
                (left, left_at) = (right, right_at);
                at = right_at + 1;
                continue;
            }
        }
        at += 1;
    }
    turn_at(&mut corners, end);
    corners
}

/// The chunks `ring` chunks from `home`, as a square ring round it. A point any distance off has a
/// home at most at the end of the numbers chunks go by, past which there are none.
fn ring_of(home: WalkChunkAt, ring: i32) -> Vec<WalkChunkAt> {
    if ring == 0 {
        return vec![home];
    }
    let rows = (-ring..=ring).flat_map(|along| [(along, -ring), (along, ring)]);
    let columns = (1 - ring..ring).flat_map(|along| [(-ring, along), (ring, along)]);
    rows.chain(columns)
        .filter_map(|(column, row)| {
            Some(WalkChunkAt {
                column: home.column.checked_add(column)?,
                row: home.row.checked_add(row)?,
            })
        })
        .collect()
}

fn bit(words: &[u64], index: usize) -> bool {
    words[index / 64] & (1 << (index % 64)) != 0
}

/// The clear points of row `row` of `bits` among the columns `across`, a bit a column.
fn row_among(bits: &[u64; WORDS], row: usize, across: (usize, usize)) -> u128 {
    let whole = u128::from(bits[row * 2]) | u128::from(bits[row * 2 + 1]) << 64;
    whole & (u128::MAX >> (127 - across.1)) & (u128::MAX << across.0)
}

/// Which aligned squares of the clear points `bits` are free, a level at a time from two points a
/// side: a square is free when the four it is made of are.
fn free_blocks(bits: &[u64; WORDS]) -> Box<[u64; BLOCK_WORDS]> {
    let mut blocks = Box::new([0u64; BLOCK_WORDS]);
    for level in 1..LEVELS {
        let side = SIDE as usize >> level;
        let (before, below) = (
            block_words_before(level),
            block_words_before(level.saturating_sub(1)),
        );
        for y in 0..side {
            for x in 0..side {
                let finer = |x: usize, y: usize| {
                    let index = y * side * 2 + x;
                    if level == 1 {
                        bit(&bits[..], index)
                    } else {
                        bit(&blocks[below..before], index)
                    }
                };
                if finer(2 * x, 2 * y)
                    && finer(2 * x + 1, 2 * y)
                    && finer(2 * x, 2 * y + 1)
                    && finer(2 * x + 1, 2 * y + 1)
                {
                    let index = y * side + x;
                    blocks[before + index / 64] |= 1 << (index % 64);
                }
            }
        }
    }
    blocks
}

/// The pieces the clear points of `bits` fall into: the piece of each point, where there is more
/// than one, and each piece's reach. Points beside each other along a lattice line are of one
/// piece.
fn pieces(first: Node, bits: &[u64; WORDS]) -> (Option<Box<[u16]>>, Vec<PieceReach>) {
    const NONE: u16 = u16::MAX;
    let side = SIDE as usize;
    let clear = |index: usize| bits[index / 64] & (1 << (index % 64)) != 0;
    let mut labels = vec![NONE; side * side].into_boxed_slice();
    let mut reaches = Vec::new();
    let mut stack = Vec::new();
    for start in 0..side * side {
        if !clear(start) || labels[start] != NONE {
            continue;
        }
        let piece = reaches.len() as u16;
        let (mut low, mut high) = ((usize::MAX, usize::MAX), (0, 0));
        labels[start] = piece;
        stack.push(start);
        while let Some(index) = stack.pop() {
            let (x, y) = (index % side, index / side);
            low = (low.0.min(x), low.1.min(y));
            high = (high.0.max(x), high.1.max(y));
            let mut visit = |next: usize| {
                if clear(next) && labels[next] == NONE {
                    labels[next] = piece;
                    stack.push(next);
                }
            };
            if x > 0 {
                visit(index - 1);
            }
            if x + 1 < side {
                visit(index + 1);
            }
            if y > 0 {
                visit(index - side);
            }
            if y + 1 < side {
                visit(index + side);
            }
        }
        reaches.push(PieceReach {
            low: Node {
                x: first.x + low.0 as i64,
                y: first.y + low.1 as i64,
            },
            high: Node {
                x: first.x + high.0 as i64,
                y: first.y + high.1 as i64,
            },
        });
    }
    ((reaches.len() > 1).then_some(labels), reaches)
}

/// Whether `at` lies within `reach` of `rect`, or within it.
fn within_reach(rect: Rect<Meters>, at: Pos<Meters>, reach: f64) -> bool {
    at.x >= rect.min_x() - reach
        && at.x <= rect.max_x() + reach
        && at.y >= rect.min_y() - reach
        && at.y <= rect.max_y() + reach
}

/// How far `at` lies from `rect`: nothing within it.
fn distance_to_rect(rect: Rect<Meters>, at: Pos<Meters>) -> f64 {
    let dx = (rect.min_x() - at.x).max(at.x - rect.max_x()).max(0.0);
    let dy = (rect.min_y() - at.y).max(at.y - rect.max_y()).max(0.0);
    (dx * dx + dy * dy).sqrt()
}

fn distance_to_segment(a: Pos<Meters>, b: Pos<Meters>, point: Pos<Meters>) -> f64 {
    nearest_on(a, b, point).distance(point).0
}
