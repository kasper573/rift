//! Where an area's bodies go: a field for each way of going (the ground and the air, each for
//! everyone and for the wild, and the liquid deep enough for each draught), built a chunk at a time
//! from the area's ground and what stands on it, when a question first reaches the chunk. An area
//! as wide as a continent costs what was asked of it lately, and what someone holds of it.

use std::sync::Arc;

use rayon::prelude::*;

use super::carve::Carvings;
use super::prop::PropPlacement;
use super::scenery::expand::SceneryChunk;
use super::terrain::TerrainId;
use super::{Area, Obstacle};
use crate::core::aged::{Aged, AgedHold};
use crate::core::audio::playback::SfxId;
use crate::core::content::Content;
use crate::core::ground::{TILE_SIDE, TileKey, UpperFloor};
use crate::core::math::{Offset, Pos, Rect, Rng, Size};
use crate::core::units::{
    Bytes, CellPos, Degrees, GridDims, GridSize, GroundCell, MeterPos, MeterSize, Meters, Storey,
};
use crate::systems::liquid::Footing;
use crate::systems::movement::field::{
    BlockedOutline, CELL, WALK_FIELD_AGES, WalkBlocking, WalkChunk, WalkChunkAt, WalkChunkSource,
    WalkDeck, WalkField, WalkFieldReach,
};

/// What a terrain is underfoot: whether actors walk on it, and what a step on it sounds like.
#[derive(Clone, Debug)]
pub struct Underfoot {
    pub walkable: bool,
    pub footstep: SfxId,
}

/// One way of going about an area, each with a field of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WalkLayer {
    /// The ground: it blocks where it is painted mostly with a terrain that blocks, where it is
    /// steeper than the area's `max_slope`, where its liquid is too deep to wade and under every
    /// prop's footprint, an object's look standing as a prop does. A safe zone keeps the wild
    /// out of it.
    Ground { wild: bool },
    /// The air, which knows only the area's edge and, for the wild, the safe zones.
    Air { wild: bool },
    /// The liquid at least as deep as the draught at this place among the area's, whatever lies
    /// under it, less every prop's footprint.
    Liquid { draught: usize },
    /// The floors of a storey over the ground, less its walls, the wells in its floors, the
    /// steps that rise from it and the footprint of every prop that stands on it. Nobody walks
    /// off the edge of a floor, and a safe zone keeps the wild out of it.
    Upper { storey: Storey, wild: bool },
}

/// The fields of an area, as far as they were asked about lately.
pub struct WalkFields {
    chunks: Arc<Aged<(WalkLayer, WalkChunkAt), WalkChunk>>,
    /// The liquid each floating field is laid over, at the shallowest.
    draughts: Vec<Meters>,
}

impl WalkFields {
    /// The fields of an area nothing was asked of yet, with one to float on for each of
    /// `draughts`.
    pub(super) fn empty(draughts: Vec<Meters>) -> WalkFields {
        WalkFields {
            chunks: Aged::new(&WALK_FIELD_AGES),
            draughts,
        }
    }

    /// What the fields keep in memory now.
    pub(super) fn held(&self) -> WalksHeld {
        WalksHeld {
            chunks: self.chunks.len(),
            bytes: self.chunks.bytes(),
            held: self.chunks.held(),
        }
    }
}

/// What an area's fields keep in memory: how many chunks, the bytes they take, and how many
/// chunks someone holds, which stay however long nobody asks about them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WalksHeld {
    pub chunks: usize,
    pub bytes: Bytes,
    pub held: usize,
}

/// One of an area's fields, to ask where its bodies go.
#[derive(Clone, Copy)]
pub struct AreaWalk<'a> {
    area: &'a Area,
    layer: WalkLayer,
}

impl WalkChunkSource for AreaWalk<'_> {
    fn chunk(&self, at: WalkChunkAt) -> Arc<WalkChunk> {
        let layer = self.settled(at);
        let chunks = &self.area.fields.chunks;
        if let Some(chunk) = chunks.get((layer, at)) {
            return chunk;
        }
        let chunk = Arc::new(WalkChunk::build(
            at,
            blocking(self.area, layer, at),
            self.area.bodies.radius,
        ));
        chunks.insert((layer, at), chunk.clone());
        chunk
    }
}

impl<'a> AreaWalk<'a> {
    pub(super) fn of(area: &'a Area, layer: WalkLayer) -> AreaWalk<'a> {
        AreaWalk { area, layer }
    }

    /// Whether a body stands at `at`, with a way on from there.
    pub fn walkable(&self, at: Pos<Meters>) -> bool {
        self.field().walkable(at)
    }

    /// Whether a walk no longer than the game lets one be leads from `from` to `to`, give or take
    /// how it winds.
    pub fn connects(&self, from: Pos<Meters>, to: Pos<Meters>) -> bool {
        self.field().connects(from, to, self.window(from, to))
    }

    /// The corners of a short walk from `from` to `to`, `to` last, or none when no walk the game
    /// lets one be leads there. Each corner is a point to walk straight to from the one before.
    pub fn route(&self, from: Pos<Meters>, to: Pos<Meters>) -> Option<Vec<Pos<Meters>>> {
        self.field().route(from, to, self.window(from, to))
    }

    /// As [`AreaWalk::connects`], of a walk that keeps within `within`, however long it is.
    pub fn connects_within(
        &self,
        from: Pos<Meters>,
        to: Pos<Meters>,
        within: Rect<Meters>,
    ) -> bool {
        self.field().connects(from, to, within)
    }

    /// As [`AreaWalk::route`], of a walk that keeps within `within`, however long it is.
    pub fn route_within(
        &self,
        from: Pos<Meters>,
        to: Pos<Meters>,
        within: Rect<Meters>,
    ) -> Option<Vec<Pos<Meters>>> {
        self.field().route(from, to, within)
    }

    /// The point a body stands at nearest `at`, within a tile of it: `at` itself where one stands
    /// there.
    pub fn nearest(&self, at: Pos<Meters>) -> Option<Pos<Meters>> {
        self.field().nearest(at, TILE_SIDE)
    }

    /// The nearest point a body stands at that `fits`, searched along rings `step` apart around
    /// `at` within a tile of it, so a body of radius `step / 2` finds a place that fits between
    /// those already taken.
    pub fn nearest_where(
        &self,
        at: Pos<Meters>,
        step: Meters,
        fits: impl Fn(Pos<Meters>) -> bool,
    ) -> Option<Pos<Meters>> {
        self.field().nearest_where(at, step, TILE_SIDE, fits)
    }

    /// A point within `bounds` a body stands at that `fits`, each spot as likely as any other of
    /// the same size; none where the draws keep missing.
    pub fn random_point_within(
        &self,
        rng: &mut Rng,
        bounds: Rect<Meters>,
        fits: impl Fn(Pos<Meters>) -> bool,
    ) -> Option<Pos<Meters>> {
        self.field().random_point_within(rng, bounds, fits)
    }

    /// A point within `bounds` that `fits` and that a walk leads to from `from` without straying
    /// far from the two, drawn as [`AreaWalk::random_point_within`] draws.
    pub fn random_reachable(
        &self,
        rng: &mut Rng,
        from: Pos<Meters>,
        bounds: Rect<Meters>,
        fits: impl Fn(Pos<Meters>) -> bool,
    ) -> Option<Pos<Meters>> {
        let reached = self.reach_around(from, bounds);
        self.random_point_within(rng, bounds, |at| fits(at) && reached.holds(self, at))
    }

    /// A point anywhere in the area a body stands at that `fits`, drawn as
    /// [`AreaWalk::random_point_within`] draws.
    pub fn random_point(
        &self,
        rng: &mut Rng,
        fits: impl Fn(Pos<Meters>) -> bool,
    ) -> Option<Pos<Meters>> {
        self.random_point_within(rng, self.area.size.bounds(), fits)
    }

    /// Whether a body stands anywhere within `bounds`.
    pub fn covers(&self, bounds: Rect<Meters>) -> bool {
        self.field().covers(bounds)
    }

    /// A point within `bounds` that a body stands on, where there is one.
    pub fn ground_within(&self, bounds: Rect<Meters>) -> Option<Pos<Meters>> {
        self.field().ground_within(bounds)
    }

    /// The ground a walk from `from` leads over without leaving `window`, or as much of it as
    /// was gone over before the walk was found to lead out.
    pub fn reach(&self, from: Pos<Meters>, window: Rect<Meters>) -> WalkReach {
        WalkReach(self.field().reach(from, window))
    }

    /// All the ground a walk from `from` leads over without straying far from it and `around`:
    /// what to ask whether a walk leads to each of many places near one another.
    pub fn reach_around(&self, from: Pos<Meters>, around: Rect<Meters>) -> WalkReach {
        let window = Rect::from_points([from, around.min(), around.max()])
            .inflate(WalkChunkAt::SIDE.0, WalkChunkAt::SIDE.0);
        WalkReach(self.field().reach_within(from, window))
    }

    /// Which lattice points of the chunk at `at` bodies stand on, as [`WalkField::clear_points`]
    /// tells them.
    pub fn clear_points(&self, at: WalkChunkAt) -> Vec<bool> {
        self.field().clear_points(at)
    }

    /// Holds the field over `rect` at hand, worked out on every core where it isn't, through
    /// every age for as long as what this hands back lives, so questions about it never wait
    /// for it.
    pub fn hold(&self, rect: Rect<Meters>) -> AgedHold {
        let chunks: Vec<WalkChunkAt> = WalkChunkAt::within(rect).collect();
        let keys = chunks.iter().map(|&at| (self.settled(at), at));
        let hold = self.area.fields.chunks.hold(keys);
        chunks.par_iter().for_each(|at| {
            self.chunk(*at);
        });
        hold
    }

    fn field(&self) -> WalkField<'_, AreaWalk<'a>> {
        WalkField::of(self)
    }

    /// The ground a walk between `from` and `to` no longer than the game lets one be keeps
    /// within: no such walk strays farther from the two than half of what it has to spare.
    fn window(&self, from: Pos<Meters>, to: Pos<Meters>) -> Rect<Meters> {
        let spare = (self.area.walk_cap.0 - from.distance(to).0).max(0.0) / 2.0 + CELL.0;
        Rect::from_points([from, to]).inflate(spare, spare)
    }

    /// The layer whose chunk at `at` this layer's is: the wild's is everyone's wherever no safe
    /// zone reaches it.
    fn settled(&self, at: WalkChunkAt) -> WalkLayer {
        let near = near(self.area, at);
        let zoned = || {
            self.area
                .safe
                .iter()
                .any(|ground| ground.bounds.intersects(&near))
        };
        match self.layer {
            WalkLayer::Ground { wild: true } if !zoned() => WalkLayer::Ground { wild: false },
            WalkLayer::Air { wild: true } if !zoned() => WalkLayer::Air { wild: false },
            WalkLayer::Upper { storey, wild: true } if !zoned() => WalkLayer::Upper {
                storey,
                wild: false,
            },
            layer => layer,
        }
    }
}

/// The ground a walk leads over from where it set out, as [`AreaWalk::reach`] finds it, to ask of
/// the field it was found on.
pub struct WalkReach(WalkFieldReach);

impl WalkReach {
    /// Whether the walk leads out of the window it was held to.
    pub fn leaves(&self) -> bool {
        self.0.leaves()
    }

    /// Whether the walk was found to lead to `at`.
    pub fn holds(&self, walk: &AreaWalk, at: Pos<Meters>) -> bool {
        self.0.holds(&walk.field(), at)
    }

    /// Whether the walk was found to lead to anything within `bounds`.
    pub fn touches(&self, walk: &AreaWalk, bounds: Rect<Meters>) -> bool {
        self.0.touches(&walk.field(), bounds)
    }

    /// Which lattice points of the chunk at `at` the walk was found to lead to, as
    /// [`AreaWalk::clear_points`] lays them out.
    pub fn points(&self, walk: &AreaWalk, at: WalkChunkAt) -> Vec<bool> {
        self.0.points(&walk.field(), at)
    }
}

/// What a check asks of an area's ground.
#[derive(Clone, Copy, Debug)]
pub enum WalkQuestion {
    /// Whether everyone walks at the point.
    Walkable(Pos<Meters>),
    /// Whether some ground within the bounds is walked: by the wild, or by everyone.
    Covers { bounds: Rect<Meters>, wild: bool },
    /// Whether liquid stands somewhere within the bounds, clear of every prop. Asked only of an
    /// area that spawns on liquid.
    Wet(Rect<Meters>),
}

impl WalkQuestion {
    /// The ground the question is about.
    pub(super) fn bounds(&self) -> Rect<Meters> {
        match *self {
            WalkQuestion::Walkable(at) => Rect::new(at, Size::zero()),
            WalkQuestion::Covers { bounds, .. } | WalkQuestion::Wet(bounds) => bounds,
        }
    }
}

/// The answers to `questions` about `area`, in their order, each worked out on a core of its own.
pub(super) fn answer(area: &Area, questions: &[WalkQuestion]) -> Vec<bool> {
    questions
        .par_iter()
        .map(|question| match *question {
            WalkQuestion::Walkable(at) => area.walk().walkable(at),
            WalkQuestion::Covers { bounds, wild } => area.walk_for(wild, false).covers(bounds),
            WalkQuestion::Wet(bounds) => area
                .standing_liquid()
                .is_some_and(|liquid| liquid.covers(bounds)),
        })
        .collect()
}

/// The least liquid there is: any at all. What an area spawns on liquid lies wherever it stands.
pub(super) const ANY_LIQUID: Meters = Meters(0.0);

/// The draughts `area_modules` and the game's mounts have an area keep a field of liquid for, the
/// shallowest first: every mount's, and any liquid at all where something is spawned on it.
pub(super) fn draughts(content: &Content, area_modules: &[super::Flattened]) -> Vec<Meters> {
    let mut draughts = crate::systems::mount::draughts(content);
    let spawns_afloat = area_modules.iter().any(|placed| match &placed.module {
        super::LaidModule::Spawner(spawner) => spawner.afloat(),
        super::LaidModule::Population(lives) => lives.population.afloat(),
        _ => false,
    });
    if spawns_afloat && !draughts.contains(&ANY_LIQUID) {
        draughts.insert(0, ANY_LIQUID);
    }
    draughts
}

/// The field whatever draws `draught` of liquid floats on in `area`: none for a draught the area
/// keeps no field for.
pub(super) fn liquid(area: &Area, draught: Meters) -> Option<AreaWalk<'_>> {
    let place = area
        .fields
        .draughts
        .iter()
        .position(|held| *held == draught)?;
    Some(AreaWalk::of(area, WalkLayer::Liquid { draught: place }))
}

/// What each of `terrains` is underfoot, by its index in the area.
pub(super) fn underfoot(content: &Content, terrains: &[TerrainId]) -> Vec<Underfoot> {
    terrains
        .iter()
        .map(|terrain| {
            let def = terrain.get(content);
            Underfoot {
                walkable: !def.blocks,
                footstep: def.footstep,
            }
        })
        .collect()
}

/// Every part of every prop's footprint, where one blocks the ground, less what the gates set into
/// a wall open through it; each prop with its place among the area's prop sources, if it has one.
pub(super) fn footprints<'a>(
    content: &Content,
    props: impl Iterator<Item = (Option<u32>, &'a PropPlacement)>,
    carvings: &Carvings,
) -> Vec<Obstacle> {
    props
        .flat_map(|(source, placed)| {
            let def = placed.prop.get(content);
            let outlines = def.footprint.outlines(placed.at, placed.yaw, placed.scale);
            match source {
                Some(source) => carvings.opened(source, outlines),
                None => outlines,
            }
            .into_iter()
            .map(|outline| Obstacle {
                outline,
                placed: placed.clone(),
            })
        })
        .collect()
}

/// The ground whatever blocks a point of the chunk at `at` lies within: the chunk, and as far
/// round it as a body reaches and a point of the chunk is from the lattice point that joins it.
fn near(area: &Area, at: WalkChunkAt) -> Rect<Meters> {
    let reach = area.bodies.radius.0 + CELL.0;
    at.rect().inflate(reach, reach)
}

/// What keeps bodies going by `layer` off the chunk at `at` of `area`.
fn blocking(area: &Area, layer: WalkLayer, at: WalkChunkAt) -> WalkBlocking {
    let near = near(area, at);
    let bounds = area.size.bounds();
    let safe = || {
        area.safe
            .iter()
            .filter(|ground| ground.bounds.intersects(&near))
            .map(|ground| BlockedOutline::new(ground.outline.clone()))
    };
    let (patches, mut outlines) = match layer {
        WalkLayer::Air { .. } => (Vec::new(), Vec::new()),
        WalkLayer::Ground { .. } => (
            unwalked(area, near),
            taken_within(area, near, Storey::GROUND),
        ),
        WalkLayer::Liquid { draught } => (
            shallow(area, near, area.fields.draughts[draught]),
            taken_within(area, near, Storey::GROUND),
        ),
        WalkLayer::Upper { storey, .. } => (Vec::new(), taken_within(area, near, storey)),
    };
    if matches!(
        layer,
        WalkLayer::Ground { wild: true }
            | WalkLayer::Air { wild: true }
            | WalkLayer::Upper { wild: true, .. }
    ) {
        outlines.extend(safe());
    }
    let decks = match layer {
        WalkLayer::Ground { .. } => area
            .stood_on
            .decks_within(near)
            .map(|(index, deck)| WalkDeck::new(deck.outline.clone(), area.rails_of(index).to_vec()))
            .collect(),
        WalkLayer::Air { .. } | WalkLayer::Liquid { .. } | WalkLayer::Upper { .. } => Vec::new(),
    };
    let (floors, rails) = match layer {
        WalkLayer::Upper { storey, .. } => {
            let laid: Vec<(usize, &UpperFloor)> = area
                .stood_on
                .floors_among(near)
                .filter(|(_, floor)| floor.storey == storey)
                .collect();
            (
                Some(
                    laid.iter()
                        .map(|(_, floor)| BlockedOutline::new(floor.outline.clone()))
                        .collect(),
                ),
                laid.iter()
                    .flat_map(|(index, _)| area.storeys.rails_of(*index).iter().copied())
                    .collect(),
            )
        }
        _ => (None, Vec::new()),
    };
    WalkBlocking {
        bounds: (!bounds.contains_rect(&near)).then_some(bounds),
        patches,
        outlines,
        decks,
        floors,
        rails,
    }
}

/// The stretches of the edge of the deck at `deck` among those `area` lays that no body
/// crosses: wherever what lies beside the deck lies more than a step higher or lower than it,
/// or is ground nobody walks.
pub(super) fn rails(area: &Area, deck: usize) -> Vec<[Pos<Meters>; 2]> {
    let Some(laid) = area.stood_on.decks().nth(deck) else {
        return Vec::new();
    };
    let spacing = TileKey::spacing(0).0;
    let step = spacing * f64::from(area.max_slope.0).to_radians().tan();
    let bounds = area.size.bounds();
    let count = laid.outline.len();
    let turns: f64 = (0..count)
        .map(|at| {
            laid.outline[at]
                .to_vector()
                .cross(laid.outline[(at + 1) % count].to_vector())
        })
        .sum();
    let crossed = |on: Pos<Meters>, beside: Pos<Meters>| {
        let height = laid.height_at(on).0;
        match area.stood_on.deck_at(beside) {
            Some((other, _)) if other == deck => true,
            Some((_, other)) => (other.height_at(beside).0 - height).abs() <= step,
            None => {
                let stood = area
                    .stood_on
                    .under_decks(&area.heights, &area.liquid, beside)
                    .0;
                bounds.contains(beside)
                    && (stood - height).abs() <= step
                    && !unwalked_at(area, beside)
            }
        }
    };
    let mut rails: Vec<[Pos<Meters>; 2]> = Vec::new();
    for at in 0..count {
        let (from, to) = (laid.outline[at], laid.outline[(at + 1) % count]);
        let run = from.distance_to(to);
        if run <= 0.0 {
            continue;
        }
        let way = (to - from) / run;
        // Round to the left the outside of an edge lies to its right.
        let out = Offset::new(way.y, -way.x) * turns.signum();
        let steps = (run / CELL.0).ceil().max(1.0) as usize;
        let mut open: Option<Pos<Meters>> = None;
        for step in 0..steps {
            let (start, end) = (
                from + way * (run * step as f64 / steps as f64),
                from + way * (run * (step + 1) as f64 / steps as f64),
            );
            let middle = start.lerp(end, 0.5);
            if crossed(middle, middle + out * spacing) {
                rails.extend(open.take().map(|began| [began, start]));
            } else {
                open.get_or_insert(start);
            }
        }
        rails.extend(open.map(|began| [began, to]));
    }
    rails
}

/// The outlines within `reach` no body of `storey` stands within. On the ground's storey: the
/// ground the props standing there take up, those placed and scattered and those the terrains'
/// stands grow there, and the ground the walls of the area's scene stand on. On a storey over
/// it: what the props placed on it take up, its walls, the wells in its floors and the steps
/// that rise from it.
fn taken_within(area: &Area, reach: Rect<Meters>, storey: Storey) -> Vec<BlockedOutline> {
    let placed = area
        .footprints_within(reach)
        .into_iter()
        .filter(|footprint| area.storey_of(&footprint.placed) == storey)
        .map(|footprint| footprint.outline);
    if !storey.is_ground() {
        return placed
            .chain(area.storeys.blocks_within(storey, reach).cloned())
            .map(BlockedOutline::new)
            .collect();
    }
    let grown = SceneryChunk::within(area.size.bounds(), reach)
        .iter()
        .map(|chunk| area.grown_in(chunk));
    placed
        .chain(area.blocks_within(reach).cloned())
        .chain(grown.flat_map(|grown| {
            let outlines = grown.iter().map(|grown| &grown.placed);
            outlines
                .flat_map(|placed| area.stands.outlines_of(placed))
                .collect::<Vec<_>>()
        }))
        .map(BlockedOutline::new)
        .collect()
}

/// The metre cells of `area` reaching into `rect`: the first, and how many across and down.
fn cells_within(area: &Area, rect: Rect<Meters>) -> Option<(CellPos, GridSize)> {
    let grid = area.size.grid();
    let span = |low: f64, high: f64, cells: u32| {
        let first = (low + 0.5).floor().max(0.0) as i64;
        let last = ((high + 0.5).floor() as i64).min(i64::from(cells) - 1);
        (first <= last).then_some((first as i32, (last - first + 1) as u32))
    };
    let (x, width) = span(rect.min_x(), rect.max_x(), grid.width)?;
    let (y, height) = span(rect.min_y(), rect.max_y(), grid.height)?;
    Some((CellPos::new(x, y), GridSize::new(width, height)))
}

/// The patches of ground within `rect` nobody walks: terrain that doesn't walk, ground steeper
/// than the area allows, and ground under liquid too deep to wade or that nobody enters on foot.
/// A liquid walked on as ground is carries anyone, whatever lies under it, and so does a deck.
fn unwalked(area: &Area, rect: Rect<Meters>) -> Vec<Rect<Meters>> {
    let Some((origin, dims)) = cells_within(area, rect) else {
        return Vec::new();
    };
    // Ground nothing read yet is read from a file each of its liquid, paint and heights: on a
    // core each, a chunk asked about for the first time waits for the slowest of them alone.
    let (liquids, (terrains, slopes)) = rayon::join(
        || liquids_in(area, origin, dims),
        || {
            rayon::join(
                || area.laid().dominant_in(origin, dims),
                || area.heights.steepest_in(origin, dims),
            )
        },
    );
    let cells = barred(area, liquids, terrains, slopes);
    patches(origin, dims, &under_no_deck(area, origin, dims, cells))
}

/// Whether nobody walks the ground at `at`, as [`unwalked`] tells it. Read on the thread that
/// asks: a deck's rails are worked out under a lock, and a rayon thread waiting on work it
/// handed out takes up other work meanwhile, which may want the lock the thread itself holds.
fn unwalked_at(area: &Area, at: Pos<Meters>) -> bool {
    let Some((origin, dims)) = cells_within(area, Rect::new(at, Size::zero())) else {
        return false;
    };
    let cells = barred(
        area,
        liquids_in(area, origin, dims),
        area.laid().dominant_in(origin, dims),
        area.heights.steepest_in(origin, dims),
    );
    under_no_deck(area, origin, dims, cells).contains(&true)
}

/// How steep the ground of each metre cell reaching into `rect` is where it is too steep for
/// anyone to climb, as [`unwalked`] tells it: ground a deck or a liquid walked on carries bodies
/// over is not told.
pub(super) fn too_steep(area: &Area, rect: Rect<Meters>) -> Vec<(CellPos, Degrees)> {
    let Some((origin, dims)) = cells_within(area, rect) else {
        return Vec::new();
    };
    let slopes = area.heights.steepest_in(origin, dims);
    if slopes.iter().all(|slope| *slope <= area.max_slope) {
        return Vec::new();
    }
    let liquids = liquids_in(area, origin, dims);
    let steep = slopes.iter().enumerate().map(|(index, slope)| {
        *slope > area.max_slope
            && !matches!(footing_on(area, &liquids, index), Some((Footing::Solid, _)))
    });
    let steep = under_no_deck(area, origin, dims, steep.collect());
    (dims.cells().zip(slopes).zip(steep))
        .filter(|(_, steep)| *steep)
        .map(|((cell, slope), _)| (origin + cell.to_vector(), slope))
        .collect()
}

type LiquidsIn = Option<(Vec<Meters>, Vec<u8>)>;

fn liquids_in(area: &Area, origin: CellPos, dims: GridSize) -> LiquidsIn {
    (!area.liquid.is_dry()).then(|| {
        (
            area.liquid.depths_in(&area.heights, origin, dims),
            area.liquid_map.dominant_in(origin, dims),
        )
    })
}

/// How bodies go in the liquid over the cell at `index` of those `liquids` was read for, and how
/// deep it stands there: none where the cell lies dry.
fn footing_on(area: &Area, liquids: &LiquidsIn, index: usize) -> Option<(Footing, Meters)> {
    let (depths, lying) = liquids.as_ref()?;
    let depth = depths[index];
    (depth.0 > 0.0).then(|| (area.afoot_in(lying[index]).footing, depth))
}

fn barred(area: &Area, liquids: LiquidsIn, terrains: Vec<u8>, slopes: Vec<Degrees>) -> Vec<bool> {
    terrains
        .into_iter()
        .zip(slopes)
        .enumerate()
        .map(
            |(index, (terrain, slope))| match footing_on(area, &liquids, index) {
                Some((Footing::Solid, _)) => false,
                Some((footing, depth)) if footing.bars(depth) => true,
                _ => !area.underfoot_of(terrain).walkable || slope > area.max_slope,
            },
        )
        .collect()
}

/// `blocked`, the cells of the `size` from `origin` nobody walks, less those a deck lies over
/// the middle of: what lies under a deck keeps nobody off it.
fn under_no_deck(
    area: &Area,
    origin: CellPos,
    size: GridSize,
    mut blocked: Vec<bool>,
) -> Vec<bool> {
    let over = Rect::from_points([
        origin.bounds().min(),
        (origin + CellPos::new(size.width as i32 - 1, size.height as i32 - 1).to_vector())
            .bounds()
            .max(),
    ]);
    if area.stood_on.decks_within(over).next().is_none() {
        return blocked;
    }
    let width = size.width as usize;
    for (index, blocked) in blocked
        .iter_mut()
        .enumerate()
        .filter(|(_, blocked)| **blocked)
    {
        let cell =
            origin + CellPos::new((index % width) as i32, (index / width) as i32).to_vector();
        let middle = cell.bounds().center();
        *blocked = area.stood_on.deck_at(middle).is_none() && !meets_a_deck(area, middle);
    }
    blocked
}

/// Whether `at` lies on the edge of a deck where the deck meets the ground, within a step of
/// it: the ground a body crosses onto the deck by, whatever lies under the deck beside it.
fn meets_a_deck(area: &Area, at: Pos<Meters>) -> bool {
    let step = TileKey::spacing(0).0 * f64::from(area.max_slope.0).to_radians().tan();
    let ground = area.heights.height_at(at).0;
    area.stood_on
        .decks_within(Rect::new(at, Size::zero()).inflate(ON_AN_EDGE, ON_AN_EDGE))
        .any(|(_, deck)| {
            let count = deck.outline.len();
            let on_edge = (0..count).any(|side| {
                let (from, to) = (deck.outline[side], deck.outline[(side + 1) % count]);
                let run = to - from;
                let along =
                    ((at - from).dot(run) / run.square_length().max(f64::EPSILON)).clamp(0.0, 1.0);
                (from + run * along).distance_to(at) <= ON_AN_EDGE
            });
            on_edge && (deck.height_at(at).0 - ground).abs() <= step
        })
}

/// How near a deck's outline, in metres, a point lies on its edge.
const ON_AN_EDGE: f64 = 1e-6;

/// The patches of ground within `rect` whose liquid stands shallower than `draught`, or not at
/// all, or floats nothing.
fn shallow(area: &Area, rect: Rect<Meters>, draught: Meters) -> Vec<Rect<Meters>> {
    let Some((origin, dims)) = cells_within(area, rect) else {
        return Vec::new();
    };
    let lying = area.liquid_map.dominant_in(origin, dims);
    let cells: Vec<bool> = area
        .liquid
        .depths_in(&area.heights, origin, dims)
        .into_iter()
        .zip(lying)
        .map(|(depth, lying)| {
            depth <= Meters(0.0) || depth < draught || !area.afoot_in(lying).floats
        })
        .collect();
    patches(origin, dims, &cells)
}

/// The blocked cells of the `size` cells from `origin` as rectangles: each row's runs, and runs
/// alike on consecutive rows joined.
fn patches(origin: CellPos, size: GridSize, blocked: &[bool]) -> Vec<Rect<Meters>> {
    let (width, height) = (size.width as usize, size.height as usize);
    let mut patches: Vec<Rect<Meters>> = Vec::new();
    for y in 0..height {
        let mut x = 0;
        while x < width {
            if !blocked[y * width + x] {
                x += 1;
                continue;
            }
            let start = x;
            while x < width && blocked[y * width + x] {
                x += 1;
            }
            let run = (origin + CellPos::new(start as i32, y as i32).to_vector())
                .bounds()
                .union(&(origin + CellPos::new(x as i32 - 1, y as i32).to_vector()).bounds());
            match patches.iter_mut().find(|patch| {
                patch.min_x() == run.min_x()
                    && patch.max_x() == run.max_x()
                    && patch.max_y() == run.min_y()
            }) {
                Some(above) => *above = above.union(&run),
                None => patches.push(run),
            }
        }
    }
    patches
}
