use std::collections::BTreeMap;

use bevy_ecs::prelude::*;
use bevy_replication::Interest;
use engine::core::content::Content;
use engine::core::math::{Offset, Pos};
use engine::core::script::Value;
use engine::core::units::Meters;
use engine::systems::area::{self, AreaDef};
use engine::systems::area_map::{self, MapMarkKind};
use engine::systems::class::NodeKey;
use engine::systems::combat::{self, Blow};
use engine::systems::held_ground;
use engine::systems::memory::{self, MemoryDef};
use engine::systems::movement::{self, Position, position};
use engine::systems::npc::{self, NpcDef};
use engine::systems::party::PartyRequest;
use engine::systems::player::ClientId;
use engine::systems::reach::ReachIntent;
use engine::systems::skill::{self, Rank, SkillAim, SkillDef, SkillUseWay, UseSkillRequest};
use engine::systems::social_request::RequestAnswer;
use engine::systems::status::{self, StatusEffectDef};
use engine::systems::visibility::{self, ClientSight, Perceivers};
use engine::systems::{actor, request_sources, stat};
use serde_json::json;
use testkit::{Game, Map, Sim, chain, leads, path, script, told};

use crate::server::Server;

#[test]
fn a_player_is_shown_what_stands_in_sight_and_is_there_for_them() {
    let hermit = json!({
        "type": "life",
        "who": [{ "what": path("npc", "hermit") }],
        "at": { "x": 6.0, "y": 9.0 },
        "when": { "type": "remembers", "memory": path("memories", "met") },
    });
    let mut sim = field_with(Some(hermit));
    let hero = sim.join(1);
    let other = sim.join(2);
    let sight = visibility::sight(&sim.world);
    let near = spawn(&mut sim, hero, Offset::new(sight.0 - 4.0, 0.0));
    let far = spawn(&mut sim, hero, Offset::new(sight.0 + 40.0, 0.0));
    let gate = area::object::named(&sim.world, sim.id::<AreaDef>("field"), "gate", None)
        .expect("the gate");
    let watch = area::object::named(&sim.world, sim.id::<AreaDef>("field"), "watch", None)
        .expect("the watch");
    let crow = sim.id::<NpcDef>("crow");
    let theirs = npc::summon(
        &mut sim.world,
        crow,
        1,
        Meters(1.5),
        hero,
        Some(ClientId(2)),
        None,
    )[0];
    sim.tick();

    let (shown, owned) = shown_to(&mut sim, 1);
    assert!(shown.contains(&hero) && shown.contains(&near));
    assert!(shown.contains(&gate), "a warp, though nothing stands on it");
    assert!(
        !shown.contains(&watch),
        "ground that sends only some back is no warp"
    );
    assert!(!shown.contains(&far), "beyond sight");
    assert!(!shown.contains(&theirs), "there for another player alone");
    assert!(owned.contains(&hero) && !owned.contains(&other));
    assert!(shown_to(&mut sim, 2).0.contains(&theirs));

    let hermit = sim.npc("hermit");
    assert!(
        !shown.contains(&hermit),
        "who lives there only for those who met them is sent to nobody else"
    );
    let met = sim.id::<MemoryDef>("met");
    memory::set(&mut sim.world, hero, met, Value::Bool(true));
    sim.tick();
    assert!(shown_to(&mut sim, 1).0.contains(&hermit));

    let beside = position(&sim.world, hero).expect("a position") + Offset::new(3.0, 0.0);
    sim.world.entity_mut(far).insert(Position::at(beside));
    sim.tick();
    let (shown, _) = shown_to(&mut sim, 1);
    assert!(shown.contains(&far), "come into sight");
}

#[test]
fn a_players_map_marks_the_townsfolk_and_players_in_sight_and_never_a_creature() {
    let mut sim = field();
    let hero = sim.join(1);
    sim.join(2);
    let sight = visibility::sight(&sim.world);
    spawn(&mut sim, hero, Offset::new(sight.0 - 4.0, 0.0));
    spawn(&mut sim, hero, Offset::new(sight.0 + 40.0, 0.0));
    let beside = position(&sim.world, hero).expect("a position") + Offset::new(3.0, 0.0);
    let (wolf, area) = (sim.id::<NpcDef>("wolf"), sim.id::<AreaDef>("field"));
    npc::spawn(&mut sim.world, wolf, beside, area, None);
    sim.tick();

    let mut marked: Vec<(MapMarkKind, String)> = area_map::marks(&mut sim.world, hero)
        .into_iter()
        .map(|mark| (mark.kind, mark.name))
        .collect();
    marked.sort_by_key(|(kind, _)| *kind == MapMarkKind::Character);
    let kinds: Vec<MapMarkKind> = marked.iter().map(|(kind, _)| *kind).collect();
    assert_eq!(
        kinds,
        [MapMarkKind::Townsperson, MapMarkKind::Character],
        "{marked:?}"
    );
    assert_eq!(marked[0].1, "crow", "the one in sight, by its name");
}

#[test]
fn a_concealed_actor_is_there_only_for_itself_its_party_and_those_with_sight_of_it() {
    let mut server = hiding();
    let wren = server.sign_in(1, "Wren", "village");
    let hale = server.sign_in(2, "Hale", "village");
    let marrow = server.sign_in(3, "Marrow", "village");
    server.send(1, PartyRequest::Invite(server.number("Hale")));
    server.step();
    server.answer(2, RequestAnswer::Accept);
    server.step();
    let sim = &mut server.village;
    for (who, x) in [(wren, 4.0), (hale, 14.0), (marrow, 16.0)] {
        movement::relocate(&mut sim.world, who, Pos::new(x, 6.0));
        let knows = BTreeMap::from([(NodeKey::from("bite"), Rank(1))]);
        sim.world.entity_mut(who).insert(skill::Learned(knows));
    }
    let (area, wolf) = (sim.id::<AreaDef>("village"), sim.id::<NpcDef>("wolf"));
    let wolf = npc::spawn(&mut sim.world, wolf, Pos::new(7.0, 6.0), area, None);
    sim.run(0.5);
    assert!(
        carries(sim, wren, "spotted"),
        "a monster finds whoever stands near it"
    );

    hold(sim, wren, "hidden");
    sim.run(0.3);
    lift(sim, wren, "spotted");
    sim.run(0.5);
    let shown: Vec<bool> = [1, 2, 3]
        .map(|client| shown_to(sim, client).0.contains(&wren))
        .to_vec();
    assert_eq!(
        (shown, carries(sim, wren, "spotted")),
        (vec![true, true, false], false),
        "the concealed are sent to themselves and their party, and no monster's scan finds them"
    );

    hold(sim, marrow, "keen");
    sim.run(0.3);
    assert!(
        !shown_to(sim, 3).0.contains(&wren),
        "sight of the concealed reaches no farther than it says"
    );
    movement::relocate(&mut sim.world, marrow, Pos::new(6.0, 7.0));
    sim.run(0.3);
    assert_eq!(
        (
            shown_to(sim, 3).0.contains(&wren),
            sim.world
                .get::<Perceivers>(wren)
                .map(|seers| seers.0.clone()),
        ),
        (true, Some(vec![marrow])),
        "whoever perceives the concealed from near enough is sent them, and the hider is told"
    );
    movement::relocate(&mut sim.world, marrow, Pos::new(16.0, 6.0));
    sim.run(0.3);
    assert_eq!(
        (
            shown_to(sim, 3).0.contains(&wren),
            sim.world
                .get::<Perceivers>(wren)
                .map(|seers| seers.0.clone()),
        ),
        (false, Some(Vec::new())),
    );

    let (bite, burst) = (sim.id::<SkillDef>("bite"), sim.id::<SkillDef>("burst"));
    let at_wren = SkillAim::Point(position(&sim.world, wren).expect("a position").into());
    assert!(
        skill::use_skill(
            &mut sim.world,
            wolf,
            bite,
            SkillAim::Actor(wren),
            SkillUseWay::Lent
        )
        .is_err(),
        "nobody singles out whom they do not see"
    );
    skill::use_skill(&mut sim.world, wolf, burst, at_wren, SkillUseWay::Lent)
        .expect("an area is used at");
    assert!(
        sim.run_until(3.0, |world| has(world, wren, "singed")),
        "a skill that lands on whoever stands in an area lands on the concealed too"
    );

    let conn = sim.conn(1);
    let aim = SkillAim::Actor(wolf);
    sim.send(conn, UseSkillRequest { skill: bite, aim });
    assert!(
        sim.run_until(5.0, |world| has(world, wolf, "bitten")),
        "the concealed strike those who cannot see them"
    );
    assert_eq!(
        (carries(sim, wolf, "ambushed"), carries(sim, wren, "hidden")),
        (true, false),
        "a skill used while concealed is told so, and ends the concealment of whoever used it"
    );
    hold(sim, wren, "hidden");
    sim.run(0.3);
    combat::strike(&mut sim.world, Blow::plain(wren, Some(wolf), 1.0));
    sim.run(0.3);
    assert!(
        !carries(sim, wren, "hidden"),
        "and so does a blow that harms the concealed"
    );

    movement::relocate(&mut sim.world, marrow, Pos::new(16.0, 6.0));
    lift(sim, marrow, "keen");
    lift(sim, wolf, "bitten");
    let conn = sim.conn(3);
    sim.send(conn, UseSkillRequest { skill: bite, aim });
    sim.run(0.3);
    assert!(sim.world.get::<ReachIntent>(marrow).is_some());
    sim.forget_notified();
    hold(sim, wolf, "hidden");
    sim.run(0.5);
    assert_eq!(
        (
            sim.world.get::<ReachIntent>(marrow).is_some(),
            has(&sim.world, wolf, "bitten"),
            sim.errors(3).pop(),
        ),
        (
            false,
            false,
            Some("You lost sight of your target".to_owned())
        ),
        "a skill not yet performed is given up when its target can no longer be seen"
    );
}

/// What the client playing `client` is shown, and whose private state it is told.
fn shown_to(sim: &mut Sim, client: u32) -> (Vec<Entity>, Vec<Entity>) {
    let conn = sim.conn(client);
    let mut sight = ClientSight::default();
    sight.prepare(&mut sim.world);
    let mut sightings = Vec::new();
    sight.seen_by(&sim.world, conn, &mut sightings);
    let shown: Vec<Entity> = sightings.iter().map(|seen| seen.entity).collect();
    let owned = shown
        .iter()
        .copied()
        .filter(|&entity| sight.owns(&sim.world, conn, entity))
        .collect();
    (shown, owned)
}

fn spawn(sim: &mut Sim, near: Entity, offset: Offset<Meters>) -> Entity {
    let at: Pos<Meters> = position(&sim.world, near).expect("a position") + offset;
    let (crow, area) = (sim.id::<NpcDef>("crow"), sim.id::<AreaDef>("field"));
    npc::spawn(&mut sim.world, crow, at, area, None)
}

fn hold(sim: &mut Sim, on: Entity, status: &str) {
    let status = sim.id::<StatusEffectDef>(status);
    status::apply(&mut sim.world, on, status, 1.0, None);
}

fn lift(sim: &mut Sim, from: Entity, status: &str) {
    let status = sim.id::<StatusEffectDef>(status);
    status::remove(&mut sim.world, from, status);
}

fn carries(sim: &Sim, who: Entity, status: &str) -> bool {
    has(&sim.world, who, status)
}

fn has(world: &World, who: Entity, status: &str) -> bool {
    let content = world.resource::<Content>();
    let status = content
        .by_path::<StatusEffectDef>(&path("status_effect", status))
        .expect("the status");
    status::has(world, who, status)
}

/// What the player was told, in words.
/// A server whose village plays statuses, skills and a wolf that marks the nearest character it
/// finds within six metres as spotted.
fn hiding() -> Server {
    let apply = |status: &str, who: serde_json::Value| {
        json!({ "apply": {
            "status": path("status_effect", status),
            "for": "until_removed",
            "who": who,
        } })
    };
    let nearest = json!({ "type": "nearest", "among": "characters", "within": 6.0 });
    let mut game = Game::new()
        .area("village", &Map::open(40, 12), json!([]))
        .area("forest", &Map::open(9, 9), json!([]))
        .hero("village", 4.0, 6.0)
        .shader("damage_pop")
        .edit("class", "hero", |hero| {
            hero["tree"] = json!([
                { "key": "bite", "skill": "bite.skill.json", "at": [0.0, -0.428571] },
            ]);
        })
        .asset("icons/status.png", testkit::png(1, 1))
        .npc(
            "wolf",
            100.0,
            json!({ "script": script(json!({
                "when_started": { "when_started": {}, "to": { "next": "set_attitude" } },
                "set_attitude": {
                    "set_attitude": { "attitude": "hostile" },
                    "to": { "next": "repeat" },
                },
                "repeat": { "repeat": {}, "to": { "each_time": "wait" } },
                "wait": { "wait": { "seconds": 0.1 }, "to": { "next": "apply" } },
                "apply": leads(apply("spotted", nearest), json!({ "next": "repeat" })),
            })) }),
        )
        .row(
            "skill",
            "bite",
            json!({
                "name": "Bite",
                "icon": "icons/status.png",
                "target": "enemy",
                "range": 1.5,
                "points": [1],
                "power": 1.0,
                "script": script(json!({
                    "when_used": { "when_used": {}, "to": { "next": "if" } },
                    "if": {
                        "if": { "holds": told("unseen") },
                        "to": { "no": "apply_2", "yes": "apply" },
                    },
                    "apply": leads(apply("ambushed", told("target")), json!({ "next": "apply_2" })),
                    "apply_2": apply("bitten", told("target")),
                })),
            }),
        )
        .row(
            "skill",
            "burst",
            json!({
                "name": "Burst",
                "icon": "icons/status.png",
                "target": "enemy",
                "range": 8.0,
                "area": { "circle": { "radius": 2.0 } },
                "points": [1],
                "power": 1.0,
                "script": chain(json!({ "when_used": {} }), json!([
                    apply("singed", told("targets")),
                ])),
            }),
        )
        .sfx("ui_refuse")
        .edit_settings(|settings| {
            settings["party"] = json!({
                "size": 3,
                "invite_lasts": 60.0,
                "call_lasts": 120.0,
                "absent_for": 300.0,
                "range": 40.0,
                "experience": { "split": "even", "bonus": 20.0 },
            });
        });
    let armored = json!({ "boost": { "stat": "armor", "by": 1.0 } });
    let statuses = [
        ("hidden", json!({ "conceal": {} })),
        ("keen", json!({ "perceive": { "within": 4.0 } })),
        ("spotted", armored.clone()),
        ("bitten", armored.clone()),
        ("ambushed", armored.clone()),
        ("singed", armored),
    ];
    for (name, row) in statuses {
        game = game.status(
            name,
            json!({
                "name": name,
                "icon": "icons/status.png",
                "kind": "buff",
                "while_active": [row],
            }),
        );
    }
    let mut server = Server::of(game, request_sources());
    let sim = &mut server.village;
    sim.accept::<UseSkillRequest>()
        .add((movement::file_by_chunk, status::expire))
        .add((
            skill::using::request,
            skill::using::cut_barred,
            visibility::settle_concealed,
            visibility::tell_perceivers,
            actor::playing::progress,
        ))
        .plan((
            status::aspect::SettleAspects::default(),
            status::aspect::TickAspects::default(),
        ))
        .plan(skill::using::StepSkillUses::default())
        .plan((
            engine::systems::roster::ListRoster::default(),
            engine::core::script::run::FlowRunner::default(),
            movement::AdvanceWalks::default(),
        ))
        .plan(stat::SettleVitals::default())
        .plan(actor::SettleActions::default());
    engine::systems::spawn_scripts(&mut sim.world);
    server
}

fn field() -> Sim {
    field_with(None)
}

fn field_with(life: Option<serde_json::Value>) -> Sim {
    let content = Game::new()
        .area(
            "field",
            &Map::open(120, 12),
            json!([
                {
                    "type": "place",
                    "name": "gate",
                    "outlines": [testkit::box_border([8.0, 5.0, 2.0, 2.0])],
                    "script": chain(json!({ "when_entered": {} }), json!([{ "send_to": {
                        "to": { "area": path("area", "field"), "x": 60.0, "y": 6.0 },
                        "who": told("visitor"),
                    } }])),
                },
                {
                    "type": "place",
                    "name": "watch",
                    "outlines": [testkit::box_border([12.0, 5.0, 2.0, 2.0])],
                    "script": script(json!({
                        "when_entered": { "when_entered": {}, "to": { "next": "if" } },
                        "if": {
                            "if": { "holds": {
                                "type": ">=",
                                "b": 3,
                                "a": {
                                    "type": "about",
                                    "who": told("visitor"),
                                    "value": { "type": "level" },
                                },
                            } },
                            "to": { "no": "send_to" },
                        },
                        "send_to": { "send_to": {
                            "to": { "area": path("area", "field"), "x": 4.0, "y": 6.0 },
                            "who": told("visitor"),
                        } },
                    })),
                },
            ]),
        )
        .edit_scene("field", |scene| {
            scene.as_array_mut().expect("a scene").extend(life);
        })
        .hero("field", 4.0, 6.0)
        .npc("crow", 5.0, json!({}))
        .npc(
            "wolf",
            5.0,
            json!({ "script": chain(json!({ "when_started": {} }), json!([
                { "set_attitude": { "attitude": "hostile" } },
            ])) }),
        )
        .npc("hermit", 5.0, json!({}))
        .memory("met", "never")
        .load();
    let mut sim = Sim::new(content);
    sim.serve("field").add(movement::file_by_chunk);
    engine::systems::spawn_scripts(&mut sim.world);
    held_ground::hold_whole(&mut sim.world);
    sim
}
