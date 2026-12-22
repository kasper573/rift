use bevy_ecs::prelude::*;
use engine::core::math::{Offset, Pos};
use engine::core::script::run::FlowRunner;
use engine::core::script::{Instances, Owner};
use engine::core::units::{Meters, Seconds};
use engine::systems::area::AreaDef;
use engine::systems::combat::Dead;
use engine::systems::movement::{self, Position};
use engine::systems::npc::{self, NPC_RUNNER, NpcDef};
use engine::systems::sleep;
use engine::systems::stat;
use engine::systems::status::{self, StatusEffectDef};
use serde_json::{Value, json};
use testkit::{Game, Map, Sim, path};

#[test]
fn a_status_put_on_forty_creatures_in_one_tick_holds_on_every_one() {
    let mut sim = yard(status_game("hardy", boosting()));
    let herd = herd(&mut sim, 40);
    let hardy = sim.id::<StatusEffectDef>("hardy");

    for &creature in &herd {
        status::apply(&mut sim.world, creature, hardy, 5.0, None);
    }
    sim.tick();

    let hardened = herd
        .iter()
        .filter(|&&creature| stat::max_health(&sim.world, creature) == 15.0)
        .count();
    assert_eq!(hardened, 40);
}

#[test]
fn what_lasts_holds_from_the_moment_its_owner_starts_whatever_the_steps_before_it_come_to() {
    let steps = [
        (
            "a wait",
            json!({ "type": "wait", "seconds": 2.0, "at_most": 2.0, "next": "hold" }),
        ),
        (
            "a step that fails",
            json!({ "type": "items", "take": [{ "item": path("item", "token") }], "done": "hold" }),
        ),
    ];
    for (before, step) in steps {
        let nodes = json!({
            "began": { "type": "on", "event": "activated", "next": "first" },
            "first": step,
            "hold": { "type": "boost", "stat": "max_health", "by": 5.0 },
        });
        let mut sim = yard(
            status_game("hardy", nodes.clone())
                .item(
                    "charm",
                    json!({
                        "kind": { "type": "resource" },
                        "modules": [
                            { "type": "stack", "max": 5 },
                            { "type": "script", "script": path("script", "charm_carried") },
                        ],
                    }),
                )
                .script("charm_carried", "item", nodes),
        );
        let hardy = sim.id::<StatusEffectDef>("hardy");
        let player = sim.join(1);
        sim.tick();
        let base = stat::max_health(&sim.world, player);

        status::apply(&mut sim.world, player, hardy, 1.0, None);
        assert_eq!(
            stat::max_health(&sim.world, player),
            base + 5.0,
            "a status past {before}"
        );
        sim.give(player, "charm", 1);
        sim.tick();
        assert_eq!(
            stat::max_health(&sim.world, player),
            base + 10.0,
            "an item past {before}"
        );

        sim.take(player, "charm", 1);
        status::remove(&mut sim.world, player, hardy);
        sim.run(3.0);
        assert_eq!(
            stat::max_health(&sim.world, player),
            base,
            "let go of with its owner, past {before}"
        );
    }
}

#[test]
fn what_a_test_stands_before_holds_only_when_the_test_does() {
    let mut sim = yard(status_game(
        "hardy",
        json!({
            "began": { "type": "on", "event": "activated", "next": "strong" },
            "strong": {
                "type": "if",
                "test": { "type": "more", "a": { "type": "status_power" }, "b": 3.0 },
                "yes": "hold",
            },
            "hold": { "type": "boost", "stat": "max_health", "by": 5.0 },
        }),
    ));
    let hardy = sim.id::<StatusEffectDef>("hardy");
    let herd = herd(&mut sim, 2);
    for (&creature, power) in herd.iter().zip([1.0, 4.0]) {
        status::apply(&mut sim.world, creature, hardy, power, None);
    }
    sim.tick();
    let healths: Vec<f32> = herd
        .iter()
        .map(|&creature| stat::max_health(&sim.world, creature))
        .collect();
    assert_eq!(healths, [10.0, 15.0]);
}

#[test]
fn a_status_applied_again_starts_over_at_its_new_power_and_keeps_its_beat() {
    let give = |item: &str| json!({ "type": "items", "give": [{ "item": path("item", item) }] });
    let mut sim = yard(status_game(
        "hardy",
        json!({
            "began": { "type": "on", "event": "activated", "next": "gather" },
            "gather": { "type": "wait", "seconds": 1.0, "at_most": 1.0, "next": "hold" },
            "hold": { "type": "boost", "stat": "max_health", "by": { "type": "status_power" }, "next": "start" },
            "start": give("start"),
            "every": { "type": "on", "event": "interval", "seconds": 2.0, "next": "beat" },
            "beat": give("beat"),
            "over": { "type": "on", "event": "deactivated", "next": "end" },
            "end": give("end"),
        }),
    ));
    let hardy = sim.id::<StatusEffectDef>("hardy");
    let player = sim.join(1);
    sim.tick();
    let base = stat::max_health(&sim.world, player);
    let came_to = |sim: &Sim| ["start", "beat", "end"].map(|item| sim.count(player, item));

    status::apply(&mut sim.world, player, hardy, 5.0, None);
    sim.run(0.7);
    status::apply(&mut sim.world, player, hardy, 9.0, None);
    sim.run(0.6);
    assert_eq!(stat::max_health(&sim.world, player), base + 9.0);
    assert_eq!(
        came_to(&sim),
        [0, 0, 0],
        "what runs as it starts began anew, and it never ended"
    );
    sim.run(0.5);
    assert_eq!(came_to(&sim), [1, 0, 0]);
    sim.run(0.4);
    assert_eq!(
        came_to(&sim),
        [1, 1, 0],
        "two seconds from when it was first put on"
    );

    status::remove(&mut sim.world, player, hardy);
    sim.run(0.2);
    assert_eq!(stat::max_health(&sim.world, player), base);
    assert_eq!(came_to(&sim), [1, 1, 1]);
}

#[test]
fn what_a_creature_holds_of_its_own_lasts_from_its_first_tick_through_sleep_until_it_falls() {
    let mut sim = yard(
        Game::new()
            .npc(
                "boar",
                10.0,
                json!([{ "type": "script", "script": path("script", "boar_lives") }]),
            )
            .script(
                "boar_lives",
                "npc",
                json!({
                    "began": { "type": "on", "event": "started", "next": "graze" },
                    "graze": { "type": "wait", "seconds": 2.0, "at_most": 2.0, "next": "tough" },
                    "tough": { "type": "boost", "stat": "max_health", "by": 6.0 },
                }),
            ),
    );
    sim.add(sleep::settle)
        .add(movement::file_by_chunk)
        .add(npc::clear_fallen);
    let hero = sim.join(1);
    let far = Pos::new(220.0, 6.0);
    let boar = stand(&mut sim, "boar", far);
    sim.tick();
    assert_eq!(stat::max_health(&sim.world, boar), 16.0, "its first tick");
    sim.run(3.0);
    sim.world
        .entity_mut(hero)
        .insert(Position::at(far - Offset::new(4.0, 0.0)));
    sim.run(3.0);
    assert_eq!(stat::max_health(&sim.world, boar), 16.0, "woken");

    sim.world.entity_mut(boar).insert(Dead { at: Seconds(1e6) });
    sim.tick();
    assert_eq!(stat::max_health(&sim.world, boar), 10.0, "fallen");
}

#[test]
fn every_bearer_of_a_status_has_its_beat_in_the_tick_it_falls_due() {
    const BEARERS: usize = 500;
    let mut sim = yard(
        status_game(
            "pulsing",
            json!({
                "every": { "type": "on", "event": "interval", "seconds": 1.0, "next": "beat" },
                "beat": { "type": "apply_status", "effect": path("status_effect", "beaten") },
            }),
        )
        .row("status_effect", "beaten", effect(json!([]))),
    );
    let herd = herd(&mut sim, BEARERS);
    let [pulsing, beaten] = ["pulsing", "beaten"].map(|status| sim.id::<StatusEffectDef>(status));
    for &creature in &herd {
        status::apply(&mut sim.world, creature, pulsing, 1.0, None);
    }
    let had_it = |world: &World| {
        herd.iter()
            .filter(|&&creature| status::has(world, creature, beaten))
            .count()
    };
    assert!(sim.run_until(2.0, |world| had_it(world) > 0));
    assert_eq!(had_it(&sim.world), BEARERS);
}

#[test]
fn a_trigger_raised_over_and_over_has_one_flow_for_each_person_it_is_about() {
    let mut sim = yard(
        Game::new()
            .npc(
                "elder",
                10.0,
                json!([{ "type": "script", "script": path("script", "elder_broods") }]),
            )
            .script(
                "elder_broods",
                "npc",
                json!({
                    "hit": { "type": "on", "event": "attacked", "next": "brood" },
                    "brood": { "type": "wait", "seconds": 3600.0, "at_most": 3600.0 },
                }),
            ),
    );
    let elder = stand(&mut sim, "elder", Pos::new(4.0, 4.0));
    let flows = |sim: &Sim| {
        sim.world
            .resource::<Instances>()
            .live_flows(Owner::Entity(NPC_RUNNER, elder))
    };
    let player = sim.join(1);
    for _ in 0..60 {
        for _ in 0..5 {
            npc::attacked(&mut sim.world, elder, player);
        }
        sim.tick();
    }
    assert_eq!(flows(&sim), 1, "one player, however often");

    let crowd = herd(&mut sim, 40);
    for _ in 0..2 {
        for &other in &crowd {
            npc::attacked(&mut sim.world, elder, other);
        }
        sim.tick();
    }
    assert_eq!(flows(&sim), 41, "and everyone else theirs");
}

#[test]
fn an_owner_answers_no_more_than_32_triggers() {
    let loads_with = |triggers: usize| {
        let nodes: Value = (0..triggers)
            .map(|index| {
                let event = ["struck", "dealt"][index % 2];
                let damage = path("damage_type", &format!("kind_{}", index / 2));
                (
                    format!("on_{index}"),
                    json!({ "type": "on", "event": event, "damage": damage }),
                )
            })
            .collect::<serde_json::Map<_, _>>()
            .into();
        let game = (0..triggers.div_ceil(2)).fold(status_game("thorny", nodes), |game, kind| {
            game.row(
                "damage_type",
                &format!("kind_{kind}"),
                json!({ "name": "Kind", "icon": "icons/status.png", "armor": false }),
            )
        });
        grounds(game).try_load().map(|_| ())
    };
    if let Err(report) = loads_with(32) {
        panic!("{report}");
    }
    let report = loads_with(33).expect_err("refused").to_string();
    assert!(
        report.contains("thorny.status_effect.json") && report.contains("33"),
        "{report}"
    );
}

/// A game in which the status `name` runs `nodes`, with what the steps of these tests hand over.
fn status_game(name: &str, nodes: Value) -> Game {
    let script = format!("{name}_held");
    let modules = json!([{ "type": "script", "script": path("script", &script) }]);
    ["token", "start", "beat", "end"]
        .into_iter()
        .fold(Game::new(), |game, item| {
            game.item(
                item,
                json!({ "kind": { "type": "resource" }, "modules": [{ "type": "stack", "max": 50 }] }),
            )
        })
        .row("status_effect", name, effect(modules))
        .script(&script, "status_effect", nodes)
}

fn effect(modules: Value) -> Value {
    json!({
        "name": "Effect",
        "icon": "icons/status.png",
        "category": "buff",
        "modules": modules,
    })
}

fn boosting() -> Value {
    json!({
        "began": { "type": "on", "event": "activated", "next": "hold" },
        "hold": { "type": "boost", "stat": "max_health", "by": { "type": "status_power" } },
    })
}

fn grounds(game: Game) -> Game {
    game.area("yard", &Map::open(240, 12), json!([]))
        .hero("yard", 4.0, 6.0)
        .npc("cow", 10.0, json!([]))
        .asset("icons/status.png", testkit::png(1, 1))
        .sfx("ui_refuse")
}

fn yard(game: Game) -> Sim {
    let mut sim = Sim::new(grounds(game).load());
    sim.serve("yard")
        .add(status::expire)
        .plan((
            status::aspect::SettleAspects::default(),
            status::aspect::TickAspects::default(),
        ))
        .plan(FlowRunner::default());
    engine::systems::spawn_scripts(&mut sim.world);
    sim.tick();
    sim
}

/// `count` creatures of ten health each, standing about the yard.
fn herd(sim: &mut Sim, count: usize) -> Vec<Entity> {
    (0..count)
        .map(|index| {
            let at = Pos::new(4.0 + (index % 20) as f64, 4.0 + (index / 20 % 4) as f64);
            stand(sim, "cow", at)
        })
        .collect()
}

/// A creature of the kind `npc` standing `at` a point of the yard.
fn stand(sim: &mut Sim, npc: &str, at: Pos<Meters>) -> Entity {
    let (kind, yard) = (sim.id::<NpcDef>(npc), sim.id::<AreaDef>("yard"));
    npc::spawn(&mut sim.world, kind, at, yard, None)
}
