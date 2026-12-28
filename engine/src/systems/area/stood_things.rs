//! What stands in an area, worked out a module at a time: each module at its height, what it stands
//! there, and what of that shines, blocks, holds up and is cut.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::sync::Arc;

use super::carve::{Carved, Gate};
use super::group::Flattened;
use super::grown::StrewnProp;
use super::laid_scene::{AreaModules, ModuleKey};
use super::prop::PropLight;
use super::recheck::covered;
use super::snap::{RestedOn, SnapSurfaces, rests_within};
use super::standing::{Obstacle, from_foot, on_storey};
use super::{
    Area, LaidModule, PointLightDef, PropPlacement, PropStance, Strewn, reads, scenery, tile_alike,
};
use crate::core::carve::Opening;
use crate::core::content::FileHashes;
use crate::core::ground::{GroundGrid, GroundValue, Heightfield, LiquidSurface, StoodOn};
use crate::core::math::{Pos, Rect, Size};
use crate::core::parts::{Asking, Laying, PartKey, PartTally, SceneField, ScenePart, SceneSetting};
use crate::core::render::world::gpu::arena::Housed;
use crate::core::units::{Meters, Storey};
use crate::systems::build::{BuiltPiece, DoorLeaf, LaidFault, LaidProp, StoodBuilding};

/// The ground an area's things stand on, as it is worked out before any of them, and the decks over
/// it.
#[derive(Clone)]
pub(super) struct StoodUpon {
    pub hashes: Arc<FileHashes>,
    /// As the files hold it.
    pub files: Heightfield,
    /// With the floors laid on it worked in, which a building stands on.
    pub floored: Heightfield,
    pub heights: Heightfield,
    pub liquid: LiquidSurface,
    pub decks: StoodOn,
}

impl SceneField<AreaModules> for StoodUpon {
    fn after(_: Option<&StoodUpon>, laying: &Laying<AreaModules>) -> StoodUpon {
        laying.given::<StoodUpon>().clone()
    }

    fn apart(&self, was: &StoodUpon) -> Vec<Rect<Meters>> {
        let mut apart = self.reads_apart(was, |of| &of.files);
        apart.extend(self.reads_apart(was, |of| &of.floored));
        apart.extend(self.reads_apart(was, |of| &of.heights));
        apart.extend(self.reads_apart(was, |of| &of.liquid));
        apart.extend(self.decks.changes_from(&was.decks));
        apart
    }
}

impl StoodUpon {
    fn reads_apart<T: GroundValue>(
        &self,
        was: &StoodUpon,
        ground: impl Fn(&StoodUpon) -> &GroundGrid<T>,
    ) -> Vec<Rect<Meters>> {
        reads_apart((&was.hashes, &self.hashes), (ground(was), ground(self)))
    }
}

/// The ground whoever reads the second of two grids reads otherwise than the first, each read from the
/// files of its own hashes.
pub(super) fn reads_apart<T: GroundValue>(
    (was_files, files): (&FileHashes, &FileHashes),
    (was, now): (&GroundGrid<T>, &GroundGrid<T>),
) -> Vec<Rect<Meters>> {
    let apart = now.apart_from(was, |key| {
        tile_alike(was, now, key, (&was_files.0, &files.0))
    });
    apart.into_iter().map(scenery::as_wide_as_read).collect()
}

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

impl ScenePart<AreaModules> for StoodModule {
    fn of(module: &Arc<Flattened>, asking: &Asking<AreaModules>) -> Vec<StoodModule> {
        let mut stands = Flattened::clone(module);
        if let Some(foot) = module.foot {
            let under = asking.field::<StoodUpon>(spot(foot));
            from_foot(under.files.whole(asking.off()), &mut stands);
        }
        let on = module.stands.and(module.module.anchor());
        let fault = on.and_then(|at| {
            let upon = asking.field::<StoodUpon>(spot(at));
            on_storey(upon.heights.whole(asking.off()), &upon.decks, &mut stands)
        });
        let module = ModuleAtHeight {
            laid: module.clone(),
            stands: Arc::new(stands),
        };
        vec![StoodModule { module, fault }]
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

fn spot(at: Pos<Meters>) -> Rect<Meters> {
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

/// A building among the modules.
#[derive(PartialEq)]
pub(super) struct IsBuilding;

impl ScenePart<AreaModules> for IsBuilding {
    fn of(module: &Arc<Flattened>, _: &Asking<AreaModules>) -> Vec<IsBuilding> {
        let building = matches!(module.module, LaidModule::Building(_));
        building.then_some(IsBuilding).into_iter().collect()
    }
}

/// The area's buildings in the scene's order, which each goes by where a view lifts one off.
#[derive(PartialEq)]
pub(super) struct BuildingOrder(Vec<ModuleKey>);

impl SceneSetting<AreaModules> for BuildingOrder {
    fn of(laying: &Laying<AreaModules>) -> BuildingOrder {
        let buildings = laying.every::<IsBuilding>().into_iter();
        BuildingOrder(buildings.map(|(key, _)| key.node).collect())
    }
}

/// A building as it stands on its ground.
#[derive(PartialEq)]
pub(super) struct StoodHouse {
    /// Its place among the area's buildings.
    pub number: u32,
    pub foot: Meters,
    pub stood: StoodBuilding,
}

impl ScenePart<AreaModules> for StoodHouse {
    fn of(_: &Arc<Flattened>, asking: &Asking<AreaModules>) -> Vec<StoodHouse> {
        let LaidModule::Building(building) = &own_module(asking).module else {
            return Vec::new();
        };
        let order = &asking.setting::<BuildingOrder>().0;
        let number = order.iter().position(|key| Some(*key) == asking.node());
        let number = number.expect("a building is one of the area's") as u32;
        let upon = asking.field::<StoodUpon>(building.bounds());
        let foot = building.foot(upon.floored.whole(asking.off()));
        let heights = upon.heights.whole(asking.off());
        let under = |at| match upon.decks.deck_at(at) {
            Some((_, deck)) => deck.height_at(at),
            None => heights.height_at(at),
        };
        let stood = building.stand(asking.content(), foot, number, under);
        vec![StoodHouse {
            number,
            foot,
            stood,
        }]
    }
}

/// What the walls, the ways, the floors and the climbs of a scene stand, build and clear, by the
/// module that does, as it is worked out before any of the parts.
#[derive(Clone)]
pub(super) struct StoodWorks(pub Arc<HashMap<ModuleKey, StoodWork>>);

#[derive(PartialEq)]
pub(super) struct StoodWork {
    /// The ground its module lies on.
    pub ground: Rect<Meters>,
    pub props: Vec<LaidProp>,
    pub pieces: Vec<BuiltPiece>,
    /// The ground a way, a climb or the flights of a building take, by its outlines.
    pub cleared: Vec<Vec<Pos<Meters>>>,
}

impl SceneField<AreaModules> for StoodWorks {
    fn after(_: Option<&StoodWorks>, laying: &Laying<AreaModules>) -> StoodWorks {
        laying.given::<StoodWorks>().clone()
    }

    fn apart(&self, was: &StoodWorks) -> Vec<Rect<Meters>> {
        let only_in = |these: &StoodWorks, those: &StoodWorks| -> Vec<Rect<Meters>> {
            let these = these.0.iter();
            let apart = these.filter(|(module, work)| those.0.get(module) != Some(*work));
            apart.map(|(_, work)| work.ground).collect()
        };
        [only_in(self, was), only_in(was, self)].concat()
    }
}

/// What the module of the parts lays by itself, where it is one that lays.
pub(super) fn own_work<'a>(asking: &Asking<'a, AreaModules>) -> Option<&'a StoodWork> {
    let ground = covered(asking.content(), &own_module(asking).module)?;
    let works = &asking.field::<StoodWorks>(ground).0;
    works.get(&asking.node()?)
}

/// A piece built where it stands, of a building or of what the scene lays.
#[derive(PartialEq)]
pub(super) struct StoodPiece(pub BuiltPiece);

impl ScenePart<AreaModules> for StoodPiece {
    fn of(_: &Arc<Flattened>, asking: &Asking<AreaModules>) -> Vec<StoodPiece> {
        let pieces = match &own_module(asking).module {
            LaidModule::Building(_) => {
                let house = asking.own::<StoodHouse>().first();
                house.map(|house| &house.stood.pieces)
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
    pub housed: Housed,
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

impl Area {
    /// The props placed one by one in the area's scene.
    pub fn placed_props(&self) -> impl Iterator<Item = &PropPlacement> {
        let every = self.parts.every::<PropSource>().into_iter();
        every.filter_map(|(_, source)| source.placed())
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
    pub(super) fn told(&self) -> String {
        let stands = match &self.stands {
            SourceStands::Prop(placed) => format!("{placed:?}"),
            SourceStands::Module(module) => serde_json::to_string(&module.stands.module)
                .unwrap_or_else(|error| error.to_string()),
        };
        format!("{stands} {:?} {:?}", self.housed, self.door)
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
            housed: Housed::NOWHERE,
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
        set_in: Option<Housed>,
        light: Option<&PropLight>,
    ) -> PropSource {
        let housed = set_in.unwrap_or_else(|| {
            let upon = asking.field::<StoodUpon>(spot(placed.at));
            let heights = upon.heights.whole(asking.off());
            reads::housing(&upon.decks, heights, (placed.at, placed.rise))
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
                let house = &house.expect("a building stands").stood;
                let openings = house.openings.iter().map(|opening| {
                    let passes = &opening.passes;
                    let when = passes.bodies_when();
                    let placed = opening.placed.clone();
                    let light = carried(&placed);
                    PropSource {
                        door: (passes.bodies() || when.is_some()).then(|| DoorLeaf {
                            storey: Storey(opening.housed.storey()),
                            when: when.cloned(),
                        }),
                        ..PropSource::prop(asking, placed, Some(opening.housed), light)
                    }
                });
                let lengths = house.lengths.iter().map(|(housed, placed)| {
                    let light = carried(placed);
                    PropSource::prop(asking, placed.clone(), Some(*housed), light)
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

    fn tally(&self, tally: &mut PartTally) {
        let scaled = |scale: f32| PropScale(Upward(f64::from(scale)));
        if let Some(placed) = self.placed() {
            tally.add(placed.prop);
            tally.add(scaled(placed.scale));
        }
        if let Some(strewn) = self.strewn() {
            for &prop in &strewn.scatter.props {
                tally.add(prop);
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
            let upon = asking.field::<StoodUpon>(spot(placed.at));
            let heights = upon.heights.whole(asking.off());
            let over = match placed.prop.get(asking.content()).stands {
                PropStance::Afloat => {
                    let liquid = upon.liquid.whole(asking.off());
                    liquid.depth_at(heights, placed.at)
                }
                PropStance::Ground | PropStance::Snap => {
                    let deck = upon.decks.deck_at(placed.at);
                    deck.map_or(Meters(0.0), |(_, deck)| {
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

impl SceneField<AreaModules> for SnapSurfaces {
    fn after(before: Option<&SnapSurfaces>, laying: &Laying<AreaModules>) -> SnapSurfaces {
        let decks = laying.field::<StoodUpon>().decks.clone();
        SnapSurfaces::of(laying.content(), before, laying.held::<RestedOn>(), decks)
    }

    fn apart(&self, was: &SnapSurfaces) -> Vec<Rect<Meters>> {
        self.floors.apart_from(&was.floors)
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
                        let upon = asking.field::<StoodUpon>(within);
                        let snaps = asking.field::<SnapSurfaces>(within);
                        for under in snaps.floors_stand_at(within) {
                            asking.field::<StoodUpon>(spot(under));
                        }
                        let off = asking.off();
                        let ground = (upon.heights.whole(off), upon.liquid.whole(off));
                        snaps.stand(ground, stood).foot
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

/// Ground a prop takes up, which no other thing stands on: a part of its footprint, less what the
/// gates set into it open through it.
#[derive(PartialEq)]
pub(super) struct TakenGround(pub Obstacle);

impl ScenePart<AreaModules> for TakenGround {
    fn of(_: &Arc<Flattened>, asking: &Asking<AreaModules>) -> Vec<TakenGround> {
        let (sources, cuts) = (asking.own::<PropSource>(), asking.own::<CutSource>());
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
            taken.extend(outlines.into_iter().map(|outline| {
                TakenGround(Obstacle {
                    outline,
                    placed: placed.clone(),
                })
            }));
        }
        for StrewnProp(placed) in asking.own::<StrewnProp>() {
            let footprint = &placed.prop.get(asking.content()).footprint;
            let outlines = footprint.outlines(placed.at, placed.yaw, placed.scale);
            taken.extend(outlines.into_iter().map(|outline| {
                TakenGround(Obstacle {
                    outline,
                    placed: placed.clone(),
                })
            }));
        }
        taken
    }

    fn covers(&self) -> Option<Rect<Meters>> {
        Some(Rect::from_points(self.0.outline.iter().copied()))
    }
}
