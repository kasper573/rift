//! What of an area breaks a rule, worked out with its parts wherever it is judged. A rule is held a
//! module at a time and asks for what it rests on as every part does, so judging an area after an
//! edit holds again only what the edit reaches.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::marker::PhantomData;
use std::sync::Arc;

use super::area_def::AreaDef;
use super::checks::module_pointer;
use super::grounds::GroundEnds;
use super::group::{Flattened, PlacedModule, SceneOf};
use super::laid_scene::{AreaModules, ModuleKey};
use super::regions::StoodRegions;
use super::warp::WarpObject;
use super::{AreaId, LaidModule, TerrainId};
use crate::core::aged::Kept;
use crate::core::content::{Content, ContentProblem, RowCheck, RowError};
use crate::core::ground::GroundSize;
use crate::core::math::{Offset, Pos, Rect, Size};
use crate::core::parts::{
    Asking, KindOf, Laying, LazyPart, PartKey, PartTally, PlacesAsked, ReadByPlace, SceneField,
    ScenePart, SceneSetting,
};
use crate::core::units::{Bytes, Meters};
use crate::systems::build::Climb;
use crate::systems::npc::NpcId;
use crate::systems::population::{LivesIn, LivesOn};

/// A rule each module of an area is held to. Whoever adds one says what of a module breaks it, and
/// lists it as [`Breaks`] among the kinds an area is judged by.
pub(super) trait ModuleRule: PartialEq + Send + Sync + Sized + 'static {
    const TOLD: ToldAt = ToldAt::Laid;

    /// Tells `check` what of `module` breaks the rule, each at its field.
    fn hold(module: &Flattened, asking: &Asking<AreaModules, Breaks<Self>>, check: &mut RowCheck);
}

/// Where what breaks a rule is told.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum ToldAt {
    /// At the node of the area's scene that lays the module.
    Laid,
    /// Where the module is written: in a saved group's file, once for all its copies.
    Written,
}

/// What of a module breaks the rule `R`: a part for each such thing.
#[derive(PartialEq)]
pub(super) struct Breaks<R> {
    breach: Breach,
    rule: PhantomData<fn() -> R>,
}

impl<R: ModuleRule> ScenePart<AreaModules> for Breaks<R>
where
    Breaks<R>: KindOf<AreaModules>,
{
    fn of(module: &Arc<Flattened>, asking: &Asking<AreaModules, Self>) -> Vec<Breaks<R>> {
        let of = asking.node().expect("a rule is held a module at a time");
        let mut check = RowCheck::default();
        R::hold(module, asking, &mut check);
        let broken = check.into_errors().into_iter();
        let breach = |error| Breach {
            of,
            told: R::TOLD,
            error,
        };
        let rule = PhantomData;
        broken
            .map(|error| Breaks {
                breach: breach(error),
                rule,
            })
            .collect()
    }

    fn tally(&self, _: PartKey<ModuleKey>, tally: &mut PartTally) {
        tally.add(self.breach.clone());
    }
}

/// Something of a module that breaks a rule.
#[derive(Clone)]
pub(super) struct Breach {
    pub of: ModuleKey,
    told: ToldAt,
    error: RowError,
}

impl Breach {
    /// The file and the pointer it is told at, where `module` is that of the scene of `area`, and
    /// what is wrong.
    pub fn told_of(
        &self,
        module: &PlacedModule,
        (content, area): (&Content, AreaId),
    ) -> (String, String, ContentProblem) {
        let field = &self.error.pointer;
        let (file, pointer) = match self.told {
            ToldAt::Laid => (
                super::scene::scene_file(area.path(content)),
                module_pointer(module, field),
            ),
            ToldAt::Written => {
                let (file, pointer) = module.site(content, SceneOf::Area(area));
                (file, format!("{pointer}{field}"))
            }
        };
        (file, pointer, self.error.problem.clone())
    }

    fn all(&self) -> impl Ord {
        let RowError { pointer, problem } = &self.error;
        let ContentProblem {
            rule,
            found,
            expected,
            nearest,
            spot,
            weight,
        } = problem;
        let spot = spot.map(|spot| (spot.x.to_bits(), spot.y.to_bits()));
        let told = (rule, found, expected, nearest, spot, weight);
        (self.of, self.told, pointer, told)
    }
}

impl Ord for Breach {
    fn cmp(&self, other: &Breach) -> Ordering {
        self.all().cmp(&other.all())
    }
}

impl PartialOrd for Breach {
    fn partial_cmp(&self, other: &Breach) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for Breach {
    fn eq(&self, other: &Breach) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Eq for Breach {}

/// The area whose rules are held, as its files say it.
#[derive(Clone)]
pub(super) struct JudgedArea {
    pub id: AreaId,
    pub def: Arc<AreaDef>,
    /// Whether it is held to the rules too that only a game being checked is.
    pub thorough: bool,
    /// What in it takes whoever steps onto it somewhere, in the order of its scene.
    pub warps: Arc<[(ModuleKey, WarpObject)]>,
}

#[derive(PartialEq)]
pub(super) struct Judged {
    pub id: AreaId,
    pub size: GroundSize,
}

impl SceneSetting<AreaModules> for Judged {
    fn of(laying: &Laying<AreaModules, Self>) -> Judged {
        let judged = laying.given().judged();
        Judged {
            id: judged.id,
            size: judged.def.size,
        }
    }
}

/// Whether the area is held to the rules that only a game being checked is.
#[derive(PartialEq)]
pub(super) struct Thorough(pub bool);

impl SceneSetting<AreaModules> for Thorough {
    fn of(laying: &Laying<AreaModules, Self>) -> Thorough {
        Thorough(laying.given().judged().thorough)
    }
}

/// Everything lies on the area's ground.
#[derive(PartialEq)]
pub(super) struct OnItsGround;

impl ModuleRule for OnItsGround {
    fn hold(module: &Flattened, asking: &Asking<AreaModules, Breaks<Self>>, check: &mut RowCheck) {
        let outside = |at: Pos<Meters>| {
            let ends = asking.field::<GroundEnds>(Rect::new(at, Size::zero()));
            (!ends.bounds().contains(at)).then_some(at)
        };
        let corner_outside = |rect: Rect<Meters>| {
            outside(rect.min())
                .or_else(|| outside(rect.max() - Offset::new(0.001, 0.001)).map(|_| rect.max()))
        };
        let lands = match &module.module {
            LaidModule::Object(object) => corner_outside(object.shape.bounds()),
            LaidModule::Prop(prop) => outside(prop.at),
            LaidModule::Strewn(strewn) => corner_outside(strewn.bounds()),
            LaidModule::Fog(bank) => corner_outside(bank.over.bounds()),
            LaidModule::Light(light) => outside(light.at),
            LaidModule::Resident(resident) => outside(resident.at),
            LaidModule::Spawner(spawner) => spawner
                .within
                .bounds()
                .and_then(|within| outside(within.min())),
            LaidModule::Population(lives) => match &lives.within {
                LivesIn::Outline(_) => lives.within.bounds().and_then(corner_outside),
                within => within.bounds().and_then(|within| outside(within.min())),
            },
            _ => None,
        };
        if let Some(at) = lands {
            let brought = module.brought_as(asking.content());
            let size = asking.setting::<Judged>().size;
            check.error(
                "",
                "outside the terrain",
                format!(
                    "{} lands outside the terrain at {}, {}",
                    brought.unwrap_or_else(|| "it".to_owned()),
                    at.x,
                    at.y
                ),
                format!(
                    "everything inside the {} × {} m ground",
                    size.width, size.height
                ),
            );
        }
    }
}

/// An npc who lives in the area.
#[derive(PartialEq)]
pub(super) struct LivesHere(NpcId);

impl ScenePart<AreaModules> for LivesHere {
    fn of(module: &Arc<Flattened>, _: &Asking<AreaModules, Self>) -> Vec<LivesHere> {
        match &module.module {
            LaidModule::Resident(resident) => vec![LivesHere(resident.npc)],
            _ => Vec::new(),
        }
    }
}

/// The modules that have an npc live in the area who does already.
#[derive(PartialEq)]
pub(super) struct LivesTwice(BTreeSet<ModuleKey>);

impl SceneSetting<AreaModules> for LivesTwice {
    fn of(laying: &Laying<AreaModules, Self>) -> LivesTwice {
        let mut met = BTreeSet::new();
        let residents = laying.every::<LivesHere>().into_iter();
        let twice = residents.filter(|(_, resident)| !met.insert(resident.0));
        LivesTwice(twice.map(|(key, _)| key.node).collect())
    }
}

/// An npc lives in an area once.
#[derive(PartialEq)]
pub(super) struct LivesOnce;

impl ModuleRule for LivesOnce {
    fn hold(module: &Flattened, asking: &Asking<AreaModules, Breaks<Self>>, check: &mut RowCheck) {
        let LaidModule::Resident(resident) = &module.module else {
            return;
        };
        let twice = &asking.setting::<LivesTwice>().0;
        if !asking.node().is_some_and(|node| twice.contains(&node)) {
            return;
        }
        let content = asking.content();
        let area = asking.setting::<Judged>().id;
        check.error(
            "",
            "resident twice",
            format!("{} in {}", resident.npc.path(content), area.path(content)),
            format!(
                "{} already lives in this area.",
                resident.npc.get(content).name
            ),
        );
    }
}

/// A climb the scene lays by itself, as it is written.
#[derive(PartialEq)]
pub(super) struct WrittenClimb(Climb);

impl ScenePart<AreaModules> for WrittenClimb {
    fn of(module: &Arc<Flattened>, _: &Asking<AreaModules, Self>) -> Vec<WrittenClimb> {
        match &module.module {
            LaidModule::Climb(climb) => vec![WrittenClimb(climb.clone())],
            _ => Vec::new(),
        }
    }

    fn covers(&self) -> Option<Rect<Meters>> {
        Some(Rect::from_points([self.0.foot, self.0.top]))
    }
}

/// Buildings and floors are made as such are.
#[derive(PartialEq)]
pub(super) struct MadeRight;

impl ModuleRule for MadeRight {
    const TOLD: ToldAt = ToldAt::Written;

    fn hold(module: &Flattened, asking: &Asking<AreaModules, Breaks<Self>>, check: &mut RowCheck) {
        let climbs = |within| {
            let climbs = asking.near::<WrittenClimb>(within).into_iter();
            climbs.map(|(_, climb)| &climb.0).collect()
        };
        check_made(asking.content(), module, climbs, check);
    }
}

/// What of `module` is made as no such thing is, `climbs` giving those the scene lays on a stretch
/// of ground.
pub(super) fn check_made<'c>(
    content: &Content,
    module: &Flattened,
    climbs: impl Fn(Rect<Meters>) -> Vec<&'c Climb>,
    check: &mut RowCheck,
) {
    match &module.module {
        LaidModule::Building(building) => {
            building.check_made(content, &climbs(building.bounds()), "", check);
        }
        LaidModule::Floor(floor) => floor.check_made(content, "", check),
        _ => {}
    }
}

/// The terrains the area lists, which are those its ground can be painted with.
#[derive(PartialEq)]
pub(super) struct ListedTerrains(Vec<TerrainId>);

impl SceneSetting<AreaModules> for ListedTerrains {
    fn of(laying: &Laying<AreaModules, Self>) -> ListedTerrains {
        ListedTerrains(laying.given().judged().def.terrains.in_order())
    }
}

/// Whether the area lists a terrain: asked for by the terrain, so that listing another has nothing held
/// again that doesn't ask for that one.
#[derive(PartialEq)]
pub(super) struct IsListed(bool);

impl Kept for IsListed {
    fn bytes(&self) -> Bytes {
        Bytes(size_of::<IsListed>() as u64)
    }
}

impl LazyPart<AreaModules> for IsListed {
    type At = TerrainId;

    // No place of the ground: a spot no other terrain has.
    fn middle(terrain: TerrainId) -> Pos<Meters> {
        Pos::new(f64::from(terrain.raw()), 0.0)
    }

    fn of(terrain: TerrainId, asking: &Asking<AreaModules, Self>) -> IsListed {
        IsListed(asking.setting::<ListedTerrains>().0.contains(&terrain))
    }
}

/// What lives on some terrains alone finds one of them in the area.
#[derive(PartialEq)]
pub(super) struct LivesOnPaint;

impl ModuleRule for LivesOnPaint {
    const TOLD: ToldAt = ToldAt::Written;

    fn hold(module: &Flattened, asking: &Asking<AreaModules, Breaks<Self>>, check: &mut RowCheck) {
        let lives = match &module.module {
            LaidModule::Population(lives) => Some(&lives.population),
            LaidModule::Spawner(spawner) => {
                spawner.populations.first().map(|wave| &wave.population)
            }
            _ => None,
        };
        let Some(LivesOn::Terrains(terrains)) = lives.and_then(|lives| lives.lives_on.as_ref())
        else {
            return;
        };
        if !(terrains.iter()).any(|&terrain| asking.at::<IsListed>(terrain).0) {
            check.error(
                "/lives_on",
                "lives on terrains the area doesn't paint",
                format!("{} terrains", terrains.len()),
                "This area paints none of these.",
            );
        }
    }
}

/// The area's named regions lie in one another as they say, and beside each other.
#[derive(PartialEq)]
pub(super) struct RegionsApart;

impl ModuleRule for RegionsApart {
    fn hold(module: &Flattened, asking: &Asking<AreaModules, Breaks<Self>>, check: &mut RowCheck) {
        let LaidModule::Region(region) = &module.module else {
            return;
        };
        let regions = asking.field::<StoodRegions>(region.bounds());
        for (field, problem) in regions.faults_of(asking.node()) {
            check.problem(field, problem.clone());
        }
    }
}

/// The warps of the area, in the order of its scene.
pub(super) struct StoodWarps {
    warps: Arc<[(ModuleKey, WarpObject)]>,
    asked: PlacesAsked,
}

impl StoodWarps {
    /// The warp that `node` lays, and those the scene lays after it that lie over it.
    fn from(&self, node: Option<ModuleKey>) -> Option<(&WarpObject, Vec<&WarpObject>)> {
        let own = self.warps.iter().position(|(key, _)| Some(*key) == node)?;
        let warp = &self.warps[own].1;
        let bounds = warp.shape.bounds();
        debug_assert!(self.asked.hold(bounds), "{bounds:?} was never asked for");
        let after = self.warps[own + 1..].iter().map(|(_, other)| other);
        let over = after.filter(|other| warp.shape.overlaps(&other.shape));
        Some((warp, over.collect()))
    }

    /// Those that are in `other` too, in the order these come in.
    fn shared_with(&self, other: &StoodWarps) -> Vec<&(ModuleKey, WarpObject)> {
        let others: BTreeMap<ModuleKey, &WarpObject> =
            other.warps.iter().map(|(key, warp)| (*key, warp)).collect();
        let shared = self.warps.iter();
        let shared = shared.filter(|(key, warp)| others.get(key) == Some(&warp));
        shared.collect()
    }
}

impl SceneField<AreaModules> for StoodWarps {
    fn after(_: Option<&StoodWarps>, laying: &Laying<AreaModules, Self>) -> StoodWarps {
        StoodWarps {
            warps: laying.given().judged().warps.clone(),
            asked: PlacesAsked::default(),
        }
    }
}

/// Where a warp came, went or is another, and where all lie once they come in another order.
impl ReadByPlace for StoodWarps {
    fn apart(&self, was: &StoodWarps) -> Vec<Rect<Meters>> {
        let (now, then) = (self.shared_with(was), was.shared_with(self));
        let reordered = now != then;
        let apart = |of: &StoodWarps, shared: &[&(ModuleKey, WarpObject)]| {
            let shared: BTreeSet<ModuleKey> = shared.iter().map(|(key, _)| *key).collect();
            let warps = of.warps.iter();
            let warps = warps.filter(|(key, _)| reordered || !shared.contains(key));
            warps
                .map(|(_, warp)| warp.shape.bounds())
                .collect::<Vec<_>>()
        };
        [apart(self, &now), apart(was, &then)].concat()
    }

    fn held_to(&self, asked: &PlacesAsked) -> StoodWarps {
        StoodWarps {
            warps: self.warps.clone(),
            asked: asked.clone(),
        }
    }
}

/// No warp lies over another.
#[derive(PartialEq)]
pub(super) struct WarpsApart;

impl ModuleRule for WarpsApart {
    fn hold(module: &Flattened, asking: &Asking<AreaModules, Breaks<Self>>, check: &mut RowCheck) {
        let LaidModule::Object(object) = &module.module else {
            return;
        };
        let warps = asking.field::<StoodWarps>(object.shape.bounds());
        let Some((warp, over)) = warps.from(asking.node()) else {
            return;
        };
        let over: Vec<String> = over.into_iter().map(WarpObject::called).collect();
        if !over.is_empty() {
            check.error(
                "",
                "warp objects overlap",
                format!("{} and {}", warp.called(), over.join(" and ")),
                "warp objects that never overlap",
            );
        }
    }
}
