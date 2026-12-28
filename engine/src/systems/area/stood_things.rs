//! What stands in an area, worked out a module at a time: each module at its height, what it stands
//! there, and what of that shines, blocks, holds up and is cut.

use std::cmp::Ordering;
use std::sync::Arc;

use super::carve::{Carved, Gate};
use super::grounds::{AskedGround, PlayedHeights, PlayedLiquid};
use super::group::Flattened;
use super::grown::StrewnProp;
use super::laid_scene::{AreaModules, ModuleKey};
use super::laid_things::{FootedModule, StoodUpon, StoodWork, own_foot, own_key};
use super::prop::{PropId, PropLight};
use super::snap::{RestedOn, StoodGround, rests_within};
use super::standing::{Obstacle, on_storey};
use super::{Area, LaidModule, PointLightDef, PropPlacement, PropStance, Strewn, reads};
use crate::core::carve::Opening;
use crate::core::ground::HousedIn;
use crate::core::math::{Pos, Rect, Size};
use crate::core::parts::{Asking, PartKey, PartTally, ScenePart};
use crate::core::units::Meters;
use crate::systems::build::{BuiltPiece, DoorLeaf, LaidFault, LaidUpon, LaidWork, StoodBuilding};

/// A module standing at its height: over the ground its copy's foot is on, and on the floor it
/// names.
#[derive(PartialEq)]
pub(super) struct StoodModule {
    pub module: ModuleAtHeight,
    /// Where it asks for a floor that isn't there.
    pub fault: Option<LaidFault>,
}

#[derive(Clone)]
pub(super) struct ModuleAtHeight {
    laid: Arc<Flattened>,
    pub stands: Arc<Flattened>,
}

impl PartialEq for ModuleAtHeight {
    fn eq(&self, other: &ModuleAtHeight) -> bool {
        Arc::ptr_eq(&self.laid, &other.laid)
            && height_of(&self.stands.module) == height_of(&other.stands.module)
    }
}

impl ModuleAtHeight {
    /// `laid` as it `stands`.
    pub fn of(laid: &Arc<Flattened>, stands: Arc<Flattened>) -> ModuleAtHeight {
        ModuleAtHeight {
            laid: laid.clone(),
            stands,
        }
    }
}

impl ScenePart<AreaModules> for StoodModule {
    fn of(module: &Arc<Flattened>, asking: &Asking<AreaModules>) -> Vec<StoodModule> {
        let footed = asking.own::<FootedModule>().first();
        let FootedModule(footed) = footed.expect("every module has its height");
        let Some(at) = module.stands.and(module.module.anchor()) else {
            return vec![StoodModule {
                module: footed.clone(),
                fault: None,
            }];
        };
        let mut stands = Flattened::clone(&footed.stands);
        let heights = asking.field::<PlayedHeights>(spot(at));
        let upon = asking.field::<StoodUpon>(spot(at)).on();
        let fault = on_storey(heights.whole(asking.off()), upon, &mut stands);
        vec![StoodModule {
            module: ModuleAtHeight::of(module, Arc::new(stands)),
            fault,
        }]
    }
}

/// How high `module` stands by what it says of itself, for one that is raised by what it stands on.
fn height_of(module: &LaidModule) -> Option<Meters> {
    match module {
        LaidModule::Floor(floor) => Some(floor.height),
        LaidModule::Building(building) => building.base,
        LaidModule::Prop(prop) => Some(prop.rise),
        LaidModule::Object(object) => Some(object.rise),
        LaidModule::Light(light) => Some(light.height),
        _ => None,
    }
}

pub(super) fn spot(at: Pos<Meters>) -> Rect<Meters> {
    Rect::new(at, Size::zero())
}

/// The module the parts are made of as it stands, which nearly every kind starts from.
pub(super) fn own_module<'a>(asking: &Asking<'a, AreaModules>) -> &'a Flattened {
    &own_at_height(asking).stands
}

fn own_at_height<'a>(asking: &Asking<'a, AreaModules>) -> &'a ModuleAtHeight {
    let stood = asking.own::<StoodModule>();
    &stood.first().expect("every module stands").module
}

/// A building as it stands on its ground.
#[derive(PartialEq)]
pub(super) struct StoodHouse(pub StoodBuilding);

impl ScenePart<AreaModules> for StoodHouse {
    fn of(_: &Arc<Flattened>, asking: &Asking<AreaModules>) -> Vec<StoodHouse> {
        let LaidModule::Building(building) = &own_module(asking).module else {
            return Vec::new();
        };
        let upon = AskedGround::of(asking);
        let under = |at| match upon.stood(at).deck_at(at) {
            Some(deck) => deck.height_at(at),
            None => upon.heights(at).height_at(at),
        };
        let (foot, key) = (own_foot(asking), own_key(asking));
        let stood = building.stand(asking.content(), foot, Some(key), under);
        vec![StoodHouse(stood)]
    }
}

/// What the module of the parts lays by itself, where it is one that lays.
fn own_work<'a>(asking: &Asking<'a, AreaModules>) -> Option<&'a LaidWork> {
    let work = asking.own::<StoodWork>().first();
    work.map(|stood| &stood.work)
}

/// A piece built where it stands, of a building or of what the scene lays.
#[derive(PartialEq)]
pub(super) struct StoodPiece(pub BuiltPiece);

impl ScenePart<AreaModules> for StoodPiece {
    fn of(_: &Arc<Flattened>, asking: &Asking<AreaModules>) -> Vec<StoodPiece> {
        let pieces = match &own_module(asking).module {
            LaidModule::Building(_) => {
                let house = asking.own::<StoodHouse>().first();
                house.map(|house| &house.0.pieces)
            }
            LaidModule::Floor(_)
            | LaidModule::Wall(_)
            | LaidModule::Way(_)
            | LaidModule::Climb(_) => own_work(asking).map(|work| &work.pieces),
            _ => None,
        };
        let pieces = pieces.into_iter().flatten().cloned();
        pieces.map(StoodPiece).collect()
    }

    fn covers(&self) -> Option<Rect<Meters>> {
        let stands = self.0.ground();
        Some(stands.union(&spot(self.0.at)))
    }
}

/// One of what stands the area's props: the module itself, or a prop it stands besides.
#[derive(PartialEq)]
pub struct PropSource {
    pub(super) stands: SourceStands,
    pub housed: Option<HousedIn>,
    pub door: Option<DoorLeaf>,
    /// What it is cut by to fit where it is laid.
    cut: Option<Opening>,
    takes_ground: bool,
    /// The light it carries.
    light: Option<PropLight>,
    /// The ground under a placed prop, or that a patch strews.
    over: Option<Rect<Meters>>,
    /// How far from where a patch strews its props their footprints reach.
    strewn_reach: Option<Upward>,
}

/// A number that is told in its order.
#[derive(Clone, Copy, Debug)]
struct Upward(f64);

impl PartialEq for Upward {
    fn eq(&self, other: &Upward) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Eq for Upward {}

impl PartialOrd for Upward {
    fn partial_cmp(&self, other: &Upward) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Upward {
    fn cmp(&self, other: &Upward) -> Ordering {
        self.0.total_cmp(&other.0)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct StrewnReach(Upward);

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct PropScale(Upward);

/// That a source stands or strews a prop, in the order of the props.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct PropStoodBy {
    prop: PropId,
    source: PartKey<ModuleKey>,
}

impl Area {
    /// The props placed one by one in the area's scene.
    pub fn placed_props(&self) -> impl Iterator<Item = &PropPlacement> {
        let every = self.parts.every::<PropSource>().into_iter();
        every.filter_map(|(_, source)| source.placed())
    }

    /// What stands or strews `prop` in the area, but for its stands and the covers of its ground.
    pub fn sources_of(&self, prop: PropId) -> impl Iterator<Item = PartKey<ModuleKey>> {
        let by = |node, nth| PropStoodBy {
            prop,
            source: PartKey { node, nth },
        };
        let stood = by(ModuleKey::FIRST, u32::MIN)..=by(ModuleKey::LAST, u32::MAX);
        self.parts.summed_in(stood).map(|stood| stood.source)
    }

    /// What the prop `source` stands is cut by, where it is cut.
    pub fn openings_in(&self, source: PartKey<ModuleKey>) -> Option<&[Opening]> {
        let mut cuts = self.parts.brought::<CutSource>(source.node).iter();
        let cut = cuts.find(|cut| cut.nth == source.nth as usize)?;
        Some(cut.carved.openings())
    }

    /// The farthest a scattered prop's footprint reaches from where it stands.
    pub(super) fn strewn_reach(&self) -> Meters {
        let reaches = self.parts.summed::<StrewnReach>();
        Meters(reaches.last().map_or(0.0, |reach| reach.0.0))
    }

    /// How many times its model's size the largest of its placed and scattered props stands.
    pub(super) fn largest_scale(&self) -> f32 {
        let scales = self.parts.summed::<PropScale>();
        scales.last().map_or(0.0, |scale| scale.0.0 as f32)
    }
}

#[derive(PartialEq)]
pub(super) enum SourceStands {
    /// A module that stands no prop at a place of its own: what it lays, builds or strews.
    Module(ModuleAtHeight),
    Prop(PropPlacement),
}

impl PropSource {
    /// Whether it stands what `other` does and looks alike, whatever light the two carry.
    pub fn looks_as(&self, other: &PropSource) -> bool {
        // What a module lays or builds looks as its pieces do.
        self.placed() == other.placed()
            && self.strewn() == other.strewn()
            && self.housed == other.housed
            && self.door == other.door
            && self.cut == other.cut
    }

    pub fn placed(&self) -> Option<&PropPlacement> {
        match &self.stands {
            SourceStands::Prop(placed) => Some(placed),
            SourceStands::Module(_) => None,
        }
    }

    pub fn strewn(&self) -> Option<&Strewn> {
        match &self.stands {
            SourceStands::Module(module) => match &module.stands.module {
                LaidModule::Strewn(strewn) => Some(strewn),
                _ => None,
            },
            SourceStands::Prop(_) => None,
        }
    }

    /// What it stands, told whatever ids its things go by.
    pub(super) fn told(&self, area: &Area) -> String {
        let stands = match &self.stands {
            SourceStands::Prop(placed) => format!("{placed:?}"),
            SourceStands::Module(module) => serde_json::to_string(&module.stands.module)
                .unwrap_or_else(|error| error.to_string()),
        };
        format!(
            "{stands} {:?} {:?}",
            area.told_housed(self.housed),
            self.door
        )
    }

    /// How far from where they stand the footprints of the props it strews reach.
    pub(super) fn strewn_reach(&self) -> Meters {
        Meters(self.strewn_reach.map_or(0.0, |reach| reach.0))
    }

    fn itself(asking: &Asking<AreaModules>) -> PropSource {
        let mut over = None;
        let strewn_reach = match &own_module(asking).module {
            LaidModule::Strewn(strewn) => {
                over = Some(strewn.bounds());
                let mix = &strewn.scatter;
                let reaches = mix.props.iter().filter_map(|prop| {
                    let reach = prop.get(asking.content()).footprint.reach()?;
                    Some(Upward(reach.0 * f64::from(mix.size.max)))
                });
                reaches.max()
            }
            _ => None,
        };
        PropSource {
            stands: SourceStands::Module(own_at_height(asking).clone()),
            housed: None,
            door: None,
            cut: None,
            takes_ground: true,
            light: None,
            over,
            strewn_reach,
        }
    }

    /// `placed`, in the part of a building it is set in, or the one it lies in where it is set in
    /// none.
    fn prop(
        asking: &Asking<AreaModules>,
        placed: PropPlacement,
        set_in: Option<HousedIn>,
        light: Option<&PropLight>,
    ) -> PropSource {
        let housed = set_in.or_else(|| {
            let upon = asking.field::<StoodUpon>(spot(placed.at)).on();
            let heights = asking.field::<PlayedHeights>(spot(placed.at));
            let heights = heights.whole(asking.off());
            reads::housing(upon, heights, (placed.at, placed.rise))
        });
        PropSource {
            over: Some(ground_under(asking, &placed)),
            stands: SourceStands::Prop(placed),
            housed,
            door: None,
            cut: None,
            takes_ground: true,
            light: light.cloned(),
            strewn_reach: None,
        }
    }
}

impl ScenePart<AreaModules> for PropSource {
    fn of(_: &Arc<Flattened>, asking: &Asking<AreaModules>) -> Vec<PropSource> {
        let content = asking.content();
        let module = own_module(asking);
        let carried = |placed: &PropPlacement| placed.prop.get(content).light.as_ref();
        match &module.module {
            LaidModule::Prop(placed) => {
                let light = module.light.as_ref();
                vec![PropSource::prop(asking, placed.clone(), None, light)]
            }
            LaidModule::Strewn(_) => vec![PropSource::itself(asking)],
            LaidModule::Floor(_)
            | LaidModule::Wall(_)
            | LaidModule::Way(_)
            | LaidModule::Climb(_) => {
                let props = own_work(asking).into_iter().flat_map(|work| &work.props);
                let props = props.map(|laid| PropSource {
                    cut: laid.cut.clone(),
                    takes_ground: laid.takes_ground,
                    ..PropSource::prop(asking, laid.placed.clone(), None, carried(&laid.placed))
                });
                std::iter::once(PropSource::itself(asking))
                    .chain(props)
                    .collect()
            }
            LaidModule::Building(_) => {
                let house = asking.own::<StoodHouse>().first();
                let house = &house.expect("a building stands").0;
                let set_in = |storey| HousedIn::on(own_key(asking), storey);
                let openings = house.openings.iter().map(|opening| {
                    let passes = &opening.passes;
                    let when = passes.bodies_when();
                    let placed = opening.placed.clone();
                    let light = carried(&placed);
                    PropSource {
                        door: (passes.bodies() || when.is_some()).then(|| DoorLeaf {
                            storey: opening.storey,
                            when: when.cloned(),
                        }),
                        ..PropSource::prop(asking, placed, Some(set_in(opening.storey)), light)
                    }
                });
                let lengths = house.lengths.iter().map(|(storey, placed)| {
                    let light = carried(placed);
                    PropSource::prop(asking, placed.clone(), Some(set_in(*storey)), light)
                });
                let of_house = openings.chain(lengths);
                std::iter::once(PropSource::itself(asking))
                    .chain(of_house)
                    .collect()
            }
            _ => Vec::new(),
        }
    }

    fn covers(&self) -> Option<Rect<Meters>> {
        self.over
    }

    fn tally(&self, source: PartKey<ModuleKey>, tally: &mut PartTally) {
        let scaled = |scale: f32| PropScale(Upward(f64::from(scale)));
        if let Some(placed) = self.placed() {
            tally.add(placed.prop);
            tally.add(PropStoodBy {
                prop: placed.prop,
                source,
            });
            tally.add(scaled(placed.scale));
        }
        if let Some(strewn) = self.strewn() {
            for &prop in &strewn.scatter.props {
                tally.add(prop);
                tally.add(PropStoodBy { prop, source });
            }
            tally.add(scaled(strewn.scatter.size.max));
        }
        if let Some(reach) = self.strewn_reach {
            tally.add(StrewnReach(reach));
        }
    }
}

/// The prop an object of the scene stands as, which keeps the ground under it as a placed one does.
#[derive(PartialEq)]
pub struct StoodObject {
    pub placed: PropPlacement,
    light: Option<PropLight>,
    over: Rect<Meters>,
}

impl ScenePart<AreaModules> for StoodObject {
    fn of(_: &Arc<Flattened>, asking: &Asking<AreaModules>) -> Vec<StoodObject> {
        let module = own_module(asking);
        let LaidModule::Object(object) = &module.module else {
            return Vec::new();
        };
        let placed = object.standing().into_iter();
        placed
            .map(|placed| StoodObject {
                over: ground_under(asking, &placed),
                placed,
                light: module.light.clone(),
            })
            .collect()
    }

    fn covers(&self) -> Option<Rect<Meters>> {
        Some(self.over)
    }
}

/// The ground a prop's footprint takes, or where it stands when it takes none.
fn ground_under(asking: &Asking<AreaModules>, placed: &PropPlacement) -> Rect<Meters> {
    let footprint = &placed.prop.get(asking.content()).footprint;
    let taken = footprint.bounds(placed.at, placed.yaw, placed.scale);
    let taken = taken.unwrap_or_else(|| spot(placed.at));
    Rect::from_points([taken.min(), taken.max(), placed.at])
}

/// Every prop the module stands, each with its place among the module's sources where it is one.
pub(super) fn own_props<'a>(
    asking: &Asking<'a, AreaModules>,
) -> impl Iterator<Item = (Option<usize>, &'a PropPlacement)> + use<'a> {
    let sources = asking.own::<PropSource>().iter().enumerate();
    let sources = sources.filter_map(|(nth, source)| Some((Some(nth), source.placed()?)));
    let objects = asking.own::<StoodObject>().iter();
    sources.chain(objects.map(|object| (None, &object.placed)))
}

/// A light standing in the area.
#[derive(PartialEq)]
pub struct StoodLight {
    pub light: PointLightDef,
    pub from: LitFrom,
}

/// A prop standing in the area, placed or strewn, that acts of its own accord: it plays vfx, or
/// sends ripples over the liquid.
#[derive(PartialEq)]
pub struct ActingProp(pub PropPlacement);

/// What a light comes from. An area's lights are told the scene's own first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum LitFrom {
    Scene,
    Prop,
    Object,
}

impl ScenePart<AreaModules> for ActingProp {
    fn of(_: &Arc<Flattened>, asking: &Asking<AreaModules>) -> Vec<ActingProp> {
        let content = asking.content();
        let acts = |placed: &&PropPlacement| {
            let def = placed.prop.get(content);
            !def.effects.is_empty() || def.ripples.is_some()
        };
        let placed = asking.own::<PropSource>().iter();
        let placed = placed.filter_map(PropSource::placed);
        let strewn = asking.own::<StrewnProp>().iter().map(|strewn| &strewn.0);
        let acting = placed.chain(strewn).filter(acts);
        acting.map(|placed| ActingProp(placed.clone())).collect()
    }

    fn covers(&self) -> Option<Rect<Meters>> {
        Some(spot(self.0.at))
    }
}

impl ScenePart<AreaModules> for StoodLight {
    fn of(_: &Arc<Flattened>, asking: &Asking<AreaModules>) -> Vec<StoodLight> {
        if let LaidModule::Light(light) = &own_module(asking).module {
            return vec![StoodLight {
                light: light.clone(),
                from: LitFrom::Scene,
            }];
        }
        let carried = |placed: &PropPlacement, light: &Option<PropLight>, from| {
            let light = light.as_ref()?;
            let heights = asking.field::<PlayedHeights>(spot(placed.at));
            let heights = heights.whole(asking.off());
            let over = match placed.prop.get(asking.content()).stands {
                PropStance::Afloat => {
                    let liquid = asking.field::<PlayedLiquid>(spot(placed.at));
                    liquid.whole(asking.off()).depth_at(heights, placed.at)
                }
                PropStance::Ground | PropStance::Snap => {
                    let upon = asking.field::<StoodUpon>(spot(placed.at)).on();
                    let deck = upon.deck_at(placed.at);
                    deck.map_or(Meters(0.0), |deck| {
                        deck.height_at(placed.at) - heights.height_at(placed.at)
                    })
                }
            };
            let light = light.carried(placed, Meters(over.0 + placed.rise.0));
            Some(StoodLight { light, from })
        };
        let sources = asking.own::<PropSource>().iter();
        let of_props =
            sources.filter_map(|source| carried(source.placed()?, &source.light, LitFrom::Prop));
        let objects = asking.own::<StoodObject>().iter();
        let of_objects =
            objects.filter_map(|object| carried(&object.placed, &object.light, LitFrom::Object));
        of_props.chain(of_objects).collect()
    }

    fn covers(&self) -> Option<Rect<Meters>> {
        let reach = self.light.radius.0;
        Some(spot(self.light.at).inflate(reach, reach))
    }
}

impl ScenePart<AreaModules> for RestedOn {
    fn of(_: &Arc<Flattened>, asking: &Asking<AreaModules>) -> Vec<RestedOn> {
        let props = own_props(asking);
        props
            .filter_map(|(_, placed)| RestedOn::of(asking.content(), placed))
            .collect()
    }

    fn covers(&self) -> Option<Rect<Meters>> {
        Some(self.ground())
    }
}

/// A prop that cuts the walls it stands in.
#[derive(PartialEq)]
pub(super) struct StoodGate {
    pub placed: PropPlacement,
    pub gate: Arc<Gate>,
}

impl ScenePart<AreaModules> for StoodGate {
    fn of(_: &Arc<Flattened>, asking: &Asking<AreaModules>) -> Vec<StoodGate> {
        let props = own_props(asking).filter(|(source, _)| source.is_some());
        props
            .filter_map(|(_, placed)| {
                Some(StoodGate {
                    placed: placed.clone(),
                    gate: Arc::new(Gate::of(asking.content(), placed.prop)?),
                })
            })
            .collect()
    }

    fn covers(&self) -> Option<Rect<Meters>> {
        let reach = self.gate.reaches(&self.placed).0;
        Some(spot(self.placed.at).inflate(reach, reach))
    }
}

/// A wall cut by the gates that stand in it, by its place among its module's sources.
#[derive(PartialEq)]
pub(super) struct CutSource {
    pub nth: usize,
    pub carved: Carved,
}

impl CutSource {
    /// The source it cuts, of those `module` brings.
    pub fn source(&self, module: ModuleKey) -> PartKey<ModuleKey> {
        PartKey {
            node: module,
            nth: self.nth as u32,
        }
    }
}

impl ScenePart<AreaModules> for CutSource {
    fn of(_: &Arc<Flattened>, asking: &Asking<AreaModules>) -> Vec<CutSource> {
        let content = asking.content();
        let sources = asking.own::<PropSource>().iter().enumerate();
        sources
            .filter_map(|(nth, source)| {
                let placed = source.placed()?;
                let carved = Carved::of(
                    content,
                    placed,
                    |within| {
                        let gates = asking.near::<StoodGate>(within).into_iter();
                        gates.map(|(_, gate)| (&gate.placed, &*gate.gate)).collect()
                    },
                    |stood| {
                        let within = rests_within(content, stood);
                        let floors = asking.near::<RestedOn>(within).into_iter();
                        let floors: Vec<&RestedOn> = floors.map(|(_, floor)| floor).collect();
                        for floor in &floors {
                            asking.field::<PlayedHeights>(spot(floor.placed.at));
                            asking.field::<PlayedLiquid>(spot(floor.placed.at));
                            asking.field::<StoodUpon>(spot(floor.placed.at));
                        }
                        let off = asking.off();
                        let ground = StoodGround {
                            heights: asking.field::<PlayedHeights>(within).whole(off),
                            liquid: asking.field::<PlayedLiquid>(within).whole(off),
                            decks: asking.field::<StoodUpon>(within).on(),
                        };
                        ground.stand(content, stood, |_| floors).foot
                    },
                );
                let carved = match (carved, &source.cut) {
                    (carved, None) => carved?,
                    (carved, Some(cut)) => carved.unwrap_or_default().cut_by(cut.clone()),
                };
                Some(CutSource { nth, carved })
            })
            .collect()
    }
}

fn taking(
    upon: &AskedGround,
    placed: &PropPlacement,
    outlines: Vec<Vec<Pos<Meters>>>,
) -> impl Iterator<Item = TakenGround> {
    let storey = reads::storey_under(upon, placed);
    outlines.into_iter().map(move |outline| {
        TakenGround(Obstacle {
            outline,
            placed: placed.clone(),
            storey,
        })
    })
}

/// Ground a prop takes up, which no other thing stands on: a part of its footprint, less what the
/// gates set into it open through it.
#[derive(PartialEq)]
pub(super) struct TakenGround(pub Obstacle);

impl ScenePart<AreaModules> for TakenGround {
    fn of(_: &Arc<Flattened>, asking: &Asking<AreaModules>) -> Vec<TakenGround> {
        let (sources, cuts) = (asking.own::<PropSource>(), asking.own::<CutSource>());
        let upon = AskedGround::of(asking);
        let mut taken = Vec::new();
        for (source, placed) in own_props(asking) {
            if source.is_some_and(|nth| !sources[nth].takes_ground) {
                continue;
            }
            let footprint = &placed.prop.get(asking.content()).footprint;
            let outlines = footprint.outlines(placed.at, placed.yaw, placed.scale);
            let cut = source.and_then(|nth| cuts.iter().find(|cut| cut.nth == nth));
            let outlines = match cut {
                Some(cut) => cut.carved.opened(outlines),
                None => outlines,
            };
            taken.extend(taking(&upon, placed, outlines));
        }
        for StrewnProp(placed) in asking.own::<StrewnProp>() {
            let footprint = &placed.prop.get(asking.content()).footprint;
            let outlines = footprint.outlines(placed.at, placed.yaw, placed.scale);
            taken.extend(taking(&upon, placed, outlines));
        }
        taken
    }

    fn covers(&self) -> Option<Rect<Meters>> {
        Some(Rect::from_points(self.0.outline.iter().copied()))
    }
}
