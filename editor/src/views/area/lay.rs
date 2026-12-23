//! What a gesture of each kind lays: the scene changes it makes as one step, or why it lays
//! nothing.

use std::collections::{BTreeMap, HashSet};

use bevy::math::DVec2;
use engine::core::content::{Content, ContentFile, ContentScope, Over, table_of};
use engine::core::ground::Hollow;
use engine::core::math::{Offset, Pos, Rect, Size};
use engine::core::script::{ScriptId, ScriptModule};
use engine::core::units::{Degrees, Meters, Radians, Storey};
use engine::systems::area::group::{GroupCopy, GroupDef, GroupId};
use engine::systems::area::prop::{PropId, PropStance};
use engine::systems::area::scene;
use engine::systems::area::{
    AreaDef, AreaModule, AreaPlace, FogShafts, Life, LifeKind, LifeShare, PlaceFog, ShowsName,
    Thing,
};
use engine::systems::build::{
    Building, BuildingId, BuildingOpening, BuildingStairs, Floor, FloorId, Lattice, MadeOf,
    RisesTo, StepsOf, WallId, WallRun, clear_of_wall, climb_lead,
};
use engine::systems::interact::ThingUse;
use engine::systems::liquid::LiquidId;
use engine::systems::way::{Way, WayId};

use super::draw::{DrawCx, DrawShape, Drawn, DrawnChange, Gesture, Refused, box_outline};
use super::enclose::{self, Enclosure};
use super::kinds::{Kind, PlainKind};
use super::pour::{Pour, RiverBed, runs_off};

type Laid = Result<Vec<DrawnChange>, Refused>;

/// How near the pointer a thing lies to be the one a gesture means, in metres.
const NEAR: f64 = 1.5;

pub fn prop(prop: PropId, gesture: &Gesture, cx: &DrawCx) -> Laid {
    let at = first(gesture)?;
    if gesture.take_away {
        return nearest(cx, at, |module| match module {
            AreaModule::Thing(thing) if thing.prop == Some(prop) => Some(thing.at),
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
    Ok(vec![DrawnChange::Add(AreaModule::Thing(Thing {
        turn: aimed(gesture).map_or(cx.turn, model_yaw),
        scale,
        storey: gesture.storey,
        ..Thing::of(prop, at)
    }))])
}

/// A door or a window: set in the wall of a building under the pointer, in the side of the
/// room nearest it, or slid along that wall to where a drag ends.
pub fn opening(prop: PropId, gesture: &Gesture, cx: &DrawCx) -> Laid {
    let at = *gesture.points.last().ok_or_else(nothing)?;
    let (pointer, mut building, on) =
        enclose::on_wall(cx, at, gesture.storey).ok_or_else(|| {
            Refused::because("A door or a window is set in a building's wall: none stands here")
        })?;
    let storey = &mut building.storeys[gesture.storey.index()];
    if gesture.take_away {
        let set = storey
            .openings
            .iter()
            .position(|opening| {
                let off = Lattice(opening.at.0 - on.0, opening.at.1 - on.1);
                (off.0 == 0 || off.1 == 0) && off.meters().length() <= NEAR
            })
            .ok_or_else(|| Refused::because("No door or window is set here to take away"))?;
        storey.openings.remove(set);
    } else {
        storey.openings.push(BuildingOpening {
            at: on,
            prop: Some(prop),
            up: Meters(0.0),
            passes: None,
            when: None,
        });
    }
    Ok(vec![DrawnChange::Set(
        pointer,
        AreaModule::Building(building),
    )])
}

pub fn group(group: GroupId, gesture: &Gesture, cx: &DrawCx) -> Laid {
    let at = first(gesture)?;
    if gesture.take_away {
        return nearest(cx, at, |module| match module {
            AreaModule::Group(placed) if placed.based_on == group => Some(placed.at),
            _ => None,
        })
        .map(|pointer| vec![DrawnChange::Remove(pointer)])
        .ok_or_else(|| Refused::because("None of these is placed here to take away"));
    }
    if let Some(laid) = cx.reader.path_of(group)
        && places(cx.content, laid, cx.bundle)
    {
        return Err(Refused::because(
            "A saved group can't hold itself: this one is, or has a copy of, the group drawn in",
        ));
    }
    Ok(vec![DrawnChange::Add(AreaModule::Group(GroupCopy {
        name: None,
        based_on: group,
        at,
        turn: aimed(gesture).map_or(cx.turn, model_yaw),
        own: BTreeMap::new(),
    }))])
}

/// What lives somewhere: one where a click puts it, or as many as the wheel says within a box or
/// an outline.
pub fn life(what: LifeKind, gesture: &Gesture, cx: &DrawCx) -> Laid {
    let at = first(gesture)?;
    if gesture.take_away {
        return nearest_within(cx, at, f64::MAX, |module| {
            let AreaModule::Life(life) = module else {
                return None;
            };
            life.shares().find(|(_, share)| share.what == what)?;
            match life.at {
                Some(stands) => (stands.distance_to(at) <= NEAR).then_some(stands),
                None => engine::core::geometry::inside_outline(&life.outline, at).then_some(at),
            }
        })
        .map(|pointer| vec![DrawnChange::Remove(pointer)])
        .ok_or_else(|| Refused::because("Nobody of this kind lives here to take away"));
    }
    let who = vec![LifeShare {
        what,
        share: 1,
        when: None,
    }];
    let harvested = matches!(what, LifeKind::Prop(_));
    let life = if gesture.shape == DrawShape::Patch {
        let outline = patch_of(gesture)?;
        let count = Kind::Life(what)
            .amount()
            .map_or(1.0, |amount| amount.at(gesture.amount)) as u32;
        let middle = gesture.bounds().center();
        Life {
            who,
            outline,
            count: Some(count),
            on_water: harvested && cx.area.lying_at(middle).is_some(),
            ..Life::default()
        }
    } else {
        Life {
            who,
            at: Some(at),
            storey: gesture.storey,
            facing: match what {
                LifeKind::Npc(_) => aimed(gesture).map_or(cx.turn, faced),
                LifeKind::Prop(_) => Degrees::default(),
            },
            on_water: harvested && cx.area.lying_at(at).is_some(),
            ..Life::default()
        }
    };
    Ok(vec![DrawnChange::Add(AreaModule::Life(life))])
}

/// The level a body laid in `hollow` stands at, `over` metres above the ground at its point: to
/// the quarter metre, and no higher than the hollow's rim.
pub fn body_level(hollow: &Hollow, over: f64) -> Meters {
    let asked = ((hollow.ground.0 + over) * 4.0).round() / 4.0;
    Meters(hollow.rim().map_or(asked, |rim| asked.min(rim.0)))
}

/// A liquid: a click fills the hollow under the pointer, a drag cuts a river. With Ctrl a click
/// takes away the liquid under the pointer with all it is joined to, and a drag all the liquid in
/// the box.
pub fn liquid(liquid: LiquidId, gesture: &Gesture, cx: &DrawCx) -> Laid {
    let at = first(gesture)?;
    if table_of(cx.bundle) != Some(AreaDef::TABLE) {
        return Err(Refused::because(
            "A saved group has no ground for liquid to lie on: lay it in an area",
        ));
    }
    let pour = |pour: Pour, points: Vec<Pos<Meters>>| Ok(vec![DrawnChange::Pour(pour, points)]);
    if gesture.take_away {
        if gesture.shape == DrawShape::Patch {
            return match cx.area.lying_at(at) {
                Some(_) => pour(Pour::Drain, vec![at]),
                None => Err(Refused::because("No liquid lies here to take away")),
            };
        }
        let dry = Rect::from_points(gesture.points.iter().copied());
        if dry.size.width < 1.0 || dry.size.height < 1.0 {
            return Err(Refused::because(
                "Drag a box at least a metre across to dry it",
            ));
        }
        return pour(Pour::Dry, box_outline(dry));
    }
    let over = Kind::Liquid(liquid)
        .amount()
        .map_or(1.0, |amount| amount.at(gesture.amount));
    match gesture.shape {
        DrawShape::Patch => {
            if let Some(lying) = cx.area.lying_at(at) {
                return Err(Refused::because(format!(
                    "Liquid already stands here, {:.2} m deep: Ctrl takes it away",
                    lying.depth.0
                )));
            }
            let Some(hollow) = cx.hollow else {
                return Ok(Vec::new());
            };
            let level = body_level(hollow, over);
            let within = hollow.within(level).ok_or_else(|| runs_off(hollow.falls))?;
            pour(
                Pour::Body {
                    liquid,
                    level,
                    within,
                },
                vec![at],
            )
        }
        _ => {
            let points = enclose::thinned(&gesture.points, PATH_STEP);
            if points.len() < 2 {
                return Err(Refused::because("Drag farther to draw a river"));
            }
            let bed = RiverBed {
                width: Meters(over * 2.0),
                depth: Meters(0.5),
                bank: Meters(2.0),
                deepest: Meters(4.0),
            };
            pour(Pour::River { liquid, bed }, points)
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
        name: None,
        way,
        points,
        width: (wider != 0.0).then(|| Meters((def.width.0 + wider).max(0.5))),
        storeys: [Storey::GROUND; 2],
        left_out: Vec::new(),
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
        name: None,
        wall,
        points,
        left_out: Vec::new(),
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
                building
                    .lay_floor(storey, room, Some(floor))
                    .map_err(Refused::because)?;
                return Ok(vec![DrawnChange::Set(
                    pointer,
                    AreaModule::Building(*building),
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
        name: None,
        floor,
        outline,
        height: Meters(((ground + over) * 4.0).round() / 4.0),
        storey: gesture.storey,
        left_out: Vec::new(),
    }))])
}

/// A house: a box of the kind's walls, a floor, a roof, the kind's door on the side that
/// faces the nearest way, turned on by the turn key, and its stairs between the storeys.
pub fn building(kind: BuildingId, gesture: &Gesture, cx: &DrawCx) -> Laid {
    let at = first(gesture)?;
    if gesture.take_away {
        return enclose::building_at(cx, at)
            .filter(|(_, building)| building.building == kind)
            .map(|(pointer, _)| vec![DrawnChange::Remove(pointer)])
            .ok_or_else(|| Refused::because("No building of this kind stands here"));
    }
    let (corner, across, turn) = house_box(gesture, cx);
    let steps = |meters: f64| (meters / Lattice::STEP.0).round() as i32;
    let size = Lattice(steps(across.width), steps(across.height));
    let def = cx.def(kind).ok_or_else(unloaded)?;
    let storeys = Kind::Building(kind)
        .amount()
        .map_or(1.0, |amount| amount.at(gesture.amount)) as usize;
    let stand = flight_stand(cx, kind).ok_or_else(unloaded)?;
    let least = LEAST_ROOM.max(flight_run(cx, kind, storeys).map_or(0, |run| run + 2 * stand));
    if size.0.max(size.1) < least || size.0.min(size.1) < LEAST_ROOM {
        return Err(Refused::because(format!(
            "{} is {:.1} m by {:.1} m at the least",
            Kind::Building(kind).name(cx.reader),
            f64::from(least) * Lattice::STEP.0,
            f64::from(LEAST_ROOM) * Lattice::STEP.0
        )));
    }
    let half = Lattice(size.0 / 2, size.1 / 2).meters();
    let middle = corner + turn.rotate(Offset::new(half.x, half.y));
    let mut house = Building {
        turn,
        ..Building::boxed(kind, middle, size, storeys)
    };
    let [low, _, high, _] = house.rooms(0)[0][..] else {
        return Err(unloaded());
    };
    let sides = [
        Lattice(0, low.1),
        Lattice(high.0, 0),
        Lattice(0, high.1),
        Lattice(low.0, 0),
    ];
    let facing = (0..4usize)
        .min_by(|a, b| {
            let off = |side: &usize| {
                let middle = house.place(sides[*side].meters());
                enclose::nearest_way(cx, middle).unwrap_or(f64::MAX)
            };
            off(a).total_cmp(&off(b))
        })
        .filter(|side| enclose::nearest_way(cx, house.place(sides[*side].meters())).is_some())
        .unwrap_or(2);
    let turned = (cx.turn.0 / TURN_A_SIDE).round() as i32;
    let door = (facing as i32 + turned).rem_euclid(4) as usize;
    house.storeys[0].openings.push(BuildingOpening {
        at: sides[door],
        prop: None,
        up: Meters(0.0),
        passes: None,
        when: None,
    });
    if def.stairs.is_some() {
        let long_east = size.0 >= size.1;
        for (storey, held) in house.storeys.iter_mut().enumerate().take(storeys - 1) {
            let near = storey % 2 == 0;
            let (foot, rises) = match (long_east, near) {
                (true, true) => (Lattice(low.0 + stand, low.1 + 2), RisesTo::East),
                (true, false) => (Lattice(high.0 - stand, high.1 - 2), RisesTo::West),
                (false, true) => (Lattice(low.0 + 2, low.1 + stand), RisesTo::South),
                (false, false) => (Lattice(high.0 - 2, high.1 - stand), RisesTo::North),
            };
            held.stairs.push(BuildingStairs {
                at: foot,
                rises,
                steps: None,
            });
        }
    }
    Ok(vec![DrawnChange::Add(AreaModule::Building(house))])
}

/// The fewest steps of the lattice a room is across.
const LEAST_ROOM: i32 = 4;

/// How far the turn key turns a house's door to the next side.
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
        if ((other.turn.0 - yaw.0).rem_euclid(90.0))
            .min(90.0 - (other.turn.0 - yaw.0).rem_euclid(90.0))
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
/// climb, and off the thickest of the kind's walls.
fn flight_stand(cx: &DrawCx, kind: BuildingId) -> Option<i32> {
    let def = cx.def(kind)?;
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

/// How many steps of the lattice the kind's stairs run between two storeys, when a building
/// of `storeys` storeys has one.
fn flight_run(cx: &DrawCx, kind: BuildingId, storeys: usize) -> Option<i32> {
    let def = cx.def(kind)?;
    let stairs = def.stairs.as_ref().filter(|_| storeys > 1)?;
    let high = cx.def(*def.walls.first()?)?.height.0;
    let (_, run) = StepsOf::flight_of(stairs.rise?, stairs.going?, high);
    Some((run / Lattice::STEP.0).ceil() as i32)
}

/// Steps standing by themselves: from their foot to their top, up to the storey over the one
/// worked on where a floor of it lies at their top.
pub fn steps(way: WayId, gesture: &Gesture, cx: &DrawCx) -> Laid {
    let foot = first(gesture)?;
    if gesture.take_away {
        return nearest(cx, foot, |module| match module {
            AreaModule::Way(laid) if laid.way == way => laid.points.first().copied(),
            _ => None,
        })
        .map(|pointer| vec![DrawnChange::Remove(pointer)])
        .ok_or_else(|| Refused::because("No steps of this kind have their foot here"));
    }
    let def = cx.def(way).ok_or_else(unloaded)?;
    let steps = def.steps.as_ref().ok_or_else(unloaded)?;
    let top = *gesture.points.last().ok_or_else(nothing)?;
    if foot.distance_to(top) < 0.25 {
        if steps.climbed.is_none() {
            return Err(Refused::because(
                "Stairs are walked: drag from their foot to their top",
            ));
        }
        return ladder(way, foot, gesture.storey, cx);
    }
    let above = Storey(gesture.storey.0 + 1);
    let floored = cx.modules().any(|(_, module)| match module {
        AreaModule::Floor(floor) => {
            floor.storey == above && engine::core::geometry::inside_outline(&floor.outline, top)
        }
        _ => false,
    });
    if let (MadeOf::Material(_), Some(rise), None) = (&steps.made_of, steps.rise, &steps.climbed)
        && !floored
    {
        let height = |at: Pos<Meters>| cx.area.height_at(at, gesture.storey).0;
        if height(top) - height(foot) < rise.0 {
            return Err(Refused::because(
                "Stairs lead up: end their top on a floor of the storey above, or on higher ground",
            ));
        }
    }
    let to = if floored { above } else { gesture.storey };
    Ok(flight(way, [foot, top], [gesture.storey, to]))
}

/// Steps of the kind `way` from the first of `points` to the last, on the storeys `storeys`.
fn flight(way: WayId, points: [Pos<Meters>; 2], storeys: [Storey; 2]) -> Vec<DrawnChange> {
    vec![DrawnChange::Add(AreaModule::Way(Way {
        name: None,
        way,
        points: points.to_vec(),
        width: None,
        storeys,
        left_out: Vec::new(),
    }))]
}

/// Steps that are climbed, stood by a click on a wall: from the ground on the pointer's side of the wall
/// nearest it, over the wall, to the highest floor that lies on the far side.
fn ladder(way: WayId, at: Pos<Meters>, storey: Storey, cx: &DrawCx) -> Laid {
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
                for room in enclose::outlines(building, Storey::GROUND) {
                    walls.extend(closed_sides(&room));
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
    let to = floored.unwrap_or(storey).max(storey);
    Ok(flight(way, [foot, top], [storey, to]))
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

/// A name no place of the scene goes by yet, beginning with `name`.
fn unused_name(cx: &DrawCx, name: &str) -> String {
    let taken: HashSet<&str> = cx
        .modules()
        .filter_map(|(_, module)| module.name())
        .collect();
    std::iter::once(name.to_owned())
        .chain((2..).map(|nth| format!("{name} {nth}")))
        .find(|name| !taken.contains(name.as_str()))
        .unwrap_or_default()
}

/// A bank of light fog.
const LIGHT_FOG: PlaceFog = PlaceFog {
    sight: Meters(600.0),
    depth: Meters(40.0),
    edge: Meters(20.0),
    moist_closer: 0.5,
    rain_closer: 0.2,
    shafts: FogShafts {
        dry: 0.006,
        moist: 0.04,
    },
    glow: None,
    when: None,
};

pub fn plain(plain: PlainKind, gesture: &Gesture, cx: &DrawCx) -> Laid {
    let at = first(gesture)?;
    if gesture.take_away {
        let lays = |module: &AreaModule| match (plain, module) {
            (PlainKind::Place, AreaModule::Place(place)) => place.fog.is_none(),
            (PlainKind::Fog, AreaModule::Place(place)) => place.fog.is_some(),
            (PlainKind::Spot, AreaModule::Thing(thing)) => thing.prop.is_none(),
            _ => false,
        };
        return cx
            .modules()
            .filter(|(_, module)| lays(module))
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
        PlainKind::Place => AreaModule::Place(AreaPlace {
            name: Some(unused_name(cx, "Place")),
            shows_name: Some(ShowsName::Border),
            outlines: vec![patch_of(gesture)?],
            ..AreaPlace::default()
        }),
        PlainKind::Fog => AreaModule::Place(AreaPlace {
            outlines: vec![patch_of(gesture)?],
            fog: Some(LIGHT_FOG),
            ..AreaPlace::default()
        }),
        PlainKind::Spot => {
            let scope = ContentScope::of(cx.content);
            AreaModule::Thing(Thing {
                name: None,
                prop: None,
                at,
                turn: aimed(gesture).map_or(cx.turn, model_yaw),
                scale: 1.0,
                storey: gesture.storey,
                lift: Meters(0.0),
                light: None,
                when: None,
                used: Some(Over::whole(&scope, &ThingUse::default())),
                scripts: Vec::new(),
            })
        }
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

/// Whether the saved group at `path` is the one at `inside` or has a copy of it, at any depth.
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
            .by_path::<GroupDef>(&path)
            .and_then(|id| content.table::<GroupDef>().get(id))
        else {
            continue;
        };
        scene::walk(&def.children, &mut |_, node, _| {
            if let Some(AreaModule::Group(placed)) = node.as_module() {
                open.push(placed.based_on.path(content).to_owned());
            }
        });
    }
    false
}
