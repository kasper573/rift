use super::laid_scene::ModuleKey;
use super::reached::{describe_point, walk_reach};
use super::recheck::Rechecked;
use super::said::warps;
use super::shaped::Ground;
use super::standing::{Area, module_index};
use super::{
    AreaId, AreaReads, LaidModule, ObjectDef, ObjectShape, PlacedModule, WalkQuestion, walk,
};
use crate::core::content::{Content, ContentProblem, RowCheck};
use crate::core::ground::MAX_TERRAINS;
use crate::core::math::{Offset, Pos};
use crate::core::units::{MeterSize, Meters};
use crate::systems::build::LaidFault;
use crate::systems::liquid::MAX_LIQUIDS;
use crate::systems::population::LivesIn;
use crate::systems::spawner::Stocked;

/// Where in the area's scene a problem with `placed` is reported: at its own node and field, or at
/// the placement that brings it.
pub(super) fn module_pointer(placed: &PlacedModule, field: &str) -> String {
    if placed.chain.is_empty() {
        format!("{}{field}", placed.origin)
    } else {
        placed.origin.to_string()
    }
}

/// Where the scene of `area` lays its warp that goes by `key`.
fn warp_pointer(
    content: &Content,
    area: AreaId,
    modules: &[PlacedModule],
    key: ModuleKey,
) -> String {
    let module = module_index(content, area, key).and_then(|index| modules.get(index));
    module.map_or_else(String::new, |module| module_pointer(module, ""))
}

/// What the scene could not lay on the area's ground, each told at the module that lays it.
pub(super) fn check_laid(
    ground: &Ground,
    area: &Area,
    modules: &[PlacedModule],
    check: &mut RowCheck,
) {
    if ground.terrains.len() > MAX_TERRAINS {
        check.error(
            "",
            "too many terrains",
            format!("{} terrains lie on the area", ground.terrains.len()),
            format!("at most {MAX_TERRAINS}, those its floors and ways lay among them"),
        );
    }
    if ground.liquids.len() > MAX_LIQUIDS {
        check.error(
            "",
            "too many liquids",
            format!("{} liquids lie on the area", ground.liquids.len()),
            format!("at most {MAX_LIQUIDS}, those they freeze into among them"),
        );
    }
    for (key, fault) in area.parts.every::<LaidFault>() {
        let index = area.place_of(key.node).expect("what lays it is placed");
        check.error(
            module_pointer(&modules[index as usize], fault.field),
            fault.rule,
            &fault.found,
            fault.expected.clone(),
        );
    }
}

/// Refuses a patch that holds no ground its population lives on, naming what it
/// needs.
pub(super) fn check_lived(
    content: &Content,
    on: AreaReads<'_>,
    modules: &[PlacedModule],
    again: &Rechecked,
    check: &mut RowCheck,
) {
    let area = on.area();
    let near = walk_reach(area);
    for placed in modules {
        let LaidModule::Population(lives) = &placed.module else {
            continue;
        };
        let at = module_pointer(placed, "");
        if lives.within == LivesIn::Everywhere || check.told(&at) {
            continue;
        }
        let ground = lives.within.ground(|| area.size.bounds());
        if !again.reaches(ground.bounds, near) {
            continue;
        }
        let population = &lives.population;
        let across = LIVED_LOOKS;
        let step = ground.bounds.size / f64::from(across);
        let lived = (0..across * across).any(|look| {
            let at = ground.bounds.origin
                + Offset::new(
                    (f64::from(look % across) + 0.5) * step.width,
                    (f64::from(look / across) + 0.5) * step.height,
                );
            population.suits(on, &ground, at)
        });
        if !lived {
            check.flaw(
                at,
                "no ground it lives on",
                format!("{} lives nowhere inside it", population.named(content)),
                format!("ground of {} inside it", population.ground_named(content)),
            );
        }
    }
}

/// How far liquid stands over a floor before the floor lies under it: what a height loses
/// kept to the centimetre.
pub(super) const FLOODED: Meters = Meters(0.01);

/// How finely the ground of a patch is looked at for ground its population lives on.
pub(super) const LIVED_LOOKS: u32 = 16;

/// Whether everything placed in the area that stands on its ground has ground to stand on: asked
/// of what stands near the ground held to the rules `again`.
pub(super) fn check_footing(
    content: &Content,
    id: AreaId,
    on: AreaReads<'_>,
    modules: &[PlacedModule],
    again: &Rechecked,
    check: &mut RowCheck,
) {
    let area = on.area();
    let warps = warps(content, id);
    let in_warp = |at: Pos<Meters>| {
        warps
            .iter()
            .find(|(_, warp)| warp.shape.covers(at))
            .map(|(_, warp)| warp.called())
    };
    let nearest_ground = |at: Pos<Meters>| on.walk().nearest(at).map(describe_point);
    let beside = |object: &ObjectDef| {
        let stood = object.standing()?;
        let footprint = &stood.prop.get(content).footprint;
        let room = area.bodies.spacing().0;
        Some(
            footprint
                .bounds(stood.at, stood.yaw, stood.scale)?
                .inflate(room, room),
        )
    };
    let footing = |placed: &PlacedModule| match &placed.module {
        LaidModule::Object(object) => match &object.shape {
            &ObjectShape::Point(at) => Some(match beside(object) {
                Some(bounds) => WalkQuestion::Covers {
                    bounds,
                    wild: false,
                },
                None => WalkQuestion::Walkable(at),
            }),
            ObjectShape::Rect(_) | ObjectShape::Outlines(_) => None,
        },
        LaidModule::Resident(resident) => Some(WalkQuestion::Walkable(resident.at)),
        LaidModule::Spawner(_) | LaidModule::Population(_) => {
            let stocked = Stocked::of(&placed.module, || area.size.bounds())?;
            let bounds = stocked.spawner.within.bounds()?;
            Some(if stocked.spawner.afloat() {
                WalkQuestion::Wet(bounds)
            } else {
                WalkQuestion::Covers {
                    bounds,
                    wild: stocked.spawner.keeps_wild(),
                }
            })
        }
        _ => None,
    };
    let ground_of = |shape: &ObjectShape| match shape {
        ObjectShape::Point(at) => WalkQuestion::Walkable(*at),
        shape => WalkQuestion::Covers {
            bounds: shape.bounds(),
            wild: false,
        },
    };
    let questions: Vec<WalkQuestion> = modules
        .iter()
        .filter_map(footing)
        .chain(warps.iter().map(|(_, warp)| ground_of(&warp.shape)))
        .collect();
    let near = walk_reach(area);
    let asked: Vec<bool> = questions
        .iter()
        .map(|question| again.reaches(question.bounds(), near))
        .collect();
    let questions: Vec<WalkQuestion> = questions
        .into_iter()
        .zip(&asked)
        .filter_map(|(question, asked)| asked.then_some(question))
        .collect();
    let mut answers = walk::answer(on, &questions).into_iter();
    let mut answered = asked
        .into_iter()
        .map(|asked| !asked || answers.next().unwrap_or(true));
    for placed in modules {
        if footing(placed).is_none() {
            continue;
        }
        let stands = answered.next().unwrap_or(true);
        let site = |field: &str| module_pointer(placed, field);
        match &placed.module {
            LaidModule::Object(object) => {
                if let ObjectShape::Point(at) = object.shape
                    && !stands
                {
                    check.problem(
                        site("/shape"),
                        ContentProblem::new(
                            "not walkable",
                            describe_point(at),
                            match beside(object) {
                                Some(_) => {
                                    "walkable ground beside the prop a point object stands as"
                                }
                                None => "a point object on walkable ground",
                            },
                        )
                        .near(nearest_ground(at))
                        .flaw(),
                    );
                }
            }
            LaidModule::Resident(resident) => {
                let key = resident.npc.path(content);
                if !stands {
                    check.problem(
                        site("/at"),
                        ContentProblem::new(
                            "not walkable",
                            format!("{key} {}", describe_point(resident.at)),
                            "a resident on walkable ground",
                        )
                        .near(nearest_ground(resident.at))
                        .flaw(),
                    );
                } else if let Some(warp) = in_warp(resident.at) {
                    check.error(
                        site("/at"),
                        "in a warp object",
                        format!(
                            "{key} {}, {} inside object {warp}",
                            resident.at.x, resident.at.y
                        ),
                        "a spot outside every warp object",
                    );
                }
            }
            LaidModule::Spawner(_) | LaidModule::Population(_) if !stands => {
                let Some(Stocked { spawner, .. }) =
                    Stocked::of(&placed.module, || area.size.bounds())
                else {
                    continue;
                };
                let (rule, wanted) = if spawner.afloat() {
                    ("no liquid to spawn on", "liquid to spawn on")
                } else if spawner.keeps_wild() {
                    (
                        "no ground to spawn on",
                        "walkable ground outside every safe region to spawn on",
                    )
                } else {
                    ("no ground to spawn on", "walkable ground to spawn on")
                };
                check.flaw(
                    site(""),
                    rule,
                    format!("{} in {}", spawner.named(content), id.path(content)),
                    wanted,
                );
            }
            _ => {}
        }
    }
    for ((key, warp), covered) in warps.iter().zip(answered) {
        if !covered {
            check.flaw(
                warp_pointer(content, id, modules, *key),
                "warp object has no ground",
                warp.called(),
                "a warp object covering some walkable ground",
            );
        }
    }
}
