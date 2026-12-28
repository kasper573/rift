use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, OnceLock};

use rayon::prelude::*;

use super::area_def::AreaDef;
use super::automatic::LaidAutomatic;
use super::budget::BudgetCounts;
use super::carve::Carvings;
use super::laid_scene::{self, AreaModules, LaidScene, ModuleKey};
use super::shaped::{AreaBefore, Ground, UnderLaid, read_side_by_side};
use super::sources::{build_area, region_defs};
use super::stood_things::TakenGround;
use super::{
    AreaId, AreaLight, AreaWalk, Flattened, LaidFog, LaidModule, LaidSoundscape, ObjectDef, Place,
    PointLightDef, PropId, PropPlacement, SafeGround, SnapSurfaces, StrewClearing, TerrainId,
    WalkLayer, WalksHeld, WeatherDef, said, scenery, storey, walk, warp,
};
use crate::core::aged::AgedHold;
use crate::core::audio::playback::SfxId;
use crate::core::chunk::Chunk;
use crate::core::content::{Content, ContentProblem};
use crate::core::geometry::inside_outline;
use crate::core::ground::{
    Air, GroundSize, HeightReads, Heightfield, LaidGround, LiquidMap, LiquidSurface, MadeTerrains,
    PaintMap, RainMap, SAMPLES_PER_METER, StoodOn, UpperFloor, WarmthMap,
};
use crate::core::math::{Offset, Pos, Rect, Size};
use crate::core::parts::{KindWork, NodeEdits, PartSet};
use crate::core::render::world::gpu::arena::Housed;
use crate::core::spatial::SpatialIndex;
use crate::core::units::{Degrees, GROUND_ORIGIN, MeterSize, Meters, Storey};
use crate::core::work::OffFrame;
use crate::systems::area::scenery::expand::SceneryChunk;
use crate::systems::area::stand::{GrownLately, GrownProp, Stands};
use crate::systems::build::{BuiltPieces, DoorLeaf, LaidFault};
use crate::systems::liquid::{Footing, LiquidDef, LiquidId};
use crate::systems::movement::Bodies;
use crate::systems::npc::NpcId;
use crate::systems::population::ThickPopulation;
use crate::systems::region::Regions;
use crate::systems::spawner::Stocked;

/// Ground can lean no further than upright.
pub(super) const UPRIGHT: Degrees = Degrees(90.0);

/// Metres a pictured liquid's shore rises for each metre back from the shoreline.
pub(super) const SHORE_RISE: f64 = 0.15;

/// Each area of the game as it last stood, by the area's index.
#[derive(Clone)]
pub struct Areas(pub(super) Vec<Arc<AreaStanding>>);

impl Areas {
    /// These areas with that of `id` as `standing`, after them all where it is a new one.
    pub(super) fn with(&self, id: AreaId, standing: AreaStanding) -> Areas {
        let mut areas = self.0.clone();
        if areas.len() <= id.index() {
            areas.resize_with(id.index() + 1, Arc::default);
        }
        areas[id.index()] = Arc::new(standing);
        Areas(areas)
    }
}

/// An area as the content lays it, and as it last stood.
#[derive(Default)]
pub(super) struct AreaStanding {
    pub(super) laid: Option<Arc<LaidScene>>,
    pub(super) stood: Option<Arc<StandingArea>>,
}

/// What an area's scene lays, standing on its ground, and the area it makes: none of one that
/// can't be built.
pub(super) struct StandingArea {
    pub(super) laid: Arc<LaidScene>,
    pub(super) placed: Vec<Flattened>,
    pub(super) area: Option<Arc<Area>>,
}

impl AreaStanding {
    /// The area as `content` comes to lay it by `def`, where it may have stood as `last`.
    pub(super) fn after(
        last: Option<&AreaStanding>,
        (content, def): (&Content, &AreaDef),
        off: &OffFrame,
    ) -> AreaStanding {
        let was = last.and_then(|last| last.laid.as_deref());
        AreaStanding {
            laid: Some(Arc::new(LaidScene::of(content, def, was, off))),
            stood: last.and_then(|last| last.stood.clone()),
        }
    }

    /// The area standing just as it is laid.
    pub(super) fn of(stands: StandingArea) -> AreaStanding {
        AreaStanding {
            laid: Some(stands.laid.clone()),
            stood: Some(Arc::new(stands)),
        }
    }

    /// How the content lays the area where it doesn't stand so yet.
    pub(super) fn behind(&self) -> Option<&Arc<LaidScene>> {
        let stood = self.stood.as_ref().map(|stood| &stood.laid);
        let laid = self.laid.as_ref()?;
        stood
            .is_none_or(|stood| !Arc::ptr_eq(stood, laid))
            .then_some(laid)
    }

    /// The area at `id` standing as `content` says, worked out from how it last stood.
    fn again(&self, content: &Content, id: AreaId, off: &OffFrame) -> Option<AreaStanding> {
        let laid = self.behind()?;
        let last = self.stood.as_deref();
        let before = last.and_then(|last| AreaBefore::of(id.path(content), last));
        let def = content.table::<AreaDef>().get(id);
        let stood = def.and_then(|def| {
            let scene = SceneToStand::of(laid, before.as_ref().and(last));
            stand_on_ground(content, def, scene, before.as_ref(), off)
        });
        let (placed, area) = match stood {
            Some(Stood {
                mut area, placed, ..
            }) => {
                area.warps = said::warps_of(content, id);
                (placed, Some(Arc::new(area)))
            }
            None => (laid.modules.clone(), None),
        };
        Some(AreaStanding::of(StandingArea {
            laid: laid.clone(),
            placed,
            area,
        }))
    }
}

/// The modules of a scene about to stand.
pub(super) struct SceneToStand {
    pub(super) modules: Vec<Flattened>,
    /// What each of them goes by.
    pub(super) keys: Vec<ModuleKey>,
    /// What leads to them from those that stood before.
    pub(super) edits: NodeEdits<AreaModules>,
}

impl SceneToStand {
    pub(super) fn of(laid: &LaidScene, before: Option<&StandingArea>) -> SceneToStand {
        SceneToStand {
            modules: laid.modules.clone(),
            keys: laid.keys.clone(),
            edits: laid.edits_since(before.map(|before| &*before.laid)),
        }
    }

    /// `modules` as a scene that stands once, to be looked at.
    pub(super) fn once(modules: Vec<Flattened>) -> SceneToStand {
        let edits = laid_scene::all_laid(&modules);
        SceneToStand {
            keys: edits.stand.iter().map(|(key, ..)| *key).collect(),
            modules,
            edits,
        }
    }
}

/// An area that stands, the modules it stands of, and what each asks for that isn't there, by its
/// place among them.
pub(super) struct Stood {
    pub(super) area: Area,
    pub(super) placed: Vec<Flattened>,
    pub(super) faults: Vec<(usize, LaidFault)>,
}

pub(super) fn standing(content: &Content, area: AreaId) -> Option<&Arc<AreaStanding>> {
    content.built::<Areas>().0.get(area.index())
}

/// The areas of `content` that don't stand as it has them yet.
pub fn behind(content: &Content) -> impl Iterator<Item = AreaId> {
    let areas = content.ids::<AreaDef>();
    areas.filter(|area| is_behind(content, *area))
}

/// `content` with those of `areas` that are behind standing as it says.
pub fn standing_again(content: &Content, areas: &[AreaId], off: &OffFrame) -> Content {
    let again = |&id: &AreaId| Some((id, standing(content, id)?.again(content, id, off)?));
    let stood: Vec<(AreaId, AreaStanding)> = areas.par_iter().filter_map(again).collect();
    if stood.is_empty() {
        return content.clone();
    }
    let mut areas = content.built::<Areas>().clone();
    for (id, standing) in stood {
        areas.0[id.index()] = Arc::new(standing);
    }
    content.with_built(areas)
}

/// What it took each kind of part of an area to stand, by the kind's name.
pub type AreaWork = BTreeMap<&'static str, KindWork>;

/// What it took `areas` to stand as `content` has them, those that stood otherwise in `was`.
pub fn work_since(content: &Content, was: &Content, areas: &[AreaId]) -> AreaWork {
    let mut work = AreaWork::new();
    for &area in areas {
        for (kind, again) in work_of(content, was, area) {
            *work.entry(kind).or_default() += again;
        }
    }
    work
}

fn work_of(content: &Content, was: &Content, area: AreaId) -> AreaWork {
    let mut work = said::work_since(content, was, area).unwrap_or_default();
    let (now, was) = (standing(content, area), standing(was, area));
    let laid = |standing: &Arc<AreaStanding>| standing.laid.clone();
    let (laid, had) = (now.and_then(laid), was.and_then(laid));
    if let Some(laid) = laid
        && had.is_none_or(|had| !Arc::ptr_eq(&had, &laid))
    {
        work.extend(laid.work());
    }
    let stood = |standing: &Arc<AreaStanding>| standing.stood.as_ref()?.area.clone();
    let (stood, had) = (now.and_then(stood), was.and_then(stood));
    if let Some(stood) = stood
        && had.is_none_or(|had| !Arc::ptr_eq(&had, &stood))
    {
        work.extend(stood.parts.work());
    }
    work
}

/// The kinds of part of `area` that would stand otherwise had all of it been made just now.
pub fn stale(content: &Content, area: AreaId, off: &OffFrame) -> Vec<&'static str> {
    loaded(content, area).map_or_else(Vec::new, |area| area.parts.stale(off))
}

/// Whether `area` is yet to stand as `content` has it.
pub fn is_behind(content: &Content, area: AreaId) -> bool {
    standing(content, area).is_some_and(|standing| standing.behind().is_some())
}

/// The modules of the scene of `area` as `content` lays them, whether or not they stand so yet: what
/// goes by the rows and scripts of `content` asks this, and nothing of how high anything stands.
pub fn laid(content: &Content, area: AreaId) -> &[Flattened] {
    let Some(standing) = standing(content, area) else {
        return &[];
    };
    match standing.behind() {
        Some(laid) => &laid.modules,
        None => placed(content, area),
    }
}

/// What each of the modules [`laid`] gives goes by.
pub fn module_keys(content: &Content, area: AreaId) -> &[ModuleKey] {
    let laid = standing(content, area).and_then(|standing| standing.laid.as_ref());
    laid.map_or(&[], |laid| &laid.keys)
}

/// What the scene of `area` lays, standing on its ground, as it last stood: each at its place in
/// the area [`loaded`] gives.
pub fn placed(content: &Content, area: AreaId) -> &[Flattened] {
    let stood = standing(content, area).and_then(|standing| standing.stood.as_ref());
    stood.map_or(&[], |stood| &stood.placed)
}

pub fn modules(content: &Content, area: AreaId) -> impl Iterator<Item = &LaidModule> {
    placed(content, area).iter().map(|placed| &placed.module)
}

/// Where every npc that some area places as a resident lives: at its spot in the first of them.
pub fn residences(content: &Content) -> HashMap<NpcId, Place> {
    let mut homes = HashMap::new();
    for area in content.ids::<AreaDef>() {
        for laid in laid(content, area) {
            if let LaidModule::Resident(resident) = &laid.module {
                let home = homes.entry(resident.npc);
                home.or_insert_with(|| Place::on(area, resident.stands()));
            }
        }
    }
    homes
}

pub fn objects(modules: &[Flattened]) -> impl Iterator<Item = (u32, &ObjectDef)> {
    modules
        .iter()
        .enumerate()
        .filter_map(|(index, placed)| match &placed.module {
            LaidModule::Object(object) => Some((index as u32, object)),
            _ => None,
        })
}

pub fn npcs(modules: &[Flattened]) -> impl Iterator<Item = NpcId> + '_ {
    modules
        .iter()
        .flat_map(|placed| -> Box<dyn Iterator<Item = NpcId> + '_> {
            match &placed.module {
                LaidModule::Resident(resident) => Box::new(std::iter::once(resident.npc)),
                LaidModule::Spawner(spawner) => Box::new(spawner.npcs()),
                LaidModule::Population(lives) => Box::new(lives.population.npcs()),
                _ => Box::new(std::iter::empty()),
            }
        })
}

/// The objects of `area` its scripts make warps, each with its index among the area's laid
/// modules.
pub fn warping_objects(content: &Content, area: AreaId) -> Vec<(u32, &ObjectDef)> {
    warping_among(content, area, laid(content, area))
}

/// The objects among `modules`, those of `area`, its scripts make warps, each with its index: for
/// the checks that run before the area stands.
pub(super) fn warping_among<'m>(
    content: &'m Content,
    area: AreaId,
    modules: &'m [Flattened],
) -> Vec<(u32, &'m ObjectDef)> {
    let warps = said::warps(content, area).into_iter();
    let warps: HashSet<ModuleKey> = warps.map(|(key, _)| key).collect();
    let keyed = module_keys(content, area).iter().zip(modules);
    keyed
        .enumerate()
        .filter(|(_, (key, _))| warps.contains(*key))
        .filter_map(|(index, (_, placed))| match &placed.module {
            LaidModule::Object(object) => Some((index as u32, object)),
            _ => None,
        })
        .collect()
}

/// A part of a prop's footprint where it stands, with the placement it came from: its model's
/// top then says how high it stands over any spot of it.
#[derive(Clone, Debug, PartialEq)]
pub struct Obstacle {
    pub outline: Vec<Pos<Meters>>,
    pub placed: PropPlacement,
}

/// A liquid lying at a place, and how deep it stands there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LiquidLying {
    pub liquid: LiquidId,
    pub depth: Meters,
}

impl LiquidLying {
    /// The share of their pace a body on foot keeps in it.
    pub fn pace_kept(&self, content: &Content) -> f32 {
        let liquid = self.liquid.get(content);
        liquid.footing().pace_kept(liquid.viscosity, self.depth)
    }
}

/// What a liquid is to whoever goes on it: on foot, and afloat.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct LiquidAfoot {
    pub footing: Footing,
    pub floats: bool,
}

impl LiquidAfoot {
    pub(super) fn of(liquid: &LiquidDef) -> LiquidAfoot {
        LiquidAfoot {
            footing: liquid.footing(),
            floats: liquid.floats_craft() && liquid.footing() != Footing::Solid,
        }
    }
}

/// An area as the game plays it: its ground, where it walks and flies, what stands and shines on
/// it, and what it sounds like.
pub struct Area {
    pub size: Size<Meters>,
    pub max_slope: Degrees,
    /// The bodies its walk fields keep clear of what blocks.
    pub bodies: Bodies,
    pub terrains: Vec<TerrainId>,
    pub liquids: Vec<LiquidId>,
    pub heights: Heightfield,
    /// Its heights under what is laid on it, where anything laid on it shapes it.
    pub(super) under: Option<UnderLaid>,
    pub paint: PaintMap,
    /// What its made paint takes by its slope and the air over it.
    pub made_terrains: MadeTerrains,
    pub liquid: LiquidSurface,
    pub liquid_map: LiquidMap,
    /// The share of the downpour each stretch of the area gets.
    pub rain: RainMap,
    /// How warm the air lies at height zero over each stretch of the area.
    pub warmth: WarmthMap,
    pub light: AreaLight,
    /// Its weather, with only the rain, snow and lightning its spells can bring.
    pub weather: WeatherDef,
    pub air: Option<Air>,
    /// The ground of its places that are safe, which the wild keep out of.
    pub safe: Vec<SafeGround>,
    /// The parts of it its makers named, as a tree.
    pub regions: Arc<Regions>,
    pub fogs: Vec<LaidFog>,
    /// The sounds its places carry, each over its place's ground.
    pub soundscapes: Vec<LaidSoundscape>,
    /// What its terrains grow wherever they paint the ground, a chunk at a time as it is looked at.
    pub stands: Stands,
    /// What its stands grow on its ground in the chunks asked about lately.
    pub(super) grown_lately: Arc<GrownLately>,
    /// The ground the area's strewn patches strew nothing on, which every expansion of them
    /// keeps clear of.
    pub strew_clearing: Arc<StrewClearing>,
    /// What its props that snap to the ground rest on.
    pub snap_surfaces: SnapSurfaces,
    /// Every prop the area's placed props, scatters and stands may stand, once each and in order.
    pub prop_kinds: Arc<[PropId]>,
    /// The modules that stand the area's props, placed and scattered, in the order of the scene:
    /// what any chunk's props are worked out from alone.
    pub prop_sources: Arc<[LaidModule]>,
    /// The module that brings each of `prop_sources`, by its place among the placed modules.
    pub prop_brought_by: Vec<u32>,
    /// The part of a building each of `prop_sources` stands in or is set in the wall of.
    pub prop_housing: Arc<[Housed]>,
    /// Which of `prop_sources` reach each chunk of the area's ground.
    pub sources_by_chunk: Arc<scenery::expand::SourcesByChunk>,
    /// What its buildings build, each among `prop_sources` followed by the props set in its
    /// walls.
    pub built: Arc<BuiltPieces>,
    /// How many props and lights each block of its ground holds, once a thorough load counted
    /// them: what the load after it counts its own from.
    pub(super) counted: Option<Arc<BudgetCounts>>,
    /// Where each of `prop_sources` was written: the path of the node in the area's scene that is
    /// the module or brings it.
    pub prop_origins: Vec<String>,
    /// The lights standing in it: those its scene places, and those the props it stands carry.
    pub lights: Vec<PointLightDef>,
    /// The module that brings each of `lights`, by its place among the placed modules.
    pub lit_by: Vec<u32>,
    /// Where each of `lights` was written, as `prop_origins` tells it of the props.
    pub light_origins: Vec<String>,
    /// Each piece the area's modules worked out by themselves and laid, with the module that
    /// laid it, by its place among the placed modules.
    pub automatic: Vec<(u32, LaidAutomatic)>,
    /// The props standing in it whose kinds are heard round them.
    pub sounding: Vec<PropPlacement>,
    /// The doors bodies go through, by their place among the prop sources.
    pub door_leaves: Arc<HashMap<u32, DoorLeaf>>,
    /// The props, placed and scattered, that act of their own accord, playing vfx or sending
    /// ripples over the liquid.
    pub acting: Vec<PropPlacement>,
    /// Where each of `acting` was written, as `prop_origins` tells it of the props.
    pub acting_origins: Vec<String>,
    pub(super) underfoot: Vec<walk::Underfoot>,
    /// What a step in each of `liquids` sounds like.
    pub(super) wading: Vec<SfxId>,
    /// What each of `liquids` is to whoever goes on it.
    pub(super) afoot: Vec<LiquidAfoot>,
    /// What stands over its ground for bodies to stand on: the decks its scene lays, and the
    /// liquids walked on as ground is.
    pub stood_on: StoodOn,
    /// What a step on each deck of `stood_on` sounds like, where the deck says, by its place
    /// among them.
    pub(super) deck_steps: Vec<Option<SfxId>>,
    /// What it holds over its ground: its buildings, the climbs between its storeys, and what
    /// blocks on the storeys above.
    pub storeys: storey::Storeys,
    /// The stretches of each deck's edge no body crosses, worked out when first asked for.
    pub(super) deck_rails: Vec<OnceLock<Vec<[Pos<Meters>; 2]>>>,
    /// The outlines of the ground its scene's walls stand on, which no body on foot stands
    /// within, and where each is found among them.
    pub(super) laid_blocks: Vec<Vec<Pos<Meters>>>,
    pub(super) laid_block_index: SpatialIndex,
    /// What its scene could not lay, each with the place among its modules of what lays it.
    pub(super) laid_faults: Vec<(usize, LaidFault)>,
    pub(super) liquids_act: bool,
    /// The walls the gates set into them cut, in their models and on the ground.
    pub carvings: Arc<Carvings>,
    /// The farthest a scattered prop's footprint reaches from where it stands.
    pub(super) strewn_reach: Meters,
    pub(super) fields: walk::WalkFields,
    /// How long a walk the game lets one be, at the most.
    pub(super) walk_cap: Meters,
    /// The objects and residents of its scene by the chunk they are anchored in, as indices among
    /// its placed modules.
    pub(super) modules_by_chunk: HashMap<Chunk, Vec<u32>>,
    /// What its scene keeps stocked by a count, its spawners and the populations it lays so,
    /// each by its place among the placed modules, in their order, and where each is found among
    /// them by the ground it stocks.
    pub(super) spawners: Vec<(u32, Stocked)>,
    pub(super) spawner_index: SpatialIndex,
    /// The populations its scene lays by their thickness, in their order among its modules.
    pub(super) populations: Vec<ThickPopulation>,
    /// Its warps, as its scripts say once the game has loaded.
    pub warps: Vec<warp::WarpObject>,
    /// All of it that is worked out a module at a time.
    pub parts: PartSet<AreaModules>,
}

impl Area {
    /// Its paint as it lies on its heights under its air: what reads which terrain lies where.
    pub fn laid(&self) -> LaidGround<'_> {
        self.laid_on(&self.heights, &self.paint, &self.liquid)
    }

    /// The props the area's stands grow in `chunk`, each with the share its site draws.
    pub fn grown_in(&self, chunk: SceneryChunk) -> Arc<[GrownProp]> {
        self.grown_on(&self.grown_lately, self.laid(), chunk)
    }

    /// The props the area's stands grow in `chunk` of the ground `laid` lays, `lately` keeping what
    /// they grow on that ground.
    pub(in crate::systems::area) fn grown_on(
        &self,
        lately: &GrownLately,
        laid: LaidGround<'_>,
        chunk: SceneryChunk,
    ) -> Arc<[GrownProp]> {
        let ground = self.size.bounds();
        lately.grown_in(&self.stands, laid, &self.strew_clearing, ground, chunk)
    }

    /// `paint` as it lies on `heights` under `liquid` and the area's air: the area's ground as a
    /// stroke being laid on it changes it.
    pub fn laid_on<'a>(
        &'a self,
        heights: &'a Heightfield,
        paint: &'a PaintMap,
        liquid: &'a LiquidSurface,
    ) -> LaidGround<'a> {
        LaidGround {
            paint,
            heights,
            warmth: &self.warmth,
            liquid,
            made: &self.made_terrains,
        }
    }

    /// The outlines within `rect` of the ground the walls of its scene stand on.
    pub(super) fn blocks_within(
        &self,
        rect: Rect<Meters>,
    ) -> impl Iterator<Item = &Vec<Pos<Meters>>> {
        self.laid_block_index
            .within(rect)
            .map(|index| &self.laid_blocks[index])
    }

    /// The stretches of the edge of the deck at `deck` among those stood on that no body
    /// crosses.
    pub(super) fn rails_of(&self, deck: usize, off: &OffFrame) -> &[[Pos<Meters>; 2]] {
        self.deck_rails[deck].get_or_init(|| walk::rails(self.whole(off), deck))
    }

    /// Whether any liquid of the area does anything to whoever stands in it: gives a status
    /// effect, or carries them along.
    pub fn liquids_act(&self) -> bool {
        self.liquids_act
    }

    /// What the liquid the area's map names `index` is to whoever goes on it: one nobody goes on
    /// where the map names none of the area's.
    pub(super) fn afoot_in(&self, index: u8) -> LiquidAfoot {
        self.afoot
            .get(usize::from(index))
            .copied()
            .unwrap_or(LiquidAfoot {
                footing: Footing::Barred,
                floats: false,
            })
    }

    pub fn safe(&self, at: Pos<Meters>) -> bool {
        self.safe.iter().any(|ground| ground.holds(at))
    }

    /// Where everyone walks on the area's ground.
    pub fn walk(&self) -> AreaWalk<'_> {
        self.walk_for(false, false)
    }

    /// Where an actor goes: on the ground or, flying, through the air, each kept out of the safe
    /// zones for the wild.
    pub fn walk_for(&self, wild: bool, flies: bool) -> AreaWalk<'_> {
        AreaWalk::of(
            self,
            if flies {
                WalkLayer::Air { wild }
            } else {
                WalkLayer::Ground { wild }
            },
        )
    }

    /// Where whatever draws `draught` of liquid floats: none for a draught no mount of the game
    /// floats at.
    pub fn afloat(&self, draught: Meters) -> Option<AreaWalk<'_>> {
        walk::liquid(self, draught)
    }

    /// Wherever liquid stands: none in an area that spawns nothing on liquid.
    pub fn standing_liquid(&self) -> Option<AreaWalk<'_>> {
        walk::liquid(self, walk::ANY_LIQUID)
    }

    /// What the area keeps in memory of where its bodies walk.
    pub fn walks_held(&self) -> WalksHeld {
        self.fields.held()
    }

    /// Holds the ground of `rect` at hand for as long as what this hands back lives: where
    /// bodies walk over it, everyone and the wild, and how high it and its liquid lie, worked out
    /// where they aren't. Whoever can't wait for any of it (a tick, a frame) asks for it ahead,
    /// off the tick or the frame, and keeps the hold while it has bodies there.
    pub fn hold_ground(&self, rect: Rect<Meters>) -> AgedHold {
        self.walk()
            .hold(rect)
            .and(self.walk_for(true, false).hold(rect))
            .and(self.heights.hold(rect))
            .and(self.liquid.hold(rect))
    }

    /// Holds the ground under everything laid on it at hand, as it is played and as it lies
    /// without that, for as long as what this hands back lives: whoever has the area stand again
    /// at an edit of it reads all of that, however little the edit changed.
    pub fn hold_under_laid(&self) -> AgedHold {
        let mut held = AgedHold::default();
        for rect in self.prop_sources.iter().flat_map(super::laid::stretches) {
            held = held
                .and(self.heights.hold(rect))
                .and(self.liquid.hold(rect));
            if let Some(UnderLaid { files, floored }) = &self.under {
                held = held.and(files.hold(rect)).and(floored.hold(rect));
            }
        }
        held
    }

    /// The part of a building the prop of the `source`th of the area's prop sources stands in,
    /// none for one strewn or grown, which stands on the ground.
    pub fn housing_of(&self, source: Option<u32>) -> Housed {
        source
            .and_then(|source| self.prop_housing.get(source as usize))
            .copied()
            .unwrap_or(Housed::NOWHERE)
    }

    /// The props placed one by one in the area's scene.
    pub fn placed_props(&self) -> impl Iterator<Item = &PropPlacement> {
        self.prop_sources.iter().filter_map(|module| match module {
            LaidModule::Prop(prop) => Some(prop),
            _ => None,
        })
    }

    /// The props standing within `rect`, placed and scattered, in the order of the modules
    /// standing them.
    pub fn props_within(&self, rect: Rect<Meters>) -> Vec<PropPlacement> {
        self.sourced_within(rect)
            .map(|(_, placed)| placed)
            .collect()
    }

    /// The props the area's strewn patches strew within `rect`, each with the module that strews
    /// it by its place among the placed modules, in the order of the patches.
    pub fn strewn_by_module_within(&self, rect: Rect<Meters>) -> Vec<(u32, PropPlacement)> {
        self.sourced_within(rect)
            .filter(|(source, _)| {
                matches!(self.prop_sources[*source as usize], LaidModule::Strewn(_))
            })
            .map(|(source, placed)| (self.prop_brought_by[source as usize], placed))
            .collect()
    }

    /// The props the area's strewn patches strew within `rect`, in the order of the patches.
    pub fn strewn_within(&self, rect: Rect<Meters>) -> Vec<PropPlacement> {
        self.sourced_within(rect)
            .filter(|(source, _)| {
                matches!(self.prop_sources[*source as usize], LaidModule::Strewn(_))
            })
            .map(|(_, placed)| placed)
            .collect()
    }

    /// The footprints of the props, placed and scattered, and of those the area's objects stand
    /// as, that reach into `rect`; some may lie a little outside it.
    pub fn footprints_within(&self, rect: Rect<Meters>) -> Vec<Obstacle> {
        let reach = self.strewn_reach.0;
        let scattered = self
            .strewn_within(rect.inflate(reach, reach))
            .into_iter()
            .flat_map(|placed| {
                self.strew_clearing
                    .strewn_footprint(placed.prop)
                    .map(|footprint| footprint.outlines(placed.at, placed.yaw, placed.scale))
                    .unwrap_or_default()
                    .into_iter()
                    .map(move |outline| Obstacle {
                        outline,
                        placed: placed.clone(),
                    })
            });
        (self.parts.near::<TakenGround>(rect).into_iter())
            .map(|(_, taken)| taken.0.clone())
            .chain(scattered)
            .collect()
    }

    /// Whether the top tiles of every ground of the area are in memory already.
    pub fn tops_read(&self) -> bool {
        self.heights.top_read()
            && self.paint.top_read()
            && self.liquid.top_read()
            && self.liquid_map.top_read()
            && self.rain.top_read()
            && self.warmth.top_read()
    }

    /// Reads into memory the top tile of each of its grounds, where they stay, so no read of
    /// them on a frame works out what the files under them say: what a view of the area does
    /// before it shows the area.
    pub fn read_tops(&self) {
        let reads: [&(dyn Fn() -> Result<(), ContentProblem> + Sync); 6] = [
            &|| self.heights.read_top(),
            &|| self.paint.read_top(),
            &|| self.liquid.read_top(),
            &|| self.liquid_map.read_top(),
            &|| self.rain.read_top(),
            &|| self.warmth.read_top(),
        ];
        read_side_by_side(&reads);
    }

    pub fn ground_size(&self) -> GroundSize {
        self.heights.size()
    }

    /// The props standing within `rect`, each with the place among `prop_sources` of the module
    /// standing it.
    fn sourced_within(
        &self,
        rect: Rect<Meters>,
    ) -> impl Iterator<Item = (u32, PropPlacement)> + use<> {
        let ground = self.size.bounds();
        self.sources_by_chunk
            .sourced_props_within(&scenery::expand::SceneryChunk::within(ground, rect))
            .into_iter()
            .filter(move |(_, _, placed)| rect.contains(placed.at))
            .map(|(source, _, placed)| (source, placed))
    }

    /// The objects and residents of the area's scene anchored in `chunk`, as indices among its
    /// placed modules: what comes to life as the chunk comes to be held.
    pub fn modules_in(&self, chunk: Chunk) -> &[u32] {
        self.modules_by_chunk.get(&chunk).map_or(&[], Vec::as_slice)
    }

    /// The spawners of the area's scene that spawn on ground of `chunk`, as indices among its
    /// placed modules, in their order in the scene.
    pub fn spawners_reaching(&self, chunk: Chunk) -> Vec<u32> {
        let ground = chunk.rect();
        let mut reaching: Vec<u32> = self
            .spawner_index
            .within(ground)
            .map(|found| &self.spawners[found])
            .filter(|(_, stocked)| chunk.share_of(stocked.ground.bounds) > 0.0)
            .map(|(index, _)| *index)
            .collect();
        reaching.sort_unstable();
        reaching
    }

    /// What the `module`th of the area's placed modules keeps stocked by a count, where it
    /// keeps anything so: a spawner, or a population laid as a counted patch.
    pub fn stocked(&self, module: u32) -> Option<&Stocked> {
        let at = self
            .spawners
            .binary_search_by_key(&module, |(index, _)| *index)
            .ok()?;
        Some(&self.spawners[at].1)
    }

    /// Everything the area's scene keeps stocked by a count, each with its place among the
    /// placed modules, in their order.
    pub fn all_stocked(&self) -> impl Iterator<Item = (u32, &Stocked)> {
        self.spawners
            .iter()
            .map(|(module, stocked)| (*module, stocked))
    }

    /// The populations the area's scene lays by their thickness.
    pub fn thick_populations(&self) -> impl Iterator<Item = &ThickPopulation> + '_ {
        self.populations.iter()
    }

    /// The population the `module`th of the area's placed modules lays by its thickness.
    pub fn thick_population(&self, module: u32) -> Option<&ThickPopulation> {
        let at = self
            .populations
            .binary_search_by_key(&module, |laid| laid.module)
            .ok()?;
        Some(&self.populations[at])
    }

    /// How much of the ground within `reach` of `at` each of the area's terrains covers, 0 none
    /// to 1 all of it, by its index among them.
    pub fn ground_shares(&self, at: Pos<Meters>, reach: Meters) -> Vec<f32> {
        let mut shares = vec![0.0; self.terrains.len()];
        if shares.is_empty() || reach.0 <= 0.0 {
            return shares;
        }
        let finest = reach.0 * f64::from(SAMPLES_PER_METER) / f64::from(GROUND_SHARE_GRAIN);
        let level = (finest.max(1.0).log2().floor() as u8).min(self.paint.top());
        let spacing = f64::from(1u32 << level) / f64::from(SAMPLES_PER_METER);
        let (column, row) = self.paint.pixel_at(at - Offset::splat(reach.0));
        let first = (i64::from(column >> level), i64::from(row >> level));
        let across = (2.0 * reach.0 / spacing).ceil() as u32 + 1;
        let laid = self.laid().block_at(level, first, across, across);
        let mut counted = 0u32;
        for (at_index, terrain) in laid.into_iter().enumerate() {
            let (x, y) = (at_index as u32 % across, at_index as u32 / across);
            let middle = Pos::new(
                GROUND_ORIGIN.x + (first.0 as f64 + f64::from(x) + 0.5) * spacing,
                GROUND_ORIGIN.y + (first.1 as f64 + f64::from(y) + 0.5) * spacing,
            );
            if middle.distance_to(at) > reach.0 {
                continue;
            }
            counted += 1;
            if let Some(share) = shares.get_mut(usize::from(terrain)) {
                *share += 1.0;
            }
        }
        for share in &mut shares {
            *share /= counted.max(1) as f32;
        }
        shares
    }

    /// Where a character lands in the area with nowhere else to go: the walkable ground nearest its
    /// middle, within a tile of it.
    pub fn fallback_spawn(&self) -> Pos<Meters> {
        let middle = self.center();
        self.walk().nearest(middle).unwrap_or(middle)
    }

    pub fn center(&self) -> Pos<Meters> {
        Pos::new(
            (self.size.width / 2.0).floor(),
            (self.size.height / 2.0).floor(),
        )
    }

    /// What the terrain painted with `index` is underfoot; past the area's terrains, its last.
    pub(super) fn underfoot_of(&self, index: u8) -> &walk::Underfoot {
        &self.underfoot[usize::from(index).min(self.underfoot.len() - 1)]
    }
}

/// How many readings of the ground a reach holds at the least, so a terrain's share of the ground
/// near a place moves by a step too small to hear as the place moves.
const GROUND_SHARE_GRAIN: u32 = 16;

pub fn load(content: &Content, area: AreaId) -> &Area {
    shared(content, area)
}

/// The area at `area` as it last stood, where it could be built, to keep beside the content it came
/// from.
pub fn loaded(content: &Content, area: AreaId) -> Option<&Arc<Area>> {
    standing(content, area)?.stood.as_ref()?.area.as_ref()
}

/// The area as `load` gives it, to keep beside the content it came from.
pub fn shared(content: &Content, area: AreaId) -> &Arc<Area> {
    loaded(content, area).unwrap_or_else(|| panic!("area {} failed to load", area.path(content)))
}

/// The area `scene`, laid from that of `def`, makes on its ground.
pub(super) fn stand_on_ground(
    content: &Content,
    def: &AreaDef,
    mut scene: SceneToStand,
    before: Option<&AreaBefore>,
    off: &OffFrame,
) -> Option<Stood> {
    stand_from_ground(def.heights.whole(off), &mut scene.modules);
    let laid = scene.modules.iter().map(|placed| &placed.module);
    let ground = def.ground(content, laid, before, off);
    stand(content, &ground, scene, before, off)
}

/// The area `scene` makes on `ground`, where the area may have stood `before`.
pub(super) fn stand(
    content: &Content,
    ground: &Ground,
    scene: SceneToStand,
    before: Option<&AreaBefore>,
    off: &OffFrame,
) -> Option<Stood> {
    let defs = region_defs(&scene.modules);
    let regions = (before.and_then(|before| before.regions(&defs)))
        .unwrap_or_else(|| Arc::new(Regions::of(&defs).0));
    stand_in_regions(content, ground, scene, regions, before, off)
}

/// As [`stand`], the scene's regions being `regions`.
pub(super) fn stand_in_regions(
    content: &Content,
    ground: &Ground,
    scene: SceneToStand,
    regions: Arc<Regions>,
    before: Option<&AreaBefore>,
    off: &OffFrame,
) -> Option<Stood> {
    let bodies = Bodies::of(content)?;
    let was = before.map(|before| &before.area.parts);
    let stood = build_area(content, ground, bodies, scene, (was, regions), off);
    if let Some(before) = before {
        before.lends_grown(content, &stood.area);
    }
    Some(stood)
}

/// Lays what copies of saved groups bring at the heights their files give, which count from the
/// ground of `heights` under the foot of the copy.
pub(super) fn stand_from_ground(heights: HeightReads<'_>, modules: &mut [Flattened]) {
    for placed in modules {
        from_foot(heights, placed);
    }
}

/// As [`stand_from_ground`], of `placed` alone.
pub(super) fn from_foot(heights: HeightReads<'_>, placed: &mut Flattened) {
    let Some(foot) = placed.foot else {
        return;
    };
    let under = || heights.height_at(foot);
    match &mut placed.module {
        LaidModule::Floor(floor) => floor.height = floor.height + under(),
        LaidModule::Building(building) => {
            building.base = building.base.map(|base| base + under());
        }
        _ => {}
    }
}

/// Stands `placed` on the floor it names, if it names one, over the ground of `heights`: what is
/// wrong where no such floor lies there.
pub(super) fn on_storey(
    heights: HeightReads<'_>,
    stood: &StoodOn,
    placed: &mut Flattened,
) -> Option<LaidFault> {
    let (stands, at) = (placed.stands?, placed.module.anchor()?);
    let deck = stood.deck_at(at).map(|(_, deck)| deck.height_at(at));
    let over = if stands.storey.is_ground() {
        stands.lift
    } else {
        let lying: Vec<&UpperFloor> = stood
            .floors_within(Rect::from_points([at]))
            .filter(|floor| inside_outline(&floor.outline, at))
            .collect();
        let Some(floor) = lying.iter().find(|floor| floor.storey == stands.storey) else {
            let mut storeys: Vec<String> = std::iter::once(Storey::GROUND)
                .chain(lying.iter().map(|floor| floor.storey))
                .map(|storey| storey.number().to_string())
                .collect();
            storeys.dedup();
            let has = match storeys.split_last() {
                Some((last, rest)) if !rest.is_empty() => {
                    format!("{} and {last}", rest.join(", "))
                }
                _ => storeys.concat(),
            };
            return Some(LaidFault {
                field: "/storey",
                rule: "no such floor",
                found: format!("no storey {} there", stands.storey.number()),
                expected: format!("a storey that lies there: {has}"),
            });
        };
        let under = deck.unwrap_or_else(|| heights.height_at(at));
        Meters(floor.height.0 + stands.lift.0 - under.0)
    };
    match &mut placed.module {
        LaidModule::Prop(prop) => prop.rise = over,
        LaidModule::Object(object) => object.rise = over,
        LaidModule::Light(light) => {
            let raised = deck.map_or(0.0, |deck| deck.0 - heights.height_at(at).0);
            light.height = Meters(light.height.0 + over.0 - stands.lift.0 + raised);
        }
        _ => {}
    }
    None
}
