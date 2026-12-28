//! What an area's scene lays on its ground beside its props: floors, walls, ways and climbs.
//! What each does to the ground under it before the ground is played.

use super::LaidModule;
use super::terrain::TerrainId;
use crate::core::content::Content;
use crate::core::ground::{Groundwork, HeightReads, LaidPaint, LaysGroundwork, PaintedOver};
use crate::core::math::{Pos, Rect};
use crate::core::units::Meters;

/// The ground `modules` shape under themselves besides the beds of their liquids: level under
/// a building and a floor that is the ground, graded along every stretch of a way lying dry
/// where liquid stands as deep as `depth` tells.
pub(super) fn groundwork(
    content: &Content,
    floored: HeightReads<'_>,
    module: &LaidModule,
    depth: &(dyn Fn(Pos<Meters>) -> f64 + Sync),
) -> Vec<Groundwork> {
    match module {
        LaidModule::Building(building) => building.groundwork(content, floored),
        LaidModule::Floor(floor) => floor.groundwork(content, floored),
        LaidModule::Way(way) => way.groundwork(content, &way.dry(depth)),
        _ => Vec::new(),
    }
}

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

/// The ground laying `module` reads, in stretches no wider than they need be: along a line, those
/// it runs through.
pub(super) fn stretches(module: &LaidModule) -> Vec<Rect<Meters>> {
    let along = |points: &[Pos<Meters>]| -> Vec<Rect<Meters>> {
        let runs = points.windows(2).flat_map(|ends| {
            let (from, to) = (ends[0], ends[1]);
            let steps = (from.distance_to(to) / STRETCH.0).ceil().max(1.0) as u32;
            let at = move |step: u32| from.lerp(to, f64::from(step) / f64::from(steps));
            (0..steps).map(move |step| Rect::from_points([at(step), at(step + 1)]))
        });
        runs.collect()
    };
    let read = match module {
        LaidModule::Building(building) => vec![building.bounds()],
        LaidModule::Floor(floor) => vec![Rect::from_points(floor.outline.iter().copied())],
        LaidModule::Wall(run) => along(&run.points),
        LaidModule::Way(way) => along(&way.points),
        LaidModule::Climb(climb) => vec![Rect::from_points([climb.foot, climb.top])],
        _ => Vec::new(),
    };
    let around = |rect: Rect<Meters>| rect.inflate(READ_AROUND.0, READ_AROUND.0);
    read.into_iter().map(around).collect()
}

/// How long the stretches are that a line laid on the ground is read in, and how far beside what
/// is laid its laying reads the ground.
const STRETCH: Meters = Meters(16.0);
const READ_AROUND: Meters = Meters(4.0);

/// `laid` as paint of a ground whose terrains are `listed`: a terrain it doesn't list yet is
/// listed after them.
pub(super) fn paint(
    listed: &mut Vec<TerrainId>,
    laid: Vec<(TerrainId, PaintedOver)>,
) -> Vec<LaidPaint> {
    laid.into_iter()
        .map(|(terrain, over)| {
            let at = listed.iter().position(|listed| *listed == terrain);
            let at = at.unwrap_or_else(|| {
                listed.push(terrain);
                listed.len() - 1
            });
            LaidPaint {
                // An index past what a paint can name is refused where the terrains are counted.
                terrain: u8::try_from(at).unwrap_or(u8::MAX),
                over,
            }
        })
        .collect()
}
