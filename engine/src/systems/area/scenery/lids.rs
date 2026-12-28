//! What lies over a stretch of an area's ground, for its covers not to grow up through: every prop
//! standing over it, placed, scattered or grown, whatever is built there, and the decks and climbs
//! laid there.

use std::collections::HashMap;
use std::sync::Arc;

use super::expand::{self, SceneryChunk};
use super::instances::SharedGround;
use crate::core::content::Content;
use crate::core::content::gltf::ModelTop;
use crate::core::math::Rect;
use crate::core::parts::PartKey;
use crate::core::render::world::lids::{GroundLids, StoodModel};
use crate::core::units::{MeterSize, Meters};
use crate::core::work::OffFrame;
use crate::systems::area::prop::PropId;
use crate::systems::area::{Area, ModuleKey, PropPlacement, PropSource};

/// What lies over `stretch` of `area`, on the ground as it is `lying`.
/// Of what is scattered and grown, what stands no farther off than a chunk is looked for.
pub(super) fn lids_over(
    (content, area): (&Content, &Area),
    lying: &SharedGround,
    stretch: Rect<Meters>,
    off: &OffFrame,
) -> GroundLids {
    let ground = area.size.bounds();
    let reach = lying.resting.reach().0;
    let near = stretch.inflate(reach, reach);
    let span = SceneryChunk::within(ground, near);
    // Every other placed prop is among the surfaces' floors.
    let snapped_or_scattered = |source: PartKey<ModuleKey>, placed: &PropPlacement| {
        let stands = area.parts.part::<PropSource>(source);
        stands.is_some_and(|stands| stands.placed().is_none())
            || area.snap_surfaces().snaps(placed.prop)
    };
    let sourced = expand::sourced_props_within(area, &span)
        .into_iter()
        .filter(|(source, _, placed)| snapped_or_scattered(*source, placed))
        .map(|(_, _, placed)| placed.clone());
    let grown = span.iter().flat_map(|chunk| {
        let grown = lying.grown_in(area, chunk, off);
        (0..grown.props.len()).map(move |index| grown.props[index].placed.clone())
    });
    let mut tops: HashMap<PropId, Option<Arc<ModelTop>>> = HashMap::new();
    let models = sourced
        .chain(grown)
        .filter(|placed| near.contains(placed.at))
        .filter_map(|placed| {
            let top = tops
                .entry(placed.prop)
                .or_insert_with(|| Some(placed.prop.get(content).info(content)?.top.clone()))
                .clone()?;
            let stands = area.snap_surfaces().stand(lying.surfaces(off), &placed);
            Some(StoodModel::placed(&stands, top))
        })
        .chain(
            area.snap_surfaces()
                .floors_over(lying.surfaces(off), stretch),
        )
        .filter(|model| model.ground().intersects(&stretch))
        .collect();
    let masses = area
        .pieces_over(stretch)
        .flat_map(|piece| piece.masses(content))
        .filter(|mass| mass.ground().intersects(&stretch))
        .collect();
    GroundLids::of(models, masses, area.stood_on().clone())
}
