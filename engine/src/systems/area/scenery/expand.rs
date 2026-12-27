//! What an area's scenery stands within a chunk of its ground, worked out from the chunk and the
//! area's content alone: a worker works any chunk out on its own, and the same seeds place the
//! same props and copies on every machine, whichever chunks they are worked out by.

use crate::core::ground::{ClumpField, HeightReads, LaidGround, SAMPLES_PER_METER};
use crate::core::work::OffFrame;
use std::ops::Range;
use std::sync::Arc;

use crate::core::math::{Pos, Rect, Size};
use crate::core::render::world::cover::{self, Place, Spread};
use crate::core::spatial::SpatialIndex;
use crate::core::units::{GROUND_ORIGIN, Meters};
use crate::systems::area::prop::{MAX_STREWN, StrewClearing, Strewn};
use crate::systems::area::{LaidModule, PropPlacement};

use super::PLACEMENT_CELL;

/// A chunk of an area's ground, by its place among the chunks across and down from the ground's
/// corner.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SceneryChunk {
    pub column: u32,
    pub row: u32,
}

impl SceneryChunk {
    pub const SIDE: Meters = PLACEMENT_CELL;

    /// Every chunk of `ground`, row by row.
    pub fn all(ground: Rect<Meters>) -> impl Iterator<Item = SceneryChunk> {
        let (across, down) = counts(ground);
        ChunkSpan {
            columns: 0..across,
            rows: 0..down,
        }
        .into_iter()
    }

    /// Every chunk of `ground` that `rect` reaches into, those on its far edges among them.
    pub fn within(ground: Rect<Meters>, rect: Rect<Meters>) -> ChunkSpan {
        let side = Self::SIDE.0;
        let (across, down) = counts(ground);
        let first = |at: f64, origin: f64, count: u32| {
            (((at - origin) / side).floor() as i64).clamp(0, i64::from(count)) as u32
        };
        let past = |at: f64, origin: f64, count: u32| {
            ((((at - origin) / side).floor() as i64) + 1).clamp(0, i64::from(count)) as u32
        };
        ChunkSpan {
            columns: first(rect.min_x(), ground.origin.x, across)
                ..past(rect.max_x(), ground.origin.x, across),
            rows: first(rect.min_y(), ground.origin.y, down)
                ..past(rect.max_y(), ground.origin.y, down),
        }
    }

    /// The chunk of `ground` that `at` lies in, if any: a point on a chunk's far edges lies in
    /// the chunk beyond, and one on the ground's own far edges in its last chunk, so every point
    /// of the ground lies in one chunk alone.
    pub fn at(ground: Rect<Meters>, at: Pos<Meters>) -> Option<SceneryChunk> {
        let side = Self::SIDE.0;
        let (across, down) = counts(ground);
        let column = ((at.x - ground.origin.x) / side)
            .floor()
            .min(across as f64 - 1.0);
        let row = ((at.y - ground.origin.y) / side)
            .floor()
            .min(down as f64 - 1.0);
        let within =
            column >= 0.0 && row >= 0.0 && at.x <= ground.max_x() && at.y <= ground.max_y();
        within.then_some(SceneryChunk {
            column: column as u32,
            row: row as u32,
        })
    }

    /// The ground of `ground` the chunk covers. A point on its far edges lies in the chunk beyond,
    /// so every point lies in one chunk alone.
    pub fn bounds(self, ground: Rect<Meters>) -> Rect<Meters> {
        let side = Self::SIDE.0;
        Rect::new(
            Pos::new(
                ground.origin.x + self.column as f64 * side,
                ground.origin.y + self.row as f64 * side,
            ),
            Size::new(side, side),
        )
    }

    /// Whether `at` lies in the chunk of `ground`.
    pub fn holds(self, ground: Rect<Meters>, at: Pos<Meters>) -> bool {
        Self::at(ground, at) == Some(self)
    }
}

/// A rectangle of chunks: those in `columns` across each of `rows` down.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChunkSpan {
    pub columns: Range<u32>,
    pub rows: Range<u32>,
}

impl ChunkSpan {
    /// Whether the span takes in `chunk`.
    pub fn holds(&self, chunk: SceneryChunk) -> bool {
        self.columns.contains(&chunk.column) && self.rows.contains(&chunk.row)
    }

    /// The chunks of the span, row by row.
    pub fn iter(&self) -> impl Iterator<Item = SceneryChunk> + use<> {
        let columns = self.columns.clone();
        self.rows.clone().flat_map(move |row| {
            columns
                .clone()
                .map(move |column| SceneryChunk { column, row })
        })
    }
}

impl IntoIterator for ChunkSpan {
    type Item = SceneryChunk;
    type IntoIter = Box<dyn Iterator<Item = SceneryChunk>>;

    fn into_iter(self) -> Self::IntoIter {
        Box::new(self.iter())
    }
}

/// Which of an area's prop sources reach each chunk of its ground, so that working a chunk out
/// looks at the sources that may stand anything in it alone, rather than at every source of the
/// area: each placed prop filed under the chunk it stands in, and each scatter by the region it
/// strews over, however many chunks that spans. What a scatter strews is kept once worked out,
/// the scatters asked about least lately let go past [`STREWN_KEPT`] props, as the chunks a
/// scatter reaches are mostly asked about one after another.
pub struct SourcesByChunk {
    ground: Rect<Meters>,
    modules: Arc<[LaidModule]>,
    clearing: Arc<StrewClearing>,
    /// The placed props among the sources, each by its place there with the chunk it stands in.
    placed: Vec<(u32, SceneryChunk)>,
    /// `placed` filed by where they stand.
    spots: SpatialIndex,
    /// The scatters among the sources, each by its place there with the region it strews over.
    strewn: Vec<(u32, Rect<Meters>)>,
    /// `strewn` filed by their regions.
    regions: SpatialIndex,
    /// What each scatter strews, by its place among the sources.
    kept: quick_cache::sync::Cache<u32, Arc<[PropPlacement]>, ByProps>,
}

impl Default for SourcesByChunk {
    fn default() -> SourcesByChunk {
        SourcesByChunk::of(
            Arc::from([]),
            Arc::new(StrewClearing::default()),
            Rect::default(),
        )
    }
}

impl SourcesByChunk {
    /// The sources among `modules`, strewn clear of what `clearing` keeps clear, over `ground`.
    pub fn of(
        modules: Arc<[LaidModule]>,
        clearing: Arc<StrewClearing>,
        ground: Rect<Meters>,
    ) -> SourcesByChunk {
        let mut placed = Vec::new();
        let mut at = Vec::new();
        let mut strewn = Vec::new();
        for (source, module) in modules.iter().enumerate() {
            let source = source as u32;
            match module {
                LaidModule::Prop(prop) => {
                    if let Some(chunk) = SceneryChunk::at(ground, prop.at) {
                        placed.push((source, chunk));
                        at.push(prop.at);
                    }
                }
                LaidModule::Strewn(patch) => strewn.push((source, patch.bounds())),
                _ => {}
            }
        }
        let mut spots = SpatialIndex::new(SceneryChunk::SIDE);
        spots.refile_spots(at);
        let mut regions = SpatialIndex::new(SceneryChunk::SIDE);
        regions.refile(strewn.iter().map(|(_, region)| *region));
        SourcesByChunk {
            ground,
            modules,
            clearing,
            placed,
            spots,
            strewn,
            regions,
            kept: quick_cache::sync::Cache::with_weighter(
                STREWN_KEPT / MAX_STREWN as usize,
                STREWN_KEPT as u64,
                ByProps,
            ),
        }
    }

    /// How many sources there are.
    pub fn sources(&self) -> usize {
        self.modules.len()
    }

    /// The module at `source` among the sources.
    pub fn module(&self, source: u32) -> &LaidModule {
        &self.modules[source as usize]
    }

    /// The props the sources filed as reaching `chunk` stand there, placed and scattered: the
    /// same, bit for bit and in the same order, as those of the area's props that stand there.
    /// Each comes with the place among the sources of the module standing it.
    pub fn sourced_props_in(&self, chunk: SceneryChunk) -> Vec<(u32, PropPlacement)> {
        let span = ChunkSpan {
            columns: chunk.column..chunk.column + 1,
            rows: chunk.row..chunk.row + 1,
        };
        self.sourced_props_within(&span)
            .into_iter()
            .map(|(source, _, placed)| (source, placed))
            .collect()
    }

    /// The props standing in every chunk of `span`, each with the place among the sources of the
    /// module standing it and the chunk it stands in: the same props as
    /// [`SourcesByChunk::sourced_props_in`] of each chunk.
    pub fn sourced_props_within(
        &self,
        span: &ChunkSpan,
    ) -> Vec<(u32, SceneryChunk, PropPlacement)> {
        let ground = self.ground;
        let mut props = Vec::new();
        for source in self.reaching(span) {
            let chunk_within = |placed: &PropPlacement| {
                SceneryChunk::at(ground, placed.at).filter(|chunk| span.holds(*chunk))
            };
            match &self.modules[source as usize] {
                LaidModule::Prop(prop) => {
                    if let Some(chunk) = chunk_within(prop) {
                        props.push((source, chunk, prop.clone()));
                    }
                }
                LaidModule::Strewn(strewn) => {
                    props.extend(self.strewn_by(source, strewn).iter().filter_map(|placed| {
                        chunk_within(placed).map(|chunk| (source, chunk, placed.clone()))
                    }))
                }
                _ => {}
            }
        }
        props
    }

    /// The props of [`SourcesByChunk::sourced_props_within`] that a view from far off shows, each
    /// with the place among the sources of the module standing it: of each source `least` gives
    /// a least for, those `shown_as` tells at least as large, by the liquid and the ground read
    /// no finer than `spacing`, or at their finest with none. A strewn patch is drawn anew each time,
    /// and its props asked about their ground only once they show, so it reads little.
    pub fn shown_props_within(
        &self,
        span: &ChunkSpan,
        spacing: Option<Meters>,
        least: impl Fn(&LaidModule) -> Option<f64>,
        shown_as: impl Fn(&PropPlacement) -> f64,
    ) -> Vec<(u32, PropPlacement)> {
        let ground = self.ground;
        let shows = |placed: &PropPlacement, least: f64| {
            SceneryChunk::at(ground, placed.at).is_some_and(|chunk| span.holds(chunk))
                && shown_as(placed) >= least
        };
        let mut props = Vec::new();
        for source in self.reaching(span) {
            let module = &self.modules[source as usize];
            let Some(least) = least(module) else {
                continue;
            };
            match module {
                LaidModule::Prop(prop) => {
                    if shows(prop, least) {
                        props.push((source, prop.clone()));
                    }
                }
                LaidModule::Strewn(strewn) => props.extend(
                    strewn
                        .expand_shown(&self.clearing, spacing, |placed| shows(placed, least))
                        .map(|placed| (source, placed)),
                ),
                _ => {}
            }
        }
        props
    }

    /// What `patch`, the source at `source`, strews: kept from the last time it was worked out
    /// where it still is.
    fn strewn_by(&self, source: u32, patch: &Strewn) -> Arc<[PropPlacement]> {
        if let Some(strewn) = self.kept.get(&source) {
            return strewn;
        }
        let strewn: Arc<[PropPlacement]> = patch.expand(&self.clearing).collect();
        self.kept.insert(source, strewn.clone());
        strewn
    }

    /// The sources that may stand anything in a chunk of `span`, in their order among the
    /// modules, each once.
    fn reaching(&self, span: &ChunkSpan) -> Vec<u32> {
        let side = SceneryChunk::SIDE.0;
        let corner = |column: u32, row: u32| {
            Pos::new(
                self.ground.origin.x + f64::from(column) * side,
                self.ground.origin.y + f64::from(row) * side,
            )
        };
        let covered = Rect::from_points([
            corner(span.columns.start, span.rows.start),
            corner(span.columns.end, span.rows.end),
        ]);
        let mut sources: Vec<u32> = self
            .spots
            .within(covered)
            .map(|placed| self.placed[placed])
            .filter(|(_, chunk)| span.holds(*chunk))
            .map(|(source, _)| source)
            .chain(
                self.regions
                    .within(covered)
                    .map(|scatter| self.strewn[scatter])
                    .filter(|(_, region)| {
                        let reached = SceneryChunk::within(self.ground, *region);
                        reached.columns.start < span.columns.end
                            && span.columns.start < reached.columns.end
                            && reached.rows.start < span.rows.end
                            && span.rows.start < reached.rows.end
                    })
                    .map(|(source, _)| source),
            )
            .collect();
        sources.sort_unstable();
        sources.dedup();
        sources
    }
}

/// The props `strewn` strews that stand in `chunk` of `ground`: the same, bit for bit and in the
/// same order, as those of [`Strewn::expand`] that stand there.
pub fn patch_strewn_in(
    strewn: &Strewn,
    clearing: &StrewClearing,
    ground: Rect<Meters>,
    chunk: SceneryChunk,
) -> Vec<PropPlacement> {
    let bounds = chunk.bounds(ground);
    let region = strewn.bounds();
    // A prop lands at most on the region's far edges, which the chunk past them may hold.
    let apart = region.max_x() < bounds.min_x()
        || region.max_y() < bounds.min_y()
        || region.min_x() >= bounds.max_x()
        || region.min_y() >= bounds.max_y();
    if apart {
        return Vec::new();
    }
    strewn
        .expand(clearing)
        .filter(|placed| chunk.holds(ground, placed.at))
        .collect()
}

/// A chunk of the paint, by its place among the chunks across and down.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PaintChunk {
    pub column: u32,
    pub row: u32,
}

impl PaintChunk {
    /// How far a chunk reaches along each side.
    pub const SIDE: Meters = Meters(cover::CHUNK_CELLS as f64 / SAMPLES_PER_METER as f64);

    /// The cell of paint the chunk begins at.
    pub fn first_cell(self) -> (u32, u32) {
        (
            self.column * cover::CHUNK_CELLS,
            self.row * cover::CHUNK_CELLS,
        )
    }

    /// The ground the chunk's cells cover, from the corner of its first.
    pub fn bounds(self) -> Rect<Meters> {
        let cell = 1.0 / SAMPLES_PER_METER as f64;
        let side = cover::CHUNK_CELLS as f64 * cell;
        let (column, row) = self.first_cell();
        Rect::new(
            Pos::new(
                GROUND_ORIGIN.x + column as f64 * cell,
                GROUND_ORIGIN.y + row as f64 * cell,
            ),
            Size::new(side, side),
        )
    }
}

/// A cover as it strews: the slot of the terrain that grows it among the area's terrains, and the
/// cover's seed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StrewnCover {
    pub slot: usize,
    pub seed: u64,
}

/// The terrains laid over a chunk of the paint, cell by cell: worked out once for every piece
/// strewn there, since laying a chunk costs far more than strewing a piece over it.
pub struct LaidChunk<'a> {
    heights: HeightReads<'a>,
    chunk: PaintChunk,
    columns: u32,
    rows: u32,
    terrains: Vec<u8>,
}

impl<'a> LaidChunk<'a> {
    /// `chunk` as `laid` lays it: nothing of a chunk past the ground.
    pub fn of(laid: LaidGround<'a>, chunk: PaintChunk, off: &'a OffFrame) -> LaidChunk<'a> {
        let (across, down) = laid.paint.pixels();
        let first = chunk.first_cell();
        let (columns, rows) = (
            cover::CHUNK_CELLS.min(across.saturating_sub(first.0)),
            cover::CHUNK_CELLS.min(down.saturating_sub(first.1)),
        );
        let terrains = if columns == 0 || rows == 0 {
            Vec::new()
        } else {
            laid.block_at(0, (i64::from(first.0), i64::from(first.1)), columns, rows)
        };
        LaidChunk {
            heights: laid.heights.whole(off),
            chunk,
            columns,
            rows,
            terrains,
        }
    }
}

/// Where the piece of `cover` spread by `spread` strews its copies in the chunk `laid` lays, as
/// thickly as `grown` says at each place where the piece keeps to a field: drawn from the
/// chunk's own seed over the cells of the chunk alone, so a chunk strews alike whatever lies
/// around it.
pub fn strewn_in(
    laid: &LaidChunk<'_>,
    cover: StrewnCover,
    spread: &Spread,
    grown: Option<&ClumpField>,
) -> Vec<Place> {
    if laid.terrains.is_empty() {
        return Vec::new();
    }
    let (chunk, columns, rows) = (laid.chunk, laid.columns, laid.rows);
    let first = chunk.first_cell();
    let corner = chunk.bounds().origin;
    let cell = 1.0 / f64::from(SAMPLES_PER_METER);
    let shares: Vec<f32> = laid
        .terrains
        .iter()
        .enumerate()
        .map(|(at, &terrain)| {
            if usize::from(terrain) != cover.slot {
                return 0.0;
            }
            grown.map_or(1.0, |grown| {
                let (column, row) = (at as u32 % columns, at as u32 / columns);
                let middle = Pos::new(
                    corner.x + (f64::from(column) + 0.5) * cell,
                    corner.y + (f64::from(row) + 0.5) * cell,
                );
                grown.at(middle) as f32
            })
        })
        .collect();
    let share =
        |column: u32, row: u32| shares[((row - first.1) * columns + (column - first.0)) as usize];
    let patch = cover::Patch {
        heights: laid.heights,
        first,
        columns,
        rows,
        share: &share,
    };
    cover::strew_places(&patch, spread, chunk_seed(cover, spread, chunk))
}

/// A seed of its own for every chunk of every piece, mixed from the cover's seed and where the
/// chunk lies, so changing the cover's seed rescatters everything and nothing else repeats.
fn chunk_seed(cover: StrewnCover, spread: &Spread, chunk: PaintChunk) -> u64 {
    mixed_seed(
        cover.seed,
        [
            cover.slot as u64,
            u64::from(spread.piece),
            u64::from(chunk.row),
            u64::from(chunk.column),
        ],
    )
}

pub(in crate::systems::area) fn mixed_seed(seed: u64, parts: [u64; 4]) -> u64 {
    parts
        .into_iter()
        .fold(SeedMix::of(seed), SeedMix::with)
        .seed()
}

/// A seed mixed from parts one at a time, as [`mixed_seed`] mixes them: what many seeds begin
/// alike with is mixed once and each finished from it.
#[derive(Clone, Copy, Debug)]
pub(in crate::systems::area) struct SeedMix(u64);

impl SeedMix {
    pub fn of(seed: u64) -> SeedMix {
        SeedMix(seed ^ 0x9E37_79B9_7F4A_7C15)
    }

    pub fn with(self, part: u64) -> SeedMix {
        let mut mixed = self.0 ^ part.wrapping_add(0x9E37_79B9_7F4A_7C15);
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        SeedMix(mixed ^ (mixed >> 31))
    }

    pub fn seed(self) -> u64 {
        self.0
    }
}

/// How many chunks `ground` has across and down.
fn counts(ground: Rect<Meters>) -> (u32, u32) {
    let side = SceneryChunk::SIDE.0;
    (
        (ground.size.width / side).ceil() as u32,
        (ground.size.height / side).ceil() as u32,
    )
}

/// The most props the scatters' strewing is kept for at once, as many as make a few megabytes.
const STREWN_KEPT: usize = 1 << 18;

/// Weighs what a scatter strews by its props.
#[derive(Clone)]
struct ByProps;

impl quick_cache::Weighter<u32, Arc<[PropPlacement]>> for ByProps {
    fn weight(&self, _: &u32, strewn: &Arc<[PropPlacement]>) -> u64 {
        strewn.len().max(1) as u64
    }
}
