//! What an area's scene lays on its ground beside its props: floors, walls, ways and climbs.
//! What each does to the ground under it before the ground is played.

use super::LaidModule;
use super::terrain::TerrainId;
use crate::core::content::Content;
use crate::core::ground::PaintedOver;
use crate::core::math::Pos;
use crate::core::units::Meters;

/// The terrain `module` lays on the ground under itself and where: inside a floor that is the
/// ground, and along every stretch of a way lying dry where liquid stands as deep as `depth`
/// tells.
pub(super) fn terrains(
    content: &Content,
    module: &LaidModule,
    depth: &(dyn Fn(Pos<Meters>) -> f64 + Sync),
) -> Vec<(TerrainId, PaintedOver)> {
    match module {
        LaidModule::Building(building) => building
            .terrains(content)
            .into_iter()
            .map(|(terrain, outline)| (terrain, PaintedOver::Outline(outline)))
            .collect(),
        LaidModule::Floor(floor) => floor
            .terrain(content)
            .map(|terrain| (terrain, PaintedOver::Outline(floor.outline.clone())))
            .into_iter()
            .collect(),
        LaidModule::Way(way) => {
            let Some(terrain) = way.way.get(content).terrain else {
                return Vec::new();
            };
            let half = Meters(way.width(content).0 / 2.0);
            way.dry(depth)
                .into_iter()
                .map(|section| {
                    let path = way.stretch(section);
                    (terrain, PaintedOver::Along { path, half })
                })
                .collect()
        }
        _ => Vec::new(),
    }
}

/// Where the modules among `modules` that lay something on the ground lie: where laying them
/// reads the ground.
pub(super) fn places<'a>(modules: impl IntoIterator<Item = &'a LaidModule>) -> Vec<Pos<Meters>> {
    modules
        .into_iter()
        .filter(|module| {
            matches!(
                module,
                LaidModule::Building(_)
                    | LaidModule::Floor(_)
                    | LaidModule::Wall(_)
                    | LaidModule::Way(_)
                    | LaidModule::Climb(_)
            )
        })
        .filter_map(LaidModule::anchor)
        .collect()
}
