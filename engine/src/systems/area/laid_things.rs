//! What an area's scene lays over its ground, a module at a time: what its floors, ways, climbs and
//! buildings lay for bodies to stand on, what its walls and ways build, and what of that blocks, shuts
//! a line of reach and could not be laid.

use std::sync::Arc;

use super::automatic::{AutomaticPiece, LaidAutomatic, left_out};
use super::grounds::{
    AskedGround, FileHeights, FlooredHeights, GoingBodies, GoneOver, Lying, PlayedHeights,
    PlayedLiquid, PlayedLiquidMap, otherwise_at,
};
use super::group::Flattened;
use super::laid_scene::AreaModules;
use super::recheck::covered;
use super::standing::from_foot;
use super::stood_things::{BuildingOrder, ModuleAtHeight, own_module, spot};
use super::storey::{AreaBuilding, AreaClimb, SightWall, open_edges, sight_walls};
use super::{LaidModule, walk};
use crate::core::audio::playback::SfxId;
use crate::core::ground::{ClimbLine, Deck, OverGround, StoodOn, UpperFloor, WalkedLiquids};
use crate::core::math::{Pos, Rect};
use crate::core::parts::{Asking, HeldParts, Laying, SceneField, ScenePart};
use crate::core::units::{Meters, Storey};
use crate::systems::build::{Climb, LaidClimb, LaidFault, LaidOn, LaidProp, LaidWork, WallGap};
use crate::systems::liquid::Footing;
use crate::systems::movement::Bodies;
use crate::systems::way::{Way, WayDeck, WaySection};

/// A module at the heights its file gives, counted from the ground under its copy's foot: what a floor
/// and a building are laid by, before anything is stood on them.
#[derive(PartialEq)]
pub(super) struct FootedModule(pub ModuleAtHeight);

impl ScenePart<AreaModules> for FootedModule {
    fn of(module: &Arc<Flattened>, asking: &Asking<AreaModules>) -> Vec<FootedModule> {
        let stands = module.foot.map_or_else(
            || module.clone(),
            |foot| {
                let mut stands = Flattened::clone(module);
                let files = asking.field::<FileHeights>(spot(foot));
                from_foot(files.whole(asking.off()), &mut stands);
                Arc::new(stands)
            },
        );
        vec![FootedModule(ModuleAtHeight::of(module, stands))]
    }
}

fn footed<'a>(asking: &Asking<'a, AreaModules>) -> &'a LaidModule {
    let footed = asking.own::<FootedModule>().first();
    &footed.expect("every module has its height").0.stands.module
}

/// How high the ground floor of a building lies, and its place among the area's buildings.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct HouseFoot {
    pub number: u32,
    pub foot: Meters,
}

impl ScenePart<AreaModules> for HouseFoot {
    fn of(_: &Arc<Flattened>, asking: &Asking<AreaModules>) -> Vec<HouseFoot> {
        let LaidModule::Building(building) = footed(asking) else {
            return Vec::new();
        };
        let order = &asking.setting::<BuildingOrder>().0;
        let number = order.iter().position(|key| Some(*key) == asking.node());
        let floored = asking.field::<FlooredHeights>(building.bounds());
        vec![HouseFoot {
            number: number.expect("a building is one of the area's") as u32,
            foot: building.foot(floored.whole(asking.off())),
        }]
    }
}

pub(super) fn own_foot(asking: &Asking<AreaModules>) -> HouseFoot {
    let foot = asking.own::<HouseFoot>().first();
    *foot.expect("a building has its foot")
}

/// A way of the scene, and the ground it takes along all of it.
#[derive(PartialEq)]
pub(super) struct RunningWay {
    way: Way,
    taken: Vec<Pos<Meters>>,
}

impl ScenePart<AreaModules> for RunningWay {
    fn of(_: &Arc<Flattened>, asking: &Asking<AreaModules>) -> Vec<RunningWay> {
        let LaidModule::Way(way) = footed(asking) else {
            return Vec::new();
        };
        let whole = WaySection {
            from: 0.0,
            to: f64::MAX,
        };
        vec![RunningWay {
            way: way.clone(),
            taken: way.taken(asking.content(), whole),
        }]
    }

    fn covers(&self) -> Option<Rect<Meters>> {
        let points = self.taken.iter().chain(&self.way.points);
        Some(Rect::from_points(points.copied()))
    }
}

/// What a way lays over the ground as it lies.
#[derive(PartialEq)]
pub(super) struct WayLaid {
    pub decks: Vec<WayDeck>,
    /// The ground it takes along each stretch lying dry.
    pub dry: Vec<Vec<Pos<Meters>>>,
    faults: Vec<LaidFault>,
}

impl ScenePart<AreaModules> for WayLaid {
    fn of(_: &Arc<Flattened>, asking: &Asking<AreaModules>) -> Vec<WayLaid> {
        let LaidModule::Way(way) = footed(asking) else {
            return Vec::new();
        };
        let content = asking.content();
        let upon = AskedGround::of(asking);
        let on = laid_on(asking, &upon);
        let mut faults = Vec::new();
        let decks = way.decks(&on, &mut faults);
        let dry = way.dry(|at| on.depth(at)).into_iter();
        vec![WayLaid {
            decks,
            dry: dry.map(|section| way.taken(content, section)).collect(),
            faults,
        }]
    }
}

fn laid_on<'q>(asking: &'q Asking<AreaModules>, upon: &'q AskedGround) -> LaidOn<'q> {
    LaidOn {
        content: asking.content(),
        upon,
        max_slope: asking.setting::<GoneOver>().steepest,
    }
}

fn asked_bodies(asking: &Asking<AreaModules>) -> Bodies {
    asking.setting::<GoingBodies>().0
}

/// A deck laid over the ground, and what a step on it sounds like where it says.
#[derive(Debug, PartialEq)]
pub struct StoodDeck {
    pub deck: Deck,
    pub footstep: Option<SfxId>,
}

impl ScenePart<AreaModules> for StoodDeck {
    fn of(_: &Arc<Flattened>, asking: &Asking<AreaModules>) -> Vec<StoodDeck> {
        let content = asking.content();
        let decks: Vec<(Deck, Option<SfxId>)> = match footed(asking) {
            LaidModule::Floor(floor) => floor.deck(content).into_iter().collect(),
            LaidModule::Building(building) => building.decks(content, own_foot(asking).foot),
            LaidModule::Way(_) => {
                let laid = asking.own::<WayLaid>().iter().flat_map(|laid| &laid.decks);
                laid.map(|laid| (laid.deck.clone(), laid.footstep))
                    .collect()
            }
            _ => Vec::new(),
        };
        let decks = decks.into_iter();
        decks
            .map(|(deck, footstep)| StoodDeck { deck, footstep })
            .collect()
    }

    fn covers(&self) -> Option<Rect<Meters>> {
        Some(self.deck.covers())
    }
}

/// A floor of a storey above the ground, before what climbs up through it opens it.
#[derive(PartialEq)]
pub(super) struct LaidFloor {
    floor: UpperFloor,
    footstep: Option<SfxId>,
}

impl ScenePart<AreaModules> for LaidFloor {
    fn of(_: &Arc<Flattened>, asking: &Asking<AreaModules>) -> Vec<LaidFloor> {
        let content = asking.content();
        let floors: Vec<(UpperFloor, Option<SfxId>)> = match footed(asking) {
            LaidModule::Floor(floor) => floor.upper(content).into_iter().collect(),
            LaidModule::Building(building) => {
                let HouseFoot { number, foot } = own_foot(asking);
                building.upper_floors(content, foot, number)
            }
            _ => Vec::new(),
        };
        let floors = floors.into_iter();
        floors
            .map(|(floor, footstep)| LaidFloor { floor, footstep })
            .collect()
    }

    fn covers(&self) -> Option<Rect<Meters>> {
        Some(self.floor.covers())
    }
}

/// Which of the area's liquids are walked on as ground is, and where each lies.
struct SolidLiquids {
    solid: Vec<bool>,
    map: PlayedLiquidMap,
}

impl SolidLiquids {
    fn of(laying: &Laying<AreaModules>) -> SolidLiquids {
        let map = laying.field::<PlayedLiquidMap>();
        let footings = map.footings.iter();
        SolidLiquids {
            solid: footings.map(|footing| *footing == Footing::Solid).collect(),
            map: map.clone(),
        }
    }

    fn walked(&self) -> Option<WalkedLiquids> {
        WalkedLiquids::of(&self.map, self.solid.clone())
    }

    fn apart(&self, was: &SolidLiquids) -> Vec<Rect<Meters>> {
        let walked = |solid: &[bool]| solid.contains(&true);
        if !walked(&self.solid) && !walked(&was.solid) {
            return Vec::new();
        }
        let otherwise = otherwise_at(&self.solid, &was.solid);
        let mut apart = Lying::<u8>::apart(&self.map, &was.map);
        apart.extend(self.map.naming(&was.map, otherwise));
        apart
    }
}

/// What is stood on over the ground by whoever takes no climb: what a climb's ends lie as high as,
/// which no climb changes.
pub(super) struct FloorsLaid {
    on: StoodOn,
    decks: HeldParts<AreaModules, StoodDeck>,
    floors: HeldParts<AreaModules, LaidFloor>,
    liquids: SolidLiquids,
}

struct UnderClimbs {
    decks: HeldParts<AreaModules, StoodDeck>,
    floors: HeldParts<AreaModules, LaidFloor>,
}

impl OverGround for UnderClimbs {
    fn decks(&self, within: Rect<Meters>) -> Vec<&Deck> {
        decks_of(&self.decks, within)
    }

    fn floors(&self, within: Rect<Meters>) -> Vec<&UpperFloor> {
        let floors = self.floors.near(within).into_iter();
        floors.map(|(_, laid)| &laid.floor).collect()
    }

    fn climbs(&self, _: Rect<Meters>) -> Vec<&ClimbLine> {
        Vec::new()
    }
}

fn decks_of(decks: &HeldParts<AreaModules, StoodDeck>, within: Rect<Meters>) -> Vec<&Deck> {
    let decks = decks.near(within).into_iter();
    decks.map(|(_, laid)| &laid.deck).collect()
}

impl SceneField<AreaModules> for FloorsLaid {
    fn after(_: Option<&FloorsLaid>, laying: &Laying<AreaModules>) -> FloorsLaid {
        let (decks, floors) = (laying.held::<StoodDeck>(), laying.held::<LaidFloor>());
        let liquids = SolidLiquids::of(laying);
        let laid = UnderClimbs {
            decks: decks.clone(),
            floors: floors.clone(),
        };
        FloorsLaid {
            on: StoodOn::over(Arc::new(laid), liquids.walked()),
            decks,
            floors,
            liquids,
        }
    }

    fn apart(&self, was: &FloorsLaid) -> Vec<Rect<Meters>> {
        let mut apart = self.decks.apart_from(&was.decks);
        apart.extend(self.floors.apart_from(&was.floors));
        apart.extend(self.liquids.apart(&was.liquids));
        apart
    }
}

/// A climb as it is laid: a flight of a building, or steps standing by themselves.
#[derive(PartialEq)]
pub(super) struct ClimbLaid {
    pub laid: LaidClimb,
    /// The steps standing by themselves, their foot the lower of their ends.
    risen: Option<Climb>,
    faults: Vec<LaidFault>,
}

impl ScenePart<AreaModules> for ClimbLaid {
    fn of(_: &Arc<Flattened>, asking: &Asking<AreaModules>) -> Vec<ClimbLaid> {
        let content = asking.content();
        match footed(asking) {
            LaidModule::Building(building) => {
                let climbs = building
                    .climbs(content, asked_bodies(asking), own_foot(asking).foot)
                    .into_iter();
                climbs
                    .map(|laid| ClimbLaid {
                        laid,
                        risen: None,
                        faults: Vec::new(),
                    })
                    .collect()
            }
            LaidModule::Climb(climb) => {
                let floors = |at| &asking.field::<FloorsLaid>(spot(at)).on;
                let stood_at = |at: Pos<Meters>, storey: Storey| {
                    let heights = asking.field::<PlayedHeights>(spot(at));
                    let liquid = asking.field::<PlayedLiquid>(spot(at));
                    let off = asking.off();
                    floors(at).height_on(heights.whole(off), liquid.whole(off), at, storey)
                };
                let risen = climb.clone().rising(stood_at);
                let laid = risen.laid(content, asked_bodies(asking), stood_at);
                let faults = climb_faults(&laid, |at, storey| {
                    floors(at).floor_at(at, storey).is_some()
                });
                vec![ClimbLaid {
                    laid,
                    risen: Some(risen),
                    faults,
                }]
            }
            _ => Vec::new(),
        }
    }

    fn covers(&self) -> Option<Rect<Meters>> {
        Some(self.laid.line.covers())
    }
}

/// What is wrong with steps standing by themselves, laid as `laid` where `floored` tells whether a
/// floor of a storey lies.
fn climb_faults(laid: &LaidClimb, floored: impl Fn(Pos<Meters>, Storey) -> bool) -> Vec<LaidFault> {
    let mut faults = Vec::new();
    let climbed = laid.line.top.height.0 - laid.line.foot.height.0;
    if let Some(rise) = laid.rise.filter(|_| laid.climbed.is_none())
        && climbed < rise.0
    {
        faults.push(LaidFault {
            field: "/points",
            rule: "steps that lead up to nothing",
            found: format!("{climbed:.2} m climbed"),
            expected: format!(
                "an end on a floor of the storey above, or on ground at least a step of {:.2} m \
                 higher than the other",
                rise.0
            ),
        });
    }
    for end in [laid.line.foot, laid.line.top] {
        if !end.storey.is_ground() && !floored(end.at, end.storey) {
            faults.push(LaidFault {
                field: "/storeys",
                rule: "a climb to a storey with no floor where it ends",
                found: format!(
                    "storey {} at {:.1}, {:.1}",
                    end.storey.number(),
                    end.at.x,
                    end.at.y
                ),
                expected: "a floor of that storey where the climb ends".to_owned(),
            });
        }
    }
    faults
}

/// A floor of a storey above the ground, standing open over each climb that comes up through it.
#[derive(Debug, PartialEq)]
pub struct StoodFloor {
    pub floor: UpperFloor,
    pub footstep: Option<SfxId>,
    /// The stretches of its edge no other floor of its storey lies beside, which nobody walks off.
    pub(super) rails: Vec<[Pos<Meters>; 2]>,
}

impl ScenePart<AreaModules> for StoodFloor {
    fn of(_: &Arc<Flattened>, asking: &Asking<AreaModules>) -> Vec<StoodFloor> {
        let floors = asking.own::<LaidFloor>().iter();
        floors
            .map(|laid| {
                let mut floor = laid.floor.clone();
                let covers = floor.covers();
                for (_, climb) in asking.near::<ClimbLaid>(covers) {
                    let line = &climb.laid.line;
                    let well = line.rise();
                    let under = Rect::from_points(well.iter().copied());
                    if line.top.storey == floor.storey
                        && covers.intersects(&under)
                        && !floor.wells.contains(&well)
                    {
                        floor.wells.push(well);
                    }
                }
                let beside = asking.near::<LaidFloor>(covers.inflate(BESIDE, BESIDE));
                let beside = beside.into_iter().map(|(_, beside)| &beside.floor);
                let beside: Vec<&UpperFloor> = beside
                    .filter(|beside| !std::ptr::eq(*beside, &laid.floor))
                    .collect();
                StoodFloor {
                    rails: open_edges(&beside, &floor),
                    floor,
                    footstep: laid.footstep,
                }
            })
            .collect()
    }

    fn covers(&self) -> Option<Rect<Meters>> {
        Some(self.floor.covers())
    }
}

/// How far beside a floor one lies that may share an edge with it.
const BESIDE: f64 = 0.01;

/// What is stood on over the ground, all of it laid.
pub(super) struct StoodUpon {
    pub on: StoodOn,
    decks: HeldParts<AreaModules, StoodDeck>,
    floors: HeldParts<AreaModules, StoodFloor>,
    climbs: HeldParts<AreaModules, ClimbLaid>,
    liquids: SolidLiquids,
}

struct AllLaid {
    decks: HeldParts<AreaModules, StoodDeck>,
    floors: HeldParts<AreaModules, StoodFloor>,
    climbs: HeldParts<AreaModules, ClimbLaid>,
}

impl OverGround for AllLaid {
    fn decks(&self, within: Rect<Meters>) -> Vec<&Deck> {
        decks_of(&self.decks, within)
    }

    fn floors(&self, within: Rect<Meters>) -> Vec<&UpperFloor> {
        let floors = self.floors.near(within).into_iter();
        floors.map(|(_, stood)| &stood.floor).collect()
    }

    fn climbs(&self, within: Rect<Meters>) -> Vec<&ClimbLine> {
        let climbs = self.climbs.near(within).into_iter();
        climbs.map(|(_, climb)| &climb.laid.line).collect()
    }
}

impl SceneField<AreaModules> for StoodUpon {
    fn after(_: Option<&StoodUpon>, laying: &Laying<AreaModules>) -> StoodUpon {
        let (decks, floors) = (laying.held::<StoodDeck>(), laying.held::<StoodFloor>());
        let climbs = laying.held::<ClimbLaid>();
        let liquids = SolidLiquids::of(laying);
        let laid = AllLaid {
            decks: decks.clone(),
            floors: floors.clone(),
            climbs: climbs.clone(),
        };
        StoodUpon {
            on: StoodOn::over(Arc::new(laid), liquids.walked()),
            decks,
            floors,
            climbs,
            liquids,
        }
    }

    fn apart(&self, was: &StoodUpon) -> Vec<Rect<Meters>> {
        let mut apart = self.decks.apart_from(&was.decks);
        apart.extend(self.floors.apart_from(&was.floors));
        apart.extend(self.climbs.apart_from(&was.climbs));
        apart.extend(self.liquids.apart(&was.liquids));
        apart
    }
}

/// What a floor, a wall, a way or steps standing by themselves build over the ground, without the
/// pieces they say to leave out.
#[derive(Debug, PartialEq)]
pub struct StoodWork {
    /// The ground its module lies on.
    pub ground: Rect<Meters>,
    pub work: LaidWork,
}

impl ScenePart<AreaModules> for StoodWork {
    fn of(_: &Arc<Flattened>, asking: &Asking<AreaModules>) -> Vec<StoodWork> {
        let content = asking.content();
        let module = &own_module(asking).module;
        let upon = AskedGround::of(asking);
        let on = laid_on(asking, &upon);
        let mut work = LaidWork::default();
        match module {
            LaidModule::Floor(floor) => floor.lay(&on, &mut work),
            LaidModule::Climb(_) => {
                for climb in asking.own::<ClimbLaid>() {
                    let risen = climb.risen.as_ref();
                    let risen = risen.expect("steps by themselves are told rising");
                    risen.lay(&on, &climb.laid, &mut work);
                }
            }
            LaidModule::Wall(run) => run.lay(&on, &gaps_in(asking, &run.points), &mut work),
            LaidModule::Way(way) => {
                let itself = asking.own::<RunningWay>().iter();
                let taken = itself.flat_map(|way| way.taken.iter().copied());
                let met = asking.near::<RunningWay>(Rect::from_points(taken));
                let others = (met.into_iter())
                    .filter(|(key, _)| Some(key.node) != asking.node())
                    .map(|(_, other)| other.taken.clone())
                    .collect::<Vec<_>>();
                for laid in asking.own::<WayLaid>() {
                    way.lay(&on, &laid.decks, &others, &mut work);
                }
            }
            _ => return Vec::new(),
        }
        let props = std::mem::take(&mut work.props);
        let (worked_out, props): (Vec<LaidProp>, Vec<LaidProp>) =
            props.into_iter().partition(|laid| laid.worked_out);
        let gone = module.left_out();
        let worked_out = left_out(gone, AutomaticPiece::Prop, worked_out, |laid| {
            laid.placed.at
        });
        let told = (worked_out.iter()).map(|laid| LaidAutomatic::prop(laid.placed.clone()));
        work.automatic = told.chain(work.automatic).collect();
        work.props = props.into_iter().chain(worked_out).collect();
        vec![StoodWork {
            ground: covered(content, module).expect("what is laid lies somewhere"),
            work,
        }]
    }

    fn covers(&self) -> Option<Rect<Meters>> {
        Some(self.ground)
    }
}

/// The stretches of the line through `points` the area's ways pass through.
fn gaps_in(asking: &Asking<AreaModules>, points: &[Pos<Meters>]) -> Vec<WallGap> {
    let along = Rect::from_points(points.iter().copied());
    let ways = asking.near::<RunningWay>(along).into_iter();
    ways.flat_map(|(_, met)| met.way.gaps_in(asking.content(), points))
        .collect()
}

impl ScenePart<AreaModules> for SightWall {
    fn of(_: &Arc<Flattened>, asking: &Asking<AreaModules>) -> Vec<SightWall> {
        let LaidModule::Wall(run) = &own_module(asking).module else {
            return Vec::new();
        };
        let upon = AskedGround::of(asking);
        sight_walls(&laid_on(asking, &upon), run, &gaps_in(asking, &run.points))
    }

    fn covers(&self) -> Option<Rect<Meters>> {
        Some(Rect::from_points(self.ends))
    }
}

/// Ground of a storey no body stands within: under a wall, in a well of a floor, or where a climb
/// rises, which is walked by nobody of the storey it rises from but by going up or down it.
#[derive(Debug, PartialEq)]
pub(super) struct BlockedGround {
    pub storey: Storey,
    pub outline: Vec<Pos<Meters>>,
}

impl ScenePart<AreaModules> for BlockedGround {
    fn of(_: &Arc<Flattened>, asking: &Asking<AreaModules>) -> Vec<BlockedGround> {
        let content = asking.content();
        let module = &own_module(asking).module;
        let mut blocked: Vec<BlockedGround> = Vec::new();
        let mut block = |storey, outline| blocked.push(BlockedGround { storey, outline });
        for climb in asking.own::<ClimbLaid>() {
            let line = &climb.laid.line;
            block(line.foot.storey, line.rise());
        }
        for StoodFloor { floor, .. } in asking.own::<StoodFloor>() {
            for well in &floor.wells {
                block(floor.storey, well.clone());
            }
        }
        let stands_on = match module {
            LaidModule::Floor(floor) => floor.storey,
            _ => Storey::GROUND,
        };
        for stood in asking.own::<StoodWork>() {
            for outline in &stood.work.blocks {
                block(stands_on, outline.clone());
            }
        }
        if let LaidModule::Building(building) = module {
            for storey in 0..building.storeys.len() {
                for outline in building.blocks(content, storey) {
                    block(Storey(storey as u8), outline);
                }
            }
        }
        blocked
    }

    fn covers(&self) -> Option<Rect<Meters>> {
        Some(Rect::from_points(self.outline.iter().copied()))
    }
}

impl ScenePart<AreaModules> for AreaBuilding {
    fn of(_: &Arc<Flattened>, asking: &Asking<AreaModules>) -> Vec<AreaBuilding> {
        let LaidModule::Building(building) = &own_module(asking).module else {
            return Vec::new();
        };
        let HouseFoot { number, foot } = own_foot(asking);
        let stands = AreaBuilding::standing(asking.content(), (number, building), foot);
        vec![stands]
    }

    fn covers(&self) -> Option<Rect<Meters>> {
        Some(self.bounds)
    }
}

impl ScenePart<AreaModules> for AreaClimb {
    fn of(_: &Arc<Flattened>, asking: &Asking<AreaModules>) -> Vec<AreaClimb> {
        let climbs = asking.own::<ClimbLaid>().iter();
        let climbs = climbs.map(|climb| AreaClimb::going_up(&climb.laid));
        let doors = match &own_module(asking).module {
            LaidModule::Building(building) => building.timed_doors(
                asking.content(),
                asked_bodies(asking),
                own_foot(asking).foot,
            ),
            _ => Vec::new(),
        };
        climbs
            .chain(doors.into_iter().map(AreaClimb::through))
            .collect()
    }

    fn covers(&self) -> Option<Rect<Meters>> {
        Some(self.bounds)
    }
}

/// What could not be laid of the module.
impl ScenePart<AreaModules> for LaidFault {
    fn of(_: &Arc<Flattened>, asking: &Asking<AreaModules>) -> Vec<LaidFault> {
        let ways = asking.own::<WayLaid>().iter().flat_map(|laid| &laid.faults);
        let climbs = asking.own::<ClimbLaid>().iter();
        let climbs = climbs.flat_map(|climb| &climb.faults);
        let works = asking.own::<StoodWork>().iter();
        let works = works.flat_map(|stood| &stood.work.faults);
        ways.chain(climbs).chain(works).cloned().collect()
    }
}

/// A deck as the field of the ground meets it.
#[derive(Debug, PartialEq)]
pub(super) struct RailedDeck {
    pub outline: Vec<Pos<Meters>>,
    /// The stretches of its edge no body crosses.
    pub rails: Vec<[Pos<Meters>; 2]>,
}

impl ScenePart<AreaModules> for RailedDeck {
    fn of(_: &Arc<Flattened>, asking: &Asking<AreaModules>) -> Vec<RailedDeck> {
        let decks = asking.own::<StoodDeck>().iter();
        decks
            .map(|StoodDeck { deck, .. }| {
                let beside = deck.covers().inflate(walk::READ_BESIDE, walk::READ_BESIDE);
                RailedDeck {
                    outline: deck.outline.clone(),
                    rails: walk::rails(walk::WalkedGround::asked(asking, beside), deck),
                }
            })
            .collect()
    }

    fn covers(&self) -> Option<Rect<Meters>> {
        Some(Rect::from_points(self.outline.iter().copied()))
    }
}
