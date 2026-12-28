//! The ground as the GPU holds it to draw: a clipmap. Every level of the ground the view may draw
//! holds one window of it round the ground looked at, each as many samples across as the last
//! and each sample twice as far from the next as in the level under it, so what the GPU holds
//! and what is drawn of it follow the video settings alone, however large the ground, wherever
//! the view looks and however far it has gone. The coarsest level's window takes in the whole
//! ground and never moves.
//!
//! A level's window lies in a layer of each of its texture arrays, a sample at its place in the
//! level modulo the window's side, so a window that moves on keeps what it held: only the pieces
//! that come in are read, on a worker, and written over those that left. What is drawn of a level
//! is what its layer holds whole, so a window on its way lags the view and is never torn. With
//! its ground a level holds the canopy over it, a texel a square of samples.

use std::collections::VecDeque;
use std::sync::Arc;

use bevy::diagnostic::FrameCount;
use bevy::prelude::*;
use bevy::render::render_resource::{
    Extent3d, Origin3d, TexelCopyBufferLayout, TexelCopyTextureInfo, Texture, TextureAspect,
    TextureDescriptor, TextureDimension, TextureFormat, TextureUsages, TextureView,
    TextureViewDescriptor, TextureViewDimension,
};
use bevy::render::renderer::{RenderDevice, RenderQueue};
use bevy::render::sync_world::{RenderEntity, SyncToRenderWorld};
use bevy::render::{ExtractSchedule, MainWorld, Render, RenderApp, RenderSystems};

use super::super::shadow_views::Stamp;
use super::canopy::{CANOPY_BANDS, CANOPY_TEXEL_SAMPLES, Canopy};
use super::surface::{self, standing, surface_levels, surface_shapes, wet};
use super::upload::{UploadBudget, UploadPlugin};
use crate::core::budget::{Held, Pool, Taken};
use crate::core::ground::{
    GroundHeight, GroundSize, Heightfield, LaidGround, LiquidFalls, LiquidLevel, LiquidMap,
    LiquidSurface, MadeTerrains, PaintMap, PaintNames, SAMPLES_PER_METER, TILE_PIXELS, WarmthMap,
    fall_margin,
};
use crate::core::jobs::Handoff;
use crate::core::math::{Pos, Rect, Size};
use crate::core::render::sample::UploadedBytes;
use crate::core::units::{GROUND_ORIGIN, Meters};
use crate::core::work::{OffFrame, Work, WorkKind, WorkStep, WorkTask, off_frame};

/// The ground's heights and paint read into the layers its draw reads.
pub static READING_GROUND: WorkKind = WorkKind::new("Reading the ground", WorkStep::Standing);

/// The samples along the side of a level's window: the ground is drawn about as finely as a
/// view this many pixels across can show it.
pub const WINDOW_SAMPLES: u32 = 512;

/// The pieces along a window's side: a window moves, is read and is drawn a piece at a time.
pub const WINDOW_PIECES: u32 = 16;

pub struct GroundClipmapPlugin;

impl Plugin for GroundClipmapPlugin {
    fn build(&self, app: &mut App) {
        UploadPlugin::ensure(app);
        app.add_systems(PostUpdate, keep_clipmaps);
        let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        render_app
            .add_systems(ExtractSchedule, extract_writes)
            .add_systems(
                Render,
                write_clipmaps.in_set(RenderSystems::PrepareResources),
            );
    }
}

/// The ground a terrain draws, as the main world keeps the GPU's in step with it.
#[derive(Component, Default)]
#[require(SyncToRenderWorld)]
pub struct GroundClipmap {
    laid: Option<Laid>,
    writes: Vec<ClipmapWrite>,
    /// What is drawn of the ground, counted up whenever it changes.
    revision: u64,
    shown: Arc<ClipmapShown>,
    /// The canopy over the ground, once known.
    canopy: Option<Arc<Canopy>>,
    known_as: KnownAs,
    /// How many samples of the ground have been read into the layers so far.
    read: u64,
    /// The sight followed: the ground it looks at, and how near the ground its eyes come.
    followed: Option<(Pos<Meters>, Meters)>,
}

/// How a clipmap lies over an area's ground: windows `side` samples across, of each of `levels`
/// levels from the finest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClipmapLayout {
    pub size: GroundSize,
    pub side: u32,
    pub levels: u8,
}

/// What each terrain a paint names is known as elsewhere, by its number in the paint; by that
/// number itself past those told of.
#[derive(Clone, Debug, Default)]
pub struct KnownAs {
    /// The look the ground's draw draws it in.
    pub looks: Arc<[u8]>,
    /// What the canopy knows it by.
    pub grown: Arc<[u8]>,
}

/// A rectangle of the samples of one level of the ground, from `low` up to `high`, which is past
/// its last. The ground drawn over one spans its cells, so reaches the sample at `high`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SampleRect {
    pub low: (i64, i64),
    pub high: (i64, i64),
}

/// What a piece of a level tells of its ground: how low and how high it lies, the liquid over it
/// counted in, in metres, which looks it is drawn in and which liquids lie on it, and which readings
/// of the ground its layer holds of it: its own, and those of the pieces of the level above that
/// it morphs onto.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PieceTold {
    pub low: f32,
    pub high: f32,
    pub looks: PaintNames,
    pub liquids: PaintNames,
    pub read: Option<Stamp>,
    pub morphs_onto: [Option<Stamp>; 4],
}

/// What is drawn of a clipmap: each level drawn, from the finest, every one up to the coarsest,
/// and the highest any of their pieces tells its ground to lie.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ClipmapShown {
    pub layout: Option<ClipmapLayout>,
    pub levels: Vec<ShownLevel>,
    pub highest: f32,
}

/// A level as it is drawn: over `drawn`, less what the level under it draws. Toward the edges
/// of `morphs` its points move onto those of the level above, to meet that level's along them,
/// an edge past the ground's own lying out of reach; `drawn` is as much of it as lies on the
/// ground.
#[derive(Clone, Debug, PartialEq)]
pub struct ShownLevel {
    pub level: u8,
    pub morphs: SampleRect,
    pub drawn: SampleRect,
    /// The samples the level's layer holds.
    pub held: SampleRect,
    /// Every piece with any of `drawn` on it.
    pub pieces: ShownPieces,
}

/// What each of a block of a level's pieces tells, by its place among the level's pieces.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ShownPieces {
    first: (i64, i64),
    columns: i64,
    told: Vec<PieceTold>,
}

/// How much of what a clipmap's sight wants the GPU doesn't hold as it is now: levels it holds
/// nothing of, levels it holds as they were before a change, and levels whose windows are on
/// their way to where the sight has gone.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ClipmapShortfall {
    pub missing: u32,
    pub stale: u32,
    pub ahead: u32,
}

impl GroundClipmap {
    /// Reads the ground from now on by what each terrain its paint names is `known_as`.
    pub fn read_by(&mut self, known_as: KnownAs) {
        if let Some(laid) = &mut self.laid {
            laid.ground.known_as = known_as.clone();
        }
        self.known_as = known_as;
    }

    /// Holds the ground `laid`, with `liquid` and `liquids`, in windows `side` samples across:
    /// laid anew for a ground of another size or held in other windows, else read again wherever it
    /// `changed`.
    pub fn lay(
        &mut self,
        laid: LaidGround,
        liquid: &LiquidSurface,
        liquids: &LiquidMap,
        side: u32,
        changed: &[Rect<Meters>],
    ) {
        let ground = ClipGround {
            heights: laid.heights.clone(),
            paint: laid.paint.clone(),
            warmth: laid.warmth.clone(),
            made: laid.made.clone(),
            liquid: liquid.clone(),
            liquids: liquids.clone(),
            known_as: self.known_as.clone(),
        };
        let layout = ClipmapLayout::of(laid.heights.size(), side);
        match &mut self.laid {
            Some(laid) if laid.layout == layout => {
                laid.ground = ground;
                for (level, state) in (0..).zip(&mut laid.levels) {
                    for rect in changed {
                        state.mark(layout.pieces_over(level, *rect), Parts::All);
                    }
                }
            }
            _ => {
                self.writes.push(ClipmapWrite::Lay(layout));
                self.laid = Some(Laid::new(ground, layout));
                self.revision += 1;
                if let Some((at, nearest)) = self.followed {
                    self.follow(at, nearest);
                }
            }
        }
    }

    /// Lays `canopy` over the ground from now on: each level's is worked out again where the
    /// canopy has `changed` since the one laid before, all of it when it doesn't say.
    pub fn cover(&mut self, canopy: Arc<Canopy>, changed: Option<Vec<Rect<Meters>>>) {
        let touched = changed.filter(|_| self.canopy.is_some());
        self.canopy = Some(canopy);
        let Some(laid) = &mut self.laid else {
            return;
        };
        let layout = laid.layout;
        for (level, state) in (0..).zip(&mut laid.levels) {
            match &touched {
                Some(touched) => {
                    for rect in touched {
                        state.mark(layout.pieces_over(level, *rect), Parts::Canopy);
                    }
                }
                None => state.mark(SampleRect::EVERYWHERE, Parts::Canopy),
            }
        }
    }

    /// Follows a sight looking at the ground at `at` whose eyes come no nearer the ground than
    /// `nearest`: every level's window moves to lie round `at`, a piece at a time, and no level
    /// finer than eyes that far off can tell from the next is held.
    pub fn follow(&mut self, at: Pos<Meters>, nearest: Meters) {
        self.followed = Some((at, nearest));
        let Some(laid) = &mut self.laid else {
            return;
        };
        let layout = laid.layout;
        let finest = layout.finest_for(nearest, laid.finest);
        laid.finest = Some(finest);
        for (level, state) in (0..).zip(&mut laid.levels) {
            if level >= finest {
                state.wanted = Some(layout.window_round(level, at, state.wanted));
            } else if state.wanted.take().is_some() {
                *state = ClipLevel::new();
                self.revision += 1;
            }
        }
    }

    /// How much of what the sight wants the GPU doesn't hold as it is now.
    pub fn shortfall(&self) -> ClipmapShortfall {
        let mut shortfall = ClipmapShortfall::default();
        let Some(laid) = &self.laid else {
            return shortfall;
        };
        for state in &laid.levels {
            let Some(wanted) = state.wanted else {
                continue;
            };
            let window = SampleRect::window(wanted, laid.layout.side);
            match state.held {
                None => shortfall.missing += 1,
                Some(held) if held != window => shortfall.ahead += 1,
                Some(_) if !state.dirty.is_empty() || state.filling.is_some() => {
                    shortfall.stale += 1
                }
                Some(_) => {}
            }
        }
        shortfall
    }

    pub fn layout(&self) -> Option<ClipmapLayout> {
        self.laid.as_ref().map(|laid| laid.layout)
    }

    /// How many samples of the ground have been read into the layers so far: what following
    /// its sights and its ground's changes has cost.
    pub fn samples_read(&self) -> u64 {
        self.read
    }

    /// What is drawn of the ground now.
    pub fn shown(&self) -> &Arc<ClipmapShown> {
        &self.shown
    }

    /// What the GPU has yet to write of the ground, for whoever holds the layers to write it.
    pub fn take_writes(&mut self) -> Vec<ClipmapWrite> {
        std::mem::take(&mut self.writes)
    }
}

impl ClipmapLayout {
    /// The layout of windows `side` samples across over a ground of `size`: as many levels as
    /// it takes for a window to hold the whole ground.
    pub fn of(size: GroundSize, side: u32) -> ClipmapLayout {
        let mut layout = ClipmapLayout {
            size,
            side,
            levels: 1,
        };
        let fits = |layout: ClipmapLayout| {
            let (columns, rows) = layout.last(layout.levels - 1);
            let whole = layout.drawn_of(layout.whole_window());
            columns <= whole.high.0 && rows <= whole.high.1
        };
        while !fits(layout) {
            layout.levels += 1;
        }
        layout
    }

    /// The samples along a piece's side.
    pub fn piece(self) -> u32 {
        self.side / WINDOW_PIECES
    }

    /// The coarsest level, whose window holds the whole ground.
    pub fn coarsest(self) -> u8 {
        self.levels - 1
    }

    /// The last sample of `level` on the ground, across and down.
    pub fn last(self, level: u8) -> (i64, i64) {
        let (columns, rows) = self.size.paint_pixels();
        let last = |pixels: u32| u64::from(pixels).div_ceil(1 << level) as i64;
        (last(columns), last(rows))
    }

    /// The metres between two samples of `level`.
    pub fn spacing(level: u8) -> Meters {
        Meters((1u64 << level) as f64 / f64::from(SAMPLES_PER_METER))
    }

    /// How near the ground eyes must come for the finest level to be held: farther off, a level
    /// above it is the finest worth holding.
    pub fn coarsens_past(self) -> Meters {
        Meters(f64::from(self.side) / 4.0 * ClipmapLayout::spacing(1).0)
    }

    /// The ground a level draws of the samples `held`: as far in from their edges as whoever
    /// draws a point reads round it.
    fn drawn_of(self, held: SampleRect) -> SampleRect {
        held.shrunk(READ_ROUND)
    }

    /// The window of the coarsest level, which never moves.
    fn whole_window(self) -> SampleRect {
        let piece = i64::from(self.piece());
        SampleRect::window((-piece, -piece), self.side)
    }

    /// Where the window of `level` begins for a sight looking at `at`, having begun at `was`:
    /// with the piece `at` lies on in its middle, and left where it is while `at` stays within
    /// a piece of that, so a sight going back and forth over a piece's edge moves nothing.
    fn window_round(self, level: u8, at: Pos<Meters>, was: Option<(i64, i64)>) -> (i64, i64) {
        if level == self.coarsest() {
            return self.whole_window().low;
        }
        let piece = i64::from(self.piece());
        let half = i64::from(WINDOW_PIECES / 2) * piece;
        let spacing = ClipmapLayout::spacing(level).0;
        let last = self.last(level);
        let along = |at: f64, origin: f64, last: i64, was: Option<i64>| {
            let middle = (((at - origin) / spacing).floor() as i64).clamp(0, last);
            match was {
                Some(first) if (first + half - piece..first + half + piece).contains(&middle) => {
                    first
                }
                _ => middle.div_euclid(piece) * piece - half,
            }
        };
        (
            along(at.x, GROUND_ORIGIN.x, last.0, was.map(|was| was.0)),
            along(at.y, GROUND_ORIGIN.y, last.1, was.map(|was| was.1)),
        )
    }

    /// The finest level worth holding for eyes that come no nearer the ground than `nearest`,
    /// `was` having been held: the one whose samples such eyes see as far apart as a window's
    /// own lie at its rim. It coarsens only once the eyes are well past where it would, so eyes
    /// hovering there read no level over and over.
    fn finest_for(self, nearest: Meters, was: Option<u8>) -> u8 {
        let level_at = |nearest: f64| {
            let finer = nearest / self.coarsens_past().0;
            if finer < 1.0 {
                0
            } else {
                (finer.log2().floor() as u8 + 1).min(self.coarsest())
            }
        };
        let now = level_at(nearest.0);
        match was {
            Some(was) if now > was => level_at(nearest.0 / COARSENS_PAST).max(was),
            _ => now,
        }
    }

    /// The pieces of `level` that read any ground of `rect`, as one rectangle of samples.
    fn pieces_over(self, level: u8, rect: Rect<Meters>) -> SampleRect {
        let spacing = ClipmapLayout::spacing(level);
        let reach = i64::from(surface::margin(spacing)) + 1;
        let piece = i64::from(self.piece());
        let sample = |at: f64, origin: f64| (at - origin) / spacing.0;
        let low = |at: f64, origin: f64| {
            (sample(at, origin).floor() as i64 - reach).div_euclid(piece) * piece
        };
        let high = |at: f64, origin: f64| {
            ((sample(at, origin).ceil() as i64 + reach).div_euclid(piece) + 1) * piece
        };
        SampleRect {
            low: (
                low(rect.min_x(), GROUND_ORIGIN.x),
                low(rect.min_y(), GROUND_ORIGIN.y),
            ),
            high: (
                high(rect.max_x(), GROUND_ORIGIN.x),
                high(rect.max_y(), GROUND_ORIGIN.y),
            ),
        }
    }
}

impl ShownPieces {
    /// The pieces whose samples take in `drawn`, a piece `piece` samples across, each telling
    /// what `told` tells of its place.
    fn over(drawn: SampleRect, piece: i64, told: impl Fn((i64, i64)) -> PieceTold) -> ShownPieces {
        let first = (drawn.low.0.div_euclid(piece), drawn.low.1.div_euclid(piece));
        let last = (
            (drawn.high.0 - 1).div_euclid(piece),
            (drawn.high.1 - 1).div_euclid(piece),
        );
        ShownPieces {
            first,
            columns: last.0 - first.0 + 1,
            told: (first.1..=last.1)
                .flat_map(|row| (first.0..=last.0).map(move |column| (column, row)))
                .map(told)
                .collect(),
        }
    }

    /// Every piece, row by row, with its place.
    pub fn iter(&self) -> impl Iterator<Item = ((i64, i64), &PieceTold)> {
        let (first, columns) = (self.first, self.columns);
        (0i64..).zip(&self.told).map(move |(nth, told)| {
            (
                (first.0 + nth % columns, first.1 + nth.div_euclid(columns)),
                told,
            )
        })
    }

    /// What the piece at `place` tells, none for a piece not among these.
    pub fn at(&self, place: (i64, i64)) -> Option<&PieceTold> {
        let (column, row) = (place.0 - self.first.0, place.1 - self.first.1);
        if !(0..self.columns).contains(&column) || row < 0 {
            return None;
        }
        self.told.get((row * self.columns + column) as usize)
    }
}

impl SampleRect {
    /// Every sample a level could hold.
    const EVERYWHERE: SampleRect = SampleRect {
        low: (i64::MIN / 4, i64::MIN / 4),
        high: (i64::MAX / 4, i64::MAX / 4),
    };

    /// The window `side` samples across from `first`.
    pub fn window(first: (i64, i64), side: u32) -> SampleRect {
        SampleRect {
            low: first,
            high: (first.0 + i64::from(side), first.1 + i64::from(side)),
        }
    }

    pub fn columns(self) -> i64 {
        self.high.0 - self.low.0
    }

    pub fn rows(self) -> i64 {
        self.high.1 - self.low.1
    }

    pub fn contains(self, sample: (i64, i64)) -> bool {
        (self.low.0..self.high.0).contains(&sample.0)
            && (self.low.1..self.high.1).contains(&sample.1)
    }

    /// The samples both hold, none when they share none.
    pub fn meet(self, other: SampleRect) -> Option<SampleRect> {
        let met = SampleRect {
            low: (self.low.0.max(other.low.0), self.low.1.max(other.low.1)),
            high: (self.high.0.min(other.high.0), self.high.1.min(other.high.1)),
        };
        (met.columns() > 0 && met.rows() > 0).then_some(met)
    }

    /// The samples this holds that `other` doesn't, as rectangles that share none: the rows
    /// before and after `other` whole, then what lies beside it on its own rows.
    pub fn less(self, other: SampleRect) -> Vec<SampleRect> {
        let Some(met) = self.meet(other) else {
            return vec![self];
        };
        [
            SampleRect {
                low: self.low,
                high: (self.high.0, met.low.1),
            },
            SampleRect {
                low: (self.low.0, met.high.1),
                high: self.high,
            },
            SampleRect {
                low: (self.low.0, met.low.1),
                high: (met.low.0, met.high.1),
            },
            SampleRect {
                low: (met.high.0, met.low.1),
                high: (self.high.0, met.high.1),
            },
        ]
        .into_iter()
        .filter(|rect| rect.columns() > 0 && rect.rows() > 0)
        .collect()
    }

    /// The least rectangle holding both.
    fn with(self, other: SampleRect) -> SampleRect {
        SampleRect {
            low: (self.low.0.min(other.low.0), self.low.1.min(other.low.1)),
            high: (self.high.0.max(other.high.0), self.high.1.max(other.high.1)),
        }
    }

    /// The rectangle `by` samples in from every edge.
    fn shrunk(self, by: i64) -> SampleRect {
        SampleRect {
            low: (self.low.0 + by, self.low.1 + by),
            high: (self.high.0 - by, self.high.1 - by),
        }
    }

    /// The rectangle with every edge that lies on or past an edge of `ground` taken out of
    /// reach: a level has no level above to meet past the ground's edge, so nothing morphs
    /// toward it there and nothing under it keeps off it.
    fn past_edges_of(self, ground: SampleRect) -> SampleRect {
        let low = |edge: i64, ground: i64| if edge <= ground { -OUT_OF_REACH } else { edge };
        let high = |edge: i64, ground: i64| if edge >= ground { OUT_OF_REACH } else { edge };
        SampleRect {
            low: (low(self.low.0, ground.low.0), low(self.low.1, ground.low.1)),
            high: (
                high(self.high.0, ground.high.0),
                high(self.high.1, ground.high.1),
            ),
        }
    }

    /// The rectangle in the samples of the level under its own, twice as many each way.
    fn doubled(self) -> SampleRect {
        let twice = |sample: i64| (sample * 2).clamp(-OUT_OF_REACH, OUT_OF_REACH);
        SampleRect {
            low: (twice(self.low.0), twice(self.low.1)),
            high: (twice(self.high.0), twice(self.high.1)),
        }
    }
}

/// The GPU's textures of a terrain's clipmap, laid out for the ground last laid.
#[derive(Component)]
pub struct GpuClipmap {
    pub layout: ClipmapLayout,
    textures: Vec<(ClipmapTexture, Texture, TextureView)>,
    _held: Taken,
}

/// The textures of a clipmap, as they are bound to draw: arrays a layer a level.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ClipmapTexture {
    /// At each sample the ground's height, then the height of the surface a sheet on liquid lies
    /// on there: the liquid's where it stands, under the ground away from any. In metres.
    Heights,
    /// At each sample how the surface falls toward east and south, kept as
    /// [`surface::SURFACE_FALL_MOST`] tells, and how far it lies out from the shoreline; then
    /// what lies on the pixel that begins there: the look it is drawn in in the low byte, and
    /// in the high one the liquid of the area's that lies there wherever any does.
    Surface,
    /// The canopy over each square of [`CANOPY_TEXEL_SAMPLES`] samples: its colour with how
    /// much of the ground it covers, each of its bands in a layer of its own, a level's bands
    /// after those of the level under it.
    Canopy,
    /// How wide the props of the canopy's bands are, how far apart they stand, how much they
    /// show from the side and how they are lit, laid out as the canopy is.
    CanopyProps,
}

impl GpuClipmap {
    pub fn view(&self, texture: ClipmapTexture) -> &TextureView {
        self.textures
            .iter()
            .find(|(which, ..)| *which == texture)
            .map(|(_, _, view)| view)
            .expect("a view of every texture of the clipmap")
    }
}

/// The textures of every clipmap of the program.
pub static CLIPMAPS: Pool = Pool::new("ground clipmaps", Held::Gpu);

/// How many samples round a point whoever draws it reads: its neighbours for its slope, one
/// more for a point between two, and half a texel of the canopy, whose texels blend. It is even,
/// so what a level draws begins and ends on a sample of the level above.
const READ_ROUND: i64 = (CANOPY_TEXEL_SAMPLES / 2) as i64;

/// How far past the distance at which a level would no longer be held the eyes must be before
/// it is let go of.
const COARSENS_PAST: f64 = 1.5;

/// The rows of pieces read into one write of a layer: a level's whole window goes to the GPU
/// in as many writes as this cuts it into, each small enough to share a frame's uploads with
/// whatever else arrives.
const BAND_PIECES: i64 = 2;

/// Farther off than any sample of any level lies.
const OUT_OF_REACH: i64 = 1 << 40;

/// How many changed stretches a level keeps apart before it takes them for one.
const DIRTY_KEPT: usize = 16;

/// The grids of the ground a clipmap holds, shared with the area's.
#[derive(Clone)]
struct ClipGround {
    heights: Heightfield,
    paint: PaintMap,
    warmth: WarmthMap,
    made: MadeTerrains,
    liquid: LiquidSurface,
    liquids: LiquidMap,
    known_as: KnownAs,
}

/// A ground laid in a clipmap, and what is under way to keep the GPU's in step with it.
struct Laid {
    ground: ClipGround,
    layout: ClipmapLayout,
    levels: Vec<ClipLevel>,
    /// The finest level the sight wants, once there is a sight.
    finest: Option<u8>,
    /// The revision what is shown was worked out at.
    shown_at: Option<u64>,
}

impl Laid {
    fn new(ground: ClipGround, layout: ClipmapLayout) -> Laid {
        Laid {
            ground,
            layout,
            levels: (0..layout.levels).map(|_| ClipLevel::new()).collect(),
            finest: None,
            shown_at: None,
        }
    }
}

/// A level of a clipmap: where the sight wants its window, what its layer holds, and what is
/// being read into it.
struct ClipLevel {
    /// Where the window the sight wants begins: none while the sight wants nothing of the level.
    wanted: Option<(i64, i64)>,
    /// The samples the layer holds whole.
    held: Option<SampleRect>,
    filling: Option<Fill>,
    /// The samples that have changed since they were read, and what of them has.
    dirty: Vec<(SampleRect, Parts)>,
    /// What each piece tells, by its place among the level's pieces modulo the window's.
    pieces: Vec<PieceTold>,
}

impl ClipLevel {
    fn new() -> ClipLevel {
        ClipLevel {
            wanted: None,
            held: None,
            filling: None,
            dirty: Vec::new(),
            pieces: vec![PieceTold::default(); (WINDOW_PIECES * WINDOW_PIECES) as usize],
        }
    }

    /// Marks `parts` of the samples `rect` as changed since they were read: nothing for a level
    /// that holds nothing and reads nothing, which reads all it comes to hold as it is then.
    fn mark(&mut self, rect: SampleRect, parts: Parts) {
        if self.held.is_none() && self.filling.is_none() {
            return;
        }
        self.dirty.push((rect, parts));
        if self.dirty.len() > DIRTY_KEPT {
            let all = self.dirty.drain(..).reduce(Parts::both);
            self.dirty.extend(all);
        }
    }
}

impl Parts {
    /// The one stretch holding both of two, with whatever either reads.
    fn both(
        (rect, parts): (SampleRect, Parts),
        (other, more): (SampleRect, Parts),
    ) -> (SampleRect, Parts) {
        let either = if parts == more { parts } else { Parts::All };
        (rect.with(other), either)
    }
}

/// Samples on their way into a level's layer: read on a worker, then written a band at a time
/// as the frames' uploads allow, after which the layer holds `to` whole.
struct Fill {
    to: SampleRect,
    job: Job<Vec<Band>>,
    read: Option<VecDeque<Band>>,
    begun: bool,
}

/// What of a level's samples is read: all of it, or only the canopy over them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Parts {
    All,
    Canopy,
}

/// A few rows of pieces as the GPU takes them: what to write where in the level's layers, and
/// what each piece tells, row by row, where its ground was read.
struct Band {
    rect: SampleRect,
    writes: Vec<TexelWrite>,
    pieces: Option<Vec<PieceTold>>,
}

impl Band {
    fn bytes(&self) -> usize {
        self.writes.iter().map(|write| write.bytes.len()).sum()
    }
}

/// Texels of a layer of one texture: `size` of them from `origin`, row by row.
pub struct TexelWrite {
    pub texture: ClipmapTexture,
    pub layer: u32,
    pub origin: (u32, u32),
    pub size: (u32, u32),
    pub bytes: Vec<u8>,
}

impl ClipGround {
    fn laid(&self) -> LaidGround<'_> {
        LaidGround {
            paint: &self.paint,
            heights: &self.heights,
            warmth: &self.warmth,
            liquid: &self.liquid,
            made: &self.made,
        }
    }

    /// `parts` of the samples `rect` of `level`, whole pieces of a clipmap laid out as `layout`,
    /// under `canopy`, as the GPU takes them, in bands.
    fn read(
        &self,
        layout: ClipmapLayout,
        level: u8,
        rect: SampleRect,
        (parts, off): (Parts, &OffFrame),
        canopy: Option<&Canopy>,
    ) -> Vec<Band> {
        let top = self.heights.top();
        let spacing = ClipmapLayout::spacing(level);
        // A point reads the pixels on every side of it, so a piece tells the names a pixel
        // round it holds too.
        let ring = (rect.low.0 - 1, rect.low.1 - 1);
        let ringed = ((rect.columns() + 2) as u32, (rect.rows() + 2) as u32);
        let terrains: Vec<u8> = if parts == Parts::All || canopy.is_some_and(Canopy::grows) {
            level_block(
                |level, first, columns, rows| {
                    self.laid().whole(off).block_at(level, first, columns, rows)
                },
                (level, top),
                ring,
                ringed,
            )
        } else {
            Vec::new()
        };
        let ground = (parts == Parts::All).then(|| self.read_ground(level, rect, off));
        let liquids: Vec<u8> = if ground.is_some() {
            level_block(
                |level, first, columns, rows| {
                    self.liquids
                        .whole(off)
                        .block_at(level, first, columns, rows)
                },
                (level, top),
                ring,
                ringed,
            )
        } else {
            Vec::new()
        };
        let known = |known_as: &[u8]| -> Vec<u8> {
            let known = |&terrain: &u8| *known_as.get(usize::from(terrain)).unwrap_or(&terrain);
            terrains.iter().map(known).collect()
        };
        let (looks, grown) = (known(&self.known_as.looks), known(&self.known_as.grown));
        let read = Read {
            level,
            rect,
            spacing,
            ground: ground.as_ref(),
            grown: &grown,
            looks: &looks,
            liquids: &liquids,
            canopy,
        };
        let band_rows = BAND_PIECES * i64::from(layout.piece());
        (rect.low.1..rect.high.1)
            .step_by(band_rows as usize)
            .map(|first_row| {
                read.band(
                    SampleRect {
                        low: (rect.low.0, first_row),
                        high: (rect.high.0, (first_row + band_rows).min(rect.high.1)),
                    },
                    layout,
                )
            })
            .collect()
    }

    /// The ground's heights and the surface of its liquid over the samples `rect` of `level`
    /// and as far round them as the surface is worked out from.
    fn read_ground(&self, level: u8, rect: SampleRect, off: &OffFrame) -> GroundRead {
        let top = self.heights.top();
        let spacing = ClipmapLayout::spacing(level);
        // One more than the surface is worked out from, for the sample that ends the last piece.
        let margin = i64::from(surface::margin(spacing)) + 1;
        let around = (rect.low.0 - margin, rect.low.1 - margin);
        let (wide, tall) = (
            (rect.columns() + margin * 2) as u32,
            (rect.rows() + margin * 2) as u32,
        );
        let heights_from = |first, size| {
            level_block(
                |level, first, columns, rows| {
                    self.heights
                        .whole(off)
                        .block_kept(level, first, columns, rows)
                },
                (level, top),
                first,
                size,
            )
        };
        let liquid_from = |first, size| {
            level_block(
                |level, first, columns, rows| {
                    self.liquid
                        .whole(off)
                        .block_kept(level, first, columns, rows)
                },
                (level, top),
                first,
                size,
            )
        };
        let heights: Vec<GroundHeight> = heights_from(around, (wide, tall));
        let liquid: Vec<LiquidLevel> = liquid_from(around, (wide, tall));
        let wet: Vec<bool> = wet(&heights, &liquid).collect();
        let falls = if wet.iter().any(|wet| *wet) {
            // The fall is read farther round than the shore, on a block of its own.
            let far = fall_margin(spacing);
            let wider = (wide + far as u32 * 2, tall + far as u32 * 2);
            let around = (around.0 - far as i64, around.1 - far as i64);
            LiquidFalls::read(
                &standing(&heights_from(around, wider), &liquid_from(around, wider)),
                wider.0 as usize,
                spacing,
            )
            .block((far, far), wide as usize, tall as usize)
        } else {
            vec![Vec2::ZERO; heights.len()]
        };
        let levels = surface_levels(&heights, &liquid, wide as usize);
        let ground: Vec<f64> = heights.iter().map(|height| height.meters().0).collect();
        let shapes = surface_shapes(&ground, &levels, &falls, wide as usize, spacing);
        GroundRead {
            margin,
            wide: wide as usize,
            ground,
            levels,
            wet,
            shapes,
        }
    }
}

/// The ground read over a rectangle of a level and `margin` samples round it, `wide` across:
/// its heights, the surface's levels and shapes, and where it is wet.
struct GroundRead {
    margin: i64,
    wide: usize,
    ground: Vec<f64>,
    levels: Vec<f64>,
    wet: Vec<bool>,
    shapes: Vec<[u16; 3]>,
}

/// What was read of the rectangle `rect` of `level`: its ground, where that was read, the
/// terrains and liquids over it and a pixel round it, and the canopy over it.
struct Read<'a> {
    level: u8,
    rect: SampleRect,
    spacing: Meters,
    ground: Option<&'a GroundRead>,
    /// The terrains by what the canopy grows over them by.
    grown: &'a [u8],
    /// The looks the ground is drawn in.
    looks: &'a [u8],
    liquids: &'a [u8],
    canopy: Option<&'a Canopy>,
}

impl GroundRead {
    /// Where the sample `(column, row)` lies among those read round `rect`.
    fn at(&self, rect: SampleRect, column: i64, row: i64) -> usize {
        (row - rect.low.1 + self.margin) as usize * self.wide
            + (column - rect.low.0 + self.margin) as usize
    }
}

impl Read<'_> {
    /// Where the pixel `(column, row)` lies among those read with the ring.
    fn pixel(&self, column: i64, row: i64) -> usize {
        (row - self.rect.low.1 + 1) as usize * (self.rect.columns() + 2) as usize
            + (column - self.rect.low.0 + 1) as usize
    }

    /// The samples `rect` of what was read, as the GPU takes them.
    fn band(&self, rect: SampleRect, layout: ClipmapLayout) -> Band {
        let level = u32::from(self.level);
        let mut writes = self.canopy_writes(rect, layout);
        let Some(ground) = self.ground else {
            return Band {
                rect,
                writes,
                pieces: None,
            };
        };
        let texels = (rect.columns() * rect.rows()) as usize;
        let mut heights: Vec<[f32; 2]> = Vec::with_capacity(texels);
        let mut surface: Vec<[u16; 4]> = Vec::with_capacity(texels);
        for row in rect.low.1..rect.high.1 {
            for column in rect.low.0..rect.high.0 {
                let at = ground.at(self.rect, column, row);
                let pixel = self.pixel(column, row);
                heights.push([ground.ground[at] as f32, ground.levels[at] as f32]);
                let [east, south, shore] = ground.shapes[at];
                let lying = u16::from(self.looks[pixel]) | u16::from(self.liquids[pixel]) << 8;
                surface.push([east, south, shore, lying]);
            }
        }
        let piece = i64::from(layout.piece());
        let pieces = (rect.low.1..rect.high.1)
            .step_by(piece as usize)
            .flat_map(|row| {
                (rect.low.0..rect.high.0)
                    .step_by(piece as usize)
                    .map(move |column| (column, row))
            })
            .map(|first| self.told(ground, first, piece))
            .collect();
        writes.extend(texel_writes(
            (ClipmapTexture::Heights, level),
            rect,
            layout.side,
            bytemuck::cast_slice(&heights),
        ));
        writes.extend(texel_writes(
            (ClipmapTexture::Surface, level),
            rect,
            layout.side,
            bytemuck::cast_slice(&surface),
        ));
        Band {
            rect,
            writes,
            pieces: Some(pieces),
        }
    }

    /// The canopy over the samples `rect`, as the GPU takes it: bare where none is known.
    fn canopy_writes(&self, rect: SampleRect, layout: ClipmapLayout) -> Vec<TexelWrite> {
        let per_texel = i64::from(CANOPY_TEXEL_SAMPLES);
        let texels = SampleRect {
            low: (
                rect.low.0.div_euclid(per_texel),
                rect.low.1.div_euclid(per_texel),
            ),
            high: (
                rect.high.0.div_euclid(per_texel),
                rect.high.1.div_euclid(per_texel),
            ),
        };
        let (across, down) = (texels.columns() as usize, texels.rows() as usize);
        let band_texels = across * down;
        let over = self.canopy.map(|canopy| {
            let painted: Vec<u8> = if canopy.grows() {
                (rect.low.1..rect.high.1)
                    .flat_map(|row| {
                        let from = self.pixel(rect.low.0, row);
                        self.grown[from..from + rect.columns() as usize]
                            .iter()
                            .copied()
                    })
                    .collect()
            } else {
                Vec::new()
            };
            let spacing = self.spacing.0;
            let bounds = Rect::new(
                Pos::new(
                    GROUND_ORIGIN.x + rect.low.0 as f64 * spacing,
                    GROUND_ORIGIN.y + rect.low.1 as f64 * spacing,
                ),
                Size::new(
                    rect.columns() as f64 * spacing,
                    rect.rows() as f64 * spacing,
                ),
            );
            canopy.over(bounds, (across, down), &painted)
        });
        let bare = (vec![0u8; band_texels * 4], vec![0u8; band_texels * 8]);
        let side = layout.side / CANOPY_TEXEL_SAMPLES;
        (0..CANOPY_BANDS.len())
            .flat_map(|band| {
                let layer = u32::from(self.level) * CANOPY_BANDS.len() as u32 + band as u32;
                let (colors, props) = match &over {
                    Some(over) => (
                        &over.colors[band * band_texels * 4..(band + 1) * band_texels * 4],
                        &over.props[band * band_texels * 8..(band + 1) * band_texels * 8],
                    ),
                    None => (&bare.0[..], &bare.1[..]),
                };
                let mut writes =
                    texel_writes((ClipmapTexture::Canopy, layer), texels, side, colors);
                writes.extend(texel_writes(
                    (ClipmapTexture::CanopyProps, layer),
                    texels,
                    side,
                    props,
                ));
                writes
            })
            .collect()
    }

    /// What the piece from the sample `first`, `piece` samples across, tells.
    fn told(&self, ground: &GroundRead, first: (i64, i64), piece: i64) -> PieceTold {
        let (mut low, mut high) = (f64::MAX, f64::MIN);
        for row in first.1..=first.1 + piece {
            for column in first.0..=first.0 + piece {
                let at = ground.at(self.rect, column, row);
                low = low.min(ground.ground[at]);
                high = high.max(ground.ground[at]).max(ground.levels[at]);
            }
        }
        let mut wet = false;
        let reach = surface::LEVEL_RUNS_ON as i64;
        for row in first.1 - reach..=first.1 + piece + reach {
            let from = ground.at(self.rect, first.0 - reach, row);
            wet |= ground.wet[from..=from + (piece + reach * 2) as usize]
                .iter()
                .any(|wet| *wet);
        }
        let names = |pixels: &[u8]| {
            (first.1 - 1..=first.1 + piece)
                .map(|row| {
                    let from = self.pixel(first.0 - 1, row);
                    PaintNames::of(&pixels[from..=from + piece as usize + 1])
                })
                .fold(PaintNames::default(), PaintNames::with)
        };
        PieceTold {
            low: low as f32,
            high: high as f32,
            looks: names(self.looks),
            // Ground no liquid stands on or beside has none of the liquids on it, whatever the
            // liquid map says there.
            liquids: if wet {
                names(self.liquids)
            } else {
                PaintNames::default()
            },
            ..PieceTold::default()
        }
    }
}

/// The `columns` × `rows` values of `level` from `first`, row by row, as `read` reads the
/// levels a ground has, of which `top` is the coarsest: of a level above it, every value is the
/// top level's at the same place.
fn level_block<T: Copy>(
    read: impl Fn(u8, (i64, i64), u32, u32) -> Vec<T>,
    (level, top): (u8, u8),
    first: (i64, i64),
    (columns, rows): (u32, u32),
) -> Vec<T> {
    if level <= top {
        return read(level, first, columns, rows);
    }
    let stride = 1i64 << (level - top);
    let side = TILE_PIXELS + 1;
    let whole = read(top, (0, 0), side, side);
    let at = |value: i64| (value * stride).clamp(0, i64::from(side) - 1) as usize;
    (0..i64::from(rows))
        .flat_map(|row| (0..i64::from(columns)).map(move |column| (column, row)))
        .map(|(column, row)| whole[at(first.1 + row) * side as usize + at(first.0 + column)])
        .collect()
}

/// The writes that put `bytes`, the texels of `rect` row by row, into the layer `layer` of
/// `texture`, `side` texels across, in which a texel lies at its place modulo the side: one for
/// each part of the rectangle the layer's edges cut it into.
fn texel_writes(
    (texture, layer): (ClipmapTexture, u32),
    rect: SampleRect,
    side: u32,
    bytes: &[u8],
) -> Vec<TexelWrite> {
    let texel = texture.texel_bytes();
    let side = i64::from(side);
    let parts = |low: i64, high: i64| {
        let wraps = (low.div_euclid(side) + 1) * side;
        if wraps < high {
            vec![(low, wraps), (wraps, high)]
        } else {
            vec![(low, high)]
        }
    };
    let mut writes = Vec::new();
    for (first_row, past_row) in parts(rect.low.1, rect.high.1) {
        for (first, past) in parts(rect.low.0, rect.high.0) {
            let across = (past - first) as usize * texel;
            let mut part = Vec::with_capacity(across * (past_row - first_row) as usize);
            for row in first_row..past_row {
                let from =
                    ((row - rect.low.1) * rect.columns() + first - rect.low.0) as usize * texel;
                part.extend_from_slice(&bytes[from..from + across]);
            }
            writes.push(TexelWrite {
                texture,
                layer,
                origin: (
                    first.rem_euclid(side) as u32,
                    first_row.rem_euclid(side) as u32,
                ),
                size: ((past - first) as u32, (past_row - first_row) as u32),
                bytes: part,
            });
        }
    }
    writes
}

/// What the main world asks the GPU to write into a clipmap, in order.
pub enum ClipmapWrite {
    /// The clipmap's textures made anew for a ground of `layout`, blank.
    Lay(ClipmapLayout),
    /// Texels written into a layer.
    Texels(TexelWrite),
}

/// Work on a worker, and what it came to once taken back: never in the frame it was handed out
/// in, so the work handed out in one frame runs side by side whatever the handoff.
enum Job<T> {
    Working {
        task: WorkTask<T>,
        handed: FrameCount,
    },
    Done(T),
    Taken,
}

impl<T: Send + 'static> Job<T> {
    fn spawn(
        jobs: &Work,
        work: impl FnOnce(&OffFrame) -> T + Send + 'static,
        now: FrameCount,
    ) -> Job<T> {
        Job::Working {
            task: jobs.spawn(&READING_GROUND, off_frame(work)),
            handed: now,
        }
    }

    /// What the work came to, once: taken back as `handoff` takes work once a frame has passed
    /// since it was handed out.
    fn take(&mut self, handoff: Handoff, now: FrameCount) -> Option<T> {
        if matches!(self, Job::Working { handed, .. } if handed.0 != now.0)
            && let Job::Working { task, handed } = std::mem::replace(self, Job::Taken)
        {
            *self = match handoff.take(task) {
                Ok(done) => Job::Done(done),
                Err(task) => Job::Working { task, handed },
            };
        }
        match std::mem::replace(self, Job::Taken) {
            Job::Done(done) => Some(done),
            other => {
                *self = other;
                None
            }
        }
    }
}

/// Keeps the GPU's clipmaps in step with the grounds laid and the sights followed: reads what
/// each level's window is to take in, the coarsest level first, and writes what was read
/// within the frame's budget of uploads.
fn keep_clipmaps(
    work: Res<Work>,
    mut clipmaps: Query<&mut GroundClipmap>,
    mut budget: UploadBudget,
    handoff: Option<Res<Handoff>>,
    frame: Res<FrameCount>,
) {
    let handoff = handoff.as_deref().copied().unwrap_or_default();
    for mut clipmap in &mut clipmaps {
        let clipmap = clipmap.bypass_change_detection();
        let Some(laid) = &mut clipmap.laid else {
            continue;
        };
        laid.begin_fills(&work, clipmap.canopy.as_ref(), *frame);
        let read = laid.write_fills(&mut clipmap.writes, &mut budget, handoff, *frame);
        if let Some(samples) = read {
            clipmap.read += samples;
            clipmap.revision += 1;
        }
        if laid.shown_at != Some(clipmap.revision) {
            laid.shown_at = Some(clipmap.revision);
            clipmap.shown = Arc::new(laid.shown());
        }
    }
}

impl Laid {
    /// Sets a worker to read what each level's window is yet to take in, a level whose layer
    /// is being filled once that is done: the samples of the window the sight wants that the
    /// layer doesn't hold, then those whose ground has changed.
    fn begin_fills(&mut self, work: &Work, canopy: Option<&Arc<Canopy>>, now: FrameCount) {
        let layout = self.layout;
        for (level, state) in (0..).zip(&mut self.levels) {
            let Some(wanted) = state.wanted else {
                continue;
            };
            let window = SampleRect::window(wanted, layout.side);
            // A fill toward a window the sight has left behind is let go of.
            if state
                .filling
                .as_ref()
                .is_some_and(|fill| fill.to.meet(window).is_none())
            {
                state.filling = None;
            }
            if state.filling.is_some() {
                continue;
            }
            let regions: Vec<(SampleRect, Parts)> = match state.held {
                Some(held) if held == window => {
                    let dirty = state
                        .dirty
                        .drain(..)
                        .filter_map(|(rect, parts)| Some((rect.meet(window)?, parts)))
                        .reduce(Parts::both);
                    let Some(dirty) = dirty else {
                        continue;
                    };
                    vec![dirty]
                }
                Some(held) => (window.less(held).into_iter())
                    .map(|rect| (rect, Parts::All))
                    .collect(),
                None => vec![(window, Parts::All)],
            };
            let (ground, canopy) = (self.ground.clone(), canopy.cloned());
            state.filling = Some(Fill {
                to: window,
                job: Job::spawn(
                    work,
                    move |off| {
                        regions
                            .iter()
                            .flat_map(|&(region, parts)| {
                                ground.read(layout, level, region, (parts, off), canopy.as_deref())
                            })
                            .collect()
                    },
                    now,
                ),
                read: None,
                begun: false,
            });
        }
    }

    /// Writes what the fills have read, the coarsest level's first, as far as `budget` goes:
    /// how many samples of the ground that wrote, none when nothing was written and what is
    /// drawn stays as it is.
    fn write_fills(
        &mut self,
        writes: &mut Vec<ClipmapWrite>,
        budget: &mut UploadBudget,
        handoff: Handoff,
        now: FrameCount,
    ) -> Option<u64> {
        let layout = self.layout;
        let mut changed = None;
        for state in self.levels.iter_mut().rev() {
            let Some(fill) = &mut state.filling else {
                continue;
            };
            if fill.read.is_none() {
                fill.read = fill.job.take(handoff, now).map(VecDeque::from);
            }
            let Some(read) = &mut fill.read else {
                continue;
            };
            while let Some(band) = read.front() {
                if !budget.spend(band.bytes()) {
                    return changed;
                }
                if !std::mem::replace(&mut fill.begun, true) && state.held != Some(fill.to) {
                    // The pieces that left give their texels to those coming in, so until
                    // the last of them is written the layer holds only what both windows do.
                    state.held = state.held.and_then(|held| held.meet(fill.to));
                }
                let Some(band) = read.pop_front() else {
                    break;
                };
                let piece = i64::from(layout.piece());
                let places = (band.rect.low.1..band.rect.high.1)
                    .step_by(piece as usize)
                    .flat_map(|row| {
                        (band.rect.low.0..band.rect.high.0)
                            .step_by(piece as usize)
                            .map(move |column| (column.div_euclid(piece), row.div_euclid(piece)))
                    });
                let samples = match &band.pieces {
                    Some(_) => (band.rect.columns() * band.rect.rows()) as u64,
                    None => 0,
                };
                for (place, told) in places.zip(band.pieces.into_iter().flatten()) {
                    state.pieces[piece_slot(place)] = PieceTold {
                        read: Some(Stamp::next()),
                        ..told
                    };
                }
                writes.extend(band.writes.into_iter().map(ClipmapWrite::Texels));
                changed = Some(changed.unwrap_or(0) + samples);
            }
            state.held = Some(fill.to);
            state.filling = None;
            changed.get_or_insert(0);
        }
        changed
    }

    /// What is drawn of the levels as their layers hold them: every level from the coarsest
    /// down to the first that holds nothing, each within the level above it less the rim that
    /// level morphs over, so where two levels meet the finer one's points have moved onto the
    /// coarser one's and the coarser one's stand where they are.
    fn shown(&self) -> ClipmapShown {
        let layout = self.layout;
        let piece = i64::from(layout.piece());
        let mut levels: Vec<ShownLevel> = Vec::new();
        for (level, state) in (0..layout.levels).zip(&self.levels).rev() {
            let Some(held) = state.held else {
                break;
            };
            let ground = SampleRect {
                low: (0, 0),
                high: layout.last(level),
            };
            let mut morphs = layout.drawn_of(held).past_edges_of(ground);
            if let Some(above) = levels.last() {
                let Some(met) = morphs.meet(above.morphs.shrunk(piece).doubled()) else {
                    break;
                };
                morphs = met;
            }
            let Some(drawn) = morphs.meet(ground) else {
                break;
            };
            let unmorphed = morphs.shrunk(piece);
            let above = levels.last().map(|above| above.level);
            let pieces = ShownPieces::over(drawn, piece, |place| {
                let mut told = state.pieces[piece_slot(place)];
                let first = (place.0 * piece, place.1 * piece);
                let inside = unmorphed.contains(first)
                    && unmorphed.contains((first.0 + piece, first.1 + piece));
                if let Some(above) = above.filter(|_| !inside) {
                    // A piece that morphs takes heights of the level above.
                    let coarse = &self.levels[usize::from(above)];
                    for (nth, corner) in [(0, 0), (1, 0), (0, 1), (1, 1)].into_iter().enumerate() {
                        let beside = (
                            (place.0 + corner.0).div_euclid(2),
                            (place.1 + corner.1).div_euclid(2),
                        );
                        let lies = coarse.held.is_some_and(|held| {
                            held.contains((beside.0 * piece, beside.1 * piece))
                        });
                        if lies {
                            let over = coarse.pieces[piece_slot(beside)];
                            told.low = told.low.min(over.low);
                            told.high = told.high.max(over.high);
                            told.morphs_onto[nth] = over.read;
                        }
                    }
                }
                told
            });
            levels.push(ShownLevel {
                level,
                morphs,
                drawn,
                held,
                pieces,
            });
        }
        levels.reverse();
        let highest = (levels.iter())
            .flat_map(|level| level.pieces.iter())
            .map(|(_, told)| told.high)
            .fold(f32::MIN, f32::max);
        ClipmapShown {
            layout: Some(layout),
            levels,
            highest,
        }
    }
}

/// Where the piece at `place` among its level's lies among those a window holds.
fn piece_slot(place: (i64, i64)) -> usize {
    let pieces = i64::from(WINDOW_PIECES);
    (place.1.rem_euclid(pieces) * pieces + place.0.rem_euclid(pieces)) as usize
}

/// The writes the render world is yet to make into a terrain's clipmap.
#[derive(Component, Default)]
struct ClipmapWrites(Vec<ClipmapWrite>);

fn extract_writes(mut main: ResMut<MainWorld>, mut commands: Commands) {
    let main: &mut World = &mut main;
    let mut clipmaps = main.query::<(&RenderEntity, &mut GroundClipmap)>();
    for (render, mut clipmap) in clipmaps.iter_mut(main) {
        if clipmap.writes.is_empty() {
            continue;
        }
        let writes = clipmap.bypass_change_detection().take_writes();
        commands.entity(render.id()).insert(ClipmapWrites(writes));
    }
}

fn write_clipmaps(
    mut commands: Commands,
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
    mut clipmaps: Query<(Entity, &mut ClipmapWrites, Option<&mut GpuClipmap>)>,
    mut uploaded: ResMut<UploadedBytes>,
) {
    for (entity, mut writes, mut held) in &mut clipmaps {
        let mut laid: Option<GpuClipmap> = None;
        for write in writes.0.drain(..) {
            match write {
                ClipmapWrite::Lay(layout) => laid = Some(GpuClipmap::new(&device, layout)),
                ClipmapWrite::Texels(write) => {
                    let Some(clipmap) = laid.as_mut().or(held.as_deref_mut()) else {
                        continue;
                    };
                    clipmap.write(&queue, &write);
                    uploaded.0 += write.bytes.len() as u64;
                }
            }
        }
        if let Some(laid) = laid {
            commands.entity(entity).insert(laid);
        }
    }
}

impl GpuClipmap {
    fn new(device: &RenderDevice, layout: ClipmapLayout) -> GpuClipmap {
        let all = [
            ClipmapTexture::Heights,
            ClipmapTexture::Surface,
            ClipmapTexture::Canopy,
            ClipmapTexture::CanopyProps,
        ];
        let textures = all
            .into_iter()
            .map(|which| {
                let texture = device.create_texture(&TextureDescriptor {
                    label: Some("ground clipmap"),
                    size: Extent3d {
                        width: which.side(layout),
                        height: which.side(layout),
                        depth_or_array_layers: which.layers(layout),
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: TextureDimension::D2,
                    format: which.format(),
                    usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
                    view_formats: &[],
                });
                let view = texture.create_view(&TextureViewDescriptor {
                    dimension: Some(TextureViewDimension::D2Array),
                    ..default()
                });
                (which, texture, view)
            })
            .collect();
        let bytes: u64 = all
            .into_iter()
            .map(|which| {
                u64::from(which.layers(layout))
                    * u64::from(which.side(layout)).pow(2)
                    * which.texel_bytes() as u64
            })
            .sum();
        GpuClipmap {
            layout,
            textures,
            _held: CLIPMAPS.hold(bytes),
        }
    }

    fn write(&self, queue: &RenderQueue, write: &TexelWrite) {
        let Some((_, texture, _)) = self
            .textures
            .iter()
            .find(|(which, ..)| *which == write.texture)
        else {
            return;
        };
        queue.write_texture(
            TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: Origin3d {
                    x: write.origin.0,
                    y: write.origin.1,
                    z: write.layer,
                },
                aspect: TextureAspect::All,
            },
            &write.bytes,
            TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(write.size.0 * write.texture.texel_bytes() as u32),
                rows_per_image: Some(write.size.1),
            },
            Extent3d {
                width: write.size.0,
                height: write.size.1,
                depth_or_array_layers: 1,
            },
        );
    }
}

impl ClipmapTexture {
    fn format(self) -> TextureFormat {
        match self {
            ClipmapTexture::Heights => TextureFormat::Rg32Float,
            ClipmapTexture::Surface => TextureFormat::Rgba16Uint,
            ClipmapTexture::Canopy => TextureFormat::Rgba8UnormSrgb,
            ClipmapTexture::CanopyProps => TextureFormat::Rgba16Unorm,
        }
    }

    pub fn texel_bytes(self) -> usize {
        match self {
            ClipmapTexture::Heights | ClipmapTexture::Surface | ClipmapTexture::CanopyProps => 8,
            ClipmapTexture::Canopy => 4,
        }
    }

    /// The texels along a layer's side.
    pub fn side(self, layout: ClipmapLayout) -> u32 {
        match self {
            ClipmapTexture::Heights | ClipmapTexture::Surface => layout.side,
            ClipmapTexture::Canopy | ClipmapTexture::CanopyProps => {
                layout.side / CANOPY_TEXEL_SAMPLES
            }
        }
    }

    /// The layers of the texture: an array of one layer would bind as a plain texture.
    pub fn layers(self, layout: ClipmapLayout) -> u32 {
        let levels = u32::from(layout.levels);
        match self {
            ClipmapTexture::Heights | ClipmapTexture::Surface => levels.max(2),
            ClipmapTexture::Canopy | ClipmapTexture::CanopyProps => {
                levels * CANOPY_BANDS.len() as u32
            }
        }
    }
}
