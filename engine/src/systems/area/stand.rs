//! The props that the stands of an area's terrains grow over its ground, laid out a chunk at a
//! time from the stand's seed and the chunk's place, where the terrain paints the ground: any
//! machine lays out any chunk alike on its own, so a stand over ground of any size costs only the
//! ground looked at.

use std::collections::HashMap;

use crate::core::content::Content;
use crate::core::ground::{PaintMap, SAMPLES_PER_METER};
use crate::core::math::{Offset, Pos, Rect, Rng};
use crate::core::units::{Degrees, Meters};
use crate::systems::area::PropPlacement;
use crate::systems::area::prop::{Footprint, PropId, ScatterClearing};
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

    /// Whether a stand grows any prop that, at the largest scale it grows it, spans at least
    /// `least` metres, as `extent_of` tells how wide each prop's model is.
    pub fn grows_wider_than(&self, least: f64, extent_of: impl Fn(PropId) -> Option<f64>) -> bool {
        self.by_slot.iter().flatten().any(|stand| {
            stand.props.iter().any(|&prop| {
                extent_of(prop).is_some_and(|extent| extent * f64::from(stand.scale.max) >= least)
            })
        })
    }

    /// The props the stands grow in `chunk` of `ground`, as `paint` paints it, clear of the ground
    /// `clearing` keeps: the same, bit for bit and in the same order, on every machine.
    pub fn props_in(
        &self,
        paint: &PaintMap,
        clearing: &ScatterClearing,
        ground: Rect<Meters>,
        chunk: SceneryChunk,
    ) -> Vec<PropPlacement> {
        self.grown_in(paint, clearing, ground, chunk, |_| true)
    }

    /// The props of [`Stands::props_in`] that stands growing their props at least `apart` metres
    /// apart on the whole grow.
    pub fn props_apart_in(
        &self,
        paint: &PaintMap,
        clearing: &ScatterClearing,
        ground: Rect<Meters>,
        chunk: SceneryChunk,
        apart: f64,
    ) -> Vec<PropPlacement> {
        self.grown_in(paint, clearing, ground, chunk, |stand| {
            f64::from(stand.per_square_meter) * apart * apart <= 1.0
        })
    }

    /// The props the stands grow in every chunk of `ground` that `rect` reaches into.
    pub fn props_within(
        &self,
        paint: &PaintMap,
        clearing: &ScatterClearing,
        ground: Rect<Meters>,
        rect: Rect<Meters>,
    ) -> Vec<PropPlacement> {
        if self.is_empty() {
            return Vec::new();
        }
        SceneryChunk::within(ground, rect)
            .iter()
            .flat_map(|chunk| self.props_in(paint, clearing, ground, chunk))
            .collect()
    }

    /// The outlines of the ground the props the stands grow in every chunk of `ground` that
    /// `rect` reaches into take up.
    pub fn outlines_within(
        &self,
        paint: &PaintMap,
        clearing: &ScatterClearing,
        ground: Rect<Meters>,
        rect: Rect<Meters>,
    ) -> Vec<Vec<Pos<Meters>>> {
        self.props_within(paint, clearing, ground, rect)
            .iter()
            .flat_map(|placed| {
                self.footprints
                    .get(&placed.prop)
                    .map(|footprint| footprint.outlines(placed.at, placed.yaw, placed.scale))
                    .unwrap_or_default()
            })
            .collect()
    }

    fn grown_in(
        &self,
        paint: &PaintMap,
        clearing: &ScatterClearing,
        ground: Rect<Meters>,
        chunk: SceneryChunk,
        grows: impl Fn(&Stand) -> bool,
    ) -> Vec<PropPlacement> {
        if !self.by_slot.iter().flatten().any(&grows) {
            return Vec::new();
        }
        let bounds = chunk.bounds(ground);
        let side = CHUNK_PIXELS;
        let first = (
            i64::from(chunk.column) * i64::from(side),
            i64::from(chunk.row) * i64::from(side),
        );
        let pixels = paint.block_at(0, first, side, side);
        let mut props = Vec::new();
        for (slot, stand) in self.by_slot.iter().enumerate() {
            let Some(stand) = stand.as_ref().filter(|stand| grows(stand)) else {
                continue;
            };
            let mut rng = Rng::new(mixed_seed(
                stand.seed,
                [STAND_SALT, 0, u64::from(chunk.row), u64::from(chunk.column)],
            ));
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
                if !ground.contains(at) || painted(&pixels, bounds, at) != Some(slot) {
                    continue;
                }
                let placed = PropPlacement {
                    prop,
                    at,
                    yaw,
                    scale,
                    sunk: Meters::default(),
                };
                if clearing.keeps_clear(&placed) {
                    props.push(placed);
                }
            }
        }
        props
    }
}

/// The pixels of paint along a chunk's side.
const CHUNK_PIXELS: u32 = SceneryChunk::SIDE.0 as u32 * SAMPLES_PER_METER;

/// Sets the seeds of stands apart from those of covers drawn from the same seed.
const STAND_SALT: u64 = 0x0053_5441_4e44;

/// The terrain's place painting `at`, among `pixels` of the chunk with `bounds`.
fn painted(pixels: &[u8], bounds: Rect<Meters>, at: Pos<Meters>) -> Option<usize> {
    let per_meter = f64::from(SAMPLES_PER_METER);
    let column = ((at.x - bounds.origin.x) * per_meter).floor();
    let row = ((at.y - bounds.origin.y) * per_meter).floor();
    let last = f64::from(CHUNK_PIXELS - 1);
    let index =
        row.clamp(0.0, last) as usize * CHUNK_PIXELS as usize + column.clamp(0.0, last) as usize;
    pixels.get(index).map(|&pixel| usize::from(pixel))
}
