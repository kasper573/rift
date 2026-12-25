//! What a gesture of each tool lays: the changes it makes as one step with what they come to in
//! words, or why it lays nothing.

use std::collections::{BTreeMap, HashSet};

use bevy::math::DVec2;
use engine::core::content::{Content, ContentFile, ContentScope, Over, Said, numbered, table_of};
use engine::core::ground::Hollow;
use engine::core::math::{Offset, Pos, Rect, Size};
use engine::core::units::{Degrees, MeterSize, Meters, Radians, Storey};
use engine::systems::area::group::{GroupCopy, GroupDef, GroupId};
use engine::systems::area::prop::{PropId, PropStance, Scatter};
use engine::systems::area::scene::{self, SceneGroup, SceneNode};
use engine::systems::area::{
    AreaDef, AreaModule, AreaPlace, FogShafts, Life, LifeKind, LifeShare, PlaceFog, ShowsName,
    Thing,
};
use engine::systems::build::{
    Building, BuildingId, BuildingOpening, BuildingPartition, BuildingStairs, Floor, FloorId,
    Lattice, MadeOf, RisesTo, StepsOf, WallId, WallRun, clear_of_wall, climb_lead,
};
use engine::systems::interact::ThingUse;
use engine::systems::liquid::LiquidId;
use engine::systems::way::{Way, WayId};

use super::area_places::Heading;
use super::copy_card::NamedPart;
use super::draw::{DrawCx, DrawnChange, Gesture, Laid, Lays, Refused, box_outline};
use super::enclose::{self, Cut, Enclosure};
use super::kinds::{self, GroupCard, Kind, PlaceCard, ThingCard};
use super::pour::{Pour, RiverBed, runs_off};
use super::{building_ground, nodes, reuse, scene_tree, shapes, warps};

/// How near the pointer a thing lies to be the one a gesture means, in metres.
const NEAR: f64 = 1.5;

/// How long the wall or the way a click lays is.
pub const CLICK_LENGTH: Meters = Meters(4.0);
/// How wide and deep the floor, place, scatter or room a click lays outside a room is.
pub const CLICK_BOX: Meters = Meters(4.0);
/// How wide and deep the building a click lays is, where its stairs take no more.
pub const CLICK_HOUSE: (Meters, Meters) = (Meters(12.0), Meters(16.0));
/// How wide a river a drag lays is at first.
pub const RIVER_WIDTH: Meters = Meters(2.0);

/// What `gesture` with the card of `kind` in hand lays.
pub fn of(kind: &Kind, gesture: &Gesture, cx: &DrawCx) -> Laid {
    let lays = by_its_tool(kind, gesture, cx)?;
    building_ground::refuse_held(&lays.changes, cx)?;
    Ok(lays)
}

fn by_its_tool(kind: &Kind, gesture: &Gesture, cx: &DrawCx) -> Laid {
    match kind {
        Kind::Thing(ThingCard::Prop(prop)) => thing(Some(*prop), kind, gesture, cx),
        Kind::Thing(ThingCard::Spot) => thing(None, kind, gesture, cx),
        Kind::Thing(ThingCard::Opening(prop)) => opening(*prop, kind, gesture, cx),
        Kind::Life(what) => life(*what, kind, gesture, cx),
        Kind::Wall(wall) => self::wall(*wall, kind, gesture, cx),
        Kind::Way(way) => self::way(*way, kind, gesture, cx),
        Kind::Floor(floor) => self::floor(*floor, kind, gesture, cx),
        Kind::Building(building) => self::building(*building, kind, gesture, cx),
        Kind::Place(card) => place(Laying::Place(*card), kind, gesture, cx),
        Kind::Scatter => place(Laying::Scatter, kind, gesture, cx),
        Kind::Group(GroupCard::Saved { group, outlined }) => {
            copy(*group, *outlined, kind, gesture, cx)
        }
        Kind::Group(GroupCard::Door) => warps::door(gesture, cx),
        Kind::Group(card) => plain_group(card, kind, gesture, cx),
        Kind::Liquid(liquid) => self::liquid(*liquid, kind, gesture, cx),
        Kind::Terrain(_) | Kind::Shape => Ok(Lays::of(Vec::new(), String::new())),
    }
}

/// The size a click of the card of `kind` lays, for what has an extent: what was set on the
/// card, else what its kind lays.
pub fn click_lays(kind: &Kind, cx: &DrawCx) -> Option<Size<Meters>> {
    if !kind.has_extent() {
        return None;
    }
    Some(cx.card.click_lays.unwrap_or(match kind {
        Kind::Wall(_) | Kind::Way(_) => Size::new(CLICK_LENGTH.0, 0.0),
        Kind::Building(building) => house_size(cx, *building),
        Kind::Group(GroupCard::Door) => Size::new(warps::DOOR_PLACE.0.0, warps::DOOR_PLACE.1.0),
        _ => Size::new(CLICK_BOX.0, CLICK_BOX.0),
    }))
}

/// What the card of `kind` lays before a gesture says where: the fields the next one has, plain,
/// as the panel shows them to be set. None for a card that lays no node of its own.
pub fn plain(kind: &Kind, content: &Content) -> Option<AreaModule> {
    let nowhere = Pos::new(0.0, 0.0);
    Some(match kind {
        Kind::Thing(ThingCard::Prop(prop)) => AreaModule::Thing(Thing::of(*prop, nowhere)),
        Kind::Thing(ThingCard::Spot) => AreaModule::Thing(spot(content, nowhere)),
        Kind::Life(what) => AreaModule::Life(Life {
            who: vec![LifeShare {
                what: *what,
                share: 1,
                when: None,
            }],
            ..Life::default()
        }),
        Kind::Wall(wall) => AreaModule::Wall(WallRun {
            name: None,
            wall: *wall,
            points: Vec::new(),
            left_out: Vec::new(),
        }),
        Kind::Way(way) => AreaModule::Way(Way {
            name: None,
            way: *way,
            points: Vec::new(),
            width: None,
            storeys: [Storey::GROUND; 2],
            left_out: Vec::new(),
        }),
        Kind::Floor(floor) => AreaModule::Floor(Floor {
            name: None,
            floor: *floor,
            outline: Vec::new(),
            height: Meters(0.0),
            storey: Storey::GROUND,
            left_out: Vec::new(),
        }),
        Kind::Place(card) => AreaModule::Place(match card {
            PlaceCard::Name => AreaPlace {
                name: Some(String::new()),
                shows_name: Some(ShowsName::Border),
                ..AreaPlace::default()
            },
            PlaceCard::Safe => AreaPlace {
                safe: true,
                ..AreaPlace::default()
            },
            PlaceCard::Fog => AreaPlace {
                fog: Some(LIGHT_FOG),
                ..AreaPlace::default()
            },
            PlaceCard::Trigger => AreaPlace {
                does: vec![Heading::Enters.trigger()],
                ..AreaPlace::default()
            },
            PlaceCard::Sound => AreaPlace::default(),
        }),
        Kind::Scatter => AreaModule::Place(AreaPlace {
            scatter: Some(Scatter {
                props: Vec::new(),
                per_square_meter: 0.5,
                size: Default::default(),
                wading: None,
                seed: 0,
            }),
            ..AreaPlace::default()
        }),
        Kind::Group(GroupCard::Saved { group, .. }) => AreaModule::Group(GroupCopy {
            name: None,
            based_on: *group,
            at: nowhere,
            turn: Degrees(0.0),
            own: BTreeMap::new(),
        }),
        Kind::Thing(ThingCard::Opening(_))
        | Kind::Building(_)
        | Kind::Group(_)
        | Kind::Terrain(_)
        | Kind::Liquid(_)
        | Kind::Shape => return None,
    })
}

/// What is missing of what the card of `kind` lays, which only its designer can say: the ghost
/// says it and a click lays nothing until it is set.
fn lacking(kind: &Kind, set: &AreaModule) -> Option<&'static str> {
    match (kind, set) {
        (Kind::Place(PlaceCard::Name), AreaModule::Place(place))
            if place
                .name
                .as_deref()
                .is_none_or(|name| name.trim().is_empty()) =>
        {
            Some("Say what it is called")
        }
        (Kind::Place(PlaceCard::Sound), AreaModule::Place(place)) if place.sounds.is_empty() => {
            Some("Say which sound")
        }
        (Kind::Scatter, AreaModule::Place(place))
            if place
                .scatter
                .as_ref()
                .is_none_or(|scatter| scatter.props.is_empty()) =>
        {
            Some("Say what is strewn")
        }
        _ => None,
    }
}

/// The fields set on the card of `kind`, plain where none were.
fn set_on(kind: &Kind, cx: &DrawCx) -> Result<AreaModule, Refused> {
    let plain = plain(kind, cx.content).ok_or_else(unloaded)?;
    let set = match &cx.card.next {
        Some(next) if next.kind() == plain.kind() => next.clone(),
        _ => plain,
    };
    match lacking(kind, &set) {
        Some(lacks) => Err(Refused::because(lacks)),
        None => Ok(set),
    }
}

/// What a gesture that takes the module at `pointer` away comes to.
fn takes(pointer: String, name: &str) -> Lays {
    Lays::one(DrawnChange::Remove(pointer), format!("takes away {name}"))
}

/// A spot to click at `at`: a thing with nothing to see, used with an empty title.
fn spot(content: &Content, at: Pos<Meters>) -> Thing {
    Thing {
        used: Some(Over::whole(
            &ContentScope::of(content),
            &ThingUse::default(),
        )),
        ..Thing::at(at)
    }
}

/// A thing: a click lays one, a drag lays one turned to face where it ends, and Ctrl takes the
/// one of its kind under the pointer.
fn thing(prop: Option<PropId>, kind: &Kind, gesture: &Gesture, cx: &DrawCx) -> Laid {
    let at = first(gesture)?;
    let name = cx.name(kind);
    if gesture.take_away {
        return nearest(cx, at, |module| match module {
            AreaModule::Thing(thing) if thing.prop == prop => Some(thing.at),
            _ => None,
        })
        .map(|pointer| takes(pointer, &name))
        .ok_or_else(|| Refused::because(format!("No {name} stands here to take away")));
    }
    let mut notes = Vec::new();
    if let Some(prop) = prop {
        let def = cx.def(prop).ok_or_else(unloaded)?;
        if def.stands == PropStance::Afloat && cx.area.lying_at(at).is_none() {
            return Err(Refused::because(format!(
                "{name} floats: it goes only where liquid lies"
            )));
        }
        let block = cx.area.lights_on_block(at);
        if def.light.is_some() && block.lights.len() >= block.most {
            notes.push(format!(
                "{} lights reach this spot, {} are drawn",
                block.lights.len() + 1,
                block.most
            ));
        }
    }
    let AreaModule::Thing(set) = set_on(kind, cx)? else {
        return Err(unloaded());
    };
    let scale = cx.amount(kind).unwrap_or(1.0) as f32;
    let says = if (scale - 1.0).abs() > 1e-3 {
        format!("{name}, {scale:.1} ×")
    } else {
        name
    };
    Ok(Lays {
        changes: vec![DrawnChange::Add(AreaModule::Thing(Thing {
            at,
            turn: aimed(gesture).map_or(cx.card.turn, model_yaw),
            scale,
            storey: gesture.storey,
            ..set
        }))],
        says,
        notes,
        name: None,
    })
}

/// A door or a window: set in the wall of a building under the pointer, where a click or the end
/// of a drag names it. Ctrl takes the one there, and the wall closes again.
fn opening(prop: PropId, kind: &Kind, gesture: &Gesture, cx: &DrawCx) -> Laid {
    let at = *gesture.points.last().ok_or_else(nothing)?;
    let name = cx.name(kind);
    let (pointer, mut building, on) = enclose::on_wall(cx, at, gesture.storey)
        .ok_or_else(|| Refused::because(format!("{name} needs a wall")))?;
    let storey = &mut building.storeys[gesture.storey.index()];
    let says = if gesture.take_away {
        let set = storey
            .openings
            .iter()
            .position(|opening| {
                let off = Lattice(opening.at.0 - on.0, opening.at.1 - on.1);
                (off.0 == 0 || off.1 == 0) && off.meters().length() <= NEAR
            })
            .ok_or_else(|| Refused::because("No door or window is set here to take away"))?;
        storey.openings.remove(set);
        format!("takes away {name}")
    } else {
        storey.openings.push(BuildingOpening {
            at: on,
            prop: Some(prop),
            up: Meters(0.0),
            passes: None,
            when: None,
        });
        name
    };
    Ok(Lays::one(
        DrawnChange::Set(pointer, AreaModule::Building(building)),
        says,
    ))
}

/// A copy of a saved group: a click lays one, a drag one turned to face where it ends, and Ctrl
/// takes the copy of it under the pointer. A drag of an `outlined` group draws the outline of its
/// one life or place in place of facing it.
fn copy(group: GroupId, outlined: bool, kind: &Kind, gesture: &Gesture, cx: &DrawCx) -> Laid {
    let at = first(gesture)?;
    let name = cx.name(kind);
    if gesture.take_away {
        return nearest(cx, at, |module| match module {
            AreaModule::Group(placed) if placed.based_on == group => Some(placed.at),
            _ => None,
        })
        .map(|pointer| takes(pointer, &name))
        .ok_or_else(|| Refused::because(format!("No {name} is placed here to take away")));
    }
    if let Some(laid) = cx.reader.path_of(group)
        && places(cx.content, laid, cx.bundle)
    {
        return Err(Refused::because(
            "A saved group can't hold itself: this one is, or has a copy of, the group drawn in",
        ));
    }
    let AreaModule::Group(set) = set_on(kind, cx)? else {
        return Err(unloaded());
    };
    if outlined && !gesture.is_click() {
        return drawn_copy(set, gesture, cx, name);
    }
    Ok(Lays::one(
        DrawnChange::Add(AreaModule::Group(GroupCopy {
            at,
            turn: aimed(gesture).map_or(cx.card.turn, model_yaw),
            ..set
        })),
        name,
    ))
}

/// A copy of a saved group that holds one life or one place, laid round the middle of the box
/// dragged, with the box as that one's outline: the copy says it as its own, by the part's name,
/// which the part is given in the group's file where it had none.
fn drawn_copy(set: GroupCopy, gesture: &Gesture, cx: &DrawCx, name: String) -> Laid {
    let outline = patch_of(gesture, cx)?;
    let bounds = gesture.bounds();
    let (at, turn) = (bounds.center(), cx.card.turn);
    let def = cx.group(set.based_on).ok_or_else(unloaded)?;
    let (pointer, part) = kinds::outlined_part(&def.children).ok_or_else(unloaded)?;
    let back = Degrees((360.0 - turn.0).rem_euclid(360.0));
    let own: Vec<Pos<Meters>> = (outline.iter())
        .map(|corner| Pos::origin() + back.rotate(*corner - at))
        .collect();
    let drawn = match part {
        AreaModule::Life(life) => {
            let counted =
                life.count.is_some() || life.per_square_km.is_some() || life.waves.is_some();
            AreaModule::Life(Life {
                at: None,
                outline: own,
                count: if counted { life.count } else { Some(1) },
                ..life.clone()
            })
        }
        AreaModule::Place(place) => {
            if place.fog.is_some() && turn.quarter_turns().is_none() {
                return Err(Refused::because("Fog takes boxes only"));
            }
            AreaModule::Place(AreaPlace {
                outlines: vec![own],
                ..place.clone()
            })
        }
        _ => return Err(unloaded()),
    };
    let scope = cx.reader.scope();
    let stated = part.fields(scope);
    let lower = engine::core::content::Laid {
        value: stated.clone(),
        ..Default::default()
    };
    let says = (part.lays()).own_after(
        &Default::default(),
        &lower,
        Some(&stated),
        &drawn.fields(scope),
    );
    let mut changes = Vec::new();
    let called = match part.name() {
        Some(called) => called.to_owned(),
        None => {
            let label = shapes::kind_label(part, cx.reader, cx.names);
            let taken: HashSet<String> = def.names().into_iter().map(str::to_owned).collect();
            let called = crate::rows::free_name(&label, &taken);
            changes.push(DrawnChange::NamePart(NamedPart {
                group: cx
                    .reader
                    .path_of(set.based_on)
                    .ok_or_else(unloaded)?
                    .to_owned(),
                part: pointer,
                name: called.clone(),
            }));
            called
        }
    };
    let mut copy = GroupCopy { at, turn, ..set };
    copy.own.insert(called, Said::Differs(says));
    changes.push(DrawnChange::Add(AreaModule::Group(copy)));
    Ok(Lays::of(
        changes,
        format!("{name} in {}", across(bounds.size)),
    ))
}

/// A group of an area, or what was copied, laid again as plain things round the pointer: a click
/// lays it, a drag lays it turned to face where the drag ends, and Ctrl takes the group of its
/// name under the pointer.
fn plain_group(card: &GroupCard, kind: &Kind, gesture: &Gesture, cx: &DrawCx) -> Laid {
    let at = first(gesture)?;
    let name = cx.name(kind);
    if gesture.take_away {
        let GroupCard::Of { name: held, .. } = card else {
            return Err(Refused::because("What was copied takes nothing away"));
        };
        return group_at(cx, at, held)
            .map(|pointer| takes(pointer, &name))
            .ok_or_else(|| Refused::because(format!("No group {name} lies here to take away")));
    }
    let (held, grouped) = match card {
        GroupCard::Of { area, name } => {
            let def = cx
                .reader
                .read_so_far::<AreaDef>(area)
                .ok_or_else(|| Refused::because("The area this group lies in doesn't load"))?
                .row;
            let group = named_group(&def.scene, name)
                .ok_or_else(|| Refused::because(format!("{name} is gone from its area")))?;
            (group.children().to_vec(), Some(name.clone()))
        }
        _ => (
            cx.copied
                .ok_or_else(|| Refused::because("Nothing is copied"))?
                .to_vec(),
            None,
        ),
    };
    if held.is_empty() {
        return Err(Refused::because(format!("{name} holds nothing to lay")));
    }
    let bounds = nodes::modules(&held)
        .iter()
        .filter_map(|module| shapes::bounds(&module.module, None))
        .reduce(|one, other| one.union(&other));
    let middle = bounds.map_or(Pos::new(0.0, 0.0), |bounds| bounds.center());
    let turn = aimed(gesture).map_or(cx.card.turn, model_yaw);
    let quarters = (turn.0 / 90.0).round() as i32;
    let mut taken = (cx.taken)();
    let mut laid: Vec<SceneNode> = held
        .into_iter()
        .map(|mut node| {
            reuse::shift_tree(&mut node, -middle.x, -middle.y);
            for _ in 0..quarters.rem_euclid(4) {
                turn_tree(&mut node);
            }
            reuse::shift_tree(&mut node, at.x, at.y);
            scene_tree::rename_objects(&mut node, &mut taken);
            node
        })
        .collect();
    let count = nodes::modules(&laid).len();
    if let Some(name) = grouped {
        let siblings =
            nodes::children_in(cx.scene.nodes(), cx.card.goes_into.as_deref().unwrap_or(""))
                .unwrap_or_default();
        laid = vec![SceneNode::Group(SceneGroup {
            name: Some(nodes::free_name(&name, siblings)),
            children: laid,
        })];
    }
    Ok(Lays::one(
        DrawnChange::AddNodes(laid),
        format!("{name}, {count} thing{}", ui::words::plural(count)),
    ))
}

/// The group named `name` among `nodes`, however deep.
fn named_group<'a>(nodes: &'a [SceneNode], name: &str) -> Option<&'a SceneNode> {
    let mut found = None;
    nodes::walk(nodes, &mut |_, node| {
        if found.is_none() && nodes::is_group(node) && node.name() == Some(name) {
            found = Some(node);
        }
    });
    found
}

/// The group of the scene laid as `name`, numbered or not, that holds something round `at`, by
/// where it is written.
fn group_at(cx: &DrawCx, at: Pos<Meters>, name: &str) -> Option<String> {
    let laid_as = |called: &str| numbered(called).map_or(called, |(base, _)| base) == name;
    let mut found = None;
    nodes::walk(cx.scene.nodes(), &mut |pointer, node| {
        if found.is_some() || !nodes::is_group(node) || !node.name().is_some_and(laid_as) {
            return;
        }
        let holds = nodes::modules(node.children()).iter().any(|module| {
            shapes::bounds(&module.module, None)
                .is_some_and(|bounds| bounds.inflate(NEAR, NEAR).contains(at))
        });
        if holds {
            found = Some(pointer.to_owned());
        }
    });
    found
}

/// Turns every module under `node` a quarter turn round the point they were moved to lie round.
fn turn_tree(node: &mut SceneNode) {
    match node {
        SceneNode::Group(group) => group.children.iter_mut().for_each(turn_tree),
        SceneNode::Module(module) => {
            module.land(|at| Pos::new(-at.y, at.x));
            shapes::turn(module, true);
        }
    }
}

/// What lives somewhere: a click lays one who stands here, facing the designer, and a drag as
/// many as the card counts in the box. Shift joins the box to the ground those of its kind live
/// on, and Ctrl takes the one who stands there, or the box from their ground.
fn life(what: LifeKind, kind: &Kind, gesture: &Gesture, cx: &DrawCx) -> Laid {
    let at = first(gesture)?;
    let name = cx.name(kind);
    let lives = |module: &AreaModule| match module {
        AreaModule::Life(life) => life.shares().any(|(_, share)| share.what == what),
        _ => false,
    };
    if gesture.is_click() && gesture.take_away {
        return nearest(cx, at, |module| match module {
            AreaModule::Life(life) if lives(module) => life.at,
            _ => None,
        })
        .map(|pointer| takes(pointer, &name))
        .ok_or_else(|| {
            Refused::because(format!(
                "No {name} stands here: drag a box to take ground from theirs"
            ))
        });
    }
    if gesture.adds || gesture.take_away {
        let piece = patch_of(gesture, cx)?;
        let grounds: Vec<(&str, &Life)> = cx
            .modules()
            .filter(|(_, module)| lives(module))
            .filter_map(|(pointer, module)| match module {
                AreaModule::Life(life) if !life.outline.is_empty() => Some((pointer, life)),
                _ => None,
            })
            .collect();
        if grounds.is_empty() {
            return Err(Refused::because(if gesture.adds {
                "Nothing to add to"
            } else {
                "Nothing to take from"
            }));
        }
        for (pointer, life) in grounds {
            if gesture.adds {
                let Some(outline) = enclose::joined(&life.outline, &piece) else {
                    continue;
                };
                let joined = Life {
                    outline,
                    ..life.clone()
                };
                return Ok(Lays::one(
                    DrawnChange::Set(pointer.to_owned(), AreaModule::Life(joined)),
                    format!("adds to {name}"),
                ));
            }
            match enclose::cut(&life.outline, &piece) {
                Cut::Untouched => continue,
                Cut::All => return Ok(takes(pointer.to_owned(), &name)),
                Cut::Hole => return Err(Refused::because(WOULD_LEAVE_A_HOLE)),
                Cut::Kept(left) => {
                    let [outline] = <[Vec<Pos<Meters>>; 1]>::try_from(left)
                        .map_err(|_| Refused::because("Would split their ground in two"))?;
                    let cut = Life {
                        outline,
                        ..life.clone()
                    };
                    return Ok(Lays::one(
                        DrawnChange::Set(pointer.to_owned(), AreaModule::Life(cut)),
                        format!("takes ground from {name}"),
                    ));
                }
            }
        }
        return Err(Refused::because(if gesture.adds {
            "Doesn't touch their ground"
        } else {
            "None of their ground lies in the box"
        }));
    }
    let AreaModule::Life(set) = set_on(kind, cx)? else {
        return Err(unloaded());
    };
    let harvested = matches!(what, LifeKind::Prop(_));
    if gesture.is_click() {
        if !harvested && let Some(slope) = cx.area.too_steep_at(at) {
            return Err(Refused::because(format!(
                "Too steep to stand on here ({:.0}°)",
                slope.0
            )));
        }
        if let LifeKind::Npc(npc) = &what
            && cx.modules().any(|(_, module)| {
                matches!(module, AreaModule::Life(life)
                    if super::shapes::standing(life).is_some_and(|(lives, _)| lives == *npc))
            })
        {
            return Err(Refused::because(format!(
                "{name} already lives in this area: drag a box for more of them"
            )));
        }
        let facing = match what {
            LifeKind::Npc(_) => Degrees(
                (faced(Offset::new(-gesture.across.y, gesture.across.x)).0 + cx.card.turn.0)
                    .rem_euclid(360.0),
            ),
            LifeKind::Prop(_) => Degrees::default(),
        };
        return Ok(Lays::one(
            DrawnChange::Add(AreaModule::Life(Life {
                at: Some(at),
                storey: gesture.storey,
                facing,
                on_water: set.on_water || harvested && cx.area.lying_at(at).is_some(),
                outline: Vec::new(),
                count: None,
                ..set
            })),
            name,
        ));
    }
    let outline = patch_of(gesture, cx)?;
    let count = cx.amount(kind).map(|count| count as u32);
    let bounds = gesture.bounds();
    let brings = match (&set.waves, count) {
        (Some(waves), _) => format!(
            "{name}, {}",
            ui::words::counted(waves.rounds.len(), "round")
        ),
        (None, count) => format!("{name} × {}", count.unwrap_or(1)),
    };
    Ok(Lays::one(
        DrawnChange::Add(AreaModule::Life(Life {
            at: None,
            outline,
            count: count.filter(|_| set.per_square_km.is_none()),
            on_water: set.on_water || harvested && cx.area.lying_at(bounds.center()).is_some(),
            ..set
        })),
        format!("{brings} in {}", across(bounds.size)),
    ))
}

const WOULD_LEAVE_A_HOLE: &str = "Would leave a hole. Cut in from an edge";

/// A size as a label says it: 12 × 8 m.
fn across(size: Size<Meters>) -> String {
    format!(
        "{} × {} m",
        crate::forms::metres(size.width),
        crate::forms::metres(size.height)
    )
}

/// The level a body laid in `hollow` stands at, `over` metres above the ground at its point: to
/// the quarter metre, and no higher than the hollow's rim.
pub fn body_level(hollow: &Hollow, over: f64) -> Meters {
    let asked = ((hollow.ground.0 + over) * 4.0).round() / 4.0;
    Meters(hollow.rim().map_or(asked, |rim| asked.min(rim.0)))
}

/// A liquid: a click fills the hollow under the pointer up to the card's level, a drag lays a
/// river. With Ctrl a click empties the liquid under the pointer with all it is joined to, and a
/// drag dries a strip as wide as a river with its banks.
fn liquid(liquid: LiquidId, kind: &Kind, gesture: &Gesture, cx: &DrawCx) -> Laid {
    let at = first(gesture)?;
    let name = cx.name(kind);
    if table_of(cx.bundle) != Some(AreaDef::TABLE) {
        return Err(Refused::because(
            "A saved group has no ground for liquid to lie on: lay it in an area",
        ));
    }
    let pour = |pour: Pour, points: Vec<Pos<Meters>>, says: String| {
        Ok(Lays::one(DrawnChange::Pour(pour, points), says))
    };
    let deep = cx.amount(kind).unwrap_or(1.0);
    let width = cx
        .card
        .click_lays
        .map_or(RIVER_WIDTH.0, |size| size.width.max(0.5));
    if gesture.take_away {
        if gesture.is_click() {
            return match cx.area.lying_at(at) {
                Some(_) => pour(Pour::Drain, vec![at], "empties the liquid here".to_owned()),
                None => Err(Refused::because("No liquid lies here to take away")),
            };
        }
        let strip = enclose::swept_to_shore(&gesture.points, width / 2.0 + RIVER_BANK.0, &|at| {
            cx.area.lying_at(at).is_some()
        });
        if strip.len() < 3 {
            return Err(Refused::because("Drag farther to dry a strip"));
        }
        return pour(
            Pour::Dry,
            strip,
            format!(
                "dries a strip {} m wide and its banks",
                crate::forms::metres(width)
            ),
        );
    }
    if gesture.is_click() {
        if let Some(lying) = cx.area.lying_at(at) {
            return Err(Refused::because(format!(
                "Liquid already stands here, {:.2} m deep: Ctrl takes it away",
                lying.depth.0
            )));
        }
        let Some(hollow) = cx.hollow else {
            return Ok(Lays::of(Vec::new(), name));
        };
        let level = body_level(hollow, deep);
        let within = hollow.within(level).ok_or_else(|| runs_off(hollow.falls))?;
        return pour(
            Pour::Body {
                liquid,
                level,
                within,
            },
            vec![at],
            format!(
                "{name}, {} m deep here",
                crate::forms::metres(level.0 - hollow.ground.0)
            ),
        );
    }
    let points = enclose::thinned(&gesture.points, PATH_STEP);
    if points.len() < 2 {
        return Err(Refused::because("Drag farther to draw a river"));
    }
    let bed = RiverBed {
        width: Meters(width),
        depth: Meters(deep),
        bank: RIVER_BANK,
        deepest: Meters(deep.max(4.0)),
    };
    pour(
        Pour::River { liquid, bed },
        points,
        format!(
            "{name}, a river {} m wide and {} m deep",
            crate::forms::metres(width),
            crate::forms::metres(deep)
        ),
    )
}

/// How far the banks of a river reach out from its bed on each side: its liquid stands over them
/// too, so what dries a river reaches as far.
const RIVER_BANK: Meters = Meters(2.0);

/// How far apart the points of a drawn river or way are kept, in metres.
const PATH_STEP: f64 = 4.0;

/// The length a click lays: as long as the card says, centred on the pointer, running left to
/// right on the screen, turned to the nearest quarter of the area, or of the building the stage
/// is inside of.
fn click_length(gesture: &Gesture, cx: &DrawCx, length: f64) -> Result<[Pos<Meters>; 2], Refused> {
    let at = first(gesture)?;
    let quarters = cx
        .inside
        .and_then(|inside| match cx.module(inside) {
            Some(AreaModule::Building(building)) => Some(building.turn),
            _ => None,
        })
        .unwrap_or_default();
    let faced = gesture.across.y.atan2(gesture.across.x).to_degrees() as f32 - quarters.0;
    let along = Degrees((faced / 90.0).round() * 90.0 + quarters.0).rotate(Offset::new(1.0, 0.0));
    let half = Offset::new(along.x * length / 2.0, along.y * length / 2.0);
    Ok([at - half, at + half])
}

/// The line among those `line` gives that the first point of `gesture` touches, by where it is
/// written, its points, and whether the gesture begins nearer its end than its beginning.
fn touched_line<'a>(
    cx: &'a DrawCx,
    at: Pos<Meters>,
    line: impl Fn(&AreaModule) -> Option<&Vec<Pos<Meters>>>,
) -> Option<(&'a str, &'a AreaModule, bool)> {
    cx.modules()
        .filter_map(|(pointer, module)| {
            let points = line(module)?;
            let far = enclose::distance_to_line(points, at);
            let (first, last) = (points.first()?, points.last()?);
            (far <= NEAR).then(|| {
                let at_end = last.distance_to(at) <= first.distance_to(at);
                (far, pointer, module, at_end)
            })
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, pointer, module, at_end)| (pointer, module, at_end))
}

/// The points of a line that goes on from an end of `stands` through `drawn`.
fn gone_on(stands: &[Pos<Meters>], at_end: bool, drawn: &[Pos<Meters>]) -> Vec<Pos<Meters>> {
    let mut points = stands.to_vec();
    let rest = drawn.iter().skip(1).copied();
    if at_end {
        points.extend(rest);
    } else {
        points.reverse();
        points.extend(rest);
    }
    points
}

/// A way: a click lays a length of it, a drag follows the pointer. Shift goes on from the way of
/// its kind the gesture begins on, and Ctrl takes the stretch away. A way that is only its steps
/// runs straight from its foot to its top.
fn way(way: WayId, kind: &Kind, gesture: &Gesture, cx: &DrawCx) -> Laid {
    let def = cx.def(way).ok_or_else(unloaded)?;
    if def.is_steps() {
        return steps(way, kind, gesture, cx);
    }
    let name = cx.name(kind);
    if gesture.take_away {
        return cut_lines(
            cx,
            gesture,
            &name,
            |module| match module {
                AreaModule::Way(laid) if laid.way == way => Some(laid.points.clone()),
                _ => None,
            },
            |module, points| {
                if let AreaModule::Way(laid) = module {
                    laid.points = points;
                }
            },
        );
    }
    let length = click_lays(kind, cx).map_or(CLICK_LENGTH.0, |size| size.width);
    let drawn = if gesture.is_click() && !gesture.adds {
        click_length(gesture, cx, length)?.to_vec()
    } else {
        enclose::thinned(&gesture.points, PATH_STEP)
    };
    if gesture.adds {
        let at = first(gesture)?;
        let (pointer, module, at_end) = touched_line(cx, at, |module| match module {
            AreaModule::Way(laid) if laid.way == way => Some(&laid.points),
            _ => None,
        })
        .ok_or_else(|| Refused::because("Nothing to add to"))?;
        let AreaModule::Way(stands) = module else {
            return Err(unloaded());
        };
        if drawn.len() < 2 {
            return Err(Refused::because("Drag from the way to where it goes on to"));
        }
        let longer = Way {
            points: gone_on(&stands.points, at_end, &drawn),
            ..stands.clone()
        };
        return Ok(Lays::one(
            DrawnChange::Set(pointer.to_owned(), AreaModule::Way(longer)),
            format!("{name} goes on"),
        ));
    }
    if drawn.len() < 2 {
        return Err(Refused::because("A way takes two points or more"));
    }
    let AreaModule::Way(set) = set_on(kind, cx)? else {
        return Err(unloaded());
    };
    Ok(Lays::one(
        DrawnChange::Add(AreaModule::Way(Way {
            points: drawn,
            ..set
        })),
        name,
    ))
}

/// A wall: a click lays a length of it, a drag a straight run. Shift goes on from the wall of its
/// kind the gesture begins on, and Ctrl takes the stretch away. Inside a building it parts a
/// room.
fn wall(wall: WallId, kind: &Kind, gesture: &Gesture, cx: &DrawCx) -> Laid {
    let name = cx.name(kind);
    let length = click_lays(kind, cx).map_or(CLICK_LENGTH.0, |size| size.width);
    let ends = if gesture.is_click() {
        click_length(gesture, cx, length)?
    } else {
        [first(gesture)?, *gesture.points.last().ok_or_else(nothing)?]
    };
    if let Some(inside) = cx.inside {
        return partition(cx, inside, wall, gesture, ends, &name);
    }
    if gesture.take_away {
        return cut_lines(
            cx,
            gesture,
            &name,
            |module| match module {
                AreaModule::Wall(run) if run.wall == wall => Some(run.points.clone()),
                _ => None,
            },
            |module, points| {
                if let AreaModule::Wall(run) = module {
                    run.points = points;
                }
            },
        );
    }
    if gesture.adds {
        let at = first(gesture)?;
        let (pointer, module, at_end) = touched_line(cx, at, |module| match module {
            AreaModule::Wall(run) if run.wall == wall => Some(&run.points),
            _ => None,
        })
        .ok_or_else(|| Refused::because("Nothing to add to"))?;
        let AreaModule::Wall(stands) = module else {
            return Err(unloaded());
        };
        if gesture.is_click() {
            return Err(Refused::because(
                "Drag from the wall to where it goes on to",
            ));
        }
        let longer = WallRun {
            points: gone_on(&stands.points, at_end, &ends),
            ..stands.clone()
        };
        return Ok(Lays::one(
            DrawnChange::Set(pointer.to_owned(), AreaModule::Wall(longer)),
            format!("{name} goes on"),
        ));
    }
    if ends[0].distance_to(ends[1]) < 0.25 {
        return Err(Refused::because("A wall takes two points apart"));
    }
    let AreaModule::Wall(set) = set_on(kind, cx)? else {
        return Err(unloaded());
    };
    Ok(Lays::one(
        DrawnChange::Add(AreaModule::Wall(WallRun {
            points: ends.to_vec(),
            ..set
        })),
        format!(
            "{name}, {} m",
            crate::forms::metres(ends[0].distance_to(ends[1]))
        ),
    ))
}

/// A wall drawn inside the building at `inside`, between the two `ends`: a wall that parts a
/// room, on the lattice of the building. Ctrl takes the stretch of the inner walls of its kind
/// away, each end left on the lattice.
fn partition(
    cx: &DrawCx,
    inside: &str,
    wall: WallId,
    gesture: &Gesture,
    ends: [Pos<Meters>; 2],
    name: &str,
) -> Laid {
    let Some(AreaModule::Building(stands)) = cx.module(inside) else {
        return Err(Refused::because(
            "The building the stage is inside of is gone",
        ));
    };
    let mut building = stands.clone();
    let kind = cx
        .def(building.building)
        .ok_or_else(|| Refused::because("The building's kind doesn't load"))?;
    let local = |at: Pos<Meters>| lattice_at(stands.local(at));
    let Some(storey) = building.storeys.get_mut(gesture.storey.index()) else {
        return Err(Refused::because(
            "The building has no such storey: add one first",
        ));
    };
    let (from, to) = (local(ends[0]), local(ends[1]));
    let says = if gesture.take_away {
        let mut cut = false;
        for partition in std::mem::take(&mut storey.partitions) {
            let line = [partition.from, partition.to].map(|end| stands.place(end.meters()));
            let kept = (partition.wall.unwrap_or(kind.inner) == wall)
                .then(|| stretch_off(&line, gesture))
                .flatten();
            let Some(kept) = kept else {
                storey.partitions.push(partition);
                continue;
            };
            cut = true;
            let runs = kept.iter().filter_map(|run| {
                let (from, to) = (local(*run.first()?), local(*run.last()?));
                (from != to).then_some(BuildingPartition {
                    from,
                    to,
                    ..partition
                })
            });
            storey.partitions.extend(runs);
        }
        if !cut {
            return Err(no_stretch(name));
        }
        stretch_said(name)
    } else {
        if from == to {
            return Err(Refused::because(
                "Drag from one end of the wall to the other",
            ));
        }
        storey.partitions.push(BuildingPartition {
            wall: (wall != kind.inner).then_some(wall),
            from,
            to,
        });
        format!("{name} between two points")
    };
    Ok(Lays::one(
        DrawnChange::Set(inside.to_owned(), AreaModule::Building(building)),
        says,
    ))
}

/// The box a gesture lays: the box dragged, or for a click the room the pointer is in, and
/// outside a room a box of the size a click lays, round the pointer.
fn box_of(kind: &Kind, gesture: &Gesture, cx: &DrawCx) -> Result<Vec<Pos<Meters>>, Refused> {
    if !gesture.is_click() {
        return patch_of(gesture, cx);
    }
    let at = first(gesture)?;
    if cx.card.click_lays.is_none()
        && let Some(enclosure) = enclose::around(cx, at, gesture.storey)
    {
        return Ok(enclosure.outline());
    }
    let size = click_lays(kind, cx).unwrap_or(Size::new(CLICK_BOX.0, CLICK_BOX.0));
    let half = Offset::new(size.width / 2.0, size.height / 2.0);
    Ok(box_outline(on_ground(Rect::new(at - half, size), cx)?))
}

/// The part of `rect` that lies on the ground: a box that reaches over the ground's edge ends
/// there.
fn on_ground(rect: Rect<Meters>, cx: &DrawCx) -> Result<Rect<Meters>, Refused> {
    rect.intersection(&cx.area.size.bounds())
        .ok_or_else(|| Refused::because("None of it would lie on the ground"))
}

/// A floor: a click lays a box, or fills the room the pointer is in, and a drag lays a box. Shift
/// joins the box to the floor of its kind it touches, and Ctrl cuts the box out. It lies as high
/// as the height taken with its card, else the ground where the gesture began, and the card's
/// amount sets how far over that.
fn floor(floor: FloorId, kind: &Kind, gesture: &Gesture, cx: &DrawCx) -> Laid {
    let at = first(gesture)?;
    let name = cx.name(kind);
    let laid = |module: &AreaModule| matches!(module, AreaModule::Floor(laid) if laid.floor == floor && laid.storey == gesture.storey);
    if gesture.adds || gesture.take_away {
        let piece = box_of(kind, gesture, cx)?;
        let floors: Vec<(&str, &Floor)> = cx
            .modules()
            .filter(|(_, module)| laid(module))
            .filter_map(|(pointer, module)| match module {
                AreaModule::Floor(floor) => Some((pointer, floor)),
                _ => None,
            })
            .collect();
        if floors.is_empty() {
            return Err(Refused::because(if gesture.adds {
                "Nothing to add to"
            } else {
                "No floor of this kind lies here to take away"
            }));
        }
        if gesture.adds {
            let (pointer, joined) = floors
                .iter()
                .find_map(|(pointer, floor)| {
                    Some((
                        *pointer,
                        Floor {
                            outline: enclose::joined(&floor.outline, &piece)?,
                            ..(*floor).clone()
                        },
                    ))
                })
                .ok_or_else(|| Refused::because("Doesn't touch the floor"))?;
            return Ok(Lays::one(
                DrawnChange::Set(pointer.to_owned(), AreaModule::Floor(joined)),
                format!("adds to {name}"),
            ));
        }
        let mut changes = Vec::new();
        for (pointer, floor) in floors {
            match enclose::cut(&floor.outline, &piece) {
                Cut::Untouched => {}
                Cut::All => changes.push(DrawnChange::Remove(pointer.to_owned())),
                Cut::Hole => return Err(Refused::because(WOULD_LEAVE_A_HOLE)),
                Cut::Kept(left) => {
                    let mut left = left.into_iter();
                    if let Some(outline) = left.next() {
                        changes.push(DrawnChange::Set(
                            pointer.to_owned(),
                            AreaModule::Floor(Floor {
                                outline,
                                ..floor.clone()
                            }),
                        ));
                    }
                    changes.extend(left.map(|outline| {
                        DrawnChange::Add(AreaModule::Floor(Floor {
                            outline,
                            ..floor.clone()
                        }))
                    }));
                }
            }
        }
        if changes.is_empty() {
            return Err(Refused::because(
                "No floor of this kind lies in the box to take away",
            ));
        }
        return Ok(Lays::of(changes, format!("takes the box from {name}")));
    }
    if gesture.is_click()
        && cx.card.click_lays.is_none()
        && let Some(Enclosure::Room {
            pointer,
            mut building,
            storey,
            room,
            ..
        }) = enclose::around(cx, at, gesture.storey)
    {
        building
            .lay_floor(storey, room, Some(floor))
            .map_err(Refused::because)?;
        return Ok(Lays::one(
            DrawnChange::Set(pointer, AreaModule::Building(*building)),
            format!("{name} in this room"),
        ));
    }
    let outline = box_of(kind, gesture, cx)?;
    let bounds = Rect::from_points(outline.iter().copied());
    if bounds.size.width < 0.5 || bounds.size.height < 0.5 {
        return Err(Refused::because(
            "A floor is half a metre across at the least",
        ));
    }
    let over = cx.amount(kind).unwrap_or(0.0);
    let ground = cx
        .card
        .height
        .unwrap_or_else(|| cx.area.heights.height_at(at))
        .0;
    let AreaModule::Floor(set) = set_on(kind, cx)? else {
        return Err(unloaded());
    };
    let says = if over == 0.0 {
        format!("{name}, {}", across(bounds.size))
    } else {
        format!("{name}, {} m up", crate::forms::metres(over))
    };
    Ok(Lays::one(
        DrawnChange::Add(AreaModule::Floor(Floor {
            outline,
            height: Meters(((ground + over) * 4.0).round() / 4.0),
            storey: gesture.storey,
            ..set
        })),
        says,
    ))
}

/// What a card of the place tool lays: a place with one part filled in, or a scatter.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Laying {
    Place(PlaceCard),
    Scatter,
}

impl Laying {
    /// Whether `place` is one the card lays, which Ctrl takes from.
    fn lays(self, place: &AreaPlace) -> bool {
        match self {
            Laying::Scatter => place.scatter.is_some(),
            Laying::Place(PlaceCard::Fog) => place.fog.is_some(),
            Laying::Place(PlaceCard::Sound) => !place.sounds.is_empty(),
            Laying::Place(PlaceCard::Safe) => place.safe,
            Laying::Place(PlaceCard::Trigger) => !place.behaviour().is_empty(),
            Laying::Place(PlaceCard::Name) => place.name.is_some(),
        }
    }
}

/// A place: a click lays a box, or the room the pointer is in, and a drag lays a box. Shift adds
/// a piece to the place the box touches, else to the one the card names, one piece with that it
/// lies over, and Ctrl cuts the box out of the places the card lays.
fn place(laying: Laying, kind: &Kind, gesture: &Gesture, cx: &DrawCx) -> Laid {
    let name = cx.name(kind);
    let piece = box_of(kind, gesture, cx)?;
    let bounds = Rect::from_points(piece.iter().copied());
    let places = || {
        cx.modules().filter_map(|(pointer, module)| match module {
            AreaModule::Place(place) => Some((pointer, place)),
            _ => None,
        })
    };
    let called = |place: &AreaPlace| place.name.clone().unwrap_or_else(|| name.clone());
    if gesture.adds {
        let over = places().find_map(|(pointer, place)| {
            let mut outlines = place.outlines.iter().enumerate();
            let (at, outline) = outlines.find(|(_, outline)| enclose::overlaps(outline, &piece))?;
            Some((
                pointer,
                place,
                Some((at, enclose::joined(outline, &piece)?)),
            ))
        });
        let touched = || {
            let (pointer, place) = places().find(|(_, place)| {
                let mut outlines = place.outlines.iter();
                outlines.any(|outline| enclose::joined(outline, &piece).is_some())
            })?;
            Some((pointer, place, None))
        };
        let named = || {
            let pointer = cx.card.adds_to.as_deref()?;
            let (pointer, place) = places().find(|(at, _)| *at == pointer)?;
            Some((pointer, place, None))
        };
        let (pointer, place, joined) = over
            .or_else(touched)
            .or_else(named)
            .ok_or_else(|| Refused::because("Nothing to add to"))?;
        if place.fog.is_some() {
            return Err(Refused::because("Fog takes boxes only"));
        }
        let mut longer = place.clone();
        match joined {
            Some((at, outline)) => longer.outlines[at] = outline,
            None => longer.outlines.push(piece),
        }
        let pieces = longer.outlines.len();
        return Ok(Lays::one(
            DrawnChange::Set(pointer.to_owned(), AreaModule::Place(longer)),
            format!(
                "adds to {} ({pieces} piece{})",
                called(place),
                ui::words::plural(pieces)
            ),
        ));
    }
    if gesture.take_away {
        let mut changes = Vec::new();
        let mut said = None;
        for (pointer, place) in places().filter(|(_, place)| laying.lays(place)) {
            let mut left = Vec::new();
            let mut touched = false;
            for outline in &place.outlines {
                match enclose::cut(outline, &piece) {
                    Cut::Untouched => left.push(outline.clone()),
                    Cut::All => touched = true,
                    Cut::Hole => return Err(Refused::because(WOULD_LEAVE_A_HOLE)),
                    Cut::Kept(kept) => {
                        touched = true;
                        left.extend(kept);
                    }
                }
            }
            if !touched {
                continue;
            }
            if place.fog.is_some() && !left.iter().all(|outline| is_box(outline)) {
                return Err(Refused::because("Fog takes boxes only"));
            }
            said.get_or_insert_with(|| called(place));
            changes.push(if left.is_empty() {
                DrawnChange::Remove(pointer.to_owned())
            } else {
                DrawnChange::Set(
                    pointer.to_owned(),
                    AreaModule::Place(AreaPlace {
                        outlines: left,
                        ..place.clone()
                    }),
                )
            });
        }
        let said = said
            .ok_or_else(|| Refused::because(format!("No {name} lies in the box to take away")))?;
        return Ok(Lays::of(changes, format!("takes the box from {said}")));
    }
    if bounds.size.width < 0.5 || bounds.size.height < 0.5 {
        return Err(Refused::because(
            "A place is half a metre across at the least",
        ));
    }
    let AreaModule::Place(mut set) = set_on(kind, cx)? else {
        return Err(unloaded());
    };
    if set.fog.is_some() && !is_box(&piece) {
        return Err(Refused::because("Fog takes boxes only"));
    }
    let says = match (&mut set.scatter, laying) {
        (Some(scatter), Laying::Scatter) => {
            scatter.per_square_meter = cx.amount(kind).unwrap_or(0.5) as f32;
            let count = (f64::from(scatter.per_square_meter) * enclose::area_of(&piece)).round();
            format!("{count} strewn in {}", across(bounds.size))
        }
        _ => match &set.name {
            Some(called) => format!("{called}, {}", across(bounds.size)),
            None => format!("{name}, {}", across(bounds.size)),
        },
    };
    let place = AreaPlace {
        outlines: vec![piece],
        ..set
    };
    let mut lays = Lays::one(DrawnChange::Add(AreaModule::Place(place)), says);
    if laying == Laying::Place(PlaceCard::Name) && cx.modules().any(|(_, module)| {
        matches!(module, AreaModule::Place(place) if place.name == lays_name(&lays))
    }) {
        lays = lays.noting("Another place has this name: both are one place to the game");
    }
    Ok(lays)
}

/// The name of the place `lays` adds.
fn lays_name(lays: &Lays) -> Option<String> {
    lays.changes.iter().find_map(|change| match change {
        DrawnChange::Add(AreaModule::Place(place)) => place.name.clone(),
        _ => None,
    })
}

/// Whether `outline` is a box along the area's axes.
fn is_box(outline: &[Pos<Meters>]) -> bool {
    engine::core::geometry::boxed(outline).is_some()
}

/// The house a card of the building `kind` is pictured as: as large as a click lays one, its door to
/// the south.
pub(crate) fn sample_house(kind: BuildingId) -> Building {
    let steps = |side: Meters| (side.0 / Lattice::STEP.0).round() as i32;
    let size = Lattice(steps(CLICK_HOUSE.0), steps(CLICK_HOUSE.1));
    let mut house = Building::boxed(kind, Pos::new(0.0, 0.0), size, 2);
    let south = Lattice(0, size.1 - size.1 / 2);
    house.storeys[0].openings.push(own_door(south));
    house
}

/// The door of its kind, set in a building's wall at `at`.
fn own_door(at: Lattice) -> BuildingOpening {
    BuildingOpening {
        at,
        prop: None,
        up: Meters(0.0),
        passes: None,
        when: None,
    }
}

/// The size of the house a click of the building kind `kind` lays: the size set on the card,
/// else twelve by sixteen metres, or the smallest house that holds its stairs when that is larger.
fn house_size(cx: &DrawCx, kind: BuildingId) -> Size<Meters> {
    if let Some(set) = cx.card.click_lays {
        return set;
    }
    let storeys = cx.amount(&Kind::Building(kind)).unwrap_or(2.0) as usize;
    let least =
        least_side(cx, kind, storeys).map_or(0.0, |least| f64::from(least) * Lattice::STEP.0);
    Size::new(CLICK_HOUSE.0.0.max(least), CLICK_HOUSE.1.0.max(least))
}

/// The fewest steps of the lattice the longer side of a house of `kind` with `storeys` storeys
/// is across, for its stairs to stand clear of its walls.
fn least_side(cx: &DrawCx, kind: BuildingId, storeys: usize) -> Option<i32> {
    let stand = flight_stand(cx, kind)?;
    Some(LEAST_ROOM.max(flight_run(cx, kind, storeys).map_or(0, |run| run + 2 * stand)))
}

/// A building: a click lays a house of the size a click lays, a drag one over the box, its door
/// facing the nearest way, turned by the card's turn. Shift adds a wing to the building of its
/// kind the box touches, or a room inside one; Ctrl takes the building, or inside one the box
/// from its rooms.
fn building(kind_id: BuildingId, kind: &Kind, gesture: &Gesture, cx: &DrawCx) -> Laid {
    let at = first(gesture)?;
    let name = cx.name(kind);
    if let Some(inside) = cx.inside {
        return rooms(cx, inside, gesture, &name);
    }
    if gesture.take_away {
        return enclose::building_at(cx, at)
            .filter(|(_, building)| building.building == kind_id)
            .map(|(pointer, _)| takes(pointer, &name))
            .ok_or_else(|| Refused::because(format!("No {name} stands here to take away")));
    }
    if gesture.adds {
        let piece = patch_of(gesture, cx)?;
        let (pointer, stands) = cx
            .modules()
            .find_map(|(pointer, module)| match module {
                AreaModule::Building(building) if building.building == kind_id => {
                    let touches = enclose::outlines(building, Storey::GROUND)
                        .iter()
                        .any(|room| enclose::joined(room, &piece).is_some());
                    touches.then_some((pointer, building))
                }
                _ => None,
            })
            .ok_or_else(|| Refused::because("Nothing to add to"))?;
        let mut longer = stands.clone();
        let (low, high) = lattice_box(stands, &piece);
        longer.add_room(0, low, high).map_err(Refused::because)?;
        return Ok(Lays::one(
            DrawnChange::Set(pointer.to_owned(), AreaModule::Building(longer)),
            format!("a wing of {name}"),
        ));
    }
    let click = house_size(cx, kind_id);
    let dragged;
    let boxed = if gesture.is_click() {
        let yaw = if gesture.unsnapped {
            Degrees(0.0)
        } else {
            way_square(cx, at).unwrap_or(Degrees(0.0))
        };
        let yaw = Degrees(yaw.0 + cx.card.turn.0);
        let half = yaw.rotate(Offset::new(click.width / 2.0, click.height / 2.0));
        (at - half, click, yaw)
    } else {
        dragged = house_box(gesture, cx);
        dragged
    };
    let (corner, across_box, turn) = boxed;
    let steps = |meters: f64| (meters / Lattice::STEP.0).round() as i32;
    let size = Lattice(steps(across_box.width), steps(across_box.height));
    let def = cx.def(kind_id).ok_or_else(unloaded)?;
    let storeys = cx.amount(kind).unwrap_or(2.0) as usize;
    let stand = flight_stand(cx, kind_id).ok_or_else(unloaded)?;
    let least = least_side(cx, kind_id, storeys).ok_or_else(unloaded)?;
    if size.0.max(size.1) < least || size.0.min(size.1) < LEAST_ROOM {
        return Err(Refused::because(format!(
            "{name} is {:.1} m by {:.1} m at the least",
            f64::from(least) * Lattice::STEP.0,
            f64::from(LEAST_ROOM) * Lattice::STEP.0
        )));
    }
    let half = Lattice(size.0 / 2, size.1 / 2).meters();
    let middle = corner + turn.rotate(Offset::new(half.x, half.y));
    let mut house = Building {
        turn,
        ..Building::boxed(kind_id, middle, size, storeys)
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
    let door = (0..4usize)
        .min_by(|a, b| {
            let off = |side: &usize| {
                let middle = house.place(sides[*side].meters());
                enclose::nearest_way(cx, middle).unwrap_or(f64::MAX)
            };
            off(a).total_cmp(&off(b))
        })
        .filter(|side| enclose::nearest_way(cx, house.place(sides[*side].meters())).is_some())
        .unwrap_or(2);
    house.storeys[0].openings.push(own_door(sides[door]));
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
    let says = format!(
        "{name}, {}, {storeys} storey{}",
        across(Size::new(
            f64::from(size.0) * Lattice::STEP.0,
            f64::from(size.1) * Lattice::STEP.0
        )),
        ui::words::plural(storeys)
    );
    Ok(Lays::one(
        DrawnChange::Add(AreaModule::Building(house)),
        says,
    ))
}

/// The corners of the lattice of `building` the box round `piece` spans.
fn lattice_box(building: &Building, piece: &[Pos<Meters>]) -> (Lattice, Lattice) {
    let corners: Vec<Lattice> = piece
        .iter()
        .map(|at| lattice_at(building.local(*at)))
        .collect();
    let low = |pick: fn(&Lattice) -> i32| corners.iter().map(pick).min().unwrap_or(0);
    let high = |pick: fn(&Lattice) -> i32| corners.iter().map(pick).max().unwrap_or(0);
    (
        Lattice(low(|at| at.0), low(|at| at.1)),
        Lattice(high(|at| at.0), high(|at| at.1)),
    )
}

/// A building's card inside the building at `inside`: a click or a drag with Shift adds a room
/// over the box on the storey worked on, and with Ctrl cuts the box out of its rooms.
fn rooms(cx: &DrawCx, inside: &str, gesture: &Gesture, name: &str) -> Laid {
    let Some(AreaModule::Building(stands)) = cx.module(inside) else {
        return Err(Refused::because(
            "The building the stage is inside of is gone",
        ));
    };
    let piece = if gesture.is_click() {
        let at = first(gesture)?;
        let size = cx
            .card
            .click_lays
            .unwrap_or(Size::new(CLICK_BOX.0, CLICK_BOX.0));
        let half = Offset::new(size.width / 2.0, size.height / 2.0);
        box_outline(on_ground(Rect::new(at - half, size), cx)?)
    } else {
        patch_of(gesture, cx)?
    };
    let storey = gesture.storey.index();
    if stands.storeys.len() <= storey {
        return Err(Refused::because(
            "The building has no such storey: add one first",
        ));
    }
    let (low, high) = lattice_box(stands, &piece);
    let mut changed = stands.clone();
    let says = if gesture.take_away {
        let cut: Vec<Pos<Meters>> = [low, Lattice(high.0, low.1), high, Lattice(low.0, high.1)]
            .iter()
            .map(|corner| {
                let at = corner.meters();
                Pos::new(at.x, at.y)
            })
            .collect();
        let held = changed.rooms(storey).to_vec();
        let mut left = Vec::new();
        let mut touched = false;
        for room in held {
            let outline: Vec<Pos<Meters>> = room
                .iter()
                .map(|corner| {
                    let at = corner.meters();
                    Pos::new(at.x, at.y)
                })
                .collect();
            match enclose::cut(&outline, &cut) {
                Cut::Untouched => left.push(room),
                Cut::All => touched = true,
                Cut::Hole => return Err(Refused::because(WOULD_LEAVE_A_HOLE)),
                Cut::Kept(kept) => {
                    touched = true;
                    left.extend(kept.into_iter().map(|outline| {
                        outline
                            .into_iter()
                            .map(|at| lattice_at(DVec2::new(at.x, at.y)))
                            .collect::<Vec<Lattice>>()
                    }));
                }
            }
        }
        if !touched {
            return Err(Refused::because("No room lies in the box to take away"));
        }
        if left.is_empty() {
            return Err(Refused::because(
                "A building keeps a room: take the building itself away from outside",
            ));
        }
        changed.storeys[storey].rooms = left;
        format!("takes the box from {name}")
    } else {
        changed
            .add_room(storey, low, high)
            .map_err(Refused::because)?;
        "a room".to_owned()
    };
    Ok(Lays::one(
        DrawnChange::Set(inside.to_owned(), AreaModule::Building(changed)),
        says,
    ))
}

/// The fewest steps of the lattice a room is across.
const LEAST_ROOM: i32 = 4;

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

/// Steps standing by themselves: a drag runs them from their foot to their top, up to the storey
/// over the one worked on where a floor of it lies at their top. A click stands steps that are
/// climbed against the wall under the pointer, and lays a length of those that are walked, their
/// foot at its lower end.
fn steps(way: WayId, kind: &Kind, gesture: &Gesture, cx: &DrawCx) -> Laid {
    let at = first(gesture)?;
    let name = cx.name(kind);
    if gesture.take_away {
        return nearest(cx, at, |module| match module {
            AreaModule::Way(laid) if laid.way == way => laid.points.first().copied(),
            _ => None,
        })
        .map(|pointer| takes(pointer, &name))
        .ok_or_else(|| Refused::because(format!("No {name} has its foot here to take away")));
    }
    let def = cx.def(way).ok_or_else(unloaded)?;
    let steps = def.steps.as_ref().ok_or_else(unloaded)?;
    let (from, onto) = (gesture.from_storey, gesture.storey);
    let height = |at: Pos<Meters>, storey: Storey| cx.area.height_at(at, storey).0;
    let (foot, top) = if gesture.is_click() {
        if steps.climbed.is_some() {
            return ladder(way, at, [from, onto], cx, name);
        }
        let length = click_lays(kind, cx).map_or(CLICK_LENGTH.0, |size| size.width);
        let [one, other] = click_length(gesture, cx, length)?;
        if height(one, from) <= height(other, from) {
            (one, other)
        } else {
            (other, one)
        }
    } else {
        (at, *gesture.points.last().ok_or_else(nothing)?)
    };
    if foot.distance_to(top) < 0.25 {
        return Err(Refused::because("Drag from their foot to their top"));
    }
    let above = Storey(from.0 + 1);
    let floored = cx.modules().any(|(_, module)| match module {
        AreaModule::Floor(floor) => {
            floor.storey == above && engine::core::geometry::inside_outline(&floor.outline, top)
        }
        _ => false,
    });
    let to = if onto == from && floored { above } else { onto };
    if let (MadeOf::Material(_), Some(rise), None) = (&steps.made_of, steps.rise, &steps.climbed)
        && !(floored && to == above)
        && height(top, to) - height(foot, from) < rise.0
    {
        return Err(Refused::because(
            "Stairs lead up: end their top on a floor of the storey above, or on higher ground",
        ));
    }
    Ok(climbs(way, [foot, top], [from, to], name))
}

/// The steps called `name` laid between `points`, saying the storeys they join where they join two.
fn climbs(way: WayId, points: [Pos<Meters>; 2], storeys: [Storey; 2], name: String) -> Lays {
    let [from, to] = storeys;
    let says = if from == to {
        name
    } else {
        format!("{name}, storey {} to {}", from.number(), to.number())
    };
    Lays::one(flight(way, points, storeys), says)
}

/// Steps of the kind `way` from the first of `points` to the last, on the storeys `storeys`.
fn flight(way: WayId, points: [Pos<Meters>; 2], storeys: [Storey; 2]) -> DrawnChange {
    DrawnChange::Add(AreaModule::Way(Way {
        name: None,
        way,
        points: points.to_vec(),
        width: None,
        storeys,
        left_out: Vec::new(),
    }))
}

/// Steps that are climbed, stood by a click on a wall: from the ground on the pointer's side of
/// the wall nearest it, over the wall, to the storey gone on to while the button was held, else
/// the highest floor that lies on the far side.
fn ladder(
    way: WayId,
    at: Pos<Meters>,
    [storey, onto]: [Storey; 2],
    cx: &DrawCx,
    name: String,
) -> Laid {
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
    let to = if onto == storey {
        floored.unwrap_or(storey).max(storey)
    } else {
        onto
    };
    Ok(climbs(way, [foot, top], [storey, to], name))
}

/// The sides of the closed outline through `corners`.
pub(super) fn closed_sides(corners: &[Pos<Meters>]) -> impl Iterator<Item = [Pos<Meters>; 2]> + '_ {
    (0..corners.len()).map(|at| [corners[at], corners[(at + 1) % corners.len()]])
}

/// How far `at` lies from the nearest side of the closed outline through `corners`, in metres.
pub(super) fn from_edge(corners: &[Pos<Meters>], at: Pos<Meters>) -> f64 {
    closed_sides(corners)
        .map(|[from, to]| nearest_on(from, to, at).distance_to(at))
        .fold(f64::MAX, f64::min)
}

/// The point of the segment from `from` to `to` nearest `at`.
pub(super) fn nearest_on(from: Pos<Meters>, to: Pos<Meters>, at: Pos<Meters>) -> Pos<Meters> {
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

/// A bank of light fog.
pub(super) const LIGHT_FOG: PlaceFog = PlaceFog {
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

/// The outline of a box gesture: the box between its two corners as far as it lies on the
/// ground, at least a metre across.
fn patch_of(gesture: &Gesture, cx: &DrawCx) -> Result<Vec<Pos<Meters>>, Refused> {
    let bounds = on_ground(gesture.bounds(), cx)?;
    if gesture.points.len() < 2 || bounds.size.width < 1.0 || bounds.size.height < 1.0 {
        return Err(Refused::because("Drag a box at least a metre across"));
    }
    Ok(box_outline(bounds))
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

/// Takes away the stretch of every line `line` gives that lies under the gesture: a line cut in
/// two becomes two modules with the same fields, one cut at an end a shorter one, and a stretch
/// left shorter than half a metre goes too.
fn cut_lines(
    cx: &DrawCx,
    gesture: &Gesture,
    name: &str,
    line: impl Fn(&AreaModule) -> Option<Vec<Pos<Meters>>>,
    set: impl Fn(&mut AreaModule, Vec<Pos<Meters>>),
) -> Laid {
    let mut changes = Vec::new();
    for (pointer, module) in cx.modules() {
        let Some(kept) = line(module).and_then(|points| stretch_off(&points, gesture)) else {
            continue;
        };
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
        Err(no_stretch(name))
    } else {
        Ok(Lays::of(changes, stretch_said(name)))
    }
}

/// What is left of the line through `points` once the stretch of it under the gesture is taken
/// away: none where the gesture begins and ends off the line.
fn stretch_off(points: &[Pos<Meters>], gesture: &Gesture) -> Option<Vec<Vec<Pos<Meters>>>> {
    let (from, to) = (*gesture.points.first()?, *gesture.points.last()?);
    let near = |at: Pos<Meters>| enclose::distance_to_line(points, at) <= NEAR;
    (near(from) || near(to)).then(|| {
        let (a, b) = (enclose::along(points, from), enclose::along(points, to));
        enclose::without(points, a.min(b) - CUT_SLACK, a.max(b) + CUT_SLACK)
    })
}

fn stretch_said(name: &str) -> String {
    format!("takes a stretch of {name}")
}

fn no_stretch(name: &str) -> Refused {
    Refused::because(format!("No {name} runs here to take a stretch of"))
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
