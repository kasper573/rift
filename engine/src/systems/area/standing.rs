use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, LazyLock, Mutex};

use imbl::Vector;
use rayon::prelude::*;

use super::area_def::AreaDef;
use super::broken::JudgedArea;
use super::grounds::LiquidsAfoot;
use super::grown::StrewnProp;
use super::laid_scene::{self, AreaModules, LaidScene, ModuleKey};
use super::laid_things::{StoodDeck, StoodUpon};
use super::played::{BareGround, GroundScene, GroundStands};
use super::shaped::read_side_by_side;
use super::sources::build_area;
use super::stood_things::{PropSource, TakenGround, spot};
use super::walk::WalkPlace;
use super::{
    AreaId, AreaLight, Flattened, LaidModule, ObjectDef, Place, PlacedModule, PlacedModules,
    PropPlacement, TerrainId, WeatherDef, said, saved_groups,
};
use crate::core::audio::playback::SfxId;
use crate::core::content::{Content, ContentProblem};
use crate::core::geometry::inside_outline;
use crate::core::ground::{
    Air, GroundSize, HeightReads, Heightfield, LaidGround, LiquidMap, LiquidSurface, MadeTerrains,
    PaintMap, RainMap, SAMPLES_PER_METER, StoodOn, UpperFloor, WarmthMap,
};
use crate::core::math::{Offset, Pos, Rect, Size};
use crate::core::parts::{KindWork, NodeEdits, PartKey, PartSet};
use crate::core::units::{Degrees, GROUND_ORIGIN, MeterSize, Meters, Storey};
use crate::core::work::OffFrame;
use crate::systems::area::scenery::expand::SceneryChunk;
use crate::systems::build::LaidFault;
use crate::systems::liquid::{Footing, LiquidDef, LiquidId};
use crate::systems::movement::Bodies;
use crate::systems::npc::NpcId;
use crate::systems::region::Regions;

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
    pub(super) area: Option<Arc<Area>>,
}

impl StandingArea {
    /// What the scene lays, standing on its ground, or as it is laid where nothing can be built of it.
    pub(super) fn placed(&self) -> &PlacedModules {
        let area = self.area.as_ref();
        area.map_or(&self.laid.modules, |area| &area.placed)
    }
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
        let def = content.table::<AreaDef>().get(id);
        let stood = def.and_then(|def| {
            let before = last.and_then(|last| last.area.as_deref().zip(Some(last)));
            let scene = SceneToStand::of(laid, before.map(|(_, last)| last));
            let before = before.map(|(area, _)| area);
            stand(content, def.bare(content), scene, (before, None), off)
        });
        Some(AreaStanding::of(StandingArea {
            laid: laid.clone(),
            area: stood.map(Arc::new),
        }))
    }
}

/// The modules of a scene about to stand.
pub(super) struct SceneToStand<'a> {
    pub(super) modules: PlacedModules,
    /// What leads to them from those that stood before, and to what they lay on the ground.
    pub(super) edits: NodeEdits<AreaModules>,
    pub(super) lays: NodeEdits<GroundScene>,
    pub(super) from: Option<StoodFrom<'a>>,
    /// The area as another had it since, whose ground may be worked out already.
    pub(super) at_hand: Option<&'a Area>,
}

/// The area a scene about to stand stands on from.
pub(super) struct StoodFrom<'a> {
    pub(super) laid: &'a LaidScene,
    /// The scene as the area had it.
    pub(super) was: &'a LaidScene,
    pub(super) area: &'a Area,
}

impl<'a> SceneToStand<'a> {
    pub(super) fn of(laid: &'a LaidScene, before: Option<&'a StandingArea>) -> SceneToStand<'a> {
        let from = before.and_then(|before| {
            Some(StoodFrom {
                laid,
                was: &before.laid,
                area: before.area.as_deref()?,
            })
        });
        SceneToStand {
            modules: laid.modules.clone(),
            edits: laid.edits_since(before.map(|before| &*before.laid)),
            lays: laid.edits_since(before.map(|before| &*before.laid)),
            from,
            at_hand: None,
        }
    }

    /// `modules` as a scene that stands once, to be looked at.
    pub(super) fn once(modules: PlacedModules) -> SceneToStand<'a> {
        SceneToStand {
            edits: laid_scene::all_laid(&modules),
            lays: laid_scene::all_laid(&modules),
            modules,
            from: None,
            at_hand: None,
        }
    }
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

/// What it took `areas` to stand as `content` has them, those that stood otherwise in `was`, the saved
/// groups they copy laid by themselves.
pub fn work_since(content: &Content, was: &Content, areas: &[AreaId]) -> AreaWork {
    let mut work = saved_groups::work_since(content, was);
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
        work.insert(MODULES_LAID, put_of(laid.put(), &laid.modules));
    }
    let stood = |standing: &Arc<AreaStanding>| standing.stood.as_ref()?.area.clone();
    let (stood, had) = (now.and_then(stood), was.and_then(stood));
    if let Some(stood) = stood
        && had.is_none_or(|had| !Arc::ptr_eq(&had, &stood))
    {
        work.extend(stood.shapes.work());
        work.extend(stood.parts.work());
        work.insert(MODULES_PLACED, put_of(stood.put, &stood.placed));
    }
    work
}

/// What the lists of an area's modules go by among its work: as its scene lays them, and as they stand.
const MODULES_LAID: &str = "the modules laid";
const MODULES_PLACED: &str = "the modules placed";

fn put_of(put: usize, modules: &Vector<PlacedModule>) -> KindWork {
    KindWork {
        nodes: modules.len(),
        changed: put,
        ..KindWork::default()
    }
}

/// How many nodes of the scene of `area` were looked into to tell them from those of the scene it was
/// laid from before: all of them where there was none.
pub fn nodes_looked_into(content: &Content, area: AreaId) -> usize {
    let laid = standing(content, area).and_then(|standing| standing.laid.as_ref());
    laid.map_or(0, |laid| laid.looked_into())
}

/// The kinds of part of `area`, and of the saved groups by themselves, that would stand otherwise had all
/// of it been made just now.
pub fn stale(content: &Content, area: AreaId, off: &OffFrame) -> Vec<&'static str> {
    let laid = standing(content, area).and_then(|standing| standing.laid.as_ref());
    let mut stale = laid.map_or_else(Vec::new, |laid| laid.stale(off));
    stale.extend(loaded(content, area).map_or_else(Vec::new, |area| {
        [area.shapes.stale(off), area.parts.stale(off)].concat()
    }));
    stale.extend(saved_groups::stale(content, off));
    stale
}

/// Whether `area` is yet to stand as `content` has it.
pub fn is_behind(content: &Content, area: AreaId) -> bool {
    standing(content, area).is_some_and(|standing| standing.behind().is_some())
}

/// The modules of the scene of `area` as `content` lays them, whether or not they stand so yet: what
/// goes by the rows and scripts of `content` asks this, and nothing of how high anything stands.
pub fn laid(content: &Content, area: AreaId) -> &PlacedModules {
    let Some(standing) = standing(content, area) else {
        return &NOTHING_PLACED;
    };
    match standing.behind() {
        Some(laid) => &laid.modules,
        None => placed(content, area),
    }
}

/// The place among the modules [`laid`] gives of the one that goes by `key`.
pub fn module_index(content: &Content, area: AreaId, key: ModuleKey) -> Option<usize> {
    standing(content, area)?.laid.as_ref()?.index_of(key)
}

/// What the scene of `area` lays, standing on its ground, as it last stood: each at its place in
/// the area [`loaded`] gives.
pub fn placed(content: &Content, area: AreaId) -> &PlacedModules {
    let stood = standing(content, area).and_then(|standing| standing.stood.as_ref());
    stood.map_or(&NOTHING_PLACED, |stood| stood.placed())
}

static NOTHING_PLACED: LazyLock<PlacedModules> = LazyLock::new(PlacedModules::default);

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

pub fn objects<'a>(
    modules: impl IntoIterator<Item = &'a PlacedModule>,
) -> impl Iterator<Item = (u32, &'a ObjectDef)> {
    modules
        .into_iter()
        .enumerate()
        .filter_map(|(index, placed)| match &placed.module {
            LaidModule::Object(object) => Some((index as u32, object)),
            _ => None,
        })
}

pub fn npcs<'a>(
    modules: impl IntoIterator<Item = &'a PlacedModule>,
) -> impl Iterator<Item = NpcId> {
    modules.into_iter().flat_map(
        |placed: &'a PlacedModule| -> Box<dyn Iterator<Item = NpcId> + 'a> {
            match &placed.module {
                LaidModule::Resident(resident) => Box::new(std::iter::once(resident.npc)),
                LaidModule::Spawner(spawner) => Box::new(spawner.npcs()),
                LaidModule::Population(lives) => Box::new(lives.population.npcs()),
                _ => Box::new(std::iter::empty()),
            }
        },
    )
}

/// A part of a prop's footprint where it stands, with the placement it came from: its model's
/// top then says how high it stands over any spot of it.
#[derive(Clone, Debug, PartialEq)]
pub struct Obstacle {
    pub outline: Vec<Pos<Meters>>,
    pub placed: PropPlacement,
    /// The storey the prop stands on.
    pub storey: Storey,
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
    /// The parts of it its makers named, as a tree.
    pub regions: Arc<Regions>,
    /// What a step on each of `terrains` sounds like.
    pub(super) underfoot: Vec<SfxId>,
    /// What a step in each of `liquids` sounds like.
    pub(super) wading: Vec<SfxId>,
    pub(super) liquids_act: bool,
    /// What its scene lays, each standing on its ground, in the scene's order.
    pub placed: PlacedModules,
    /// How many of them were put in their places to stand on from the area before.
    pub(super) put: usize,
    /// The chunks a read at hand found nothing grown in yet.
    pub(super) grown_missed: Mutex<BTreeSet<SceneryChunk>>,
    /// The chunks a walk at hand found nobody has worked out yet.
    pub(super) walks_missed: Mutex<BTreeSet<WalkPlace>>,
    /// What of its scene shapes its ground.
    pub(super) shapes: GroundStands,
    /// All of it that is worked out a module at a time.
    pub parts: PartSet<AreaModules>,
}

impl Area {
    /// Its paint as it lies on its heights under its air: what reads which terrain lies where.
    pub fn laid(&self) -> LaidGround<'_> {
        self.laid_on(&self.heights, &self.paint, &self.liquid)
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

    /// What stands over its ground for bodies to stand on: the decks, the floors and the climbs its
    /// scene lays, and the liquids walked on as ground is.
    pub fn stood_on(&self) -> &StoodOn {
        self.parts.field::<StoodUpon>().on()
    }

    /// The highest deck lying at `at`.
    pub(super) fn deck_laid_at(&self, at: Pos<Meters>) -> Option<&StoodDeck> {
        let over = self.parts.near::<StoodDeck>(spot(at)).into_iter();
        over.map(|(_, laid)| laid)
            .filter(|laid| inside_outline(&laid.deck.outline, at))
            .max_by(|a, b| {
                let height = |laid: &StoodDeck| laid.deck.height_at(at).0;
                height(a).total_cmp(&height(b))
            })
    }

    /// Whether any liquid of the area does anything to whoever stands in it: gives a status
    /// effect, or carries them along.
    pub fn liquids_act(&self) -> bool {
        self.liquids_act
    }

    /// What the liquid the area's map names `index` is to whoever goes on it: one nobody goes on
    /// where the map names none of the area's.
    pub(super) fn afoot_in(&self, index: u8) -> LiquidAfoot {
        let LiquidsAfoot(afoot) = self.parts.setting();
        let known = afoot.get(usize::from(index)).copied();
        known.unwrap_or(LiquidAfoot {
            footing: Footing::Barred,
            floats: false,
        })
    }

    /// The props standing within `rect`, placed and scattered, in the order of the modules
    /// standing them.
    pub fn props_within(&self, rect: Rect<Meters>) -> Vec<PropPlacement> {
        let ground = self.size.bounds();
        (self.sourced_over(rect).into_iter())
            .map(|(_, placed)| placed)
            .filter(|placed| rect.contains(placed.at))
            .filter(|placed| SceneryChunk::at(ground, placed.at).is_some())
            .cloned()
            .collect()
    }

    /// The props placed over any of `rect` and those of every patch that strews over any of it, each
    /// with its source and in their order in the scene.
    pub(super) fn sourced_over(
        &self,
        rect: Rect<Meters>,
    ) -> Vec<(PartKey<ModuleKey>, &PropPlacement)> {
        let mut props = Vec::new();
        for (source, stands) in self.parts.near::<PropSource>(rect) {
            props.extend(stands.placed().map(|placed| (source, placed)));
            if stands.strewn().is_some() {
                let strewn = self.parts.brought::<StrewnProp>(source.node).iter();
                props.extend(strewn.map(|strewn| (source, &strewn.0)));
            }
        }
        props
    }

    /// The footprints of the props, placed and scattered, and of those the area's objects stand
    /// as, that reach into `rect`; some may lie a little outside it.
    pub fn footprints_within(&self, rect: Rect<Meters>) -> impl Iterator<Item = &Obstacle> {
        let near = self.parts.near::<TakenGround>(rect).into_iter();
        near.map(|(_, taken)| &taken.0)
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

    /// How much of the ground within `reach` of `at` each of the area's terrains covers, 0 none
    /// to 1 all of it, by its index among them, read at hand.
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
        let laid = self.laid().at_hand().block_at(level, first, across, across);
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

    pub fn center(&self) -> Pos<Meters> {
        Pos::new(
            (self.size.width / 2.0).floor(),
            (self.size.height / 2.0).floor(),
        )
    }

    /// What a step on the terrain painted with `index` sounds like; past the area's terrains, its
    /// last.
    pub(super) fn underfoot_of(&self, index: u8) -> SfxId {
        self.underfoot[usize::from(index).min(self.underfoot.len() - 1)]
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

/// The area `scene` makes on `bare`, going on from the area as it stood `before`, held to its rules
/// where it is `judged`.
pub(super) fn stand(
    content: &Content,
    bare: BareGround,
    scene: SceneToStand,
    (before, judged): (Option<&Area>, Option<JudgedArea>),
    off: &OffFrame,
) -> Option<Area> {
    let bodies = Bodies::of(content)?;
    let mut scene = scene;
    let unstood = content.without_built::<Areas>();
    let was = before.map(|before| &before.shapes);
    let lays = std::mem::take(&mut scene.lays);
    let shapes = GroundStands::after(was, (&unstood, bare), lays, off);
    if let Some(at_hand) = scene.at_hand {
        shapes.take_in(was, &at_hand.shapes);
    }
    let was = before.map(|before| &before.parts);
    Some(build_area(
        content,
        shapes,
        bodies,
        scene,
        (was, judged),
        off,
    ))
}

/// Lays what a copy of a saved group brings at the heights its file gives, which count from the ground
/// of `heights` under the foot of the copy.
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
    let deck = stood.deck_at(at).map(|deck| deck.height_at(at));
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
