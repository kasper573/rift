use bevy_ecs::prelude::*;
use engine::core::math::Pos;
use engine::core::units::{MeterPos, Meters, Storey};
use engine::systems::area::{self, AreaDef, Wild};
use engine::systems::combat::{self, AttackRequest};
use engine::systems::held_ground;
use engine::systems::movement::{self, MoveRequest, MoveSeq, position};
use engine::systems::npc::{self, NpcDef};
use engine::systems::{actor, reach, skill, stat};
use serde_json::{Value, json};
use testkit::{Game, Map, Sim, hunting, path};

const LAIR: Pos<Meters> = Pos::new(1.0, 4.0);
const DOORSTEP: Pos<Meters> = Pos::new(4.0, 4.0);
const REFUGE: Pos<Meters> = Pos::new(9.5, 4.0);

#[test]
fn wild_monsters_never_set_foot_in_a_safe_region() {
    let mut sim = border(json!([
        { "type": "spawner", "populations": [{ "population": path("population", "wanderers"), "max_spawned_at_once": 6 }] },
    ]));
    let monsters: Vec<Entity> = sim
        .world
        .query_filtered::<Entity, With<Wild>>()
        .iter(&sim.world)
        .collect();
    assert_eq!(monsters.len(), 6);
    let spawns: Vec<_> = monsters
        .iter()
        .map(|&monster| position(&sim.world, monster))
        .collect();

    let mut trespassed = false;
    sim.run_until(30.0, |world| {
        trespassed |= monsters
            .iter()
            .any(|&monster| on_safe_ground(world, monster));
        false
    });

    let roamed = monsters
        .iter()
        .zip(&spawns)
        .filter(|&(&monster, &spawn)| position(&sim.world, monster) != spawn)
        .count();
    assert!(roamed > 0, "no monster roamed");
    assert!(!trespassed);
}

#[test]
fn a_wild_monster_gives_up_a_player_who_reaches_a_safe_region_and_a_summoned_one_follows_them_in() {
    let mut sim = border(json!([]));
    let player = sim.join(1);
    sim.equip(player, "sword");
    movement::relocate(&mut sim.world, player, DOORSTEP);
    let wild = spawn(&mut sim, "hunter", LAIR);
    sim.world.entity_mut(wild).insert(Wild);
    let hunter = sim.id::<NpcDef>("hunter");
    let summoned = npc::summon(
        &mut sim.world,
        hunter,
        1,
        Meters(1.5),
        player,
        None,
        Some(player),
    )
    .first()
    .copied()
    .expect("summoned");
    assert!(hunted_by(&mut sim, wild, player));
    assert!(hunted_by(&mut sim, summoned, player));

    let conn = sim.conn(1);
    sim.send(
        conn,
        MoveRequest {
            pos: REFUGE,
            storey: Storey::GROUND,
            seq: MoveSeq(1),
        },
    );
    let (mut trespassed, mut followed) = (false, false);
    sim.run_until(10.0, |world| {
        trespassed |= on_safe_ground(world, wild);
        followed |= on_safe_ground(world, summoned);
        false
    });

    assert!(on_safe_ground(&sim.world, player));
    assert!(!trespassed, "the wild one never sets foot inside");
    assert_eq!(reach::attacking(&sim.world, wild), None, "and gives up");
    assert!(followed, "the summoned one follows in");
    assert_eq!(reach::attacking(&sim.world, summoned), Some(player));
}

#[test]
fn a_wild_flyer_flies_around_a_safe_region_instead_of_over_it() {
    let mut sim = border(json!([]));
    let (from, to) = (DOORSTEP, Pos::new(15.0, 4.0));
    let content = sim
        .world
        .resource::<engine::core::content::Content>()
        .clone();
    let bat = sim.id::<NpcDef>("bat");
    let area = sim.id::<AreaDef>("border");
    let bat = npc::spawn_actor(&mut sim.world, bat.get(&content), from, area);
    sim.world.entity_mut(bat).insert(Wild);

    movement::goto(&mut sim.world, bat, to);
    let mut trespassed = false;
    let arrived = sim.run_until(60.0, |world| {
        trespassed |= on_safe_ground(world, bat);
        position(world, bat).is_some_and(|at| at.distance(to) < Meters(0.01))
    });

    assert!(arrived, "the bat never got there");
    assert!(!trespassed);
}

fn border(modules: Value) -> Sim {
    let mut modules = modules;
    modules.as_array_mut().expect("modules").push(json!({
        "type": "region",
        "safe": true,
        "border": [
            { "x": 6.5, "y": 1.5 },
            { "x": 12.5, "y": 1.5 },
            { "x": 12.5, "y": 6.5 },
            { "x": 6.5, "y": 6.5 },
        ],
    }));
    let content = Game::new()
        .area("border", &Map::open(20, 9), modules)
        .hero("border", 15.0, 4.0)
        .sword()
        .npc(
            "wanderer",
            25.0,
            json!([{ "type": "script", "script": "wanderer_roam.script.json" }]),
        )
        .population(
            "wanderers",
            json!({ "spawns": [{ "type": "npc", "npc": path("npc", "wanderer") }] }),
        )
        .script(
            "wanderer_roam",
            "npc",
            json!({
                "spawned": { "type": "on", "event": "started", "next": "roam" },
                "roam": { "type": "wander", "priority": 1, "next": "rest" },
                "rest": { "type": "wait", "seconds": 0, "at_most": 1.0, "next": "roam" },
            }),
        )
        .npc(
            "hunter",
            1_000.0,
            json!([{ "type": "script", "script": "hunter_hunt.script.json" }]),
        )
        .row("script", "hunter_hunt", hunting(8.0))
        .edit("npc", "hunter", |hunter| {
            hunter["basic_attack"] = json!(path("skill", "strike"))
        })
        .skeleton_of(
            "wings",
            &testkit::rig_clips(),
            json!({ "modules": [{ "type": "airborne" }] }),
        )
        .npc("bat", 8.0, json!([]))
        .model_on("bat", "wings", 1.5, json!([]))
        .shader("damage_pop")
        .vfx("defeated")
        .load();
    let mut sim = Sim::new(content);
    sim.serve("border")
        .accept::<MoveRequest>()
        .accept::<AttackRequest>()
        .add((
            movement::move_request,
            combat::request,
            actor::playing::progress,
        ))
        .add(skill::hotbar::settle_basic_attack)
        .plan(skill::casting::StepCasts::default())
        .plan((
            engine::systems::roster::ListRoster::default(),
            engine::core::script::run::FlowRunner::default(),
            npc::body::DriveBodies::default(),
            movement::AdvanceWalks::default(),
        ))
        .plan(stat::SettleVitals::default())
        .add(combat::defeats)
        .plan(actor::SettleActions::default());
    held_ground::hold_whole(&mut sim.world);
    engine::systems::spawn_scripts(&mut sim.world);
    sim
}

fn spawn(sim: &mut Sim, key: &str, at: Pos<Meters>) -> Entity {
    let area = sim.id::<AreaDef>("border");
    let def = sim.id::<NpcDef>(key);
    npc::spawn(&mut sim.world, def, at, area, None)
}

fn on_safe_ground(world: &World, entity: Entity) -> bool {
    match (area::of(world, entity), position(world, entity)) {
        (Some(area), Some(at)) => area.safe(at),
        _ => false,
    }
}

fn hunted_by(sim: &mut Sim, hunter: Entity, player: Entity) -> bool {
    sim.run_until(5.0, |world| reach::attacking(world, hunter) == Some(player))
}
