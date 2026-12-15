//! What a gesture of each kind lays: the scene changes it makes as one step, or why it lays
//! nothing.

use std::collections::{BTreeMap, HashSet};

use bevy::math::DVec2;
use engine::core::content::{Content, ContentFile};
use engine::core::ground::Hollow;
use engine::core::math::{Offset, Pos, Rect, Rgb, Size};
use engine::core::script::{ScriptId, ScriptModule};
use engine::core::units::{Degrees, Meters, Radians, Seconds, Storey};
use engine::systems::actor::Pose;
use engine::systems::area::blueprint::Placement;
use engine::systems::area::blueprint::{BlueprintDef, BlueprintId};
use engine::systems::area::lighting::PointLightDef;
use engine::systems::area::object::{ObjectDef, ObjectShape};
use engine::systems::area::prop::{PropId, PropPlacement, PropStance, StrewId, StrewOf, Strewn};
use engine::systems::area::scene;
use engine::systems::area::{
    AreaModule, CharacterPlace, FogBank, Overlook, Resident, SoundscapeId,
};
use engine::systems::build::building::{
    BuildingFlight, BuildingOpening, FlightHeading, LatticeSteps,
};
use engine::systems::build::{
    Building, BuildingStyleId, Climb, ClimbDef, ClimbGait, ClimbId, ClimbLook, Floor, FloorId,
    Lattice, Roof, RoofId, WallId, WallRun, clear_of_wall, climb_lead,
};
use engine::systems::liquid::{LiquidId, LiquidLaid};
use engine::systems::npc::NpcId;
use engine::systems::population::{Lives, PopulationDef, PopulationId};
use engine::systems::region::{MapIndicator, RegionDef, RegionKey};
use engine::systems::spawner::{Schedule, Spawner, SpawnerWave};
use engine::systems::way::{Way, WayId};
use ui::words;

use super::draw::{DrawCx, DrawShape, Drawn, DrawnChange, Gesture, Refused, box_outline};
use super::enclose::{self, Enclosure};
use super::kinds::{Kind, PlainKind};

type Laid = Result<Vec<DrawnChange>, Refused>;

/// How near the pointer a thing lies to be the one a gesture means, in metres.
const NEAR: f64 = 1.5;

pub fn prop(prop: PropId, gesture: &Gesture, cx: &DrawCx) -> Laid {
    let at = first(gesture)?;
    if gesture.take_away {
        return nearest(cx, at, |module| match module {
            AreaModule::Prop(placed) if placed.prop == prop => Some(placed.at),
            _ => None,
        })
        .map(|pointer| vec![DrawnChange::Remove(pointer)])
        .ok_or_else(|| Refused::because("None of these stands here to take away"));
    }
    let def = cx.def(prop).ok_or_else(unloaded)?;
    if def.stands == PropStance::Afloat && cx.area.lying_at(at).is_none() {
        return Err(Refused::because(format!(
            "{} floats: it goes only where liquid lies",
            Kind::Prop(prop).name(cx.reader)
        )));
    }
    let scale = Kind::Prop(prop)
        .amount()
        .map_or(1.0, |amount| amount.at(gesture.amount)) as f32;
    Ok(vec![DrawnChange::Add(AreaModule::Prop(PropPlacement {
        prop,
        at,
        yaw: aimed(gesture).map_or(cx.turn, model_yaw),
        scale,
        rise: Meters::default(),
    }))])
}

/// A door or a window: set in the wall of a building under the pointer, in the side of the
/// room nearest it, or slid along that wall to where a drag ends.
pub fn opening(prop: PropId, gesture: &Gesture, cx: &DrawCx) -> Laid {
    let at = *gesture.points.last().ok_or_else(nothing)?;
    let (pointer, mut building, side) =
        enclose::wall_side(cx, at, gesture.storey).ok_or_else(|| {
            Refused::because("A door or a window is set in a building's wall: none stands here")
        })?;
    let storey = &mut building.storeys[gesture.storey.index()];
    if gesture.take_away {
        let set = storey
            .openings
            .iter()
            .position(|opening| {
                opening.room == side.room
                    && opening.side == side.side
                    && (opening.along.0 - side.along.0).abs() <= 3
            })
            .ok_or_else(|| Refused::because("No door or window is set here to take away"))?;
        storey.openings.remove(set);
    } else {
        storey.openings.push(BuildingOpening {
            prop,
            room: side.room,
            side: side.side,
            along: side.along,
            up: Meters(0.0),
            passes: None,
        });
    }
    Ok(vec![DrawnChange::Set(
        pointer,
        AreaModule::Building(building),
    )])
}

pub fn blueprint(blueprint: BlueprintId, gesture: &Gesture, cx: &DrawCx) -> Laid {
    let at = first(gesture)?;
    if gesture.take_away {
        return nearest(cx, at, |module| match module {
            AreaModule::Blueprint(placed) if placed.blueprint == blueprint => Some(placed.at),
            _ => None,
        })
        .map(|pointer| vec![DrawnChange::Remove(pointer)])
        .ok_or_else(|| Refused::because("None of these is placed here to take away"));
    }
    if let Some(laid) = cx.reader.path_of(blueprint)
        && places(cx.content, laid, cx.bundle)
    {
        return Err(Refused::because(
            "A blueprint can't hold itself: this one is, or places, the blueprint drawn in",
        ));
    }
    Ok(vec![DrawnChange::Add(AreaModule::Blueprint(Placement {
        blueprint,
        at,
        yaw: aimed(gesture).map_or(cx.turn, model_yaw),
        values: BTreeMap::new(),
    }))])
}

pub fn resident(npc: NpcId, gesture: &Gesture, cx: &DrawCx) -> Laid {
    let at = first(gesture)?;
    if gesture.take_away {
        return nearest(cx, at, |module| match module {
            AreaModule::Resident(resident) if resident.npc == npc => Some(resident.at),
            _ => None,
        })
        .map(|pointer| vec![DrawnChange::Remove(pointer)])
        .ok_or_else(|| Refused::because("Nobody of this kind lives here to take away"));
    }
    Ok(vec![DrawnChange::Add(AreaModule::Resident(Resident {
        npc,
        at,
        storey: gesture.storey,
        facing: aimed(gesture).map_or(cx.turn, faced),
        pose: Pose::Idle,
        shown: None,
        respawn: None,
    }))])
}

/// A strew: along a stroke, as wide as its points lie apart, or over the whole of what
/// encloses the pointer.
pub fn strew(strew: StrewId, gesture: &Gesture, cx: &DrawCx) -> Laid {
    let at = first(gesture)?;
    if gesture.take_away {
        let under: Vec<DrawnChange> = cx
            .modules()
            .filter(|(_, module)| match module {
                AreaModule::Strewn(strewn) => {
                    strewn.strew == StrewOf::File(strew)
                        && gesture.points.iter().any(|point| strewn.holds(*point))
                }
                _ => false,
            })
            .map(|(pointer, _)| DrawnChange::Remove(pointer.to_owned()))
            .collect();
        return if under.is_empty() {
            Err(Refused::because(
                "Nothing of this strew lies under the stroke",
            ))
        } else {
            Ok(under)
        };
    }
    let outline = match gesture.shape {
        DrawShape::Patch => enclose::around(cx, at, gesture.storey)
            .map(Enclosure::outline)
            .ok_or_else(|| {
                Refused::because(
                    "Nothing encloses the pointer here: a room, a floor or a walled yard does",
                )
            })?,
        _ => enclose::swept(&gesture.points, STREW_HALF_WIDTH),
    };
    if outline.len() < 3 {
        return Err(Refused::because("Drag farther to strew along the stroke"));
    }
    let thick = Kind::Strew(strew)
        .amount()
        .map_or(1.0, |amount| amount.at(gesture.amount)) as f32;
    let seed = outline.iter().fold(0u64, |seed, point| {
        seed.rotate_left(7) ^ point.x.to_bits() ^ point.y.to_bits().rotate_left(29)
    });
    Ok(vec![DrawnChange::Add(AreaModule::Strewn(Strewn {
        strew: StrewOf::File(strew),
        outline,
        seed,
        thick,
        mix: Default::default(),
        skips: Vec::new(),
    }))])
}

/// The level a body laid in `hollow` stands at, `over` metres above the ground at its point: to
/// the quarter metre, and no higher than the hollow's rim.
pub fn body_level(hollow: &Hollow, over: f64) -> Meters {
    let asked = ((hollow.ground.0 + over) * 4.0).round() / 4.0;
    Meters(hollow.rim().map_or(asked, |rim| asked.min(rim.0)))
}

/// How far either side of a stroke a strew lies, in metres.
const STREW_HALF_WIDTH: f64 = 2.0;

/// A liquid: a click fills the hollow under the pointer as a body, a drag draws a path. With
/// Ctrl a click takes the body under the pointer away, and a drag keeps the ground it boxes
/// dry of the liquid the land laid.
pub fn liquid(liquid: LiquidId, gesture: &Gesture, cx: &DrawCx) -> Laid {
    let at = first(gesture)?;
    if gesture.take_away {
        if gesture.shape == DrawShape::Patch {
            return nearest_within(cx, at, f64::MAX, |module| match module {
                AreaModule::Liquid(LiquidLaid::Body {
                    at: middle, within, ..
                }) if middle.distance_to(at) <= within.0 && cx.area.lying_at(at).is_some() => {
                    Some(*middle)
                }
                _ => None,
            })
            .map(|pointer| vec![DrawnChange::Remove(pointer)])
            .ok_or_else(|| {
                Refused::because(
                    "No body drawn here to take away: drag a box to keep the land's liquid dry",
                )
            });
        }
        let paths: Vec<DrawnChange> = cx
            .modules()
            .filter(|(_, module)| match module {
                AreaModule::Liquid(LiquidLaid::Path { points, width, .. }) => gesture
                    .points
                    .iter()
                    .any(|point| enclose::distance_to_line(points, *point) <= width.0),
                _ => false,
            })
            .map(|(pointer, _)| DrawnChange::Remove(pointer.to_owned()))
            .collect();
        if !paths.is_empty() {
            return Ok(paths);
        }
        let dry = Rect::from_points(gesture.points.iter().copied());
        if dry.size.width < 1.0 || dry.size.height < 1.0 {
            return Err(Refused::because(
                "Drag a box at least a metre across to keep dry",
            ));
        }
        return Ok(vec![DrawnChange::Add(AreaModule::Liquid(
            LiquidLaid::Dry {
                outline: box_outline(dry),
            },
        ))]);
    }
    let over = Kind::Liquid(liquid)
        .amount()
        .map_or(1.0, |amount| amount.at(gesture.amount));
    match gesture.shape {
        DrawShape::Patch => {
            if let Some(lying) = cx.area.lying_at(at) {
                return Err(Refused::because(format!(
                    "Liquid already stands here, {:.2} m deep: Ctrl takes a body away",
                    lying.depth.0
                )));
            }
            let Some(hollow) = cx.hollow else {
                return Ok(Vec::new());
            };
            let level = body_level(hollow, over);
            let Some(within) = hollow.within(level) else {
                return Err(Refused::because(match hollow.falls {
                    Some(falls) => format!(
                        "The ground holds no liquid here: it would run {}",
                        words::compass(falls.x, -falls.y)
                    ),
                    None => "The ground holds no liquid here".to_owned(),
                }));
            };
            Ok(vec![DrawnChange::Add(AreaModule::Liquid(
                LiquidLaid::Body {
                    liquid,
                    at,
                    level,
                    within,
                },
            ))])
        }
        _ => {
            let points = enclose::thinned(&gesture.points, PATH_STEP);
            if points.len() < 2 {
                return Err(Refused::because("Drag farther to draw a path"));
            }
            Ok(vec![DrawnChange::Add(AreaModule::Liquid(
                LiquidLaid::Path {
                    liquid,
                    points,
                    width: Meters(over * 2.0),
                    depth: Meters(0.5),
                    bank: Meters(2.0),
                    deepest_cut: Meters(4.0),
                },
            ))])
        }
    }
}

/// How far apart the points of a drawn path or way are kept, in metres.
const PATH_STEP: f64 = 4.0;

pub fn way(way: WayId, gesture: &Gesture, cx: &DrawCx) -> Laid {
    if gesture.take_away {
        return cut_lines(
            cx,
            gesture,
            |module| match module {
                AreaModule::Way(laid) if laid.way == way => Some(laid.points.clone()),
                _ => None,
            },
            |module, points| {
                if let AreaModule::Way(laid) = module {
                    laid.points = points;
                }
            },
            "No way of this kind lies under the stroke",
        );
    }
    let points = enclose::thinned(&gesture.points, PATH_STEP);
    if points.len() < 2 {
        return Err(Refused::because("A way takes two points or more"));
    }
    let def = cx.def(way).ok_or_else(unloaded)?;
    let wider = Kind::Way(way)
        .amount()
        .map_or(0.0, |amount| amount.at(gesture.amount));
    Ok(vec![DrawnChange::Add(AreaModule::Way(Way {
        way,
        points,
        width: (wider != 0.0).then(|| Meters((def.width.0 + wider).max(0.5))),
        skips: Vec::new(),
    }))])
}

/// A wall: a run along a line, or with Shift a yard of four runs round a box. Inside a
/// building a line is a wall that parts nothing and a box is a room.
pub fn wall(wall: WallId, gesture: &Gesture, cx: &DrawCx) -> Laid {
    if let Some(inside) = cx.inside {
        return enclose::in_building(cx, inside, wall, gesture);
    }
    if gesture.take_away {
        return cut_lines(
            cx,
            gesture,
            |module| match module {
                AreaModule::Wall(run) if run.wall == wall => Some(run.points.clone()),
                _ => None,
            },
            |module, points| {
                if let AreaModule::Wall(run) = module {
                    run.points = points;
                }
            },
            "No wall of this kind stands under the stroke",
        );
    }
    let points = match gesture.shape {
        DrawShape::Patch => {
            let mut round = gesture.outline();
            round.extend(round.first().copied());
            round
        }
        _ => gesture.points.clone(),
    };
    if points.len() < 2
        || points[0].distance_to(points[points.len() - 1]) < 0.25 && points.len() < 4
    {
        return Err(Refused::because("A wall takes two points apart or more"));
    }
    Ok(vec![DrawnChange::Add(AreaModule::Wall(WallRun {
        wall,
        points,
        skips: Vec::new(),
    }))])
}

/// A floor: a click fills what encloses the pointer, a room with this floor or a walled yard
/// with a floor of its outline, and a drag lays a box. It lies as high as the height taken with
/// its kind, else the ground where the gesture began, and the wheel sets how far over that.
pub fn floor(floor: FloorId, gesture: &Gesture, cx: &DrawCx) -> Laid {
    let at = first(gesture)?;
    if gesture.take_away {
        return nearest_within(cx, at, f64::MAX, |module| match module {
            AreaModule::Floor(laid)
                if laid.floor == floor
                    && engine::core::geometry::inside_outline(&laid.outline, at) =>
            {
                Some(at)
            }
            _ => None,
        })
        .map(|pointer| vec![DrawnChange::Remove(pointer)])
        .ok_or_else(|| Refused::because("No floor of this kind lies here to take away"));
    }
    let outline = match gesture.points.len() {
        1 => match enclose::around(cx, at, gesture.storey) {
            Some(Enclosure::Room {
                pointer,
                mut building,
                storey,
                room,
                ..
            }) => {
                building.storeys[storey].rooms[room].floor = Some(floor);
                return Ok(vec![DrawnChange::Set(
                    pointer,
                    AreaModule::Building(building),
                )]);
            }
            Some(enclosure) => enclosure.outline(),
            None => {
                return Err(Refused::because(
                    "Nothing encloses the pointer here: drag a box to lay a floor",
                ));
            }
        },
        _ => gesture.outline(),
    };
    let bounds = Rect::from_points(outline.iter().copied());
    if bounds.size.width < 0.5 || bounds.size.height < 0.5 {
        return Err(Refused::because(
            "A floor is half a metre across at the least",
        ));
    }
    let over = Kind::Floor(floor)
        .amount()
        .map_or(0.0, |amount| amount.at(gesture.amount));
    let ground = gesture
        .height
        .unwrap_or_else(|| cx.area.heights.height_at(at))
        .0;
    Ok(vec![DrawnChange::Add(AreaModule::Floor(Floor {
        floor,
        outline,
        height: Meters(((ground + over) * 4.0).round() / 4.0),
        storey: gesture.storey,
        skips: Vec::new(),
    }))])
}

/// A roof: the building under the pointer wears it in place of its style's, its ridge turned a
/// quarter by each press of the turn key.
pub fn roof(roof: RoofId, gesture: &Gesture, cx: &DrawCx) -> Laid {
    let at = first(gesture)?;
    let turns = ((cx.turn.0 / TURN_A_SIDE).round() as i32).rem_euclid(4) as u8;
    let lone = || {
        cx.modules().find_map(|(pointer, module)| match module {
            AreaModule::Roof(laid)
                if engine::core::geometry::inside_outline(&laid.corners(), at) =>
            {
                Some((pointer.to_owned(), laid.clone()))
            }
            _ => None,
        })
    };
    if gesture.points.len() < 2 {
        if let Some((pointer, mut building)) = enclose::building_at(cx, at) {
            building.roof = (!gesture.take_away).then_some(roof);
            if !gesture.take_away {
                building.roof_turns = turns;
            }
            return Ok(vec![DrawnChange::Set(
                pointer,
                AreaModule::Building(building),
            )]);
        }
        let (pointer, mut laid) = lone().ok_or_else(|| {
            Refused::because("Drag a box to lay a roof, or click a building to have it wear this")
        })?;
        if gesture.take_away {
            return Ok(vec![DrawnChange::Remove(pointer)]);
        }
        laid.roof = roof;
        laid.turns = turns;
        return Ok(vec![DrawnChange::Set(pointer, AreaModule::Roof(laid))]);
    }
    if gesture.take_away {
        return lone()
            .map(|(pointer, _)| vec![DrawnChange::Remove(pointer)])
            .ok_or_else(|| Refused::because("No roof laid by itself stands here to take away"));
    }
    let (corner, across, yaw) = house_box(gesture, cx);
    let steps = |meters: f64| (meters / Lattice::STEP.0).round() as i32;
    let across = Lattice(steps(across.width), steps(across.height));
    if across.0.min(across.1) < LEAST_ROOF {
        return Err(Refused::because(format!(
            "A roof is {:.1} m across at the least",
            f64::from(LEAST_ROOF) * Lattice::STEP.0
        )));
    }
    let height = Kind::Roof(roof)
        .amount()
        .map(|amount| amount.at(gesture.amount))
        .filter(|_| gesture.amount != 0)
        .map(Meters);
    Ok(vec![DrawnChange::Add(AreaModule::Roof(Roof {
        roof,
        at: corner,
        yaw,
        across,
        height,
        turns,
    }))])
}

/// The fewest half metres a roof laid by itself reaches each way.
const LEAST_ROOF: i32 = 2;

/// A house: a box of the style's walls, a floor, a roof, the style's door on the side that
/// faces the nearest way, turned on by the turn key, and its flight between the storeys.
pub fn building(style: BuildingStyleId, gesture: &Gesture, cx: &DrawCx) -> Laid {
    let at = first(gesture)?;
    if gesture.take_away {
        return enclose::building_at(cx, at)
            .filter(|(_, building)| building.style == style)
            .map(|(pointer, _)| vec![DrawnChange::Remove(pointer)])
            .ok_or_else(|| Refused::because("No building of this style stands here"));
    }
    let (corner, across, yaw) = house_box(gesture, cx);
    let steps = |meters: f64| (meters / Lattice::STEP.0).round() as i32;
    let size = Lattice(steps(across.width), steps(across.height));
    let def = cx.def(style).ok_or_else(unloaded)?;
    let storeys = Kind::Style(style)
        .amount()
        .map_or(1.0, |amount| amount.at(gesture.amount)) as usize;
    let stand = flight_stand(cx, style).ok_or_else(unloaded)?;
    let least = LEAST_ROOM.max(flight_run(cx, style, storeys).map_or(0, |run| run + 2 * stand));
    if size.0.max(size.1) < least || size.0.min(size.1) < LEAST_ROOM {
        return Err(Refused::because(format!(
            "A house of {} is {:.1} m by {:.1} m at the least",
            def.name,
            f64::from(least) * Lattice::STEP.0,
            f64::from(LEAST_ROOM) * Lattice::STEP.0
        )));
    }
    let mut house = Building::boxed(style, corner, size, storeys);
    house.yaw = yaw;
    let sides = [
        (Lattice(size.0 / 2, 0), size.0),
        (Lattice(size.0, size.1 / 2), size.1),
        (Lattice(size.0 / 2, size.1), size.0),
        (Lattice(0, size.1 / 2), size.1),
    ];
    let facing = (0..4u16)
        .min_by(|a, b| {
            let off = |side: &u16| {
                let middle = house.place(sides[usize::from(*side)].0.meters());
                enclose::nearest_way(cx, middle).unwrap_or(f64::MAX)
            };
            off(a).total_cmp(&off(b))
        })
        .filter(|side| {
            enclose::nearest_way(cx, house.place(sides[usize::from(*side)].0.meters())).is_some()
        })
        .unwrap_or(2);
    let turned = (cx.turn.0 / TURN_A_SIDE).round() as i32;
    let door = (i32::from(facing) + turned).rem_euclid(4) as u16;
    house.storeys[0].openings.push(BuildingOpening {
        prop: def.door,
        room: 0,
        side: door,
        along: LatticeSteps(sides[usize::from(door)].1 / 2),
        up: Meters(0.0),
        passes: None,
    });
    if def.flight.is_some() {
        let long_east = size.0 >= size.1;
        for (storey, held) in house.storeys.iter_mut().enumerate().take(storeys - 1) {
            let near = storey % 2 == 0;
            let (foot, rises) = match (long_east, near) {
                (true, true) => (Lattice(stand, 2), FlightHeading::East),
                (true, false) => (Lattice(size.0 - stand, size.1 - 2), FlightHeading::West),
                (false, true) => (Lattice(2, stand), FlightHeading::South),
                (false, false) => (Lattice(size.0 - 2, size.1 - stand), FlightHeading::North),
            };
            held.flights.push(BuildingFlight {
                climb: None,
                foot,
                rises,
            });
        }
    }
    Ok(vec![DrawnChange::Add(AreaModule::Building(house))])
}

/// The fewest steps of the lattice a room is across.
const LEAST_ROOM: i32 = 4;

/// How far the turn key turns a house's door to the next side, or a roof's ridge a quarter.
const TURN_A_SIDE: f32 = 15.0;

/// The house a box drag lays: its corner, its size and its turn. On the snap it stands square to
/// the nearest way, and a side that comes near a neighbouring house's wall standing square to it
/// lies flush against it; off the snap it stands as dragged.
fn house_box(gesture: &Gesture, cx: &DrawCx) -> (Pos<Meters>, Size<Meters>, Degrees) {
    let (from, to) = match gesture.points.as_slice() {
        [from, .., to] => (*from, *to),
        _ => {
            let bounds = gesture.bounds();
            return (bounds.origin, bounds.size, Degrees(0.0));
        }
    };
    let middle = from + (to - from) * 0.5;
    let yaw = if gesture.unsnapped {
        Degrees(0.0)
    } else {
        way_square(cx, middle).unwrap_or(Degrees(0.0))
    };
    let local = |at: Pos<Meters>| Degrees(-yaw.0).rotate(at - from);
    let reach = local(to);
    let mut low = Offset::new(reach.x.min(0.0), reach.y.min(0.0));
    let size = Size::new(reach.x.abs(), reach.y.abs());
    if !gesture.unsnapped {
        let shift = flush_with(cx, from, yaw, low, size);
        low = Offset::new(low.x + shift.x, low.y + shift.y);
    }
    (from + yaw.rotate(low), size, yaw)
}

/// The turn that stands a box square to the way nearest `at`, within [`SQUARE_REACH`].
fn way_square(cx: &DrawCx, at: Pos<Meters>) -> Option<Degrees> {
    cx.modules()
        .filter_map(|(_, module)| match module {
            AreaModule::Way(way) => Some(way.points.windows(2)),
            _ => None,
        })
        .flatten()
        .map(|pair| {
            (
                nearest_on(pair[0], pair[1], at).distance_to(at),
                pair[1] - pair[0],
            )
        })
        .filter(|(far, along)| *far <= SQUARE_REACH.0 && along.length() > 0.0)
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, along)| {
            let turned = along.y.atan2(along.x).to_degrees().rem_euclid(90.0);
            // A quarter turn stands the box the same, so the snap keeps to whole degrees.
            Degrees(turned.round() as f32 % 90.0)
        })
}

/// How far to move a box from `low`, `size` across in the frame turned `yaw` at `origin`, to lie
/// flush against the nearest wall of a house standing square to it, on each axis within
/// [`FLUSH_REACH`].
fn flush_with(
    cx: &DrawCx,
    origin: Pos<Meters>,
    yaw: Degrees,
    low: Offset<Meters>,
    size: Size<Meters>,
) -> Offset<Meters> {
    let high: Offset<Meters> = Offset::new(low.x + size.width, low.y + size.height);
    let mut shift = [None::<f64>, None::<f64>];
    for (_, module) in cx.modules() {
        let AreaModule::Building(other) = module else {
            continue;
        };
        if ((other.yaw.0 - yaw.0).rem_euclid(90.0))
            .min(90.0 - (other.yaw.0 - yaw.0).rem_euclid(90.0))
            > 0.5
        {
            continue;
        }
        let bounds = other.bounds();
        let corners = [
            bounds.origin,
            bounds.origin + Offset::new(bounds.size.width, 0.0),
            bounds.origin + Offset::new(0.0, bounds.size.height),
            bounds.origin + Offset::new(bounds.size.width, bounds.size.height),
        ]
        .map(|at| Degrees(-yaw.0).rotate(at - origin));
        let (their_low, their_high) = corners.iter().fold(
            (
                Offset::<Meters>::new(f64::MAX, f64::MAX),
                Offset::<Meters>::new(f64::MIN, f64::MIN),
            ),
            |(low, high), at| {
                (
                    Offset::new(low.x.min(at.x), low.y.min(at.y)),
                    Offset::new(high.x.max(at.x), high.y.max(at.y)),
                )
            },
        );
        let overlaps = [
            low.y < their_high.y && their_low.y < high.y,
            low.x < their_high.x && their_low.x < high.x,
        ];
        let moves = [
            [their_high.x - low.x, their_low.x - high.x],
            [their_high.y - low.y, their_low.y - high.y],
        ];
        for axis in 0..2 {
            if !overlaps[axis] {
                continue;
            }
            for by in moves[axis] {
                if by.abs() <= FLUSH_REACH.0
                    && shift[axis].is_none_or(|kept: f64| by.abs() < kept.abs())
                {
                    shift[axis] = Some(by);
                }
            }
        }
    }
    Offset::new(shift[0].unwrap_or(0.0), shift[1].unwrap_or(0.0))
}

/// How far from a way a house drawn is squared to it.
const SQUARE_REACH: Meters = Meters(24.0);
/// How near a neighbouring house's wall a house drawn is set flush against it.
const FLUSH_REACH: Meters = Meters(1.5);

/// How many steps of the lattice a flight's foot, or its top, lies from the wall before it,
/// so that whoever takes it stands clear of the wall at either end: what a body stands off a
/// climb, and off the thickest of the style's walls.
fn flight_stand(cx: &DrawCx, style: BuildingStyleId) -> Option<i32> {
    let def = cx.def(style)?;
    let thick = def
        .walls
        .iter()
        .map(|wall| cx.def(*wall).map(|wall| wall.thick))
        .collect::<Option<Vec<_>>>()?
        .into_iter()
        .max_by(|a, b| a.0.total_cmp(&b.0))?;
    let stood_off = climb_lead(cx.content).0 + clear_of_wall(cx.content, thick).0;
    Some((stood_off / Lattice::STEP.0).ceil() as i32)
}

/// How many steps of the lattice the style's flight runs between two storeys, when a building
/// of `storeys` storeys has one.
fn flight_run(cx: &DrawCx, style: BuildingStyleId, storeys: usize) -> Option<i32> {
    let def = cx.def(style)?;
    let flight = cx.def(def.flight.filter(|_| storeys > 1)?)?;
    let ClimbLook::Steps { rise, going, .. } = flight.look else {
        return None;
    };
    let high = cx.def(*def.walls.first()?)?.height.0;
    let (_, run) = ClimbDef::flight_of(rise, going, high);
    Some((run / Lattice::STEP.0).ceil() as i32)
}

/// A climb: from its foot to its top, up to the storey over the one worked on where a floor
/// of it lies at its top.
pub fn climb(climb: ClimbId, gesture: &Gesture, cx: &DrawCx) -> Laid {
    let foot = first(gesture)?;
    if gesture.take_away {
        return nearest(cx, foot, |module| match module {
            AreaModule::Climb(laid) if laid.climb == climb => Some(laid.foot),
            _ => None,
        })
        .map(|pointer| vec![DrawnChange::Remove(pointer)])
        .ok_or_else(|| Refused::because("No climb of this kind has its foot here"));
    }
    let top = *gesture.points.last().ok_or_else(nothing)?;
    if foot.distance_to(top) < 0.25 {
        let def = cx.def(climb).ok_or_else(unloaded)?;
        if !matches!(def.gait, ClimbGait::Climbed { .. }) {
            return Err(Refused::because(
                "A flight is walked: drag from its foot to its top",
            ));
        }
        return ladder(climb, foot, gesture.storey, cx);
    }
    let above = Storey(gesture.storey.0 + 1);
    let floored = cx.modules().any(|(_, module)| match module {
        AreaModule::Floor(floor) => {
            floor.storey == above && engine::core::geometry::inside_outline(&floor.outline, top)
        }
        _ => false,
    });
    let def = cx.def(climb).ok_or_else(unloaded)?;
    if let ClimbLook::Steps { rise, .. } = def.look
        && def.walked()
        && !floored
    {
        let height = |at: Pos<Meters>| cx.area.height_at(at, gesture.storey).0;
        if height(top) - height(foot) < rise.0 {
            return Err(Refused::because(
                "A flight leads up: end its top on a floor of the storey above, or on higher ground",
            ));
        }
    }
    Ok(vec![DrawnChange::Add(AreaModule::Climb(Climb {
        climb,
        foot,
        top,
        from: gesture.storey,
        to: if floored { above } else { gesture.storey },
    }))])
}

/// A climb climbed, stood by a click on a wall: from the ground on the pointer's side of the wall
/// nearest it, over the wall, to the highest floor that lies on the far side.
fn ladder(climb: ClimbId, at: Pos<Meters>, storey: Storey, cx: &DrawCx) -> Laid {
    let mut walls: Vec<[Pos<Meters>; 2]> = Vec::new();
    for (_, module) in cx.modules() {
        match module {
            AreaModule::Wall(run) => {
                walls.extend(run.points.windows(2).map(|pair| [pair[0], pair[1]]))
            }
            AreaModule::Floor(floor) if floor.storey == storey => {
                walls.extend(closed_sides(&floor.outline));
            }
            AreaModule::Building(building) => {
                for room in building
                    .storeys
                    .first()
                    .into_iter()
                    .flat_map(|storey| &storey.rooms)
                {
                    let corners: Vec<Pos<Meters>> = room
                        .outline
                        .iter()
                        .map(|corner| building.place(corner.meters()))
                        .collect();
                    walls.extend(closed_sides(&corners));
                }
            }
            _ => {}
        }
    }
    let (on, side) = walls
        .iter()
        .map(|&[from, to]| (nearest_on(from, to, at), [from, to]))
        .min_by(|(a, _), (b, _)| a.distance_to(at).total_cmp(&b.distance_to(at)))
        .filter(|(on, _)| on.distance_to(at) <= LADDER_REACH.0)
        .ok_or_else(|| Refused::because("Click on a wall to stand a ladder against it"))?;
    let along = DVec2::new(side[1].x - side[0].x, side[1].y - side[0].y).normalize_or_zero();
    let mut away = DVec2::new(-along.y, along.x);
    if away.dot(DVec2::new(on.x - at.x, on.y - at.y)) < 0.0 {
        away = -away;
    }
    let step = |from: Pos<Meters>, by: f64| Pos::new(from.x + away.x * by, from.y + away.y * by);
    let (foot, top) = (step(on, -LADDER_CLEAR.0), step(on, LADDER_CLEAR.0));
    let floored = cx
        .modules()
        .filter_map(|(_, module)| match module {
            AreaModule::Floor(floor)
                if engine::core::geometry::inside_outline(&floor.outline, top) =>
            {
                Some(floor.storey)
            }
            _ => None,
        })
        .max();
    Ok(vec![DrawnChange::Add(AreaModule::Climb(Climb {
        climb,
        foot,
        top,
        from: storey,
        to: floored.unwrap_or(storey).max(storey),
    }))])
}

/// The sides of the closed outline through `corners`.
fn closed_sides(corners: &[Pos<Meters>]) -> impl Iterator<Item = [Pos<Meters>; 2]> + '_ {
    (0..corners.len()).map(|at| [corners[at], corners[(at + 1) % corners.len()]])
}

/// The point of the segment from `from` to `to` nearest `at`.
fn nearest_on(from: Pos<Meters>, to: Pos<Meters>, at: Pos<Meters>) -> Pos<Meters> {
    let along = DVec2::new(to.x - from.x, to.y - from.y);
    let share = if along.length_squared() > 0.0 {
        (DVec2::new(at.x - from.x, at.y - from.y).dot(along) / along.length_squared())
            .clamp(0.0, 1.0)
    } else {
        0.0
    };
    Pos::new(from.x + along.x * share, from.y + along.y * share)
}

/// How far from a wall a click stands a ladder against it.
const LADDER_REACH: Meters = Meters(2.0);
/// How far either side of the wall's line a ladder's foot and top lie.
const LADDER_CLEAR: Meters = Meters(0.75);

/// A population: a click a lair, a drag a patch, and with Shift a click lays it wherever it
/// can live in the area.
pub fn population(population: PopulationId, gesture: &Gesture, cx: &DrawCx) -> Laid {
    let at = first(gesture)?;
    if gesture.take_away {
        return nearest_within(cx, at, f64::MAX, |module| match module {
            AreaModule::Population(lives) if lives.population() == population => match lives {
                Lives::Lair {
                    at: den, within, ..
                } if den.distance_to(at) <= within.0 => Some(*den),
                Lives::Patch { outline, .. }
                    if engine::core::geometry::inside_outline(outline, at) =>
                {
                    Some(at)
                }
                Lives::Everywhere { .. } if gesture.whole => Some(at),
                _ => None,
            },
            _ => None,
        })
        .map(|pointer| vec![DrawnChange::Remove(pointer)])
        .ok_or_else(|| Refused::because("This population isn't laid here to take away"));
    }
    let count = Kind::Population(population)
        .amount()
        .map_or(4.0, |amount| amount.at(gesture.amount)) as u32;
    let lives = match (gesture.shape, gesture.whole) {
        (_, true) => {
            let def = cx.def(population).ok_or_else(unloaded)?;
            if def.per_square_km.0 <= 0.0 {
                return Err(Refused::because(format!(
                    "{} names no thickness to live by over a whole area: lay it as a lair",
                    PopulationDef::TABLE
                )));
            }
            Lives::Everywhere { population }
        }
        (DrawShape::Spot, _) => Lives::Lair {
            population,
            at,
            count,
            within: Meters(LAIR_WITHIN),
        },
        _ => {
            let bounds = gesture.bounds();
            if bounds.size.width < 1.0 || bounds.size.height < 1.0 {
                return Err(Refused::because("A patch is a metre across at the least"));
            }
            let thick = cx
                .def(population)
                .is_some_and(|def| def.per_square_km.0 > 0.0);
            Lives::Patch {
                population,
                outline: gesture.outline(),
                count: (!thick).then_some(count),
            }
        }
    };
    Ok(vec![DrawnChange::Add(AreaModule::Population(lives))])
}

/// How far round its spot a lair laid first keeps its count, in metres.
const LAIR_WITHIN: f64 = 8.0;

/// A soundscape: a box or an outline lays a region that carries it, and with Shift a click
/// gives it to the region under the pointer.
pub fn soundscape(soundscape: SoundscapeId, gesture: &Gesture, cx: &DrawCx) -> Laid {
    let at = first(gesture)?;
    if gesture.whole || gesture.take_away {
        let (pointer, mut region) = cx
            .modules()
            .filter_map(|(pointer, module)| match module {
                AreaModule::Region(region)
                    if engine::core::geometry::inside_outline(&region.border, at) =>
                {
                    Some((pointer.to_owned(), region.clone()))
                }
                _ => None,
            })
            .min_by(|a, b| span(&a.1.border).total_cmp(&span(&b.1.border)))
            .ok_or_else(|| Refused::because("No region lies under the pointer to take it"))?;
        region.soundscape = (!gesture.take_away).then_some(soundscape);
        return Ok(vec![DrawnChange::Set(pointer, AreaModule::Region(region))]);
    }
    let border = patch_of(gesture)?;
    Ok(vec![DrawnChange::Add(AreaModule::Region(RegionDef {
        key: None,
        name: None,
        within: None,
        border,
        map_indicator: MapIndicator::Border,
        safe: false,
        soundscape: Some(soundscape),
        reach: Meters(SOUND_REACH),
    }))])
}

/// How far past its border a region laid with a soundscape is first heard, in metres.
const SOUND_REACH: f64 = 16.0;

pub fn script(script: ScriptId, cx: &DrawCx) -> Laid {
    let runs = cx
        .modules()
        .any(|(_, module)| matches!(module, AreaModule::Script(laid) if laid.script == script));
    if runs {
        return Err(Refused::because("The area already runs this script"));
    }
    Ok(vec![DrawnChange::Add(AreaModule::Script(ScriptModule {
        script,
        values: BTreeMap::new(),
    }))])
}

/// The key a region with `border` is first known by: none for a border of no point.
pub fn region_key(border: &[Pos<Meters>]) -> Option<RegionKey> {
    let corner = border.first()?;
    Some(RegionKey(format!("region-{}-{}", corner.x, corner.y)))
}

/// The key of the innermost named region among `modules` whose border holds the whole of
/// `border`, other than one of that very border: the region a named region drawn there lies
/// within.
pub fn region_around<'m>(
    modules: impl IntoIterator<Item = &'m AreaModule>,
    border: &[Pos<Meters>],
) -> Option<RegionKey> {
    let count = border.len().max(1) as f64;
    let (x, y) = border
        .iter()
        .fold((0.0, 0.0), |(x, y), at| (x + at.x, y + at.y));
    let middle = Pos::new(x / count, y / count);
    // A border drawn along its parent's own is held by it: each point is looked at a hair inside.
    let held = |outline: &[Pos<Meters>]| {
        border.iter().all(|at| {
            let inward = middle - *at;
            let nudge = inward * (REGION_EDGE / inward.length().max(REGION_EDGE));
            engine::core::geometry::inside_outline(outline, *at + nudge)
        })
    };
    modules
        .into_iter()
        .filter_map(|module| match module {
            AreaModule::Region(region) if region.border != border && held(&region.border) => {
                Some((region.key.clone()?, span(&region.border)))
            }
            _ => None,
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(key, _)| key)
}

/// How far inside its border a region's points are looked at to tell what holds it, in metres.
const REGION_EDGE: f64 = 0.05;

pub fn plain(plain: PlainKind, gesture: &Gesture, cx: &DrawCx) -> Laid {
    let at = first(gesture)?;
    if gesture.take_away {
        let kind = match plain {
            PlainKind::Region => engine::systems::area::AreaModuleKind::Region,
            PlainKind::Fog => engine::systems::area::AreaModuleKind::Fog,
            PlainKind::Light => engine::systems::area::AreaModuleKind::Light,
            PlainKind::Spawner => engine::systems::area::AreaModuleKind::Spawner,
            PlainKind::CharacterPlace => engine::systems::area::AreaModuleKind::CharacterPlace,
            PlainKind::Overlook => engine::systems::area::AreaModuleKind::Overlook,
            PlainKind::Object => engine::systems::area::AreaModuleKind::Object,
        };
        return cx
            .modules()
            .filter(|(_, module)| module.kind() == kind)
            .filter_map(|(pointer, module)| {
                let bounds = super::shapes::bounds(module, None)?;
                bounds
                    .inflate(NEAR, NEAR)
                    .contains(at)
                    .then(|| (pointer.to_owned(), bounds.center().distance_to(at)))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(pointer, _)| vec![DrawnChange::Remove(pointer)])
            .ok_or_else(|| {
                Refused::because(format!("No {} lies here to take away", plain.title()))
            });
    }
    let module = match plain {
        PlainKind::Region => {
            let border = patch_of(gesture)?;
            let key = region_key(&border).ok_or_else(nothing)?;
            let within = region_around(cx.modules().map(|(_, module)| module), &border);
            AreaModule::Region(RegionDef {
                within,
                ..RegionDef::named(key, "Region".to_owned(), border)
            })
        }
        PlainKind::Fog => {
            let border = patch_of(gesture)?;
            AreaModule::Fog(FogBank::light_over(Rect::from_points(border)))
        }
        PlainKind::Spawner => {
            let population = cx
                .reader
                .paths_of::<PopulationDef>()
                .first()
                .and_then(|path| cx.reader.id_of::<PopulationDef>(path))
                .ok_or_else(|| {
                    Refused::because("A spawner wakes populations, and the game has none yet")
                })?;
            AreaModule::Spawner(Spawner {
                name: None,
                populations: vec![SpawnerWave {
                    population,
                    size: None,
                    max_spawned_at_once: 4,
                }],
                schedule: Schedule::Ordered,
                repopulate: false,
                delay_between: Seconds(0.0),
                dormant: false,
                within: Some(Rect::from_points(patch_of(gesture)?)),
            })
        }
        PlainKind::Light => AreaModule::Light(PointLightDef {
            at,
            color: Rgb::WHITE,
            intensity: 20.0,
            radius: Meters(6.0),
            height: Meters(2.0),
            flicker: 0.0,
            when: None,
        }),
        PlainKind::CharacterPlace => AreaModule::CharacterPlace(CharacterPlace {
            at,
            facing: aimed(gesture).map_or(cx.turn, faced),
            pose: Pose::Idle,
            view: Degrees::default(),
        }),
        PlainKind::Overlook => {
            let eye = aimed(gesture).map_or(at + Offset::new(0.0, 8.0), |toward| at + toward);
            AreaModule::Overlook(Overlook {
                eye,
                eye_height: Meters(3.0),
                target: at,
                target_height: Meters(1.0),
                fov: Degrees(40.0),
            })
        }
        PlainKind::Object => AreaModule::Object(ObjectDef {
            name: None,
            title: None,
            nameplate: false,
            shape: ObjectShape::Point(at),
            look: None,
            yaw: aimed(gesture).map_or(cx.turn, model_yaw),
            shown: None,
            scripts: Vec::new(),
        }),
    };
    Ok(vec![DrawnChange::Add(module)])
}

/// The first point of a gesture.
fn first(gesture: &Gesture) -> Result<Pos<Meters>, Refused> {
    gesture.points.first().copied().ok_or_else(nothing)
}

fn nothing() -> Refused {
    Refused::because("The gesture names no point")
}

fn unloaded() -> Refused {
    Refused::because("The kind doesn't load")
}

/// The outline of a patch gesture: a box at least a metre across, or the corners clicked.
fn patch_of(gesture: &Gesture) -> Result<Vec<Pos<Meters>>, Refused> {
    let bounds = gesture.bounds();
    if gesture.points.len() < 2 || bounds.size.width < 1.0 || bounds.size.height < 1.0 {
        return Err(Refused::because("Drag a box at least a metre across"));
    }
    Ok(gesture.outline())
}

/// How wide the box round `border` is, to tell the innermost of regions that hold a point.
fn span(border: &[Pos<Meters>]) -> f64 {
    let Size { width, height, .. } = Rect::from_points(border.iter().copied()).size;
    width * height
}

/// Where a spot dragged is aimed from its point, none for one clicked.
fn aimed(gesture: &Gesture) -> Option<Offset<Meters>> {
    let [from, to] = gesture.points.as_slice() else {
        return None;
    };
    (from.distance_to(*to) > 0.25).then(|| *to - *from)
}

/// The yaw that turns a model's front, which faces south unturned, along `toward`.
fn model_yaw(toward: Offset<Meters>) -> Degrees {
    Degrees(((-toward.x).atan2(toward.y).to_degrees() as f32).rem_euclid(360.0))
}

/// The facing of a body that looks along `toward`.
fn faced(toward: Offset<Meters>) -> Degrees {
    Degrees(Radians::of(toward).0.to_degrees().rem_euclid(360.0))
}

/// The module nearest `at` among those `spot` gives a spot for, within [`NEAR`] of it.
fn nearest(
    cx: &DrawCx,
    at: Pos<Meters>,
    spot: impl Fn(&AreaModule) -> Option<Pos<Meters>>,
) -> Option<String> {
    nearest_within(cx, at, NEAR, spot)
}

fn nearest_within(
    cx: &DrawCx,
    at: Pos<Meters>,
    within: f64,
    spot: impl Fn(&AreaModule) -> Option<Pos<Meters>>,
) -> Option<String> {
    cx.modules()
        .filter_map(|(pointer, module)| Some((pointer, spot(module)?.distance_to(at))))
        .filter(|(_, far)| *far <= within)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(pointer, _)| pointer.to_owned())
}

/// Takes away the stretch of every line `line` gives that lies under the gesture's stroke: a
/// line cut in two becomes two modules, and one cut at an end a shorter one.
fn cut_lines(
    cx: &DrawCx,
    gesture: &Gesture,
    line: impl Fn(&AreaModule) -> Option<Vec<Pos<Meters>>>,
    set: impl Fn(&mut AreaModule, Vec<Pos<Meters>>),
    none: &str,
) -> Laid {
    let (Some(&from), Some(&to)) = (gesture.points.first(), gesture.points.last()) else {
        return Err(nothing());
    };
    let mut changes = Vec::new();
    for (pointer, module) in cx.modules() {
        let Some(points) = line(module) else {
            continue;
        };
        let near = |at: Pos<Meters>| enclose::distance_to_line(&points, at) <= NEAR;
        if !near(from) && !near(to) {
            continue;
        }
        let (a, b) = (enclose::along(&points, from), enclose::along(&points, to));
        let (a, b) = (a.min(b), a.max(b));
        let kept = enclose::without(&points, a - CUT_SLACK, b + CUT_SLACK);
        let mut kept = kept.into_iter();
        match kept.next() {
            None => changes.push(DrawnChange::Remove(pointer.to_owned())),
            Some(first) => {
                let mut shorter = module.clone();
                set(&mut shorter, first);
                changes.push(DrawnChange::Set(pointer.to_owned(), shorter));
            }
        }
        for rest in kept {
            let mut other = module.clone();
            set(&mut other, rest);
            changes.push(DrawnChange::Add(other));
        }
    }
    if changes.is_empty() {
        Err(Refused::because(none))
    } else {
        Ok(changes)
    }
}

/// How far past either end of a stroke a cut takes, so a click takes a stretch away.
const CUT_SLACK: f64 = 1.0;

/// Where a point of a building's lattice lies nearest `local`, its own metres.
pub(super) fn lattice_at(local: DVec2) -> Lattice {
    Lattice(
        (local.x / Lattice::STEP.0).round() as i32,
        (local.y / Lattice::STEP.0).round() as i32,
    )
}

/// Whether the blueprint at `path` is the one at `inside` or places it, at any depth.
fn places(content: &Content, path: &str, inside: &str) -> bool {
    let mut seen = HashSet::new();
    let mut open = vec![path.to_owned()];
    while let Some(path) = open.pop() {
        if path == inside {
            return true;
        }
        if !seen.insert(path.clone()) {
            continue;
        }
        let Some(def) = content
            .by_path::<BlueprintDef>(&path)
            .and_then(|id| content.table::<BlueprintDef>().get(id))
        else {
            continue;
        };
        scene::walk(&def.scene, &mut |_, node, _| {
            if let Some(AreaModule::Blueprint(placed)) = node.as_module() {
                open.push(placed.blueprint.path(content).to_owned());
            }
        });
    }
    false
}
