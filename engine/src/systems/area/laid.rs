//! What an area's scene lays on its ground beside its props: floors, walls, ways and climbs.
//! Each shapes and paints the ground under it before the ground is played, and is then built
//! over the ground as it lies: decks and floors to stand on, climbs between them, shapes the
//! engine builds, props stood, outlines that block.

use rayon::prelude::*;

use super::blueprint::Flattened;
use super::terrain::TerrainId;
use super::{AreaModule, Ground};
use crate::core::audio::playback::SfxId;
use crate::core::content::Content;
use crate::core::ground::{
    Deck, Groundwork, Heightfield, LaidPaint, LaysGroundwork, PaintedOver, StoodOn, UpperFloor,
    WalkedLiquids,
};
use crate::core::math::{Pos, Rect};
use crate::core::units::{Meters, Storey};
use crate::systems::build::{ClimbLook, LaidClimb, LaidFault, LaidOn, LaidWork, WallGap, WallRun};
use crate::systems::way::{Way, WayDeck, WaySection};

/// What the scene lays for bodies to stand on over the ground.
pub(super) struct LaidDecks {
    pub stood: StoodOn,
    /// What a step on each deck sounds like, where the deck says, by its place among them.
    pub deck_steps: Vec<Option<SfxId>>,
    /// The decks each way lays, by the way's place among the scene's ways.
    of_ways: Vec<Vec<WayDeck>>,
    /// What could not be laid, each with the place among the modules of what lays it.
    pub faults: Vec<(usize, LaidFault)>,
    /// What a step on each floor over the ground sounds like, where the floor says, by its
    /// place among them.
    pub floor_steps: Vec<Option<SfxId>>,
    /// The climbs, in the order of the lines `stood` tells, each with the place among the
    /// modules of what lays it.
    pub climbs: Vec<(usize, LaidClimb)>,
}

/// The ground `modules` shape under themselves besides the beds of their liquids: level under
/// a building and a floor that is the ground, graded along every stretch of a way lying dry
/// where liquid stands as deep as `depth` tells.
pub(super) fn groundwork(
    content: &Content,
    floored: &Heightfield,
    module: &AreaModule,
    depth: &(dyn Fn(Pos<Meters>) -> f64 + Sync),
) -> Vec<Groundwork> {
    match module {
        AreaModule::Building(building) => building.groundwork(content, floored),
        AreaModule::Floor(floor) => floor.groundwork(content, floored),
        AreaModule::Way(way) => way.groundwork(content, &way.dry(depth)),
        _ => Vec::new(),
    }
}

/// The terrain `module` lays on the ground under itself and where: inside a floor that is the
/// ground, and along every stretch of a way lying dry where liquid stands as deep as `depth`
/// tells.
pub(super) fn terrains(
    content: &Content,
    module: &AreaModule,
    depth: &(dyn Fn(Pos<Meters>) -> f64 + Sync),
) -> Vec<(TerrainId, PaintedOver)> {
    match module {
        AreaModule::Building(building) => building
            .terrains(content)
            .into_iter()
            .map(|(terrain, outline)| (terrain, PaintedOver::Outline(outline)))
            .collect(),
        AreaModule::Floor(floor) => floor
            .terrain(content)
            .map(|terrain| (terrain, PaintedOver::Outline(floor.outline.clone())))
            .into_iter()
            .collect(),
        AreaModule::Way(way) => {
            let def = way.way.get(content);
            let half = Meters(way.width(content).0 / 2.0);
            way.dry(depth)
                .into_iter()
                .map(|section| {
                    let path = way.stretch(section);
                    (def.terrain, PaintedOver::Along { path, half })
                })
                .collect()
        }
        _ => Vec::new(),
    }
}

/// Where the modules among `modules` that lay something on the ground lie: where laying them
/// reads the ground.
pub(super) fn places<'a>(modules: impl IntoIterator<Item = &'a AreaModule>) -> Vec<Pos<Meters>> {
    modules
        .into_iter()
        .filter(|module| {
            matches!(
                module,
                AreaModule::Building(_)
                    | AreaModule::Floor(_)
                    | AreaModule::Roof(_)
                    | AreaModule::Wall(_)
                    | AreaModule::Way(_)
                    | AreaModule::Climb(_)
            )
        })
        .filter_map(AreaModule::anchor)
        .collect()
}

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

impl LaidDecks {
    /// What `modules` lay for bodies to stand on over `ground`, beside the liquids `walked` on
    /// as ground is.
    pub(super) fn of(
        content: &Content,
        ground: &Ground,
        modules: &[Flattened],
        walked: Option<WalkedLiquids>,
    ) -> LaidDecks {
        let bare = StoodOn::default();
        let on = LaidOn {
            content,
            heights: &ground.heights,
            liquid: &ground.liquid,
            stood: &bare,
            max_slope: ground.max_slope,
        };
        let footstep = |surface: super::terrain::SurfaceId| surface.get(content).footstep;
        let built_on = ground.floored.as_ref().unwrap_or(&ground.heights);
        let nth_buildings: Vec<u32> = modules
            .iter()
            .scan(0, |buildings, placed| {
                let nth = *buildings;
                *buildings += u32::from(matches!(placed.module, AreaModule::Building(_)));
                Some(nth)
            })
            .collect();
        // Side by side, as each reads the ground it lies on and works out what of it nothing
        // read before.
        let stood: Vec<ModuleDecks> = modules
            .par_iter()
            .zip(&nth_buildings)
            .map(|(placed, &nth_building)| match &placed.module {
                AreaModule::Floor(floor) => ModuleDecks {
                    floors: (floor.upper(content).into_iter())
                        .map(|(upper, surface)| (upper, Some(footstep(surface))))
                        .collect(),
                    decks: (floor.deck(content).into_iter())
                        .map(|(deck, surface)| (deck, Some(footstep(surface))))
                        .collect(),
                    ..Default::default()
                },
                AreaModule::Building(building) => {
                    let foot = building.foot(built_on);
                    ModuleDecks {
                        floors: (building.upper_floors(content, foot, nth_building))
                            .into_iter()
                            .map(|(upper, surface)| (upper, surface.map(footstep)))
                            .collect(),
                        decks: (building.decks(content, foot).into_iter())
                            .map(|(deck, surface)| (deck, Some(footstep(surface))))
                            .collect(),
                        ..Default::default()
                    }
                }
                AreaModule::Way(way) => {
                    let mut faults = Vec::new();
                    let laid = way.decks(&on, &mut faults);
                    ModuleDecks {
                        decks: (laid.iter())
                            .map(|laid| (laid.deck.clone(), laid.surface.map(footstep)))
                            .collect(),
                        of_way: Some(laid),
                        faults,
                        ..Default::default()
                    }
                }
                _ => ModuleDecks::default(),
            })
            .collect();
        let mut decks: Vec<Deck> = Vec::new();
        let mut deck_steps = Vec::new();
        let mut of_ways = Vec::new();
        let mut faults = Vec::new();
        let mut floors: Vec<UpperFloor> = Vec::new();
        let mut floor_steps: Vec<Option<SfxId>> = Vec::new();
        for (index, stood) in stood.into_iter().enumerate() {
            for (upper, stepped) in stood.floors {
                floors.push(upper);
                floor_steps.push(stepped);
            }
            for (deck, stepped) in stood.decks {
                decks.push(deck);
                deck_steps.push(stepped);
            }
            of_ways.extend(stood.of_way);
            faults.extend(stood.faults.into_iter().map(|fault| (index, fault)));
        }
        let grounded = StoodOn::of(decks, walked);
        // A climb's ends lie as high as what is stood on there, which no climb changes.
        let floored = grounded.clone().with_storeys(floors.clone(), Vec::new());
        let stood_at = |at: Pos<Meters>, storey: Storey| {
            floored.height_on(&ground.heights, &ground.liquid, at, storey)
        };
        let climbs: Vec<(usize, LaidClimb)> = modules
            .iter()
            .enumerate()
            .flat_map(|(index, placed)| {
                let laid = match &placed.module {
                    AreaModule::Building(building) => {
                        building.climbs(content, building.foot(built_on))
                    }
                    AreaModule::Climb(climb) => vec![climb.laid(content, stood_at)],
                    _ => Vec::new(),
                };
                laid.into_iter().map(move |laid| (index, laid))
            })
            .collect();
        for (index, placed) in modules.iter().enumerate() {
            let laid = climbs
                .iter()
                .find(|(module, _)| *module == index)
                .filter(|_| matches!(placed.module, AreaModule::Climb(_)));
            let Some((_, laid)) = laid else {
                continue;
            };
            let def = laid.climb.get(content);
            let climbed = laid.line.top.height.0 - laid.line.foot.height.0;
            if let ClimbLook::Steps { rise, .. } = def.look
                && def.walked()
                && climbed < rise.0
            {
                faults.push((
                    index,
                    LaidFault {
                        field: "/top",
                        rule: "a flight that leads up to nothing",
                        found: format!("{climbed:.2} m climbed"),
                        expected: format!(
                            "a top on a floor of the storey above, or on ground at least a \
                             step of {:.2} m higher than its foot",
                            rise.0
                        ),
                    },
                ));
            }
            for (field, end) in [("/from", laid.line.foot), ("/to", laid.line.top)] {
                if !end.storey.is_ground() && floored.floor_at(end.at, end.storey).is_none() {
                    faults.push((
                        index,
                        LaidFault {
                            field,
                            rule: "a climb to a storey with no floor where it ends",
                            found: format!(
                                "storey {} at {:.1}, {:.1}",
                                end.storey.0, end.at.x, end.at.y
                            ),
                            expected: "a floor of that storey where the climb ends".to_owned(),
                        },
                    ));
                }
            }
        }
        // The floor a climb comes up through stands open over it.
        for (_, climb) in &climbs {
            let well = climb.line.rise();
            let over = Rect::from_points(well.iter().copied());
            for floor in floors.iter_mut().filter(|floor| {
                floor.storey == climb.line.top.storey
                    && Rect::from_points(floor.outline.iter().copied()).intersects(&over)
                    && !floor.wells.contains(&well)
            }) {
                floor.wells.push(well.clone());
            }
        }
        LaidDecks {
            stood: grounded
                .with_storeys(floors, climbs.iter().map(|(_, climb)| climb.line).collect()),
            deck_steps,
            of_ways,
            faults,
            floor_steps,
            climbs,
        }
    }
}

/// What one module lays for bodies to stand on: its floors over the ground and its decks, each
/// with what a step on it sounds like, and for a way the decks it lays and what it could not.
#[derive(Default)]
struct ModuleDecks {
    floors: Vec<(UpperFloor, Option<SfxId>)>,
    decks: Vec<(Deck, Option<SfxId>)>,
    of_way: Option<Vec<WayDeck>>,
    faults: Vec<LaidFault>,
}

/// What the scene's ways are to one another and to its walls.
pub(super) struct LaidWays<'a> {
    content: &'a Content,
    ways: Vec<&'a Way>,
    /// The ground each way takes along all of it.
    taken: Vec<Vec<Pos<Meters>>>,
}

impl<'a> LaidWays<'a> {
    pub(super) fn of(content: &'a Content, modules: &'a [Flattened]) -> LaidWays<'a> {
        let ways: Vec<&Way> = modules
            .iter()
            .filter_map(|placed| match &placed.module {
                AreaModule::Way(way) => Some(way),
                _ => None,
            })
            .collect();
        let taken = ways
            .iter()
            .map(|way| {
                let whole = WaySection {
                    from: 0.0,
                    to: f64::MAX,
                };
                way.taken(content, whole)
            })
            .collect();
        LaidWays {
            content,
            ways,
            taken,
        }
    }

    /// The stretches of the line through `points` the ways pass through.
    pub(super) fn gaps_in(&self, points: &[Pos<Meters>]) -> Vec<WallGap> {
        self.ways
            .iter()
            .flat_map(|way| way.gaps_in(self.content, points))
            .collect()
    }

    /// The ground the ways take that nothing is strewn on: every stretch of each lying dry on
    /// `on`, and under each deck `decks` holds of them.
    pub(super) fn cleared(&self, on: &LaidOn, decks: &LaidDecks) -> Vec<Vec<Pos<Meters>>> {
        let dry = self.ways.iter().flat_map(|way| {
            way.dry(|at| on.depth(at))
                .into_iter()
                .map(|section| way.taken(self.content, section))
        });
        let decked = decks
            .of_ways
            .iter()
            .flatten()
            .map(|laid| laid.deck.outline.clone());
        dry.chain(decked).collect()
    }
}

/// What `module`, at `index` among the scene's modules, builds over the ground of `on`, the
/// `nth_way` of the scene's ways when it is one: none for a module that lays nothing there.
pub(super) fn lay(
    on: &LaidOn,
    (index, module): (usize, &AreaModule),
    (ways, decks, nth_way, walls): (&LaidWays, &LaidDecks, usize, &[&WallRun]),
) -> Option<LaidWork> {
    let mut work = LaidWork::default();
    match module {
        AreaModule::Floor(floor) => floor.lay(on, &mut work),
        AreaModule::Roof(roof) => roof.lay(on, walls, &mut work),
        AreaModule::Climb(climb) => {
            let laid = decks.climbs.iter().find(|(module, _)| *module == index);
            climb.lay(on, &laid?.1, &mut work);
        }
        AreaModule::Wall(run) => run.lay(on, &ways.gaps_in(&run.points), &mut work),
        AreaModule::Way(way) => {
            let others: Vec<Vec<Pos<Meters>>> = ways
                .taken
                .iter()
                .enumerate()
                .filter(|(other, _)| *other != nth_way)
                .map(|(_, taken)| taken.clone())
                .collect();
            way.lay(on, &decks.of_ways[nth_way], &others, &mut work);
        }
        _ => return None,
    }
    Some(work)
}
