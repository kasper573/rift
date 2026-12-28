//! More than one storey: floors laid over the ground, the climbs that lead between them, and
//! what reaches from one body to another over them.

use std::sync::atomic::{AtomicU32, Ordering};

use bevy::math::{Dir3, Vec3};
use bevy::prelude::Ray3d;
use bevy_ecs::prelude::*;
use engine::core::audio::playback::{Hush, HushedRooms};
use engine::core::content::Content;
use engine::core::geometry::{PlacedShape, Shape, inside_outline};
use engine::core::ground::HousedIn;
use engine::core::math::{Pos, Rect, Size};
use engine::core::render::{
    self as render, GroundHeights, Pointed, PointerReach, RenderOrigin, ShownStoreys,
};
use engine::core::time::{TimeCourse, WeatherClock};
use engine::core::units::StoreyPos;
use engine::core::units::{Degrees, MeterSize, Meters, Radians, Seconds, Storey};
use engine::core::vfx::{VfxInstance, VfxPlay, VfxSite};
use engine::systems::actor::BodyDef;
use engine::systems::area::prop::{PropDef, PropPlacement};
use engine::systems::area::rain::falling_on;
use engine::systems::area::scenery::IndoorLight;
use engine::systems::area::sky::SkyOver;
use engine::systems::area::stages::RAIN;
use engine::systems::area::vfx::Delivery;
use engine::systems::area::{self, Area, AreaClimb, AreaDef, Place, PropSource, ReachEnd};
use engine::systems::build::BuildingDef;
use engine::systems::combat::{self, AttackRequest, Attitude, Blow};
use engine::systems::input::claims::{self, ClickClaim};
use engine::systems::interface::InterfaceSound;
use engine::systems::item::DroppedItem;
use engine::systems::mount;
use engine::systems::mount::seat::MountRequest;
use engine::systems::movement::field::{CELL, WalkChunkAt};
use engine::systems::movement::{self, MoveRequest, MoveSeq, Position, standing};
use engine::systems::npc::{self, NpcDef};
use engine::systems::player::session::{MyCharacter, MyClient};
use engine::systems::player::snapshot::{CharacterSnapshot, CharacterStart, JoinAs, JoinOrigin};
use engine::systems::player::{self, ClientId};
use engine::systems::skill::aim::{self, Aiming};
use engine::systems::skill::{self, Rank, SkillAim, SkillDef, UseSkillRequest};
use engine::systems::spawner::Spawned;
use engine::systems::stat::{self, StatKind};
use engine::systems::status::{self, StatusEffectDef};
use engine::systems::{actor, held_ground, reward};
use serde_json::{Value, json};
use testkit::{Game, Map, Sim, body_clips, box_footprint, box_glb, chain, hunting, path, told};

/// Where the house stands: 8 m east and 5 m south from here, two storeys, a flight up from its
/// west end and a door in its south wall.
const HOUSE: Pos<Meters> = Pos::new(8.0, 8.0);
const STOREY_HIGH: f64 = 3.0;
/// In the lane before the house's door.
const LANE: Pos<Meters> = Pos::new(13.0, 16.0);
/// Inside the house, downstairs and upstairs.
const HALL: Pos<Meters> = Pos::new(14.5, 11.5);
const UPSTAIRS: Pos<Meters> = Pos::new(14.5, 9.5);
/// In the lane under the south wall, where a window is set upstairs when the house has one.
const UNDER_THE_WINDOW: Pos<Meters> = Pos::new(13.0, 15.0);

/// The tower: a floor on posts, 4 m square and as high, with a ladder up its west side.
const TOWER: Pos<Meters> = Pos::new(24.0, 8.0);
const TOP_HIGH: f64 = 4.0;
const TOWER_FOOT: Pos<Meters> = Pos::new(21.5, 11.0);
const TOWER_TOP: Pos<Meters> = Pos::new(26.0, 10.0);
/// On the tower's top by its west edge, off the ladder.
const TOP_EDGE: Pos<Meters> = Pos::new(24.6, 11.0);

/// Past the rock that parts the ground along x = 40, which a ladder leads over.
const ACROSS: Pos<Meters> = Pos::new(44.0, 10.0);
/// Ground walled in by rock on every side.
const PEN: Pos<Meters> = Pos::new(4.5, 26.5);

const UP: Storey = Storey(1);

/// A body stands on the ground or on a floor laid over it, and goes from one to the other only
/// by a climb: up a flight at their pace over the ground, as on a floor, up a ladder, and by a
/// ladder over what parts the ground. Where no floor lies there is nothing to stand on.
#[test]
fn a_body_goes_from_storey_to_storey_by_the_climbs_between_them() {
    let (mut sim, player) = play(town(house(true, "open", false)));
    let content = sim.content().clone();
    let town = standing_in(&content);
    let ground = town.whole(testkit::off()).height_at(LANE, Storey::GROUND).0;
    let high = |world: &World| {
        let at = standing(world, player).expect("the player");
        town.whole(testkit::off()).height_at(at.pos, at.storey).0 - ground
    };

    let mut rising = 0;
    ask(&mut sim, 1, StoreyPos::new(UPSTAIRS, UP));
    assert!(
        sim.run_until(20.0, |world| {
            let high = high(world);
            if high > 0.25 && high < STOREY_HIGH - 0.25 {
                rising += 1;
            }
            standing(world, player) == Some(StoreyPos::new(UPSTAIRS, UP))
        }),
        "a click on the floor upstairs walks there by the flight: at {:?}",
        standing(&sim.world, player)
    );
    assert!(
        (high(&sim.world) - STOREY_HIGH).abs() < 1e-6,
        "upstairs lies a storey's height over the ground floor"
    );
    let pace = f64::from(stat::effective(&sim.world, player, StatKind::MovementSpeed));
    let level = 3.3 / pace * f64::from(engine::systems::TICK_HZ.0);
    assert!(
        f64::from(rising) <= level + 1.0,
        "the flight is walked at one's pace over the ground: {rising} ticks on steps a floor \
         as long takes {level:.0}"
    );

    assert!(
        walks(&mut sim, player, StoreyPos::ground(LANE)),
        "and back down by it, out of the door"
    );
    assert!(
        walks(&mut sim, player, StoreyPos::new(TOWER_TOP, UP)),
        "a click on the top of a tower goes up its ladder"
    );
    assert!(
        (high(&sim.world) - TOP_HIGH).abs() < 1e-6,
        "a floor laid by itself lies as high as it says"
    );
    assert!(
        walks(&mut sim, player, StoreyPos::ground(ACROSS)),
        "a ladder over what parts the ground joins the ground on either side"
    );
    let ground_walk = town.whole(testkit::off()).walk();
    let ladder_foot = town
        .parts
        .every::<AreaClimb>()
        .into_iter()
        .map(|(_, climb)| climb.line.foot)
        .find(|foot| (30.0..40.0).contains(&foot.at.x))
        .expect("the ladder over the rock")
        .at;
    assert!(
        !ground_walk.connects(ladder_foot, ACROSS),
        "without the ladder no walk leads over the rock"
    );
    let reached = ground_walk.reach_around(
        ladder_foot,
        Rect::from_points([Pos::new(0.0, 0.0), Pos::new(48.0, 32.0)]),
    );
    let led = |at: Pos<Meters>| {
        let chunk = WalkChunkAt::holding(at);
        let first = chunk.rect().origin;
        let [x, y] = [at.x - first.x, at.y - first.y].map(|off| (off / CELL.0).round() as usize);
        reached.points(&ground_walk, chunk)[y * (WalkChunkAt::POINTS + 1) + x]
    };
    let told = [LANE, Pos::new(36.0, 10.0), ACROSS, PEN].map(led);
    assert_eq!(
        told,
        [true, true, false, false],
        "the ground a walk from the ladder's foot leads over is told point by point: the town \
         this side of the rock, neither the ground past it nor the pen"
    );

    let before = standing(&sim.world, player);
    for nowhere in [
        StoreyPos::new(LANE, UP),
        StoreyPos::new(UPSTAIRS, Storey(2)),
    ] {
        ask(&mut sim, 1, nowhere);
        sim.run(2.0);
        assert_eq!(
            standing(&sim.world, player),
            before,
            "off the floors of a storey there is nothing to stand on: {nowhere:?}"
        );
    }

    let upstairs = Place {
        area: sim.id::<AreaDef>("town"),
        at: UPSTAIRS,
        storey: UP,
    };
    let lodger = sim.join_as(
        2,
        JoinAs {
            snapshot: CharacterSnapshot::of_def(&content, "Lodger", player::def(&content)),
            start: upstairs,
            origin: JoinOrigin::Staged,
        },
    );
    assert_eq!(
        (
            standing(&sim.world, lodger),
            CharacterSnapshot::of_live(&sim.world, lodger).map(|saved| saved.start),
        ),
        (
            Some(StoreyPos::new(UPSTAIRS, UP)),
            Some(CharacterStart::At(upstairs))
        ),
        "a character whose place is upstairs joins upstairs, and is saved there"
    );
}

/// A floor laid upstairs against a house, as a balcony, is walked onto from the room inside
/// through a door upstairs: its edge stands open where it meets the room's floor, and its rail
/// stands only along what drops away.
#[test]
fn a_balcony_is_walked_onto_through_a_door_upstairs_and_railed_where_it_drops() {
    let stone = path("material", "stone");
    let balcony = [(11.0, 13.0), (15.0, 13.0), (15.0, 15.0), (11.0, 15.0)]
        .map(|(x, y)| json!({ "x": x, "y": y }));
    let railed = || {
        town(house(true, "open", false))
            .row(
                "wall",
                "rail",
                json!({
                    "made_of": stone, "height": 1.0, "thick": 0.1, "stops": "on_foot",
                }),
            )
            .row(
                "floor",
                "balcony",
                json!({
                    "made_of": stone, "along": [{ "stands": path("wall", "rail") }],
                }),
            )
    };
    let on_the_balcony = StoreyPos::new(Pos::new(13.0, 14.5), UP);
    let laid = |door_upstairs: bool| {
        railed().edit_scene("town", |scene| {
            if door_upstairs {
                scene[0]["storeys"][1]["openings"] =
                    json!([{ "prop": path("prop", "door"), "at": [10, 10], "passes": "open" }]);
            }
            scene.as_array_mut().expect("a scene").push(json!({
                "type": "floor", "floor": path("floor", "balcony"), "outline": balcony,
                "height": STOREY_HIGH, "storey": 1,
            }));
        })
    };
    let (mut sim, player) = play(laid(true));
    movement::relocate(&mut sim.world, player, StoreyPos::new(UPSTAIRS, UP));
    assert!(
        walks(&mut sim, player, on_the_balcony),
        "out of the door upstairs onto the balcony: at {:?}",
        standing(&sim.world, player)
    );
    assert!(
        walks(&mut sim, player, StoreyPos::new(UPSTAIRS, UP)),
        "and back in"
    );

    let content = sim.content().clone();
    let town = standing_in(&content);
    let from_the_lane = ShownStoreys {
        inside: town.seen_inside(StoreyPos::ground(LANE)),
    };
    let in_the_door = Pos::new(12.75, 12.8);
    assert!(
        town.stood_on()
            .floor_round(in_the_door, UP)
            .is_some_and(|floor| floor.under.is_some()),
        "the doorway's feet stand on the floor inside the house"
    );
    let girth = Meters(0.35);
    assert_eq!(
        [on_the_balcony.pos, in_the_door, UPSTAIRS].map(|at| from_the_lane.shows_on(
            town.stood_on(),
            at,
            UP,
            girth
        )),
        [true, true, false],
        "from the lane whoever stands on the balcony is seen, and so is whoever stands in the \
         door upstairs reaching out over it, but nobody further in"
    );
    let (mut sim, player) = play(laid(false));
    movement::relocate(&mut sim.world, player, StoreyPos::new(UPSTAIRS, UP));
    assert!(
        !walks(&mut sim, player, on_the_balcony),
        "with no door upstairs the house's wall keeps it from the balcony"
    );
}

/// What a creature drops lies on the floor it fell on: one struck down on the tower's top
/// scatters its loot over the top, never onto the ground under it.
#[test]
fn what_a_creature_drops_lies_on_the_floor_it_fell_on() {
    let game =
        town(house(true, "open", false))
            .resource("bone", 10)
            .edit("npc", "dummy", |dummy| {
                dummy["xp"] = json!(0);
                dummy["drops"] = json!([{ "item": path("item", "bone") }]);
            });
    let (mut sim, player) = play(game);
    sim.add(reward::kills);
    let on_top = StoreyPos::new(TOWER_TOP, UP);
    let dummy = dummy(&mut sim, on_top);
    combat::strike(
        &mut sim.world,
        Blow::plain(dummy, Some(player), 1_000_000.0),
    );
    sim.tick();
    sim.tick();
    let top = Rect::new(TOWER, Size::new(4.0, 4.0));
    let lying: Vec<(StoreyPos, bool)> = sim
        .world
        .query_filtered::<&Position, With<DroppedItem>>()
        .iter(&sim.world)
        .map(|at| (at.stands(), top.contains(at.pos)))
        .collect();
    assert!(!lying.is_empty(), "the dummy drops its bone");
    assert!(
        lying.iter().all(|(at, on)| at.storey == UP && *on),
        "and it lies on the tower's top: {lying:?}"
    );
}

/// Nothing strewn stands on a climb or where one steps onto or off it, so clutter strewn over a
/// room never bars its flight.
#[test]
fn nothing_strewn_stands_in_the_way_of_a_climb() {
    let room = testkit::box_border([HOUSE.x, HOUSE.y, 8.0, 5.0]);
    let game = town(house(true, "open", false))
        .prop("crate", box_footprint(0.4, 0.4))
        .edit_scene("town", |scene| {
            scene.as_array_mut().expect("a scene").push(json!({
                "type": "place",
            "outlines": [room],
            "scatter": { "props": [path("prop", "crate")], "per_square_meter": 2.0, "seed": 5 },
            }));
        });
    let content = game.load();
    let town = standing_in(&content);
    let strewn = town.strewn_within(Rect::new(HOUSE, Size::new(8.0, 5.0)));
    let strewn: Vec<_> = strewn.map(|(_, placed)| placed.at).collect();
    let flight = town
        .parts
        .every::<AreaClimb>()
        .into_iter()
        .map(|(_, climb)| climb)
        .find(|climb| climb.line.top.storey == UP && climb.line.foot.at.x < TOWER.x)
        .expect("the house's flight")
        .line;
    assert!(
        !strewn.is_empty()
            && strewn
                .iter()
                .all(|at| !inside_outline(&flight.taken(), *at)),
        "clutter is strewn in the room, and none of it on the flight or at its ends"
    );
}

/// A storey is only ever reached over a climb, by someone who may take it. Whoever asks for a
/// floor no climb leads to, for the far end of a climb no way leads to the near end of, or for
/// a climb they may not take as they are, held fast or mounted, stays where the ground they
/// stand on leads.
#[test]
fn nobody_reaches_a_storey_but_over_a_climb_they_may_take() {
    let stays_down = |sim: &mut Sim, player: Entity, to: StoreyPos, seconds: f32| {
        ask(sim, 1, to);
        let left = sim.run_until(seconds, |world| {
            standing(world, player).is_some_and(|at| !at.storey.is_ground())
        });
        !left && standing(&sim.world, player) != Some(to)
    };

    let (mut sim, player) = play(town(house(false, "shut", false)));
    assert!(
        stays_down(&mut sim, player, StoreyPos::new(UPSTAIRS, UP), 8.0),
        "upstairs in a house whose flight was taken away is asked for in vain"
    );

    let (mut sim, player) = play(town(house(true, "open", false)));
    movement::relocate(&mut sim.world, player, PEN);
    for to in [
        StoreyPos::ground(ACROSS),
        StoreyPos::new(TOWER_TOP, UP),
        StoreyPos::new(UPSTAIRS, UP),
    ] {
        assert!(
            stays_down(&mut sim, player, to, 4.0),
            "the far end of a climb is asked for in vain where no way leads to its near end: \
             {to:?}"
        );
        assert!(
            standing(&sim.world, player).is_some_and(|at| at.pos.distance_to(PEN) < 1.5),
            "and nobody leaves the ground that hems them in"
        );
    }

    movement::relocate(&mut sim.world, player, TOWER_FOOT);
    let rooted = sim.id::<StatusEffectDef>("rooted");
    status::apply(&mut sim.world, player, rooted, 1.0, Some(Seconds(60.0)));
    sim.run(0.2);
    assert!(
        stays_down(&mut sim, player, StoreyPos::new(TOWER_TOP, UP), 4.0)
            && standing(&sim.world, player) == Some(StoreyPos::ground(TOWER_FOOT)),
        "whoever may not move takes no climb"
    );
    status::remove(&mut sim.world, player, rooted);
    sim.run(0.2);

    let mare = sim.id::<BodyDef>("mare");
    mount::call(&mut sim.world, player, mare, SkillAim::None).expect("a mare called");
    sim.run(0.2);
    assert!(
        stays_down(&mut sim, player, StoreyPos::new(TOWER_TOP, UP), 6.0),
        "a rider takes no climb that is climbed"
    );
    assert!(
        walks(&mut sim, player, StoreyPos::new(UPSTAIRS, UP)) && mount::rides(&sim.world, player),
        "and rides up a flight, which is walked"
    );
}

/// A kind of building names the ways of riding its rooms allow. Nobody calls any other inside
/// it, whoever rides one in is on foot from its door on, and nobody on a mount that flies
/// steps off it through a roof.
#[test]
fn a_house_takes_in_no_mount_its_kind_bars_and_nobody_through_its_roof() {
    let barring = town(house(true, "open", false)).edit("building", "house", |house| {
        house["mounts"] = json!(["floating"]);
    });
    let (mut sim, player) = play(barring);
    let (mare, crow) = (sim.id::<BodyDef>("mare"), sim.id::<BodyDef>("crow"));
    mount::call(&mut sim.world, player, mare, SkillAim::None).expect("a mare called in the lane");
    assert!(
        walks(&mut sim, player, StoreyPos::ground(HALL)) && !mount::rides(&sim.world, player),
        "whoever rides into a house that bars their mount stands in it on foot"
    );
    for barred in [mare, crow] {
        assert!(
            mount::call(&mut sim.world, player, barred, SkillAim::None).is_err()
                && !mount::rides(&sim.world, player),
            "and calls no mount it bars inside it"
        );
    }

    let (mut sim, player) = play(town(house(true, "shut", false)));
    let crow = sim.id::<BodyDef>("crow");
    mount::call(&mut sim.world, player, crow, SkillAim::None).expect("a crow called in the lane");
    assert!(
        walks(&mut sim, player, StoreyPos::ground(HALL)),
        "a mount that flies carries its rider over a house"
    );
    let conn = sim.conn(1);
    for at in [None, Some(HALL)] {
        sim.send(conn, MountRequest::StepOff { at });
        sim.run(0.5);
        assert!(
            mount::rides(&sim.world, player),
            "and lets them off nowhere under its roof, at {at:?}"
        );
    }
}

/// Whatever reaches from one body to another reaches along a clear line, as far as its range
/// goes with a storey's height counted. A wall, a floor and a roof stand in the line; a window
/// and the open air do not. Whoever strikes from where the line is shut is walked to where it
/// is clear, and where no way leads to such a place the strike is refused in the game's words.
#[test]
fn nothing_reaches_through_a_wall_or_a_floor() {
    // An archer upstairs, a creature in the lane under the wall.
    let (mut sim, archer) = play(bows(town(house(true, "shut", false))));
    movement::relocate(&mut sim.world, archer, StoreyPos::new(UPSTAIRS, UP));
    let prey = dummy(&mut sim, UNDER_THE_WINDOW);
    assert_eq!(
        struck_from(&mut sim, archer, prey, 6.0),
        None,
        "a shot from upstairs in a house shut all round lands on nobody in the lane"
    );
    assert!(
        sim.errors(1).iter().any(|said| said == "Can't see them"),
        "and is refused in the game's words: {:?}",
        sim.errors(1)
    );
    assert_eq!(
        standing(&sim.world, archer),
        Some(StoreyPos::new(UPSTAIRS, UP)),
        "nor does the archer leave the room for it"
    );

    let (mut sim, archer) = play(bows(town(house(true, "shut", true))));
    movement::relocate(&mut sim.world, archer, StoreyPos::new(UPSTAIRS, UP));
    let prey = dummy(&mut sim, UNDER_THE_WINDOW);
    assert_eq!(
        struck_from(&mut sim, archer, prey, 10.0).map(|from| from.storey),
        Some(UP),
        "from beside a window the line is clear, and the shot lands from upstairs"
    );

    let (mut sim, archer) = play(bows(town(house(true, "open", false))));
    movement::relocate(&mut sim.world, archer, StoreyPos::new(UPSTAIRS, UP));
    let prey = dummy(&mut sim, UNDER_THE_WINDOW);
    assert_eq!(
        struck_from(&mut sim, archer, prey, 20.0).map(|from| from.storey),
        Some(Storey::GROUND),
        "with a way out of the house the archer comes down to where the line is clear"
    );

    // An area laid upstairs over a creature in the lane, and beside one upstairs.
    let (mut sim, user) = play(town(house(true, "shut", false)));
    movement::relocate(&mut sim.world, user, StoreyPos::new(UPSTAIRS, UP));
    let below = dummy(&mut sim, UNDER_THE_WINDOW);
    let beside = dummy(&mut sim, StoreyPos::new(Pos::new(10.5, 11.5), UP));
    let full = stat::effective(&sim.world, below, StatKind::Health);
    let quake = sim.id::<SkillDef>("quake");
    let conn = sim.conn(1);
    sim.send(
        conn,
        UseSkillRequest {
            skill: quake,
            aim: SkillAim::Point(StoreyPos::new(Pos::new(UPSTAIRS.x, UPSTAIRS.y + 1.0), UP)),
        },
    );
    assert!(
        sim.run_until(4.0, |world| {
            stat::effective(world, beside, StatKind::Health) < full
        }),
        "a skill's area lands on whoever stands in it on the user's storey"
    );
    sim.run(1.0);
    assert_eq!(
        stat::effective(&sim.world, below, StatKind::Health),
        full,
        "and on nobody a floor below it"
    );
    let defeated = sim.id("defeated");
    let laid = area::vfx::spawn(
        &mut sim.world,
        &VfxPlay::of(defeated),
        VfxSite::Area(PlacedShape::centred(
            Shape::Circle {
                radius: Meters(2.0),
            },
            UPSTAIRS,
            Radians::default(),
        )),
        Delivery {
            dealer: Some(user),
            ..Delivery::default()
        },
    )
    .expect("the effect");
    assert_eq!(
        (
            sim.world.get::<VfxInstance>(laid).map(|shown| shown.storey),
            standing(&sim.world, laid).map(|at| at.storey),
        ),
        (Some(UP), Some(UP)),
        "what is shown over an area lies on the storey of whoever dealt it"
    );

    // A blade and a wall between two bodies a step apart.
    let (mut sim, fighter) = play(town(house(true, "shut", false)));
    let inside: Pos<Meters> = Pos::new(HOUSE.x + 0.6, HOUSE.y + 2.5);
    movement::relocate(&mut sim.world, fighter, Pos::new(HOUSE.x - 0.5, inside.y));
    let prey = dummy(&mut sim, inside);
    assert_eq!(
        struck_from(&mut sim, fighter, prey, 6.0),
        None,
        "a blade reaches nobody through a wall, however near they stand"
    );

    // A blade and a bow at the foot of a tower, a creature on its open top.
    let (mut sim, fighter) = play(town(house(true, "open", false)));
    movement::relocate(&mut sim.world, fighter, TOWER_FOOT);
    let prey = dummy(&mut sim, StoreyPos::new(TOP_EDGE, UP));
    assert_eq!(
        struck_from(&mut sim, fighter, prey, 20.0).map(|from| from.storey),
        Some(UP),
        "a blade reaches nobody a floor above: its wielder goes up for the blow"
    );
    let (mut sim, archer) = play(bows(town(house(true, "open", false))));
    movement::relocate(&mut sim.world, archer, TOWER_FOOT);
    let prey = dummy(&mut sim, StoreyPos::new(TOP_EDGE, UP));
    assert_eq!(
        struck_from(&mut sim, archer, prey, 10.0),
        Some(StoreyPos::ground(TOWER_FOOT)),
        "and a bow does, from where its archer stands"
    );
}

/// Whatever is struck answers if it can: a creature struck from another storey comes for its
/// attacker over the climbs it takes, or answers along the same line when its strike is
/// ranged. One that can do neither gives up the fight and recovers, so it is never worn down
/// from where it cannot answer; a blow that fells it outright is a kill like any other. It
/// recovers from nothing others do to it from where it can answer them.
#[test]
fn a_creature_struck_from_where_it_cannot_answer_gives_up_and_recovers() {
    let tower = || bows(town(house(true, "open", false)));
    let health = |sim: &Sim, of: Entity| stat::effective(&sim.world, of, StatKind::Health);

    let (mut sim, archer) = play(tower());
    movement::relocate(&mut sim.world, archer, StoreyPos::new(TOP_EDGE, UP));
    let wolf = creature(&mut sim, "wolf", TOWER_FOOT);
    let full = health(&sim, wolf);
    let conn = sim.conn(1);
    sim.send(conn, AttackRequest { target: wolf });
    let mut hurt = false;
    sim.run_until(15.0, |world| {
        hurt |= stat::effective(world, wolf, StatKind::Health) < full;
        stat::is_dead(world, wolf)
    });
    assert!(hurt, "every strike from the tower's top lands");
    assert!(
        !stat::is_dead(&sim.world, wolf)
            && standing(&sim.world, wolf).is_some_and(|at| at.storey.is_ground()),
        "a creature that neither climbs nor strikes from afar is not worn down from where it \
         cannot answer"
    );
    ask(&mut sim, 1, StoreyPos::new(TOWER_TOP, UP));
    sim.run(3.0);
    assert_eq!(
        health(&sim, wolf),
        full,
        "it gives the fight up and recovers"
    );

    let (mut sim, archer) = play(tower().edit_settings(|settings| {
        let hero = &mut settings["player"];
        hero["stats"]["damage"] = json!(100.0);
    }));
    movement::relocate(&mut sim.world, archer, StoreyPos::new(TOP_EDGE, UP));
    let wolf = creature(&mut sim, "wolf", TOWER_FOOT);
    let conn = sim.conn(1);
    sim.send(conn, AttackRequest { target: wolf });
    assert!(
        sim.run_until(6.0, |world| stat::is_dead(world, wolf)),
        "a blow that fells it before it recovers is a kill like any other"
    );

    for (kind, answers_from) in [("climber", UP), ("slinger", Storey::GROUND)] {
        let (mut sim, archer) = play(tower());
        movement::relocate(&mut sim.world, archer, StoreyPos::new(TOP_EDGE, UP));
        let foe = creature(&mut sim, kind, TOWER_FOOT);
        let hale = health(&sim, archer);
        assert!(
            sim.run_until(20.0, |world| {
                stat::effective(world, archer, StatKind::Health) < hale
            }),
            "a {kind} answers whoever stands on the tower's top"
        );
        assert_eq!(
            standing(&sim.world, foe).map(|at| at.storey),
            Some(answers_from),
            "a {kind} answers from the storey its way or its line leads it to"
        );
    }

    let (mut sim, lookout) = play(tower());
    movement::relocate(&mut sim.world, lookout, StoreyPos::new(TOP_EDGE, UP));
    let hunter = sim.join(2);
    sim.equip(hunter, "sword");
    movement::relocate(&mut sim.world, hunter, Pos::new(16.5, 11.0));
    let wolf = creature(&mut sim, "wolf", Pos::new(22.5, 11.0));
    sim.run(1.0);
    let conn = sim.conn(2);
    sim.send(conn, AttackRequest { target: wolf });
    assert!(
        sim.run_until(15.0, |world| stat::is_dead(world, wolf)),
        "someone it cannot answer standing nearer keeps a creature from no blow it could \
         answer"
    );
}

/// A house keeps the weather out, hushes what sounds outside it and lights whoever is in it
/// as its kind says, and shows them no more of itself than the storey they are on and those
/// under it: its roof, its storeys above and all that stands on them are lifted off their
/// picture, and what they point at is the floor they see. Nobody outside sees into it, and a
/// floor under the open sky is seen by all.
#[test]
fn a_house_keeps_the_weather_out_and_shows_whoever_is_in_it_their_storey_and_those_under_it() {
    let warm = json!({
        "heard": 0.25,
        "ambient": [200, 150, 90],
        "grade": { "color": [255, 220, 180], "strength": 0.4, "warmth": 0.5 },
    });
    let game = town(house(true, "open", true))
        .edit("building", "house", |house| house["indoors"] = warm)
        .shader_on("falling", RAIN)
        .weather(
            "town",
            json!({
                "turns": 10.0,
                "spells": [{
                    "name": "storm",
                    "clouds": 1.0, "water": 1.0, "rain": 1.0,
                    "lasts": [60.0, 60.0],
                }],
                "rain": {
                    "drawn_by": { "shader": path("shader", "falling") },
                    "shells": [4.0],
                    "slant": 0.0,
                    "wets": 10.0,
                    "dries": 10.0,
                },
            }),
        );
    let (mut sim, _) = play(game);
    sim.world
        .insert_resource(WeatherClock(Some(TimeCourse::Held(0))));
    sim.tick();
    assert!(
        falling_on(&sim.world, LANE) > 0.0,
        "under a storm it rains in the lane"
    );
    for (what, at) in [
        ("a house's roof", HALL),
        ("a floor laid over the ground", TOWER_TOP),
    ] {
        assert_eq!(
            falling_on(&sim.world, at),
            0.0,
            "no rain falls on the ground under {what}"
        );
    }

    let content = sim.content().clone();
    let town = standing_in(&content);
    town.heights.warm(town.size.bounds());
    let ground = GroundHeights {
        heights: town.heights.clone(),
        liquid: town.liquid.clone(),
        stood: town.stood_on().clone(),
        bounds: town.size.bounds(),
    };
    // What a viewer pointing straight down at a place points at.
    let pointed = |shown: &ShownStoreys, at: Pos<Meters>| {
        let from = RenderOrigin::CORNER.world_point(at, Meters(50.0));
        let reach = PointerReach {
            round: at,
            reach: Meters(100.0),
        };
        ground
            .hit(
                &RenderOrigin::CORNER,
                Ray3d::new(from, Dir3::NEG_Y),
                reach,
                shown,
            )
            .map(|(_, storey)| storey)
    };
    let window = content
        .by_path::<PropDef>(&path("prop", "window"))
        .expect("the window");
    let set_in = |prop| {
        let mut sources = town.parts.every::<PropSource>().into_iter();
        let set = sources.find(|(_, source)| source.placed().is_some_and(|set| set.prop == prop));
        set.expect("it is set in").1.housed
    };
    let chest = town.whole(testkit::off()).housing(&PropPlacement {
        prop: window,
        at: UPSTAIRS,
        yaw: Degrees(0.0),
        scale: 1.0,
        rise: Meters(STOREY_HIGH),
    });
    let built: Vec<Option<HousedIn>> = town.pieces().map(|piece| piece.housed).collect();
    let house = town.building_at(HALL, Storey::GROUND).expect("the house");
    let [downstairs, upstairs, roof] =
        [0, 1, 2].map(|storey| Some(HousedIn::on(house.key, Storey(storey))));
    assert!(
        [downstairs, upstairs, roof]
            .iter()
            .all(|piece| built.contains(piece)),
        "a house is built a piece to a storey and one for its roof: {built:?}"
    );
    assert_eq!(
        (set_in(window), chest),
        (upstairs, upstairs),
        "what is set in a storey's wall and what stands on its floor are of that storey"
    );
    assert_eq!(
        (
            town.whole(testkit::off())
                .housing_at(UPSTAIRS, Meters(STOREY_HIGH + 2.0)),
            town.whole(testkit::off()).housing_at(HALL, Meters(2.0)),
        ),
        (upstairs, None),
        "a light is of the storey whose floor lies under it, and of none over the ground floor"
    );

    let viewed_from = |at: StoreyPos| ShownStoreys {
        inside: town.seen_inside(at),
    };
    let lifted_off = |view: &ShownStoreys| {
        [downstairs, upstairs, roof, chest]
            .map(|part| part.is_some_and(|part| part.lifted_from(view.housed())))
    };
    let lane = viewed_from(StoreyPos::ground(LANE));
    assert_eq!(lane, ShownStoreys::default(), "the lane is under the sky");
    assert!(
        lifted_off(&lane) == [false; 4],
        "from the lane the whole house is drawn"
    );
    assert_eq!(
        (
            lane.shows_on(&ground.stood, HALL, Storey::GROUND, Meters(0.0)),
            lane.shows_on(&ground.stood, UPSTAIRS, UP, Meters(0.0)),
            lane.shows_on(&ground.stood, TOWER_TOP, UP, Meters(0.0)),
        ),
        (true, false, true),
        "and of those in it only who stands on its ground floor, as on a top under the sky"
    );
    assert_eq!(
        (pointed(&lane, UPSTAIRS), pointed(&lane, TOWER_TOP)),
        (Some(Storey::GROUND), Some(UP)),
        "pointing at a house from outside means its ground, at an open top the top"
    );

    let hall = viewed_from(StoreyPos::ground(HALL));
    assert_eq!(
        lifted_off(&hall),
        [false, true, true, true],
        "past the door the roof and the storey above are lifted off, with what stands there"
    );
    assert!(
        !hall.shows_on(&ground.stood, UPSTAIRS, UP, Meters(0.0))
            && hall.shows_on(&ground.stood, TOWER_TOP, UP, Meters(0.0)),
        "nobody upstairs is shown to whoever stands downstairs"
    );
    assert_eq!(
        pointed(&hall, UPSTAIRS),
        Some(Storey::GROUND),
        "and pointing where upstairs lies means the floor they see"
    );

    let above = viewed_from(StoreyPos::new(UPSTAIRS, UP));
    assert_eq!(
        lifted_off(&above),
        [false, false, true, false],
        "upstairs only the roof stays off"
    );
    assert!(
        above.shows_on(&ground.stood, UPSTAIRS, UP, Meters(0.0))
            && above.shows_on(&ground.stood, HALL, Storey::GROUND, Meters(0.0)),
        "and whoever is on their storey or under it is shown"
    );
    assert_eq!(
        pointed(&above, UPSTAIRS),
        Some(UP),
        "pointing at their own floor means it"
    );

    let kind = content
        .by_path::<BuildingDef>(&path("building", "house"))
        .expect("the kind of house")
        .get(&content);
    let indoors = kind.indoors.expect("what its inside is");
    let inside = hall.inside.expect("a viewer in the hall");
    let hush = Hush(Some(HushedRooms {
        rooms: inside.rooms,
        heard: indoors.heard,
    }));
    let all_over = town.size.bounds();
    let in_the_hall = Rect::from_points([HALL, UPSTAIRS]);
    assert_eq!(
        (
            hush.heard_from(LANE),
            hush.heard_from(UPSTAIRS),
            hush.heard_over(all_over),
            hush.heard_over(in_the_hall),
            hush.heard_afar(),
        ),
        (0.25, 1.0, 0.25, 1.0, 0.25),
        "what sounds outside the house is hushed as far as its kind says, what sounds in it \
         isn't"
    );
    assert_eq!(Hush::default().heard_from(LANE), 1.0);

    let lit = (
        indoors.ambient.expect("its light in the shade"),
        indoors.grade.expect("its finish"),
    );
    let outdoors = IndoorLight::default();
    assert_eq!(
        outdoors.over(&town.light),
        (town.light.ambient, town.light.grade),
        "under the sky the view is lit as the area is"
    );
    let entering = outdoors.nearer(Some(indoors), 0.5);
    let entered = entering.nearer(Some(indoors), 0.5);
    assert_eq!(
        entered.over(&town.light),
        lit,
        "indoors it comes to the ambient light and the finish its kind names"
    );
    let (ambient, grade) = entering.over(&town.light);
    assert!(
        ambient != town.light.ambient
            && ambient != lit.0
            && grade.strength > town.light.grade.strength
            && grade.strength < lit.1.strength,
        "by way of what lies between: {ambient:?}, {grade:?}"
    );
    assert_eq!(
        entered.nearer(None, 0.5).nearer(None, 0.5),
        outdoors,
        "and goes back to the area's own out of the door"
    );
}

/// A skill that moves its user lands them where they could walk to, on whichever storey it is
/// aimed at, within how far up and down it says: a blink onto ground below, a leap up onto a
/// floor. What is built stops it short: a blink and a leap at a wall or a floor, a dash at what
/// it cannot walk through and at the edge of the floor it runs on. Only a blink that needs no
/// clear line passes a wall. Whoever aims at a storey nothing is laid on there, or one beyond
/// the move's reach, lands where the move could take them on the storey they stand on. Armed and
/// pointed at a place, the move aims where the pointer meets it: an open top seen from aside,
/// never the ground past it.
#[test]
fn a_move_by_a_skill_lands_where_its_mover_could_walk_within_its_reach() {
    let game = town(house(true, "open", false)).sfx(InterfaceSound::UiMove.into());
    let (mut sim, player) = play(game);
    let mut landed = |skill: &str, from: StoreyPos, to: StoreyPos| {
        sim.world
            .entity_mut(player)
            .remove::<movement::displace::Displacement>();
        movement::relocate(&mut sim.world, player, from);
        sim.run(0.1);
        let skill = sim.id::<SkillDef>(skill);
        let conn = sim.conn(1);
        sim.send(
            conn,
            UseSkillRequest {
                skill,
                aim: SkillAim::Point(to),
            },
        );
        sim.run(1.5);
        standing(&sim.world, player).expect("the player")
    };
    // The house's south wall lies along y = 13, its door at x = 13.
    let (outside, within) = (Pos::new(10.0, 16.0), Pos::new(10.0, 11.0));
    for skill in ["blink", "leap", "dash"] {
        let at = landed(skill, StoreyPos::ground(outside), StoreyPos::ground(within));
        assert!(
            at.storey.is_ground() && at.pos.y > 13.0 && at.pos.y < 16.0,
            "a {skill} at a house's wall stops before it: {at:?}"
        );
        let at = landed(
            skill,
            StoreyPos::ground(LANE),
            StoreyPos::ground(Pos::new(LANE.x, HALL.y)),
        );
        assert!(
            at.storey.is_ground() && at.pos.y < 13.0,
            "and goes in by its open door: {at:?}"
        );
    }
    let at = landed("hop", StoreyPos::ground(outside), StoreyPos::ground(within));
    assert_eq!(
        at,
        StoreyPos::ground(within),
        "a blink that needs no clear line passes the wall"
    );

    let over_the_lane = StoreyPos::ground(Pos::new(UPSTAIRS.x, 16.0));
    for skill in ["blink", "hop", "leap", "dash"] {
        let at = landed(skill, StoreyPos::new(UPSTAIRS, UP), over_the_lane);
        assert!(
            at.storey == UP && at.pos.y > UPSTAIRS.y && at.pos.y < 13.0,
            "a {skill} upstairs toward the lane stays upstairs, within its walls: {at:?}"
        );
    }
    let at = landed(
        "leap",
        StoreyPos::ground(HALL),
        StoreyPos::new(Pos::new(HALL.x, UPSTAIRS.y), UP),
    );
    assert!(
        at.storey.is_ground(),
        "a leap goes up through no floor: {at:?}"
    );

    let off_the_top = StoreyPos::ground(Pos::new(20.0, TOWER_TOP.y));
    for skill in ["blink", "leap"] {
        assert_eq!(
            landed(skill, StoreyPos::new(TOWER_TOP, UP), off_the_top),
            off_the_top,
            "a {skill} off an open top comes down to the ground it is aimed at"
        );
    }
    for skill in ["hop", "dash"] {
        let at = landed(skill, StoreyPos::new(TOWER_TOP, UP), off_the_top);
        assert!(
            at.storey == UP && at.pos.x >= TOWER.x && at.pos.x < TOWER_TOP.x,
            "a {skill}, which comes down no step so deep, stays on it: {at:?}"
        );
    }
    let on_top = StoreyPos::new(TOWER_TOP, UP);
    assert_eq!(
        landed("leap", StoreyPos::ground(TOWER_FOOT), on_top),
        on_top,
        "a leap that reaches as high lands up on the top it is aimed at"
    );
    let at = landed("blink", StoreyPos::ground(TOWER_FOOT), on_top);
    assert!(
        at.storey.is_ground(),
        "a blink that goes no higher than a step stays on the ground: {at:?}"
    );

    let open = Pos::new(LANE.x + 4.0, LANE.y);
    for storey in [UP, Storey(9)] {
        assert_eq!(
            landed(
                "leap",
                StoreyPos::ground(LANE),
                StoreyPos::new(open, storey)
            ),
            StoreyPos::ground(open),
            "a leap aimed at storey {storey:?}, which nothing is laid on there, lands on the ground"
        );
    }

    let content = sim.content().clone();
    let town = standing_in(&content);
    town.heights.warm(town.size.bounds());
    sim.world.insert_resource(GroundHeights {
        heights: town.heights.clone(),
        liquid: town.liquid.clone(),
        stood: town.stood_on().clone(),
        bounds: town.size.bounds(),
    });
    sim.world.insert_resource(RenderOrigin::CORNER);
    sim.world.insert_resource(PointerReach {
        round: TOWER_FOOT,
        reach: Meters(100.0),
    });
    sim.world.insert_resource(MyClient(Some(ClientId(1))));
    sim.world.insert_resource(MyCharacter(Some(player)));
    sim.world.init_resource::<Aiming>();
    movement::relocate(&mut sim.world, player, StoreyPos::ground(TOWER_FOOT));
    let blink = sim.id::<SkillDef>("blink");
    aim::arm(&mut sim.world, blink, Rank(1));
    for (what, spot) in [
        ("an open top", on_top),
        ("the ground", StoreyPos::ground(LANE)),
    ] {
        let height = render::stood_height(&sim.world, spot.pos, spot.storey);
        let at = RenderOrigin::CORNER.world_point(spot.pos, height);
        let eye = RenderOrigin::CORNER.world_point(
            Pos::new(spot.pos.x - 8.0, spot.pos.y + 8.0),
            Meters(height.0 + 10.0),
        );
        let pointer = Ray3d::new(eye, Dir3::new(at - eye).expect("a look"));
        let pointed = Pointed::along(&sim.world, pointer);
        let aimed = match claims::claim_at(&mut sim.world, Some(&pointed)) {
            ClickClaim::AimAt(aimed) => Some(aimed),
            _ => None,
        };
        assert!(
            aimed.is_some_and(
                |aimed| aimed.storey == spot.storey && aimed.pos.distance_to(spot.pos) < 0.01
            ),
            "a blink armed and pointed at {what} from aside aims where the pointer meets it: \
             {aimed:?}, not {spot:?}"
        );
    }
}

/// What is laid over the ground where nobody could stand on it is refused: a floor that is
/// the ground laid above the ground, a climb that ends on a storey no floor lies on there, a
/// flight whose top rises to nothing, which a player could walk to but never up, and a flight
/// with no room to stand at its foot.
#[test]
fn a_floor_or_a_climb_laid_where_nobody_could_stand_is_refused() {
    let rules = |game: Game| -> Vec<&'static str> {
        let report = game.try_load().err().expect("refused");
        report
            .errors
            .iter()
            .map(|error| error.problem.rule)
            .collect()
    };
    let laid = |change: &dyn Fn(&mut Value)| {
        town(house(true, "open", false))
            .row(
                "floor",
                "turf",
                json!({ "made_of": path("terrain", testkit::TURF) }),
            )
            .edit_scene("town", |scene| change(scene))
    };
    assert_eq!(
        rules(laid(
            &|scene| scene[1]["floor"] = json!(path("floor", "turf"))
        )),
        [
            "a floor of ground above the ground",
            "a climb to a storey with no floor where it ends"
        ],
        "which leaves the ladder up to it leading nowhere"
    );
    assert_eq!(
        rules(laid(&|scene| scene[2]["storeys"] = json!([0, 2]))),
        ["a climb to a storey with no floor where it ends"]
    );
    assert_eq!(
        rules(laid(&|scene| {
            scene.as_array_mut().expect("a scene").push(json!({
                "type": "way", "way": path("way", "stairs"),
                "points": [{ "x": 20.0, "y": 20.0 }, { "x": 24.0, "y": 20.0 }],
            }));
        })),
        ["steps that lead up to nothing"],
        "a flight standing on level ground"
    );
    assert_eq!(
        rules(laid(&|scene| {
            scene[0]["storeys"][0]["stairs"][0]["at"] = json!([1, 2]);
        })),
        ["stairs with no room for them"],
        "a flight whose foot leaves no room to stand clear of the wall behind it"
    );
}

/// Every body walks as the body of a new character does, so a game that makes it wider can have
/// stairs too narrow for it: worth a look, and no reason to refuse the body.
#[test]
fn stairs_only_too_narrow_for_the_games_own_body_are_to_look_at() {
    let narrow = |game: Game| {
        let told = "stairs the game's bodies are too wide for";
        game.flaws().contains(&told)
    };
    let laid = || town(house(true, "open", false));
    assert!(!narrow(laid()));
    let wider = laid().edit("body", "hero", |hero| {
        hero["hitbox"]["radius"] = json!(0.5);
    });
    assert!(narrow(wider), "a wider body");
    let nearer = laid().edit_scene("town", |scene| {
        scene[0]["storeys"][0]["stairs"][0]["at"] = json!([2, 2]);
    });
    assert!(narrow(nearer), "a flight nearer the wall behind its foot");
}

/// The stairs of a house may be lengths of a prop climbed as a ladder is, and a thing set on a
/// storey stands on the floor there, as far over it as it is lifted.
#[test]
fn a_house_takes_a_ladder_for_its_stairs_and_what_is_set_upstairs_stands_on_the_floor_there() {
    let laddered = town(house(true, "open", false))
        .edit("building", "house", |house| {
            house["stairs"] = json!({
                "made_of": path("prop", "rung"), "apart": 1.0, "width": 0.6,
                "climbed": { "move": "climb", "pace": 0.5 },
            });
        })
        .edit_scene("town", |scene| {
            let set = |lift: f64| {
                json!({
                    "type": "thing", "prop": path("prop", "rung"), "storey": 1, "lift": lift,
                    "at": { "x": UPSTAIRS.x, "y": UPSTAIRS.y },
                })
            };
            let scene = scene.as_array_mut().expect("a scene");
            scene.extend([set(0.0), set(0.25)]);
        });
    let (mut sim, player) = play(laddered);
    let content = sim.content().clone();
    let town = standing_in(&content);
    let floor = town.whole(testkit::off()).height_at(UPSTAIRS, UP).0
        - town.heights.whole(testkit::off()).height_at(UPSTAIRS).0;
    let set: Vec<f64> = (town.placed_props())
        .filter(|prop| prop.at == UPSTAIRS)
        .map(|prop| prop.rise.0)
        .collect();
    assert_eq!(set.len(), 2);
    for (rise, lift) in set.iter().zip([0.0, 0.25]) {
        assert!((rise - floor - lift).abs() < 1e-6, "{rise} over {floor}");
    }
    let up_the_tower =
        |prop: &&PropPlacement| (TOWER.x - 0.1..=TOWER.x).contains(&prop.at.x) && prop.at.y == 10.0;
    let lengths: Vec<f32> = (town.placed_props())
        .filter(up_the_tower)
        .map(|prop| prop.yaw.0)
        .collect();
    assert!(!lengths.is_empty());
    assert!(
        lengths.iter().all(|yaw| (yaw - 90.0).abs() < 1e-3),
        "a ladder up to the east stands across the way, its front to the west: {lengths:?}"
    );
    assert!(
        walks(&mut sim, player, StoreyPos::new(UPSTAIRS, UP)),
        "the ladder is climbed: at {:?}",
        standing(&sim.world, player)
    );
}

/// Sends the player of `client` walking to `to`.
fn ask(sim: &mut Sim, client: u32, to: StoreyPos) {
    static ASKED: AtomicU32 = AtomicU32::new(1);
    let conn = sim.conn(client);
    sim.send(
        conn,
        MoveRequest {
            pos: to.pos,
            storey: to.storey,
            seq: MoveSeq(ASKED.fetch_add(1, Ordering::Relaxed)),
        },
    );
}

/// The first player asks for `to`, and whether they come to stand there.
fn walks(sim: &mut Sim, player: Entity, to: StoreyPos) -> bool {
    ask(sim, 1, to);
    sim.run_until(30.0, |world| standing(world, player) == Some(to))
}

/// The first player sets on `prey`: where they stand as their first blow lands on it within
/// `seconds`, none when none does. A blow lands only along a clear line.
fn struck_from(sim: &mut Sim, striker: Entity, prey: Entity, seconds: f32) -> Option<StoreyPos> {
    let full = stat::effective(&sim.world, prey, StatKind::Health);
    let conn = sim.conn(1);
    sim.send(conn, AttackRequest { target: prey });
    let landed = sim.run_until(seconds, |world| {
        stat::effective(world, prey, StatKind::Health) < full
    });
    if !landed {
        return None;
    }
    let content = sim.content().clone();
    let end = |of: Entity| ReachEnd {
        at: standing(&sim.world, of).expect("a body"),
        over: movement::top_of(&sim.world, of),
    };
    assert!(
        standing_in(&content).whole(testkit::off()).sees(
            end(striker),
            end(prey),
            SkyOver::of(&sim.world)
        ),
        "a blow lands along a clear line: from {:?} on {:?}",
        end(striker),
        end(prey)
    );
    standing(&sim.world, striker)
}

/// A creature turned hostile that stands where it's put and never strikes back.
fn dummy(sim: &mut Sim, at: impl Into<StoreyPos>) -> Entity {
    let dummy = creature(sim, "dummy", at);
    sim.world.entity_mut(dummy).insert(Attitude::Hostile);
    dummy
}

fn creature(sim: &mut Sim, kind: &str, at: impl Into<StoreyPos>) -> Entity {
    let (area, def) = (sim.id::<AreaDef>("town"), sim.id::<NpcDef>(kind));
    let creature = npc::spawn(&mut sim.world, def, at, area, None);
    sim.tick();
    creature
}

fn standing_in(content: &Content) -> &Area {
    let id = content
        .by_path::<AreaDef>(&path("area", "town"))
        .expect("the town");
    area::load(content, id)
}

/// Nothing a population lays under the open sky is rolled a place inside a house, and what is
/// laid in a house lives in it.
#[test]
fn a_population_lives_in_no_house_but_the_one_it_is_laid_in() {
    let dummies = json!([{ "what": path("npc", "dummy") }]);
    let game = town(house(true, "open", false)).edit_scene("town", |scene| {
        let laid = scene.as_array_mut().expect("the town's scene");
        laid.push(json!({
            "type": "life", "who": dummies,
            "outline": testkit::box_border([6.0, 6.0, 12.0, 14.0]),
            "count": 12,
        }));
        laid.push(json!({
            "type": "life", "who": dummies,
            "outline": testkit::box_border([HALL.x - 3.5, HALL.y - 2.0, 2.0, 2.0]),
            "count": 3,
        }));
    });
    let (mut sim, _) = play(game);
    let content = sim.content().clone();
    let town = standing_in(&content);
    let mut kept = sim.world.query_filtered::<&Position, With<Spawned>>();
    let indoors = kept
        .iter(&sim.world)
        .filter(|at| town.building_at(at.pos, Storey::GROUND).is_some())
        .count();
    assert_eq!(kept.iter(&sim.world).count(), 15);
    assert_eq!(
        indoors, 3,
        "the life laid in the house lives in it, and nothing of the one round it does"
    );
}

/// A world playing `game`'s town: walks, skills and what they play out, creatures and their
/// scripts, statuses and mounts. Its first player stands in the lane, a sword in hand.
fn play(game: Game) -> (Sim, Entity) {
    let mut sim = Sim::new(game.load());
    sim.serve("town")
        .accept::<MoveRequest>()
        .accept::<AttackRequest>()
        .accept::<UseSkillRequest>()
        .accept::<MountRequest>()
        .add((
            area::weather::turn_sky,
            movement::displace::land,
            movement::move_request,
            combat::request,
            skill::using::request,
            mount::seat::requests,
            actor::playing::progress,
        ))
        .add(skill::hotbar::settle_basic_attack)
        .plan((
            status::aspect::SettleAspects::default(),
            status::aspect::TickAspects::default(),
        ))
        .plan(skill::using::StepSkillUses::default())
        .plan((
            engine::systems::roster::ListRoster::default(),
            npc::ApproachWatchers::default(),
            engine::core::script::run::FlowRunner::default(),
            npc::body::DriveBodies::default(),
            movement::AdvanceWalks::default(),
        ))
        .plan(mount::UnseatRiders::default())
        .plan(stat::SettleVitals::default())
        .add(combat::defeats)
        .plan(actor::SettleActions::default());
    engine::systems::spawn_scripts(&mut sim.world);
    held_ground::hold_whole(&mut sim.world);
    let player = sim.join(1);
    sim.equip(player, "sword");
    sim.tick();
    (sim, player)
}

/// `game` with its characters striking from as far as a bow shoots.
fn bows(game: Game) -> Game {
    game.edit_settings(|settings| {
        let hero = &mut settings["player"];
        hero["stats"]["range"] = json!(8.0)
    })
}

/// The house: one room on each of its two storeys, a flight between them when it has one, a
/// door in the middle of its south wall that passes what `door` says, and a window upstairs
/// over the door when `window`.
fn house(flight: bool, door: &str, window: bool) -> Value {
    let mut ground = json!({
        "rooms": [[[0, 0], [16, 0], [16, 10], [0, 10]]],
        "openings": [{ "at": [10, 10], "passes": door }],
    });
    if flight {
        ground["stairs"] = json!([{ "at": [3, 2], "rises": "east" }]);
    }
    let mut upper = json!({});
    if window {
        upper["openings"] = json!([{ "at": [10, 10], "prop": path("prop", "window"), "up": 1.0 }]);
    }
    json!({
        "type": "building",
        "building": path("building", "house"),
        "at": { "x": HOUSE.x, "y": HOUSE.y },
        "storeys": [ground, upper],
    })
}

/// A town of level ground parted by rock along its east, a pen of rock in its south-west
/// corner: `house`, a tower with a ladder up it, and a ladder over the rock. Its creatures are
/// a dummy, and three that hunt whoever comes near: a wolf, a climber that takes ladders, and
/// a slinger that strikes from afar.
fn town(house: Value) -> Game {
    let grey = [0.5, 0.5, 0.5, 1.0];
    let stone = path("material", "stone");
    let mut rows = vec![".".repeat(48); 32];
    for row in &mut rows {
        row.replace_range(40..41, "#");
    }
    for (row, walled) in [
        (24, "#####"),
        (25, "#...#"),
        (26, "#...#"),
        (27, "#...#"),
        (28, "#####"),
    ] {
        rows[row].replace_range(2..7, walled);
    }
    let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
    let point = |at: Pos<Meters>| json!({ "x": at.x, "y": at.y });
    let top = [(0.0, 0.0), (4.0, 0.0), (4.0, 4.0), (0.0, 4.0)]
        .map(|(east, south)| json!({ "x": TOWER.x + east, "y": TOWER.y + south }));
    let scene = json!([
        house,
        {
            "type": "floor", "floor": path("floor", "slab"), "outline": top,
            "height": TOP_HIGH, "storey": 1,
        },
        {
            "type": "way", "way": path("way", "ladder"),
            "points": [point(Pos::new(TOWER.x - 0.1, 10.0)), point(Pos::new(TOWER.x, 10.0))],
            "storeys": [0, 1],
        },
        {
            "type": "way", "way": path("way", "ladder"),
            "points": [point(Pos::new(39.3, 10.0)), point(Pos::new(41.7, 10.0))],
        },
    ]);
    let mut clips = body_clips();
    clips.extend(["sit", "climb"].map(|made| (made, Seconds(0.4))));
    let game = Game::new()
        .body_of("hero", &clips, json!({}))
        .plays("hero", json!({ "perch": "sit", "climb": "climb" }))
        .sfx("creak")
        .shader_on("stone", engine::systems::area::stages::PROP)
        .row(
            "material",
            "stone",
            json!({
                "drawn_by": { "shader": path("shader", "stone") },
                "footstep": path("sound", "creak"),
            }),
        )
        .row(
            "wall",
            "plain",
            json!({ "made_of": stone, "height": STOREY_HIGH, "thick": 0.2 }),
        )
        .row(
            "floor",
            "slab",
            json!({ "made_of": stone }),
        )
        .row(
            "way",
            "stairs",
            json!({ "width": 1.0, "steps": { "made_of": stone, "rise": 0.25, "going": 0.3 } }),
        )
        .row(
            "way",
            "ladder",
            json!({
                "width": 0.6,
                "steps": {
                    "made_of": path("prop", "rung"), "apart": 1.0,
                    "climbed": { "move": "climb", "pace": 0.5 },
                },
            }),
        )
        .row(
            "building",
            "house",
            json!({
                "walls": [path("wall", "plain")],
                "inner": path("wall", "plain"),
                "floor": path("floor", "slab"),
                "door": path("prop", "door"),
                "stairs": { "made_of": stone, "rise": 0.25, "going": 0.3 },
                "mounts": true,
                "roof": { "shape": "flat", "eaves": 0.2, "verge": 0.2, "material": stone, "thick": 0.1 },
            }),
        )
        .prop_of(
            "door",
            box_glb(Vec3::new(1.0, 2.0, 0.4), "wood", grey),
            json!({ "footprint": [], "opening": { "passes": "shut" } }),
        )
        .prop_of(
            "window",
            box_glb(Vec3::new(0.6, 0.8, 0.3), "wood", grey),
            json!({
                "footprint": [],
                "opening": { "passes": "sight" },
            }),
        )
        .prop("rung", json!([]))
        .area("town", &Map::of(&rows), scene)
        .hero("town", LANE.x, LANE.y)
        .sword()
        .edit("item", "sword", |sword| {
            sword["skills"] = json!(
                ["strike", "quake", "blink", "hop", "dash", "leap"].map(|skill| path("skill", skill))
            );
        })
        .row(
            "skill",
            "quake",
            json!({
                "name": "Quake",
                "icon": "icons/strike.png",
                "target": "enemy",
                "range": 3.0,
                "area": { "circle": { "radius": 6.0 } },
                "points": [1],
                "script": chain(json!({ "when_used": {} }), json!([
                    { "animate": { "move": "attack" } },
                    { "damage": {
                        "type": "none",
                        "amount": { "type": "stat", "stat": "damage" },
                        "who": told("targets"),
                    } },
                ])),
            }),
        )
        .npc("dummy", 100.0, json!({}))
        .npc("wolf", 30.0, hunting(8.0))
        .npc("climber", 30.0, hunting(8.0))
        .npc("slinger", 30.0, hunting(8.0))
        .edit("npc", "climber", |climber| climber["climbs"] = json!(true))
        .edit("npc", "slinger", |slinger| {
            slinger["stats"]["range"] = json!(10.0)
        })
        .status("rooted",
            json!({
                "name": "Rooted",
                "icon": "icons/strike.png",
                "kind": "debuff",
                "while_active": [{ "ban": { "acts": ["move"] } }],
            }),
        )
        .body("mare", 2.0)
        .body("crow", 2.0)
        .ridden(
            "mare",
            json!({
                "name": "Grey Mare",
                "seat": { "joint": "body" },
                "rides": "perch",
                "travels": "riding",
                "reach": 3.0,
                "barred": "step_off",
            }),
        )
        .ridden(
            "crow",
            json!({
                "name": "Stormcrow",
                "seat": { "joint": "body" },
                "rides": "perch",
                "travels": { "flying": { "height": 6.0, "eases": 1.0 } },
                "reach": 3.0,
            }),
        )
        .sfx("ui_refuse")
        .shader("damage_pop")
        .vfx("defeated");
    let game = [
        ("blink", json!({ "by": { "vanish": { "seconds": 0.0 } } })),
        (
            "hop",
            json!({ "by": { "vanish": { "seconds": 0.0, "clear": false } }, "down": 1.0 }),
        ),
        ("dash", json!({ "by": { "ground": { "speed": 10.0 } } })),
        (
            "leap",
            json!({ "by": { "air": { "seconds": 0.6, "arc": 2.2 } }, "up": 4.5 }),
        ),
    ]
    .into_iter()
    .fold(game, |game, (skill, mut moves)| {
        moves["to"] = json!({ "type": "aim" });
        game.row(
            "skill",
            skill,
            json!({
                "name": skill,
                "icon": "icons/strike.png",
                "target": "spot",
                "range": 20.0,
                "points": [1],
                "script": chain(json!({ "when_used": {} }), json!([{ "move": moves }])),
            }),
        )
    });
    ["wolf", "climber", "slinger"]
        .into_iter()
        .fold(game, |game, kind| {
            game.edit("npc", kind, |npc| {
                npc["skills"] = json!([{ "skill": path("skill", "strike") }]);
            })
        })
}
