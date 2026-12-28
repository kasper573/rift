//! What an area's scene lays on its ground beside its props: floors, walls, ways and climbs.
//! Each shapes and paints the ground under it before the ground is played, and is then built
//! over the ground as it lies: decks and floors to stand on, climbs between them, shapes the
//! engine builds, props stood, outlines that block.

use std::collections::HashMap;

use rayon::prelude::*;

use super::group::Flattened;
use super::terrain::TerrainId;
use super::{Ground, LaidModule, read_side_by_side};
use crate::core::audio::playback::SfxId;
use crate::core::content::Content;
use crate::core::ground::{
    Deck, Groundwork, HeightReads, LaidPaint, LaysGroundwork, PaintedOver, StoodOn, UpperFloor,
    WalkedLiquids,
};
use crate::core::math::{Pos, Rect};
use crate::core::units::{Meters, Storey};
use crate::core::work::OffFrame;
use crate::systems::build::{Climb, LaidClimb, LaidFault, LaidOn, LaidWork, WallGap};
use crate::systems::liquid::Footing;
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
    /// The steps standing by themselves, each foot the lower of its ends, by the place among the
    /// modules of what lays them.
    risen: HashMap<usize, Climb>,
}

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

impl LaidDecks {
    /// What `modules` lay for bodies to stand on over `ground`, beside the liquids walked on as
    /// ground is.
    pub(super) fn of(
        content: &Content,
        ground: &Ground,
        modules: &[Flattened],
        off: &OffFrame,
    ) -> LaidDecks {
        let walked = WalkedLiquids::of(
            &ground.liquid_map,
            ground
                .liquids
                .iter()
                .map(|liquid| liquid.get(content).footing() == Footing::Solid)
                .collect(),
        );
        // What is said under the modules laid is worked out side by side before they read it.
        let lies = places(modules.iter().map(|placed| &placed.module));
        read_side_by_side(&[
            &|| ground.heights.read_said_at(lies.iter().copied()),
            &|| ground.liquid.read_said_at(lies.iter().copied()),
            &|| ground.liquid_map.read_said_at(lies.iter().copied()),
        ]);
        let bare = StoodOn::default();
        let on = LaidOn {
            content,
            heights: ground.heights.whole(off),
            liquid: ground.liquid.whole(off),
            stood: &bare,
            max_slope: ground.steepest_walk,
        };
        let built_on = ground.built_on().whole(off);
        let nth_buildings: Vec<u32> = modules
            .iter()
            .scan(0, |buildings, placed| {
                let nth = *buildings;
                *buildings += u32::from(matches!(placed.module, LaidModule::Building(_)));
                Some(nth)
            })
            .collect();
        // Side by side, as each reads the ground it lies on and works out what of it nothing
        // read before.
        let stood: Vec<ModuleDecks> = modules
            .par_iter()
            .zip(&nth_buildings)
            .map(|(placed, &nth_building)| match &placed.module {
                LaidModule::Floor(floor) => ModuleDecks {
                    floors: floor.upper(content).into_iter().collect(),
                    decks: floor.deck(content).into_iter().collect(),
                    ..Default::default()
                },
                LaidModule::Building(building) => {
                    let foot = building.foot(built_on);
                    ModuleDecks {
                        floors: building.upper_floors(content, foot, nth_building),
                        decks: building.decks(content, foot),
                        ..Default::default()
                    }
                }
                LaidModule::Way(way) => {
                    let mut faults = Vec::new();
                    let laid = way.decks(&on, &mut faults);
                    ModuleDecks {
                        decks: (laid.iter())
                            .map(|laid| (laid.deck.clone(), laid.footstep))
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
            floored.height_on(
                ground.heights.whole(off),
                ground.liquid.whole(off),
                at,
                storey,
            )
        };
        let risen: HashMap<usize, Climb> = (modules.iter().enumerate())
            .filter_map(|(index, placed)| match &placed.module {
                LaidModule::Climb(climb) => Some((index, climb.clone().rising(stood_at))),
                _ => None,
            })
            .collect();
        let climbs: Vec<(usize, LaidClimb)> = modules
            .iter()
            .enumerate()
            .flat_map(|(index, placed)| {
                let laid = match &placed.module {
                    LaidModule::Building(building) => {
                        building.climbs(content, building.foot(built_on))
                    }
                    LaidModule::Climb(_) => vec![risen[&index].laid(content, stood_at)],
                    _ => Vec::new(),
                };
                laid.into_iter().map(move |laid| (index, laid))
            })
            .collect();
        for (index, placed) in modules.iter().enumerate() {
            let laid = climbs
                .iter()
                .find(|(module, _)| *module == index)
                .filter(|_| matches!(placed.module, LaidModule::Climb(_)));
            let Some((_, laid)) = laid else {
                continue;
            };
            let climbed = laid.line.top.height.0 - laid.line.foot.height.0;
            if let Some(rise) = laid.rise.filter(|_| laid.climbed.is_none())
                && climbed < rise.0
            {
                faults.push((
                    index,
                    LaidFault {
                        field: "/points",
                        rule: "steps that lead up to nothing",
                        found: format!("{climbed:.2} m climbed"),
                        expected: format!(
                            "an end on a floor of the storey above, or on ground at least a \
                             step of {:.2} m higher than the other",
                            rise.0
                        ),
                    },
                ));
            }
            for end in [laid.line.foot, laid.line.top] {
                if !end.storey.is_ground() && floored.floor_at(end.at, end.storey).is_none() {
                    faults.push((
                        index,
                        LaidFault {
                            field: "/storeys",
                            rule: "a climb to a storey with no floor where it ends",
                            found: format!(
                                "storey {} at {:.1}, {:.1}",
                                end.storey.number(),
                                end.at.x,
                                end.at.y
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
            risen,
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
                LaidModule::Way(way) => Some(way),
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

    /// The ground each way takes that nothing is strewn on, in the order of the ways: every
    /// stretch of it lying dry on `on`, and under each deck `decks` holds of it.
    pub(super) fn cleared<'w>(
        &'w self,
        on: &'w LaidOn,
        decks: &'w LaidDecks,
    ) -> impl Iterator<Item = Vec<Vec<Pos<Meters>>>> + 'w {
        self.ways.iter().zip(&decks.of_ways).map(|(way, decked)| {
            let dry = way.dry(|at| on.depth(at)).into_iter();
            let dry = dry.map(|section| way.taken(self.content, section));
            let decked = decked.iter().map(|laid| laid.deck.outline.clone());
            dry.chain(decked).collect()
        })
    }
}

/// What `module`, at `index` among the scene's modules, builds over the ground of `on`, the
/// `nth_way` of the scene's ways when it is one: none for a module that lays nothing there.
pub(super) fn lay(
    on: &LaidOn,
    (index, module): (usize, &LaidModule),
    (ways, decks, nth_way): (&LaidWays, &LaidDecks, usize),
) -> Option<LaidWork> {
    let mut work = LaidWork::default();
    match module {
        LaidModule::Floor(floor) => floor.lay(on, &mut work),
        LaidModule::Climb(_) => {
            let laid = decks.climbs.iter().find(|(module, _)| *module == index);
            decks.risen.get(&index)?.lay(on, &laid?.1, &mut work);
        }
        LaidModule::Wall(run) => run.lay(on, &ways.gaps_in(&run.points), &mut work),
        LaidModule::Way(way) => {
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
