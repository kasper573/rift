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
    GRASS_CELL_PIXELS, GrassArena, GrassCell, GrassChange, GrassChanges, GrassGround, GrassPiece,
    SownCell,
};
use crate::core::render::world::gpu::upload;
use crate::core::units::Meters;
use crate::core::work::WorkTask;

/// What the scenery grows of its covers' blades: the pieces that grow them, what the GPU holds of
/// them, the cells being sown and those sown waiting for room in a frame's budget, the cells grown
/// or sown for ground since changed, and how thickly they were last told to stand.
pub(super) struct Grass {
    pieces: Arc<[GrassPiece]>,
    arena: GrassArena,
    sowing: HashMap<(u32, GrassCell), WorkTask<SownCell>>,
    sown: HashMap<(u32, GrassCell), SownCell>,
    stale: HashSet<(u32, GrassCell)>,
    density: Option<f32>,
}

impl Grass {
    /// The grass of `pieces`, growing on the terrain `terrain`.
    pub(super) fn new(world: &mut World, terrain: Entity, pieces: Arc<[GrassPiece]>) -> Grass {
        if !pieces.is_empty()
            && let Some(mut changes) = world.get_resource_mut::<GrassChanges>()
        {
            changes
                .0
                .push((terrain, GrassChange::Pieces(pieces.clone())));
        }
        Grass {
            pieces,
            arena: GrassArena::default(),
            sowing: HashMap::default(),
            sown: HashMap::default(),
            stale: HashSet::default(),
            density: None,
        }
    }

    /// Grows `pieces` in place of as many it grew on the terrain `terrain`: the blades of those that
    /// are others grow anew, standing as they grew until they have.
    pub(super) fn follow(&mut self, world: &mut World, terrain: Entity, pieces: Arc<[GrassPiece]>) {
        let others: Vec<bool> = (self.pieces.iter().zip(pieces.iter()))
            .map(|(was, now)| was != now)
            .collect();
        self.pieces = pieces.clone();
        if let Some(mut changes) = world.get_resource_mut::<GrassChanges>() {
            changes.0.push((terrain, GrassChange::Pieces(pieces)));
        }
        self.outdate(|(piece, _)| others.get(piece as usize).copied().unwrap_or_default());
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
    fn outdate(&mut self, outdated: impl Fn((u32, GrassCell)) -> bool) {
        let begun = (self.arena.grown())
            .chain(self.sowing.keys().copied())
            .chain(self.sown.keys().copied());
        self.stale.extend(begun.filter(|at| outdated(*at)));
    }

    /// Takes in the cells sown since, and lets go of those `kept` leaves out.
    fn take_in(&mut self, kept: &HashSet<(u32, GrassCell)>) {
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
    if streaming.grass.density != Some(quality.density()) {
        streaming.grass.density = Some(quality.density());
        changes.push(GrassChange::Thinned(quality.density()));
    }
    let Wanted { wanted, mut kept } = wanted_cells(streaming, seen, quality);
    let grass = &mut streaming.grass;
    if !grass.stale.is_empty() {
        // What grew before a change, and is not to grow again, is cut.
        let grows: HashSet<(u32, GrassCell)> = wanted.iter().copied().collect();
        kept.retain(|at| grows.contains(at) || !grass.stale.contains(at));
    }
    let gone: Vec<(u32, GrassCell)> = grass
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
    let mut shared = None;
    for at in wanted {
        let grass = &mut streaming.grass;
        if let Some(sown) = grass.sown.remove(&at) {
            if upload::spend(world, sown.bytes()) {
                let (piece, _) = at;
                changes.extend(grass.arena.grow(&grass.pieces, piece, Arc::new(sown)));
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
        } else {
            shortfall.missing += 1;
        }
        if !begun && grass.sowing.len() < SOWING_AT_ONCE && ground_loaded(streaming, cell.bounds())
        {
            let ground = shared.get_or_insert_with(|| SharedGround::of(streaming));
            let sowing = sowing(streaming, ground, at);
            let task = streaming.work.spawn(&SOWING_GRASS, sowing);
            streaming.grass.stale.remove(&at);
            streaming.grass.sowing.insert(at, task);
        }
    }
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
    wanted: Vec<(u32, GrassCell)>,
    kept: HashSet<(u32, GrassCell)>,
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
    let ranges: Vec<Meters> = streaming
        .grass
        .pieces
        .iter()
        .map(|piece| Meters(lens.shown_within(piece.extent()).0 * f64::from(quality.range())))
        .collect();
    let farthest = ranges.iter().map(|range| range.0).fold(0.0, f64::max) * KEEP_SHARE;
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
        let (low, high) = super::held_heights(&at_hand, bounds);
        let from_eye = seen.over(bounds, low, high);
        for (piece, range) in ranges.iter().enumerate() {
            let piece = piece as u32;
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

/// The most cells sown at once: as many as the threads get through in a frame or two, so the cells
/// a sight wants last are not sown before it moves on.
const SOWING_AT_ONCE: usize = 256;

/// The work of sowing the cell `at` of the ground, off the frame.
fn sowing(
    streaming: &Streaming,
    ground: &SharedGround,
    (piece, cell): (u32, GrassCell),
) -> impl Future<Output = SownCell> + Send + 'static {
    let (content, area) = (streaming.content.clone(), streaming.area.clone());
    let filed = area.sources_by_chunk.clone();
    let pieces = streaming.grass.pieces.clone();
    let SharedGround {
        heights,
        paint,
        liquid,
    } = ground.clone();
    async move {
        let lids = lids_over(
            (&content, &area),
            &filed,
            (&heights, &paint, &liquid),
            cell.bounds(),
        );
        let laid = area.laid_on(&heights, &paint, &liquid);
        SownCell::of(GrassGround::of(cell, laid), &pieces[piece as usize], &lids)
    }
}
