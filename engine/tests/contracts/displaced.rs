use std::collections::BTreeMap;

use bevy::math::{Vec2, Vec3};
use bevy_ecs::prelude::*;
use engine::core::geometry::facing_from;
use engine::core::ground::{GroundSize, Heightfield, LiquidSurface, SAMPLES_PER_METER};
use engine::core::math::Pos;
use engine::core::units::{MeterPos, Meters, Seconds, Storey};
use engine::systems::actor::held::Wielded;
use engine::systems::actor::{self, Actor};
use engine::systems::area::{self, AreaDef, PropDef};
use engine::systems::class::NodeKey;
use engine::systems::combat::Attitude;
use engine::systems::held_ground;
use engine::systems::movement::displace::{self, Displacement};
use engine::systems::movement::{self, position};
use engine::systems::npc::{self, NpcDef};
use engine::systems::skill::{self, Rank, SkillAim, SkillDef, UseSkillRequest};
use engine::systems::stat;
use engine::systems::status::{self, StatusEffectDef};
use serde_json::{Value, json};
use testkit::{
    Game, HEIGHTS, Map, Sim, box_footprint, box_glb, chain, path, roof_glb, round_footprint,
    script, told,
};

/// Where a mover starts on a lane of the course and where it is sent, by the lane's row.
const FROM: f64 = 4.0;
const TO: f64 = 12.0;
/// The lanes of the course, each by the row it runs along: open ground, a wall taller than the
/// mover, a fence lower than it, a fence a stride from the start, a bank, a tree whose crown
/// hangs over the lane, a pond, and rock round a pocket of ground nobody walks to.
const OPEN: f64 = 4.0;
const WALL: f64 = 10.0;
const FENCE: f64 = 16.0;
const NEAR_FENCE: f64 = 22.0;
const BANK: f64 = 28.0;
const TREE: f64 = 34.0;
const POND: f64 = 40.0;
const POCKET: f64 = 44.5;
/// Where what stands across a lane stands along it.
const ACROSS: f64 = 8.0;
const SIZE: GroundSize = GroundSize {
    width: 16,
    height: 48,
};

#[test]
fn a_move_lands_as_far_along_its_line_as_its_way_and_the_ground_let_it() {
    let (mut sim, player, _) = course();
    let landed = |sim: &mut Sim, skill: &str, lane: f64| {
        place(sim, player, Pos::new(FROM, lane));
        use_skill(sim, skill, SkillAim::Point(Pos::new(TO, lane).into()));
        sim.run(1.5);
        position(&sim.world, player).expect("position")
    };
    let aimed = |at: Pos<Meters>, lane: f64| at.distance(Pos::new(TO, lane)) < Meters(0.01);
    let short_of =
        |at: Pos<Meters>, lane: f64, edge: f64| at.y == lane && at.x > FROM + 1.0 && at.x < edge;

    for skill in ["blink", "teleport", "dash", "leap"] {
        let at = landed(&mut sim, skill, OPEN);
        assert!(aimed(at, OPEN), "{skill} over open ground lands at {at:?}");
    }

    let at = landed(&mut sim, "blink", WALL);
    assert!(
        short_of(at, WALL, ACROSS),
        "a blink stops at a wall: {at:?}"
    );
    let at = landed(&mut sim, "teleport", WALL);
    assert!(
        aimed(at, WALL),
        "a blink that needs no clear line passes it: {at:?}"
    );
    let at = landed(&mut sim, "leap", WALL);
    assert!(
        short_of(at, WALL, ACROSS),
        "a leap stops at what is higher than its arc: {at:?}"
    );

    let at = landed(&mut sim, "blink", FENCE);
    assert!(
        aimed(at, FENCE),
        "a blink passes what its user sees over: {at:?}"
    );
    let at = landed(&mut sim, "leap", FENCE);
    assert!(
        aimed(at, FENCE),
        "a leap clears a fence under the top of its arc: {at:?}"
    );
    let at = landed(&mut sim, "dash", FENCE);
    assert!(
        short_of(at, FENCE, ACROSS),
        "a dash stops at what it cannot walk through: {at:?}"
    );

    let at = landed(&mut sim, "leap", NEAR_FENCE);
    assert!(
        at.y == NEAR_FENCE && at.x > FROM + 1.5 && at.x < TO - 0.5,
        "a leap whose arc has not risen over a fence lands short, on a steeper arc that has: {at:?}"
    );

    let at = landed(&mut sim, "blink", BANK);
    assert!(
        short_of(at, BANK, ACROSS),
        "a bank that hides the far side stops a blink: {at:?}"
    );
    let at = landed(&mut sim, "blink", TREE);
    assert!(
        aimed(at, TREE),
        "a crown over open ground stops nobody under it: {at:?}"
    );

    let at = landed(&mut sim, "blink", POND);
    assert!(aimed(at, POND), "liquid never blocks a line: {at:?}");
    let at = landed(&mut sim, "leap", POND);
    assert!(aimed(at, POND), "nor an arc: {at:?}");
    let at = landed(&mut sim, "dash", POND);
    assert!(
        short_of(at, POND, ACROSS),
        "a dash stops at the liquid's edge: {at:?}"
    );

    place(&mut sim, player, Pos::new(FROM, POCKET));
    use_skill(
        &mut sim,
        "teleport",
        SkillAim::Point(Pos::new(13.5, POCKET).into()),
    );
    sim.run(0.3);
    let at = position(&sim.world, player).expect("position");
    assert!(
        at.y == POCKET && at.x > 9.0 && at.x < 11.0,
        "no move lands on ground its mover could not walk to: {at:?}"
    );

    place(&mut sim, player, Pos::new(10.4, POCKET));
    sim.forget_notified();
    use_skill(
        &mut sim,
        "teleport",
        SkillAim::Point(Pos::new(13.5, POCKET).into()),
    );
    sim.run(0.3);
    assert_eq!(
        (position(&sim.world, player), sim.errors(1).pop()),
        (
            Some(Pos::new(10.4, POCKET)),
            Some("There's no room to land there".to_owned())
        ),
        "a move with less than half a metre to cover is refused"
    );
}

#[test]
fn a_dash_and_a_leap_take_their_time_and_only_their_landing_counts() {
    let (mut sim, player, _) = course();

    place(&mut sim, player, Pos::new(FROM, OPEN));
    use_skill(&mut sim, "dash", SkillAim::Point(Pos::new(TO, OPEN).into()));
    sim.run(0.4);
    let under_way = displace::standing(&sim.world, player).expect("standing");
    assert!(
        sim.world.get::<Displacement>(player).is_some()
            && under_way.x > FROM + 1.0
            && under_way.x < TO - 1.0
            && position(&sim.world, player) == Some(Pos::new(FROM, OPEN)),
        "a dash under way is told as a record, and its mover is put nowhere until it lands"
    );
    walk(&mut sim, Pos::new(FROM, OPEN + 2.0));
    sim.run(0.8);
    assert_eq!(
        (
            position(&sim.world, player),
            sim.world.get::<Displacement>(player).is_some(),
            carries(&sim, player, "arrived"),
            carries(&sim, player, "stepped"),
        ),
        (Some(Pos::new(TO, OPEN)), false, true, false),
        "it lands where it was going, walking held meanwhile, and crossing a plate triggers nothing"
    );

    use_skill(
        &mut sim,
        "dash",
        SkillAim::Point(Pos::new(ACROSS, OPEN).into()),
    );
    sim.run(1.0);
    assert!(
        carries(&sim, player, "stepped"),
        "what a move lands on is triggered"
    );

    lift(&mut sim, player, &["arrived"]);
    place(&mut sim, player, Pos::new(FROM, FENCE));
    use_skill(
        &mut sim,
        "leap",
        SkillAim::Point(Pos::new(TO, FENCE).into()),
    );
    sim.run(0.3);
    let aloft = displace::standing(&sim.world, player).expect("standing");
    assert!(
        aloft.y > 1.0,
        "a leap carries its mover over the ground: {aloft:?}"
    );
    hold(&mut sim, player, "shackled", 2.0);
    sim.run(1.0);
    assert_eq!(
        (
            position(&sim.world, player),
            carries(&sim, player, "arrived")
        ),
        (Some(Pos::new(TO, FENCE)), false),
        "a move that has begun runs to its end, though what cut its skill short keeps the rest of it"
    );
    lift(&mut sim, player, &["shackled"]);

    hold(&mut sim, player, "rooted", 5.0);
    sim.forget_notified();
    use_skill(
        &mut sim,
        "blink",
        SkillAim::Point(Pos::new(FROM, FENCE).into()),
    );
    sim.run(0.3);
    assert_eq!(
        (
            position(&sim.world, player),
            carries(&sim, player, "blocked"),
            sim.errors(1).pop(),
        ),
        (
            Some(Pos::new(TO, FENCE)),
            true,
            Some("Rooted: you can't be moved".to_owned())
        ),
        "whoever is kept from moving is not moved by a skill of their own"
    );
    lift(&mut sim, player, &["rooted", "blocked"]);

    place(&mut sim, player, Pos::new(FROM, OPEN));
    use_skill(
        &mut sim,
        "crawl",
        SkillAim::Point(Pos::new(TO, OPEN).into()),
    );
    sim.run(1.0);
    use_skill(
        &mut sim,
        "teleport",
        SkillAim::Point(Pos::new(FROM + 1.0, WALL).into()),
    );
    sim.run(0.2);
    let hopped = position(&sim.world, player);
    sim.run(4.0);
    assert_eq!(
        (hopped, position(&sim.world, player)),
        (
            Some(Pos::new(FROM + 1.0, WALL)),
            Some(Pos::new(FROM + 1.0, WALL))
        ),
        "a move that begins on one under way replaces it"
    );
}

#[test]
fn a_skill_moves_someone_else_unless_they_are_exempt_and_works_out_where_from_whom_it_reads() {
    let (mut sim, player, dummy) = course();
    let stands = |sim: &mut Sim, who: Entity, at: Pos<Meters>| place(sim, who, at);
    let home = Pos::new(FROM, OPEN);
    let far = Pos::new(FROM + 6.0, OPEN);

    stands(&mut sim, player, home);
    stands(&mut sim, dummy, far);
    hold(&mut sim, dummy, "rooted", 30.0);
    use_skill(&mut sim, "pull", SkillAim::Actor(dummy));
    sim.run(1.5);
    let pulled = position(&sim.world, dummy).expect("position");
    assert!(
        pulled.distance(Pos::new(FROM + 1.0, OPEN)) < Meters(0.01),
        "a pull takes its target to the point read for it, rooted or not: {pulled:?}"
    );
    assert_eq!(
        sim.world.get::<Actor>(dummy).map(|actor| actor.facing),
        Some(facing_from(pulled, home)),
        "someone moved by another is turned to who moved them"
    );
    lift(&mut sim, dummy, &["rooted"]);

    stands(&mut sim, dummy, far);
    hold(&mut sim, dummy, "anchored", 30.0);
    use_skill(&mut sim, "pull", SkillAim::Actor(dummy));
    sim.run(1.5);
    assert_eq!(
        (
            position(&sim.world, dummy),
            carries(&sim, player, "blocked")
        ),
        (Some(far), true),
        "whoever is exempt from being moved stays, and the script takes its blocked way"
    );
    lift(&mut sim, dummy, &["anchored"]);
    lift(&mut sim, player, &["blocked"]);

    use_skill(&mut sim, "strike", SkillAim::Actor(dummy));
    sim.run(0.15);
    let dagger = sim.id::<PropDef>("dagger");
    assert_eq!(
        sim.world
            .get::<Wielded>(player)
            .map(|wielded| wielded.tool.prop),
        Some(dagger),
        "a prop a script puts in a hand shows there"
    );
    let behind = position(&sim.world, player).expect("position");
    let facing = sim.world.get::<Actor>(dummy).expect("an actor").facing;
    let back = far
        + engine::core::math::Offset::new(f64::from(facing.0).cos(), f64::from(facing.0).sin())
            * -1.0;
    assert!(
        behind.distance(back) < Meters(0.01),
        "a point ahead of an actor by less than nothing lies behind it: {behind:?}"
    );
    assert_eq!(
        sim.world.get::<Actor>(player).map(|actor| actor.facing),
        Some(facing_from(behind, far)),
        "a mover is turned to what its move says it faces"
    );
    sim.run(1.0);
    assert_eq!(
        (
            position(&sim.world, player),
            sim.world.get::<Wielded>(player).is_some()
        ),
        (Some(home), false),
        "a point a script remembered is where it takes its mover back to, and the prop it put in a hand leaves with its run"
    );

    stands(&mut sim, player, Pos::new(FROM, WALL));
    stands(&mut sim, dummy, Pos::new(TO, WALL));
    use_skill(&mut sim, "strike", SkillAim::Actor(dummy));
    sim.run(1.0);
    assert_eq!(
        (position(&sim.world, player), carries(&sim, player, "lost")),
        (Some(Pos::new(FROM, WALL)), true),
        "a line of sight a wall stands in is not clear"
    );
}

fn course() -> (Sim, Entity, Entity) {
    let used = |name: &str, target: &str, script: Value| {
        json!({
            "name": name,
            "icon": "icons/skill.png",
            "target": target,
            "range": 20.0,
            "points": [1],
            "power": 1.0,
            "script": script,
        })
    };
    let marks = |mark: &str| {
        json!({ "apply": {
            "status": path("status_effect", mark),
            "for": "until_removed",
            "who": { "type": "user" },
        } })
    };
    let when_used = json!({ "when_used": {}, "to": { "next": "move" } });
    let goes = |name: &str, by: Value| {
        let goes = json!({
            "when_used": when_used,
            "move": {
                "move": { "to": { "type": "aim" }, "by": by },
                "to": { "next": "arrived", "if_unable": "blocked" },
            },
            "arrived": marks("arrived"),
            "blocked": marks("blocked"),
        });
        used(name, "spot", script(goes))
    };
    let across = |prop: &str, lane: f64, at: f64| json!({ "type": "thing", "prop": path("prop", prop), "at": { "x": at, "y": lane } });
    let mut rows = vec![".".repeat(SIZE.width as usize); SIZE.height as usize];
    for row in &mut rows[42..47] {
        row.replace_range(11..16, "#####");
    }
    rows[44].replace_range(13..14, ".");
    let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
    let lane = |row: u32, of: f64| (row as f64 / SAMPLES_PER_METER as f64 - of).abs() <= 2.0;
    let mid =
        |column: u32, half: f64| (column as f64 / SAMPLES_PER_METER as f64 - ACROSS).abs() <= half;
    let heights = Heightfield::from_fn(SIZE, HEIGHTS, |column, row| {
        Meters(if lane(row, BANK) && mid(column, 0.5) {
            3.0
        } else {
            0.0
        })
    });
    let liquid = LiquidSurface::from_fn(SIZE, HEIGHTS, |column, row| {
        Meters(if lane(row, POND) && mid(column, 1.0) {
            1.0
        } else {
            0.0
        })
    });
    let mut game = Game::new()
        .prop_of(
            "wall",
            box_glb(Vec3::new(0.4, 3.0, 4.0), "paint", [1.0; 4]),
            json!({ "footprint": box_footprint(0.4, 4.0) }),
        )
        .prop_of(
            "fence",
            box_glb(Vec3::new(0.2, 1.0, 4.0), "paint", [1.0; 4]),
            json!({ "footprint": box_footprint(0.2, 4.0) }),
        )
        .prop_of(
            "tree",
            roof_glb(Vec2::splat(3.0), 3.0, "paint", [1.0; 4]),
            json!({ "footprint": round_footprint(0.2) }),
        )
        .area(
            "course",
            &Map::of(&rows),
            json!([
                across("wall", WALL, ACROSS),
                across("fence", FENCE, ACROSS),
                across("fence", NEAR_FENCE, FROM + 0.8),
                across("tree", TREE + 1.0, ACROSS),
                {
                    "type": "place",
                    "name": "plate",
                    "outlines": [testkit::box_border([ACROSS - 1.0, OPEN - 1.0, 2.0, 2.0])],
                    "script": chain(json!({ "when_entered": {} }), json!([{ "apply": {
                        "status": path("status_effect", "stepped"),
                        "for": "until_removed",
                        "who": told("visitor"),
                    } }])),
                },
            ]),
        )
        .ground("course", &heights)
        .liquid("course", &liquid)
        .edit("liquid", testkit::POND, |pond| {
            pond["wading"] = json!({ "deepest": 0.5, "slowest": 0.5, "too_deep": 0.6 });
        })
        .hero("course", FROM, OPEN)
        .edit("class", "hero", |hero| {
            hero["tree"] = json!([
                { "key": "blink", "skill": "blink.skill.json", "at": [0.0, -0.428571] },
                { "key": "teleport", "skill": "teleport.skill.json", "at": [0.5, -0.428571] },
                { "key": "dash", "skill": "dash.skill.json", "at": [1.0, -0.428571] },
                { "key": "crawl", "skill": "crawl.skill.json", "at": [1.5, -0.428571] },
                { "key": "leap", "skill": "leap.skill.json", "at": [2.0, -0.428571] },
                { "key": "pull", "skill": "pull.skill.json", "at": [2.5, -0.428571] },
                { "key": "strike", "skill": "strike.skill.json", "at": [3.0, -0.428571] },
            ]);
        })
        .asset("icons/skill.png", testkit::png(1, 1))
        .row(
            "skill",
            "blink",
            goes("blink", json!({ "vanish": { "seconds": 0.0 } })),
        )
        .row(
            "skill",
            "teleport",
            goes(
                "teleport",
                json!({ "vanish": { "seconds": 0.0, "clear": false } }),
            ),
        )
        .row(
            "skill",
            "dash",
            goes("dash", json!({ "ground": { "speed": 10.0 } })),
        )
        .row(
            "skill",
            "crawl",
            goes("crawl", json!({ "ground": { "speed": 2.0 } })),
        )
        .row(
            "skill",
            "leap",
            goes("leap", json!({ "air": { "seconds": 0.6, "arc": 2.2 } })),
        )
        .row(
            "skill",
            "pull",
            used(
                "pull",
                "enemy",
                script(json!({
                    "when_used": when_used,
                    "move": {
                        "move": {
                            "who": told("target"),
                            "by": { "ground": { "speed": 12.0 } },
                            "to": {
                                "type": "offset",
                                "from": { "type": "user" },
                                "toward": { "type": "each" },
                                "by": 1.0,
                            },
                        },
                        "to": { "if_unable": "blocked" },
                    },
                    "blocked": marks("blocked"),
                })),
            ),
        )
        .row(
            "skill",
            "strike",
            used(
                "strike",
                "enemy",
                script(json!({
                    "when_used": { "when_used": {}, "to": { "next": "if" } },
                    "if": {
                        "if": { "holds": {
                            "type": "clear_line", "from": { "type": "user" }, "to": told("target"),
                        } },
                        "to": { "yes": "keep", "no": "lost" },
                    },
                    "keep": {
                        "keep": { "name": "home", "value": { "type": "spot", "of": { "type": "user" } } },
                        "to": { "next": "behind" },
                    },
                    "behind": {
                        "move": {
                            "by": { "vanish": { "seconds": 0.0 } },
                            "to": { "type": "offset", "from": told("target"), "by": -1.0 },
                            "face": told("target"),
                        },
                        "to": { "next": "draw" },
                    },
                    "draw": { "hold_prop": { "prop": path("prop", "dagger") }, "to": { "next": "wait" } },
                    "wait": { "wait": { "seconds": 0.5 }, "to": { "next": "home" } },
                    "home": { "move": {
                        "by": { "vanish": { "seconds": 0.0 } }, "to": told("home"),
                    } },
                    "lost": marks("lost"),
                })),
            ),
        )
        .prop("dagger", json!([]))
        .npc("dummy", 100.0, json!({}))
        .shader("immune_pop")
        .sfx("ui_refuse");
    let held = [
        ("rooted", json!({ "ban": { "acts": ["move"] } })),
        ("shackled", json!({ "ban": { "acts": [{ "skills": {} }] } })),
        (
            "anchored",
            json!({ "exempt": { "from": ["displacement"] } }),
        ),
    ];
    let marked = ["arrived", "blocked", "stepped", "lost"]
        .map(|mark| (mark, json!({ "boost": { "stat": "armor", "by": 1.0 } })));
    for (key, row) in held.into_iter().chain(marked) {
        let mut name = key.to_owned();
        name[..1].make_ascii_uppercase();
        game = game.status(
            key,
            json!({
                "name": name,
                "icon": "icons/skill.png",
                "kind": "debuff",
                "while_active": [row],
            }),
        );
    }
    let mut sim = Sim::new(game.load());
    sim.serve("course")
        .accept::<movement::MoveRequest>()
        .accept::<UseSkillRequest>()
        .add((
            movement::file_by_chunk,
            status::expire,
            displace::land,
            actor::held::unwield,
        ))
        .add((
            movement::move_request,
            skill::using::request,
            skill::using::cut_barred,
            actor::playing::progress,
        ))
        .plan((
            status::aspect::SettleAspects::default(),
            status::aspect::TickAspects::default(),
        ))
        .plan(skill::using::StepSkillUses::default())
        .plan((
            engine::systems::roster::ListRoster::default(),
            area::object::TrackUnderfoot::default(),
            engine::core::script::run::FlowRunner::default(),
            movement::AdvanceWalks::default(),
        ))
        .plan(stat::SettleVitals::default())
        .plan(actor::SettleActions::default());
    engine::systems::spawn_scripts(&mut sim.world);
    held_ground::hold_whole(&mut sim.world);
    let player = sim.join(1);
    let learned = [
        "blink", "teleport", "dash", "crawl", "leap", "pull", "strike",
    ]
    .map(|skill| (NodeKey::from(skill), Rank(1)));
    sim.world
        .entity_mut(player)
        .insert(skill::Learned(BTreeMap::from(learned)));
    let (area, def) = (sim.id::<AreaDef>("course"), sim.id::<NpcDef>("dummy"));
    let dummy = npc::spawn(&mut sim.world, def, Pos::new(TO, OPEN + 2.0), area, None);
    sim.world.entity_mut(dummy).insert(Attitude::Hostile);
    sim.run(0.5);
    (sim, player, dummy)
}

/// Stands `who` at `at` with nothing left of what it was doing.
fn place(sim: &mut Sim, who: Entity, at: Pos<Meters>) {
    sim.world.entity_mut(who).remove::<Displacement>();
    movement::relocate(&mut sim.world, who, at);
    sim.run(0.1);
}

fn use_skill(sim: &mut Sim, skill: &str, aim: SkillAim) {
    let skill = sim.id::<SkillDef>(skill);
    let conn = sim.conn(1);
    sim.send(conn, UseSkillRequest { skill, aim });
}

fn walk(sim: &mut Sim, to: Pos<Meters>) {
    let conn = sim.conn(1);
    let seq = movement::MoveSeq(1);
    sim.send(
        conn,
        movement::MoveRequest {
            pos: to,
            storey: Storey::GROUND,
            seq,
        },
    );
}

fn hold(sim: &mut Sim, on: Entity, status: &str, seconds: f32) {
    let status = sim.id::<StatusEffectDef>(status);
    status::apply(&mut sim.world, on, status, 1.0, Some(Seconds(seconds)));
    sim.run(0.1);
}

fn lift(sim: &mut Sim, from: Entity, statuses: &[&str]) {
    for status in statuses {
        let status = sim.id::<StatusEffectDef>(status);
        status::remove(&mut sim.world, from, status);
    }
    sim.run(0.2);
}

fn carries(sim: &Sim, who: Entity, status: &str) -> bool {
    status::has(&sim.world, who, sim.id::<StatusEffectDef>(status))
}
