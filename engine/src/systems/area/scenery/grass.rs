//! The blades an area's covers grow, round where the scenery's sight looks from: every cell of the
//! ground within as far as the view still shows a piece's blades, as much of that as the player's
//! grass setting keeps, sown off the frame from its paint and heights once they have loaded and
//! from what lies over them, grown on the GPU, the nearest first, within the frame's upload
//! budget, and let go once the sight leaves it behind.

use std::sync::Arc;

use bevy::platform::collections::{HashMap, HashSet};
use bevy::prelude::*;
use bevy::tasks::futures::check_ready;

use super::instances::SharedGround;
use super::lids::lids_over;
use super::plan::{KEEP_SHARE, Seen};
use super::{SOWING_GRASS, Shortfall, Streaming, distance_to, ground_loaded};
use crate::core::math::{Rect, Size};
use crate::core::render::video::{GrassQuality, VideoPreferences};
use crate::core::render::world::gpu::grass::{
    GRASS_CELL_PIXELS, GrassArena, GrassCell, GrassChange, GrassChanges, GrassGround,
    GrassPieceKey, GrassPieces, GrassThinning, SownCell,
};
use crate::core::render::world::gpu::upload;
use crate::core::units::Meters;
use crate::core::work::WorkTask;
use crate::core::work::off_frame;

/// What the scenery grows of its covers' blades: the pieces that grow them, what the GPU holds of
/// them, the cells being sown and those sown waiting for room in a frame's budget, the cells grown
/// or sown for ground since changed, and how thickly they were last told to stand.
pub(super) struct Grass {
    pieces: Arc<GrassPieces>,
    /// The pieces no cover has any more: what they grew stands until the ground is drawn otherwise.
    past: HashSet<GrassPieceKey>,
    arena: GrassArena,
    sowing: HashMap<(GrassPieceKey, GrassCell), WorkTask<SownCell>>,
    sown: HashMap<(GrassPieceKey, GrassCell), SownCell>,
    stale: HashSet<(GrassPieceKey, GrassCell)>,
    /// The pieces that came to a ground standing without them, until all they grow over it has.
    came: HashSet<GrassPieceKey>,
    thinning: Option<GrassThinning>,
}

impl Grass {
    /// The grass of `pieces`, growing on the terrain `terrain`.
    pub(super) fn new(world: &mut World, terrain: Entity, pieces: Arc<GrassPieces>) -> Grass {
        if !pieces.is_empty()
            && let Some(mut changes) = world.get_resource_mut::<GrassChanges>()
        {
            changes
                .0
                .push((terrain, GrassChange::Pieces(pieces.clone())));
        }
        Grass {
            pieces,
            past: HashSet::default(),
            arena: GrassArena::default(),
            sowing: HashMap::default(),
            sown: HashMap::default(),
            stale: HashSet::default(),
            came: HashSet::default(),
            thinning: None,
        }
    }

    /// Grows `pieces` in place of those it grew on the terrain `terrain`: the blades of one that is
    /// another now grow anew, standing as they grew until they have, and those of one no longer
    /// among them stand until [`Grass::drop_past`].
    pub(super) fn follow(&mut self, world: &mut World, terrain: Entity, pieces: Arc<GrassPieces>) {
        let before = self.pieces.clone();
        let mut held = (*pieces).clone();
        for (key, piece) in before.iter() {
            held.entry(*key).or_insert_with(|| piece.clone());
        }
        self.past = (held.keys().copied())
            .filter(|key| !pieces.contains_key(key))
            .collect();
        self.sowing
            .retain(|(piece, _), _| pieces.contains_key(piece));
        self.sown.retain(|(piece, _), _| pieces.contains_key(piece));
        self.came.retain(|piece| pieces.contains_key(piece));
        self.came
            .extend(pieces.keys().filter(|piece| !before.contains_key(*piece)));
        self.outdate(|(piece, _)| before.get(&piece) != held.get(&piece));
        self.hold(world, terrain, held);
    }

    /// Lets go of what stands of the pieces no cover has any more.
    pub(super) fn drop_past(&mut self, world: &mut World, terrain: Entity) {
        if self.past.is_empty() {
            return;
        }
        let mut held = (*self.pieces).clone();
        held.retain(|key, _| !self.past.contains(key));
        self.arena.keep(&held);
        self.past.clear();
        self.stale.retain(|(piece, _)| held.contains_key(piece));
        self.hold(world, terrain, held);
    }

    fn hold(&mut self, world: &mut World, terrain: Entity, pieces: GrassPieces) {
        self.pieces = Arc::new(pieces);
        if let Some(mut changes) = world.get_resource_mut::<GrassChanges>() {
            changes
                .0
                .push((terrain, GrassChange::Pieces(self.pieces.clone())));
        }
    }

    /// Grows anew the blades on the stretches of ground in `changed`, sculpted or painted anew, or
    /// with something else lying over it. A cell being sown there grows all the same once it is,
    /// and is sown again: what grows follows a brush as fast as it can be worked out.
    pub(super) fn ground_changed(&mut self, changed: &[Rect<Meters>]) {
        self.outdate(|(_, cell)| {
            let bounds = cell.bounds();
            changed.iter().any(|stretch| stretch.intersects(&bounds))
        });
    }

    /// Has every cell `outdated` tells of that is grown or begun grow anew.
    fn outdate(&mut self, outdated: impl Fn((GrassPieceKey, GrassCell)) -> bool) {
        let begun = (self.arena.grown())
            .chain(self.sowing.keys().copied())
            .chain(self.sown.keys().copied());
        self.stale.extend(begun.filter(|at| outdated(*at)));
    }

    /// Takes in the cells sown since, and lets go of those `kept` leaves out.
    fn take_in(&mut self, kept: &HashSet<(GrassPieceKey, GrassCell)>) {
        self.sown.retain(|at, _| kept.contains(at));
        let sown = &mut self.sown;
        self.sowing
            .retain(|at, task| match (kept.contains(at), check_ready(task)) {
                (false, _) => false,
                (true, Some(cell)) => {
                    sown.insert(*at, cell);
                    false
                }
                (true, None) => true,
            });
    }

    /// How many blades the GPU holds.
    pub(super) fn blades(&self) -> u64 {
        self.arena.blades()
    }
}

/// Grows the blades `seen` takes in and lets go of those it left behind: how many of its cells
/// have yet to grow, and how many stand as they grew before the ground under them changed.
pub(super) fn grow(world: &mut World, streaming: &mut Streaming, seen: &Seen) -> Shortfall {
    if streaming.grass.pieces.is_empty() {
        return Shortfall::default();
    }
    let quality = world
        .get_resource::<VideoPreferences>()
        .map_or(GrassQuality::default(), |video| video.grass);
    let terrain = streaming.terrain;
    let mut changes = Vec::new();
    let thinning = GrassThinning {
        density: quality.density(),
        covered: seen.sight.covered,
    };
    if streaming.grass.thinning != Some(thinning) {
        streaming.grass.thinning = Some(thinning);
        changes.push(GrassChange::Thinned(thinning));
    }
    let Wanted { wanted, mut kept } = wanted_cells(streaming, seen, quality);
    let grass = &mut streaming.grass;
    let past = (grass.arena.grown()).filter(|(piece, _)| grass.past.contains(piece));
    let past: Vec<(GrassPieceKey, GrassCell)> = past.collect();
    if !grass.stale.is_empty() {
        // What grew before a change, and is not to grow again, is cut.
        let grows: HashSet<(GrassPieceKey, GrassCell)> = wanted.iter().copied().collect();
        kept.retain(|at| grows.contains(at) || !grass.stale.contains(at));
    }
    kept.extend(past);
    let gone: Vec<(GrassPieceKey, GrassCell)> = grass
        .arena
        .grown()
        .filter(|grown| !kept.contains(grown))
        .collect();
    for (piece, cell) in gone {
        changes.extend(grass.arena.cut(piece, cell));
    }
    grass.take_in(&kept);
    grass.stale.retain(|at| kept.contains(at));
    let mut shortfall = Shortfall::default();
    let mut coming = HashSet::default();
    let mut shared = None;
    let mut waiting = 0;
    for at in wanted {
        let grass = &mut streaming.grass;
        if let Some(sown) = grass.sown.remove(&at) {
            if upload::spend(world, sown.bytes()) {
                let piece = &grass.pieces[&at.0];
                changes.extend(grass.arena.grow(piece, Arc::new(sown)));
            } else {
                grass.sown.insert(at, sown);
            }
        }
        let (piece, cell) = at;
        let held = grass.arena.holds(piece, cell);
        let begun = grass.sowing.contains_key(&at) || grass.sown.contains_key(&at);
        if held && !begun && !grass.stale.contains(&at) {
            continue;
        }
        if held {
            shortfall.stale += 1;
        } else if grass.came.contains(&piece) {
            shortfall.stale += 1;
            coming.insert(piece);
        } else {
            shortfall.missing += 1;
        }
        if begun || grass.sowing.len() + waiting >= SOWING_AT_ONCE {
            continue;
        }
        if ground_loaded(streaming, cell.bounds()) {
            let ground = shared.get_or_insert_with(|| SharedGround::of(streaming));
            let sowing = sowing(streaming, ground, at);
            let task = streaming.work.spawn(&SOWING_GRASS, sowing);
            streaming.grass.stale.remove(&at);
            streaming.grass.sowing.insert(at, task);
        } else {
            waiting += 1;
        }
    }
    streaming.grass.came = coming;
    if let Some(mut held) = world.get_resource_mut::<GrassChanges>() {
        held.0
            .extend(changes.into_iter().map(|change| (terrain, change)));
    }
    shortfall
}

/// Lets the GPU go of all the grass of the terrain `terrain`.
pub(super) fn drop_grass(world: &mut World, terrain: Entity) {
    if let Some(mut changes) = world.get_resource_mut::<GrassChanges>() {
        changes.0.push((terrain, GrassChange::Dropped));
    }
}

/// The cells of every piece a sight takes in, nearest first, and those it keeps standing where they
/// are grown.
struct Wanted {
    wanted: Vec<(GrassPieceKey, GrassCell)>,
    kept: HashSet<(GrassPieceKey, GrassCell)>,
}

/// The cells of every piece `seen` takes in at `quality`: within the share of as far as the view
/// shows a piece's blades that `quality` keeps, from the nearest its eyes may come to the cell;
/// and kept within [`KEEP_SHARE`] times that.
fn wanted_cells(streaming: &Streaming, seen: &Seen, quality: GrassQuality) -> Wanted {
    let (columns, rows) = streaming.paint.pixels();
    let (cells_across, cells_down) = (
        columns.div_ceil(GRASS_CELL_PIXELS),
        rows.div_ceil(GRASS_CELL_PIXELS),
    );
    let lens = seen.lens();
    let ranges: Vec<(GrassPieceKey, Meters)> = streaming
        .grass
        .pieces
        .iter()
        .filter(|(key, _)| !streaming.grass.past.contains(*key))
        .map(|(key, piece)| {
            let shown = lens.shown_within(piece.extent());
            let within = shown.0 * f64::from(quality.range());
            (*key, Meters(within.min(seen.sight.covered.0)))
        })
        .collect();
    let farthest = (ranges.iter()).fold(0.0f64, |farthest, (_, range)| farthest.max(range.0));
    let farthest = farthest * KEEP_SHARE;
    let reach = seen.reach.0.min(farthest);
    let at = seen.at();
    let around = Rect::new(at, Size::zero()).inflate(reach, reach);
    let mut wanted = Vec::new();
    let mut kept = HashSet::default();
    let at_hand = streaming.heights.at_hand();
    for cell in GrassCell::within(around, (cells_across, cells_down)) {
        let bounds = cell.bounds();
        if distance_to(bounds, at) > reach {
            continue;
        }
        let (low, high) = super::held_heights(at_hand, bounds);
        let from_eye = seen.over(bounds, low, high);
        for &(piece, range) in &ranges {
            if from_eye <= range.0 * KEEP_SHARE {
                kept.insert((piece, cell));
            }
            if from_eye <= range.0 {
                wanted.push((from_eye, (piece, cell)));
            }
        }
    }
    wanted.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    Wanted {
        wanted: wanted.into_iter().map(|(_, at)| at).collect(),
        kept,
    }
}

/// The most cells sown, or waiting for their ground to be, at once: as many as the threads get
/// through in a frame or two, so the cells a sight wants last are not sown before it moves on.
const SOWING_AT_ONCE: usize = 256;

/// The work of sowing the cell `at` of the ground, off the frame.
fn sowing(
    streaming: &Streaming,
    ground: &SharedGround,
    (piece, cell): (GrassPieceKey, GrassCell),
) -> impl Future<Output = SownCell> + Send + 'static {
    let (content, area) = (streaming.content.clone(), streaming.area.clone());
    let pieces = streaming.grass.pieces.clone();
    let ground = ground.clone();
    off_frame(move |off| {
        let lids = lids_over((&content, &area), &ground, cell.bounds(), off);
        let laid = GrassGround::of(cell, ground.laid(&area), off);
        SownCell::of(laid, &pieces[&piece], &lids)
    })
}
