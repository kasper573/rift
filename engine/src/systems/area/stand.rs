//! The props that the stands of an area's terrains grow over its ground, laid out a chunk at a
//! time from the stand's seed and the chunk's place, where the terrain paints the ground: any
//! machine lays out any chunk alike on its own, so a stand over ground of any size costs only the
//! ground looked at.

use std::collections::HashMap;

use crate::core::content::Content;
use crate::core::ground::{LaidGround, SAMPLES_PER_METER};
use crate::core::math::{Offset, Pos, Rect, Rng};
use crate::core::units::{Degrees, Meters};
use crate::systems::area::PropPlacement;
use crate::systems::area::prop::{Footprint, PropId, ScatterClearing, Wades};
use crate::systems::area::scenery::expand::{SceneryChunk, mixed_seed};
use crate::systems::area::terrain::{Stand, TerrainId};

/// The stands of an area's terrains, by each terrain's place in the area's list.
#[derive(Clone, Debug, Default)]
pub struct Stands {
    by_slot: Vec<Option<Stand>>,
    footprints: HashMap<PropId, Footprint>,
}

impl Stands {
    pub fn of(content: &Content, terrains: &[TerrainId]) -> Stands {
        let by_slot: Vec<Option<Stand>> = terrains
            .iter()
            .map(|terrain| terrain.get(content).stand.clone())
            .collect();
        let footprints = by_slot
            .iter()
            .flatten()
            .flat_map(|stand| &stand.props)
            .map(|&prop| (prop, prop.get(content).footprint.clone()))
            .collect();
        Stands {
            by_slot,
            footprints,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.by_slot.iter().all(Option::is_none)
    }

    /// The stand of each terrain, by the terrain's place in the area's list.
    pub fn slots(&self) -> &[Option<Stand>] {
        &self.by_slot
    }

    /// Every prop a stand grows, once each.
    pub fn kinds(&self) -> impl Iterator<Item = PropId> + '_ {
        self.footprints.keys().copied()
    }

    /// The props the stands grow in `chunk` of `ground`, as `laid` lays it, clear of the ground
    /// `clearing` keeps: the same, bit for bit and in the same order, on every machine.
    pub fn props_in(
        &self,
        laid: LaidGround<'_>,
        clearing: &ScatterClearing,
        ground: Rect<Meters>,
        chunk: SceneryChunk,
    ) -> Vec<PropPlacement> {
        if self.is_empty() {
            return Vec::new();
        }
        let paint = PaintBlock::under(laid, ground, chunk);
        self.grown_in(
            &paint,
            ground,
            chunk,
            |_, _| true,
            |placed, wades| clearing.lets_grow(placed, wades),
        )
    }

    /// The props of [`Stands::props_in`] that `shows` takes, of the stands it takes when asked
    /// with no prop, each stand by its terrain's place: where `paint`, the paint of a stretch of
    /// the ground holding the chunk at whatever level, has the stand's terrain, and by the water
    /// and the ground read no finer than `spacing`, or at their finest with none. A prop is asked
    /// about its ground only once `shows` takes it, so a view from far off, which takes few,
    /// reads little.
    pub fn props_shown_in(
        &self,
        paint: &PaintBlock,
        clearing: &ScatterClearing,
        (ground, chunk): (Rect<Meters>, SceneryChunk),
        spacing: Option<Meters>,
        shows: impl Fn(usize, Option<&PropPlacement>) -> bool,
    ) -> Vec<PropPlacement> {
        self.grown_in(paint, ground, chunk, shows, |placed, wades| match spacing {
            Some(spacing) => clearing.lets_grow_from_afar(placed, wades, spacing),
            None => clearing.lets_grow(placed, wades),
        })
    }

    /// The props the stands grow in every chunk of `ground` that `rect` reaches into.
    pub fn props_within(
        &self,
        laid: LaidGround<'_>,
        clearing: &ScatterClearing,
        ground: Rect<Meters>,
        rect: Rect<Meters>,
    ) -> Vec<PropPlacement> {
        if self.is_empty() {
            return Vec::new();
        }
        SceneryChunk::within(ground, rect)
            .iter()
            .flat_map(|chunk| self.props_in(laid, clearing, ground, chunk))
            .collect()
    }

    /// The outlines of the ground the props the stands grow in every chunk of `ground` that
    /// `rect` reaches into take up.
    pub fn outlines_within(
        &self,
        laid: LaidGround<'_>,
        clearing: &ScatterClearing,
        ground: Rect<Meters>,
        rect: Rect<Meters>,
    ) -> Vec<Vec<Pos<Meters>>> {
        self.props_within(laid, clearing, ground, rect)
            .iter()
            .flat_map(|placed| {
                self.footprints
                    .get(&placed.prop)
                    .map(|footprint| footprint.outlines(placed.at, placed.yaw, placed.scale))
                    .unwrap_or_default()
            })
            .collect()
    }

    /// The props the stands `shows` takes (asked with no prop, by the place of the stand's
    /// terrain) grow in `chunk`, those it takes of them, where `paint` has the stand's terrain
    /// and `lets` lets them grow.
    fn grown_in(
        &self,
        paint: &PaintBlock,
        ground: Rect<Meters>,
        chunk: SceneryChunk,
        shows: impl Fn(usize, Option<&PropPlacement>) -> bool,
        lets: impl Fn(&PropPlacement, &Wades) -> bool,
    ) -> Vec<PropPlacement> {
        let bounds = chunk.bounds(ground);
        let mut props = Vec::new();
        for (slot, stand) in self.by_slot.iter().enumerate() {
            let Some(stand) = stand.as_ref().filter(|_| shows(slot, None)) else {
                continue;
            };
            let mut rng = Rng::new(mixed_seed(
                stand.seed,
                [STAND_SALT, 0, u64::from(chunk.row), u64::from(chunk.column)],
            ));
            let wades = Wades::new(stand.wading, stand.seed);
            let expected = bounds.area() * f64::from(stand.per_square_meter);
            let count =
                expected.floor() as u32 + u32::from(f64::from(rng.rand_float()) < expected.fract());
            for _ in 0..count {
                let prop = *rng.choose(&stand.props).expect("a stand grows some prop");
                let (x, y) = (rng.rand_float(), rng.rand_float());
                let yaw = Degrees(rng.rand_float() * 360.0);
                let scale =
                    stand.scale.min + rng.rand_float() * (stand.scale.max - stand.scale.min);
                let at = bounds.origin
                    + Offset::new(
                        f64::from(x) * bounds.size.width,
                        f64::from(y) * bounds.size.height,
                    );
                let placed = PropPlacement {
                    prop,
                    at,
                    yaw,
                    scale,
                    sunk: Meters::default(),
                };
                let grows = ground.contains(at)
                    && shows(slot, Some(&placed))
                    && paint.at(at) == Some(slot)
                    && lets(&placed, &wades);
                if grows {
                    props.push(placed);
                }
            }
        }
        props
    }
}

/// The paint under a stretch of the ground at one of its levels, as the stands read which
/// terrain lies where: a chunk's own at the finest, or a wider stretch's at a coarser level, so
/// what stands far off reads no fine ground.
pub struct PaintBlock {
    pixels: Vec<u8>,
    origin: Pos<Meters>,
    per_meter: f64,
    columns: u32,
    rows: u32,
}

impl PaintBlock {
    /// The finest paint under `chunk` of `ground`, as `laid` lays it.
    pub fn under(laid: LaidGround<'_>, ground: Rect<Meters>, chunk: SceneryChunk) -> PaintBlock {
        PaintBlock::over(laid, ground, (chunk, 1), 0)
    }

    /// The paint of `level` under the `chunks` chunks each way of `ground` from `first`, as
    /// `laid` lays it: `chunks` a power of two, and `level` no coarser than leaves the stretch a
    /// pixel.
    pub fn over(
        laid: LaidGround<'_>,
        ground: Rect<Meters>,
        (first, chunks): (SceneryChunk, u32),
        level: u8,
    ) -> PaintBlock {
        let pixel = |chunk: u32| (i64::from(chunk) * i64::from(CHUNK_PIXELS)) >> level;
        let side = ((chunks * CHUNK_PIXELS) >> level).max(1);
        PaintBlock {
            pixels: laid.block_at(level, (pixel(first.column), pixel(first.row)), side, side),
            origin: first.bounds(ground).origin,
            per_meter: f64::from(SAMPLES_PER_METER) / f64::from(1u32 << level),
            columns: side,
            rows: side,
        }
    }

    /// The terrain's place painting `at`, the nearest pixel's past the stretch's edges.
    fn at(&self, at: Pos<Meters>) -> Option<usize> {
        let column = ((at.x - self.origin.x) * self.per_meter).floor();
        let row = ((at.y - self.origin.y) * self.per_meter).floor();
        let index = row.clamp(0.0, f64::from(self.rows - 1)) as usize * self.columns as usize
            + column.clamp(0.0, f64::from(self.columns - 1)) as usize;
        self.pixels.get(index).map(|&pixel| usize::from(pixel))
    }
}

/// The pixels of paint along a chunk's side.
const CHUNK_PIXELS: u32 = SceneryChunk::SIDE.0 as u32 * SAMPLES_PER_METER;

/// Sets the seeds of stands apart from those of covers drawn from the same seed.
const STAND_SALT: u64 = 0x0053_5441_4e44;
