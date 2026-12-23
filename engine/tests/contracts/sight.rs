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
use engine::systems::skill::{self, CastAim, CastWay, Rank, SkillDef, UseSkillRequest};
use engine::systems::social_request::RequestAnswer;
use engine::systems::status::{self, StatusEffectDef};
use engine::systems::visibility::{self, ClientSight, Perceivers};
use engine::systems::{actor, request_sources, stat};
use serde_json::json;
use testkit::{Game, Map, Sim, path};

use crate::server::Server;

#[test]
fn a_player_is_shown_what_stands_in_sight_and_is_there_for_them() {
    let hermit = json!({
        "type": "life",
        "who": [{ "what": path("npc", "hermit") }],
        "at": { "x": 6.0, "y": 9.0 },
        "when": { "type": "memory", "memory": path("memories", "met") },
    });
    let mut sim = field_with(Some(hermit));
    let hero = sim.join(1);
    let other = sim.join(2);
    let sight = visibility::sight(&sim.world);
    let near = spawn(&mut sim, hero, Offset::new(sight.0 - 4.0, 0.0));
    let far = spawn(&mut sim, hero, Offset::new(sight.0 + 40.0, 0.0));
    let gate =
        area::object::named(&sim.world, sim.id::<AreaDef>("field"), "gate").expect("the gate");
    let watch =
        area::object::named(&sim.world, sim.id::<AreaDef>("field"), "watch").expect("the watch");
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
    let at_wren = CastAim::Point(position(&sim.world, wren).expect("a position").into());
    assert!(
        skill::cast(
            &mut sim.world,
            wolf,
            bite,
            CastAim::Actor(wren),
            CastWay::Lent
        )
        .is_err(),
        "nobody singles out whom they do not see"
    );
    skill::cast(&mut sim.world, wolf, burst, at_wren, CastWay::Lent).expect("an area is cast at");
    assert!(
        sim.run_until(3.0, |world| has(world, wren, "singed")),
        "a skill that lands on whoever stands in an area lands on the concealed too"
    );

    let conn = sim.conn(1);
    let aim = CastAim::Actor(wolf);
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
        "a cast not yet performed is given up when its target can no longer be seen"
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
/// A server whose village plays statuses, casts and a wolf that marks the nearest character it
/// finds within six metres as spotted.
fn hiding() -> Server {
    let held = |name: &str, node: serde_json::Value| {
        (
            json!({
                "name": name,
                "icon": "icons/status.png",
                "kind": "buff",
                "scripts": [{ "script": path("script", &format!("{name}_held")) }],
            }),
            json!({
                "activated": { "type": "on", "event": "activated", "next": "hold" },
                "hold": node,
            }),
        )
    };
    let marks = |mark: &str, who: &str| {
        json!({
            "type": "apply_status",
            "who": { "type": who },
            "effect": path("status_effect", mark),
        })
    };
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
            json!([{ "type": "script", "script": path("script", "wolf_hunts") }]),
        )
        .edit("npc", "wolf", |wolf| wolf["attitude"] = json!("hostile"))
        .script(
            "wolf_hunts",
            "npc",
            json!({
                "started": { "type": "on", "event": "started", "next": "look" },
                "look": { "type": "wait", "seconds": 0.1, "at_most": 0.1, "next": "find" },
                "find": {
                    "type": "apply_status",
                    "who": { "type": "nearest", "among": "characters", "within": 6.0 },
                    "effect": path("status_effect", "spotted"),
                    "next": "look",
                },
            }),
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
                "scripts": [{ "script": path("script", "bite_used") }],
            }),
        )
        .script(
            "bite_used",
            "skill",
            json!({
                "used": { "type": "on", "event": "used", "next": "unseen" },
                "unseen": {
                    "type": "if",
                    "test": { "type": "event", "event": "concealed" },
                    "yes": "ambush",
                    "no": "bite",
                },
                "ambush": {
                    "type": "apply_status",
                    "who": { "type": "skill_targets" },
                    "effect": path("status_effect", "ambushed"),
                    "next": "bite",
                },
                "bite": marks("bitten", "skill_targets"),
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
                "scripts": [{ "script": path("script", "burst_used") }],
            }),
        )
        .script(
            "burst_used",
            "skill",
            json!({
                "used": { "type": "on", "event": "used", "next": "singe" },
                "singe": marks("singed", "skill_targets"),
            }),
        )
        .sfx("ui_refuse")
        .default_card_style()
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
    let statuses = [
        ("hidden", json!({ "type": "conceal" })),
        ("keen", json!({ "type": "perceive", "within": 4.0 })),
        (
            "spotted",
            json!({ "type": "boost", "stat": "armor", "by": 1.0 }),
        ),
        (
            "bitten",
            json!({ "type": "boost", "stat": "armor", "by": 1.0 }),
        ),
        (
            "ambushed",
            json!({ "type": "boost", "stat": "armor", "by": 1.0 }),
        ),
        (
            "singed",
            json!({ "type": "boost", "stat": "armor", "by": 1.0 }),
        ),
    ];
    for (name, node) in statuses {
        let (row, script) = held(name, node);
        game = game
            .status(name, row)
            .script(&format!("{name}_held"), "status_effect", script);
    }
    let mut server = Server::of(game, request_sources());
    let sim = &mut server.village;
    sim.accept::<UseSkillRequest>()
        .add((movement::file_by_chunk, status::expire))
        .add((
            skill::casting::request,
            skill::casting::cut_barred,
            visibility::settle_concealed,
            visibility::tell_perceivers,
            actor::playing::progress,
        ))
        .plan((
            status::aspect::SettleAspects::default(),
            status::aspect::TickAspects::default(),
        ))
        .plan(skill::casting::StepCasts::default())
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
                    "type": "object",
                    "name": "gate",
                    "shape": { "type": "rect", "x": 8.0, "y": 5.0, "w": 2.0, "h": 2.0 },
                    "scripts": [{ "script": path("script", "gate") }],
                },
                {
                    "type": "object",
                    "name": "watch",
                    "shape": { "type": "rect", "x": 12.0, "y": 5.0, "w": 2.0, "h": 2.0 },
                    "scripts": [{ "script": path("script", "watch") }],
                },
            ]),
        )
        .edit_scene("area", "field", |scene| {
            scene.as_array_mut().expect("a scene").extend(life);
        })
        .script(
            "gate",
            "object",
            json!({
                "entered": { "type": "on", "event": "entered", "by": "characters", "next": "warp" },
                "warp": { "type": "warp", "to": { "area": path("area", "field"), "x": 60.0, "y": 6.0 } },
            }),
        )
        .script(
            "watch",
            "object",
            json!({
                "entered": { "type": "on", "event": "entered", "by": "characters", "next": "seasoned" },
                "seasoned": {
                    "type": "if",
                    "test": { "type": "at_least", "a": { "type": "level" }, "b": 3 },
                    "no": "turn_back",
                },
                "turn_back": { "type": "warp", "to": { "area": path("area", "field"), "x": 4.0, "y": 6.0 } },
            }),
        )
        .hero("field", 4.0, 6.0)
        .npc("crow", 5.0, json!([]))
        .npc("wolf", 5.0, json!([]))
        .edit("npc", "wolf", |wolf| wolf["attitude"] = json!("hostile"))
        .npc("hermit", 5.0, json!([]))
        .memory("met", "never")
        .load();
    let mut sim = Sim::new(content);
    sim.serve("field").add(movement::file_by_chunk);
    engine::systems::spawn_scripts(&mut sim.world);
    held_ground::hold_whole(&mut sim.world);
    sim
}
