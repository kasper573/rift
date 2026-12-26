//! What lies over a stretch of an area's ground, for its covers not to grow up through: every prop
//! standing over it, placed, scattered or grown, whatever is built there, and the decks and climbs
//! laid there.

use std::collections::HashMap;
use std::sync::Arc;

use super::expand::{SceneryChunk, SourcesByChunk};
use crate::core::content::Content;
use crate::core::content::gltf::ModelTop;
use crate::core::ground::{Heightfield, LiquidSurface, PaintMap};
use crate::core::math::Rect;
use crate::core::render::world::lids::{GroundLids, StoodModel};
use crate::core::units::{MeterSize, Meters};
use crate::systems::area::prop::PropId;
use crate::systems::area::{Area, LaidModule, PropPlacement};

/// What lies over `stretch` of `area`, its sources filed in `filed`, on the ground as it stands.
/// Of what is scattered and grown, what stands no farther off than a chunk is looked for.
pub(super) fn lids_over(
    (content, area): (&Content, &Area),
    filed: &SourcesByChunk,
    (heights, paint, liquid): (&Heightfield, &PaintMap, &LiquidSurface),
    stretch: Rect<Meters>,
) -> GroundLids {
    let ground = area.size.bounds();
    let side = SceneryChunk::SIDE.0;
    let span = SceneryChunk::within(ground, stretch.inflate(side, side));
    let laid = area.laid_on(heights, paint, liquid);
    // Every other placed prop is among the surfaces' floors.
    let snapped_or_scattered = |source: u32, placed: &PropPlacement| {
        !matches!(filed.module(source), LaidModule::Prop(_))
            || area.snap_surfaces.snaps(placed.prop)
    };
    let sourced = filed
        .sourced_props_within(&span)
        .into_iter()
        .filter(|(source, _, placed)| snapped_or_scattered(*source, placed))
        .map(|(_, _, placed)| placed);
    let grown = span.iter().flat_map(|chunk| {
        area.stands
            .props_in(laid, &area.strew_clearing, ground, chunk)
    });
    let mut tops: HashMap<PropId, Option<Arc<ModelTop>>> = HashMap::new();
    let models = sourced
        .chain(grown)
        .filter_map(|placed| {
            let top = tops
                .entry(placed.prop)
                .or_insert_with(|| Some(placed.prop.get(content).info(content)?.top.clone()))
                .clone()?;
            let stands = area.snap_surfaces.stand((heights, liquid), &placed);
            Some(StoodModel::placed(&stands, top))
        })
        .chain(area.snap_surfaces.floors_over((heights, liquid), stretch))
        .filter(|model| model.ground().intersects(&stretch))
        .collect();
    let masses = area
        .built
        .over(stretch)
        .flat_map(|piece| piece.masses(content))
        .filter(|mass| mass.ground().intersects(&stretch))
        .collect();
    GroundLids::of(models, masses, area.stood_on.clone())
}
