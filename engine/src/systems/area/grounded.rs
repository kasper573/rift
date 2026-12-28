//! What each module of an area is held to of the ground it stands on and the walks that lead over
//! it. Each asks for just the ground and the walks it goes over, so an edit has only what lies about
//! it held again.

use std::sync::{Arc, OnceLock};

use super::broken::{Breaks, Judged, ModuleRule, StoodWarps};
use super::grounds::{
    GoingBodies, LyingLiquids, LyingTerrains, PlayedHeights, PlayedLiquid, PlayedLiquidMap,
    PlayedPaint,
};
use super::laid_scene::AreaModules;
use super::reached::{Led, ShutIn, describe_point};
use super::stood_things::{StoodModule, own_module, spot};
use super::walk::{ANY_LIQUID, AreaWalk, Draught, WalkLayer};
use super::{
    AreaBuilding, Flattened, LaidModule, LiquidLying, ObjectDef, ObjectShape, PropPlacement,
    TerrainId,
};
use crate::core::content::{ContentProblem, RowCheck};
use crate::core::geometry::inside_outline;
use crate::core::ground::BuildingKey;
use crate::core::math::{Offset, Pos, Rect};
use crate::core::parts::{Asking, KindOf, Laying, ScenePart, SceneSetting};
use crate::core::units::{Meters, Storey};
use crate::systems::GameSettings;
use crate::systems::build::LaidFault;
use crate::systems::liquid::Footing;
use crate::systems::movement::field::CELL;
use crate::systems::population::LivedUpon;
use crate::systems::spawner::{Spawner, Stocked};

/// Where in the area a game starts, if it starts there.
#[derive(PartialEq)]
pub(super) struct StartsAt(Option<Pos<Meters>>);

impl SceneSetting<AreaModules> for StartsAt {
    fn of(laying: &Laying<AreaModules, Self>) -> StartsAt {
        let area = laying.setting::<Judged>().id;
        let settings = laying.content().try_built::<GameSettings>();
        let start = settings.map(|settings| settings.start);
        let start = start.filter(|start| start.area == area);
        StartsAt(start.map(|start| start.at))
    }
}

/// Whether anyone on foot comes into the area, by a warp or by starting there, and whether at more
/// places than one.
#[derive(PartialEq)]
pub(super) struct HasEntrances {
    anywhere: bool,
    at_several: bool,
}

impl SceneSetting<AreaModules> for HasEntrances {
    fn of(laying: &Laying<AreaModules, Self>) -> HasEntrances {
        let starts = laying.setting::<StartsAt>().0.is_some();
        let entrances = laying.field::<StoodWarps>().many() + usize::from(starts);
        HasEntrances {
            anywhere: entrances > 0,
            at_several: entrances > 1,
        }
    }
}

fn on_foot<'a>(asking: &'a Asking<'a, AreaModules, impl KindOf<AreaModules>>) -> AreaWalk<'a> {
    AreaWalk::asked(asking, WalkLayer::Ground { wild: false })
}

/// Whatever is laid on the ground could be laid there, on the floor it asks for.
#[derive(PartialEq)]
pub(super) struct LaidWhole;

impl ModuleRule for LaidWhole {
    fn hold(_: &Flattened, asking: &Asking<AreaModules, Breaks<Self>>, check: &mut RowCheck) {
        let stood = asking.own::<StoodModule>().iter();
        let unstood = stood.filter_map(|stood| stood.fault.as_ref());
        for fault in unstood.chain(asking.own::<LaidFault>()) {
            let LaidFault {
                field,
                rule,
                found,
                expected,
            } = fault;
            check.error(*field, rule, found, expected);
        }
    }
}

/// Whatever stands on the ground has ground to stand on, or liquid where it lives on that.
#[derive(PartialEq)]
pub(super) struct FindsFooting;

impl ModuleRule for FindsFooting {
    const THOROUGH: bool = true;

    fn hold(module: &Flattened, asking: &Asking<AreaModules, Breaks<Self>>, check: &mut RowCheck) {
        let content = asking.content();
        let walk = on_foot(asking);
        let unwalkable = |found: String, expected: &str, at: Pos<Meters>| {
            let nearest = walk.nearest(at).map(describe_point);
            ContentProblem::new("not walkable", found, expected)
                .near(nearest)
                .flaw()
        };
        match &module.module {
            LaidModule::Object(object) => hold_object(object, &walk, asking, check),
            LaidModule::Resident(resident) => {
                let (at, key) = (resident.at, resident.npc.path(content));
                if !walk.walkable(at) {
                    let found = format!("{key} {}", describe_point(at));
                    check.problem(
                        "/at",
                        unwalkable(found, "a resident on walkable ground", at),
                    );
                } else if let Some(warp) = asking.field::<StoodWarps>(spot(at)).at(at) {
                    check.error(
                        "/at",
                        "in a warp object",
                        format!("{key} {}, {} inside object {}", at.x, at.y, warp.called()),
                        "a spot outside every warp object",
                    );
                }
            }
            LaidModule::Spawner(_) | LaidModule::Population(_) => {
                let Some((spawner, bounds)) = stocked(&module.module) else {
                    return;
                };
                let wild = spawner.keeps_wild();
                let (stands, rule, wanted) = if spawner.afloat() {
                    let draught = Draught(ANY_LIQUID);
                    let liquid = AreaWalk::asked(asking, WalkLayer::Liquid { draught });
                    let stands = liquid.covers(bounds);
                    (stands, "no liquid to spawn on", "liquid to spawn on")
                } else {
                    let walk = AreaWalk::asked(asking, WalkLayer::Ground { wild });
                    let wanted = if wild {
                        "walkable ground outside every safe region to spawn on"
                    } else {
                        "walkable ground to spawn on"
                    };
                    (walk.covers(bounds), "no ground to spawn on", wanted)
                };
                if !stands {
                    let area = asking.setting::<Judged>().id.path(content);
                    let found = format!("{} in {area}", spawner.named(content));
                    check.flaw("", rule, found, wanted);
                }
            }
            _ => {}
        }
    }
}

/// What `module` keeps stocked by a count, and the ground it does so within: none for one that keeps
/// nothing so, or all over the area.
fn stocked(module: &LaidModule) -> Option<(Spawner, Rect<Meters>)> {
    let within = match module {
        LaidModule::Spawner(spawner) => spawner.within.bounds(),
        LaidModule::Population(lives) => lives.within.bounds(),
        _ => None,
    }?;
    let Stocked { spawner, .. } = Stocked::of(module, || within)?;
    Some((spawner, within))
}

fn hold_object(
    object: &ObjectDef,
    walk: &AreaWalk,
    asking: &Asking<AreaModules, Breaks<FindsFooting>>,
    check: &mut RowCheck,
) {
    if let ObjectShape::Point(at) = object.shape {
        let beside = ground_beside(object, asking);
        let stands = beside.map_or_else(|| walk.walkable(at), |beside| walk.covers(beside));
        if !stands {
            let expected = match beside {
                Some(_) => "walkable ground beside the prop a point object stands as",
                None => "a point object on walkable ground",
            };
            check.problem(
                "/shape",
                ContentProblem::new("not walkable", describe_point(at), expected)
                    .near(walk.nearest(at).map(describe_point))
                    .flaw(),
            );
        }
    }
    let bounds = object.shape.bounds();
    let Some(warp) = asking.field::<StoodWarps>(bounds).of(asking.node()) else {
        return;
    };
    let stands = match object.shape {
        ObjectShape::Point(at) => walk.walkable(at),
        _ => walk.covers(bounds),
    };
    if !stands {
        check.flaw(
            "",
            "warp object has no ground",
            warp.called(),
            "a warp object covering some walkable ground",
        );
    }
}

/// The ground whoever comes to `object` stands on, where it stands as a prop that keeps its own.
fn ground_beside(
    object: &ObjectDef,
    asking: &Asking<AreaModules, Breaks<FindsFooting>>,
) -> Option<Rect<Meters>> {
    let stood = object.standing()?;
    let footprint = &stood.prop.get(asking.content()).footprint;
    let room = asking.setting::<GoingBodies>().0.spacing().0;
    let bounds = footprint.bounds(stood.at, stood.yaw, stood.scale)?;
    Some(bounds.inflate(room, room))
}

/// A stretch of a judged area's ground, as the land a population is put down on.
struct AskedLand<'q, 'a, K> {
    asking: &'q Asking<'a, AreaModules, K>,
    within: Rect<Meters>,
    /// Asked for only by whoever goes by what the ground is painted with.
    paint: OnceLock<&'q PlayedPaint>,
    heights: &'q PlayedHeights,
    liquid: &'q PlayedLiquid,
    liquid_map: &'q PlayedLiquidMap,
    buildings: Vec<&'a AreaBuilding>,
}

impl<'q, 'a, K: KindOf<AreaModules>> AskedLand<'q, 'a, K> {
    fn within(
        asking: &'q Asking<'a, AreaModules, K>,
        within: Rect<Meters>,
    ) -> AskedLand<'q, 'a, K> {
        let buildings = asking.near::<AreaBuilding>(within).into_iter();
        AskedLand {
            asking,
            within,
            paint: OnceLock::new(),
            heights: asking.field(within),
            liquid: asking.field(within),
            liquid_map: asking.field(within),
            buildings: buildings.map(|(_, building)| building).collect(),
        }
    }

    fn height_at(&self, at: Pos<Meters>) -> Meters {
        self.heights.whole(self.asking.off()).height_at(at)
    }
}

impl<K: KindOf<AreaModules>> LivedUpon for AskedLand<'_, '_, K> {
    fn housed_at(&self, at: Pos<Meters>) -> Option<BuildingKey> {
        let mut buildings = self.buildings.iter();
        let holds = buildings.find(|building| building.holds(at, Storey::GROUND));
        holds.map(|building| building.key)
    }

    fn terrain_at(&self, at: Pos<Meters>) -> Option<TerrainId> {
        let paint = self.paint.get_or_init(|| self.asking.field(self.within));
        let number = paint.laid().whole(self.asking.off()).at(at);
        self.asking.listed::<LyingTerrains>(number.into()).copied()
    }

    fn lying_at(&self, at: Pos<Meters>) -> Option<LiquidLying> {
        let off = self.asking.off();
        let (heights, liquid) = (self.heights.whole(off), self.liquid.whole(off));
        let depth = liquid.depth_at(heights, at);
        if depth.0 <= 0.0 {
            return None;
        }
        let number = heights.beside(self.liquid_map).at(at);
        let liquid = *self.asking.listed::<LyingLiquids>(number.into())?;
        Some(LiquidLying { liquid, depth })
    }

    fn waded_at(&self, at: Pos<Meters>) -> bool {
        let footing = |lying: LiquidLying| lying.liquid.get(self.asking.content()).footing();
        (self.lying_at(at)).is_some_and(|lying| footing(lying) != Footing::Solid)
    }
}

/// How far liquid stands over a floor before the floor lies under it: what a height loses
/// kept to the centimetre.
const FLOODED: Meters = Meters(0.01);

/// How finely the ground of a patch is looked at for what it is held to.
const LOOKS: u32 = 16;

/// Spots spread evenly over `bounds`.
fn looks(bounds: Rect<Meters>) -> impl Iterator<Item = Pos<Meters>> {
    let step = bounds.size / f64::from(LOOKS);
    (0..LOOKS * LOOKS).map(move |look| {
        let across = (f64::from(look % LOOKS) + 0.5) * step.width;
        let down = (f64::from(look / LOOKS) + 0.5) * step.height;
        bounds.origin + Offset::new(across, down)
    })
}

/// A patch holds ground its population lives on.
#[derive(PartialEq)]
pub(super) struct LivesSomewhere;

impl ModuleRule for LivesSomewhere {
    const THOROUGH: bool = true;

    fn hold(module: &Flattened, asking: &Asking<AreaModules, Breaks<Self>>, check: &mut RowCheck) {
        let LaidModule::Population(lives) = &module.module else {
            return;
        };
        let Some(bounds) = lives.within.bounds() else {
            return;
        };
        if !asking.own::<Breaks<FindsFooting>>().is_empty() {
            return;
        }
        let ground = lives.within.ground(|| bounds);
        let on = AskedLand::within(asking, ground.bounds);
        let population = &lives.population;
        if looks(ground.bounds).any(|at| population.suits(&on, &ground, at)) {
            return;
        }
        let content = asking.content();
        check.flaw(
            "",
            "no ground it lives on",
            format!("{} lives nowhere inside it", population.named(content)),
            format!("ground of {} inside it", population.ground_named(content)),
        );
    }
}

/// Liquid stands over no floor laid on the ground's storey.
#[derive(PartialEq)]
pub(super) struct FloorsDry;

impl ModuleRule for FloorsDry {
    const THOROUGH: bool = true;

    fn hold(_: &Flattened, asking: &Asking<AreaModules, Breaks<Self>>, check: &mut RowCheck) {
        let LaidModule::Floor(floor) = &own_module(asking).module else {
            return;
        };
        if !floor.storey.is_ground() {
            return;
        }
        let bounds = Rect::from_points(floor.outline.iter().copied());
        let on = AskedLand::within(asking, bounds);
        let over = looks(bounds).filter(|&at| inside_outline(&floor.outline, at));
        let over = over.filter_map(|at| {
            let lying = on.lying_at(at)?;
            let over = on.height_at(at).0 + lying.depth.0 - floor.height.0;
            (over > FLOODED.0).then_some((over, lying.liquid))
        });
        if let Some((over, liquid)) = over.max_by(|a, b| a.0.total_cmp(&b.0)) {
            check.flaw(
                "/height",
                "a floor under liquid",
                format!("{over:.1} m under {}", liquid.name(asking.content())),
                "a floor over the liquid's level, or liquid that lies lower",
            );
        }
    }
}

/// A prop the scene places, on the ground it keeps.
#[derive(PartialEq)]
pub(super) struct InTheWay(PropPlacement, Rect<Meters>);

impl ScenePart<AreaModules> for InTheWay {
    fn of(module: &Arc<Flattened>, asking: &Asking<AreaModules, Self>) -> Vec<InTheWay> {
        let LaidModule::Prop(prop) = &module.module else {
            return Vec::new();
        };
        let footprint = &prop.prop.get(asking.content()).footprint;
        let bounds = footprint.bounds(prop.at, prop.yaw, prop.scale);
        let kept = bounds.map(|bounds| InTheWay(prop.clone(), bounds));
        kept.into_iter().collect()
    }

    fn covers(&self) -> Option<Rect<Meters>> {
        Some(self.1)
    }
}

/// No prop closes a way it stands on from side to side.
#[derive(PartialEq)]
pub(super) struct WaysOpen;

impl ModuleRule for WaysOpen {
    const THOROUGH: bool = true;

    fn hold(module: &Flattened, asking: &Asking<AreaModules, Breaks<Self>>, check: &mut RowCheck) {
        let LaidModule::Way(way) = &module.module else {
            return;
        };
        let content = asking.content();
        let walk = on_foot(asking);
        let spacing = asking.setting::<GoingBodies>().0.spacing().0.max(CELL.0);
        let half = way.width(content).0 / 2.0;
        let sides = (half / spacing).floor() as i32;
        let closed = way.points.windows(2).find_map(|ends| {
            let stretch = ends[0].distance_to(ends[1]);
            let along = (ends[1] - ends[0]) / stretch.max(f64::EPSILON);
            let across = Offset::new(-along.y, along.x);
            let on_it = asking.near::<InTheWay>(Rect::from_points(ends.iter().copied()));
            let steps = (0..(stretch / spacing).ceil() as u32)
                .map(|step| ends[0] + along * (f64::from(step) * spacing));
            steps.into_iter().find_map(|at| {
                let covers = |prop: &PropPlacement| {
                    let footprint = &prop.prop.get(content).footprint;
                    footprint.covers(prop.at, prop.yaw, prop.scale, at)
                };
                let (_, InTheWay(by, _)) = on_it.iter().find(|(_, stood)| covers(&stood.0))?;
                let mut beside =
                    (-sides..=sides).map(|side| at + across * (f64::from(side) * spacing));
                let passed = beside.any(|at| walk.walkable(at));
                (!passed).then_some((at, by))
            })
        });
        if let Some((at, by)) = closed {
            check.problem(
                "/points",
                ContentProblem::new(
                    "a way something closes",
                    format!("closed {} by {}", describe_point(at), by.prop.path(content)),
                    "room to walk past whatever stands on it",
                )
                .at_spot(Some(at))
                .flaw(),
            );
        }
    }
}

/// Nobody lives and nothing leads onto ground shut in: a walk leads out of it, or to where
/// whoever goes on foot comes into the area. Each is looked at only as far round it as the longest
/// walk goes, however wide the area is, and an area nothing enters is left alone.
#[derive(PartialEq)]
pub(super) struct LedOut;

impl ModuleRule for LedOut {
    const THOROUGH: bool = true;

    fn hold(module: &Flattened, asking: &Asking<AreaModules, Breaks<Self>>, check: &mut RowCheck) {
        let content = asking.content();
        let walk = on_foot(asking);
        let mut is_warp = false;
        let (field, what, at) = match &module.module {
            LaidModule::Resident(resident) => (
                "/at",
                resident.npc.path(content).to_owned(),
                walk.walkable(resident.at).then_some(resident.at),
            ),
            LaidModule::Spawner(_) | LaidModule::Population(_) => {
                let Some((spawner, within)) = stocked(&module.module) else {
                    return;
                };
                ("", spawner.named(content), walk.ground_within(within))
            }
            LaidModule::Object(object) => {
                let bounds = object.shape.bounds();
                let Some(warp) = asking.field::<StoodWarps>(bounds).of(asking.node()) else {
                    return;
                };
                is_warp = true;
                ("", warp.called(), walk.ground_within(bounds))
            }
            _ => return,
        };
        let Some(at) = at else {
            return;
        };
        let leads_in = |led: &Led| {
            let StartsAt(start) = *asking.setting();
            let warps = asking.field::<StoodWarps>(led.window).near(led.window);
            let mut warps = warps.filter(|(key, _)| Some(*key) != asking.node());
            start.is_some_and(|start| led.touches(spot(start)))
                || warps.any(|(_, warp)| led.touches(warp.shape.bounds()))
        };
        let step = asking.setting::<GoingBodies>().0.spacing();
        let Some(shut_in) = ShutIn::found(&walk, (at, step), leads_in) else {
            return;
        };
        let entered = asking.setting::<HasEntrances>();
        if entered.at_several || !is_warp && entered.anywhere {
            check.problem(field, shut_in.told(&what));
        }
    }
}
