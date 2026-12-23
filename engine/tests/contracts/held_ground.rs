use bevy_ecs::prelude::*;
use engine::core::math::{Pos, Rect, Size};
use engine::core::units::Meters;
use engine::systems::area::warp::warp;
use engine::systems::area::{self, AreaDef, AreaObject, Place};
use engine::systems::held_ground::{self, HeldGround};
use engine::systems::movement::{Position, position};
use engine::systems::npc::Npc;
use engine::systems::player::{self, AreaDrawn, commands_locked};
use engine::systems::{sleep, spawner};
use serde_json::json;
use testkit::{Game, Map, Sim, path};

#[test]
fn an_areas_ground_and_what_stands_on_it_come_to_life_as_a_player_comes_near_and_go_again_as_they_leave()
 {
    let content = Game::new()
        .npc("crow", 5.0, json!([]))
        .npc("hawk", 5.0, json!([]))
        .area(
            "field",
            &Map::open(600, 12),
            json!([
                { "type": "life", "who": [{ "what": path("npc", "crow") }], "at": { "x": 10.0, "y": 6.0 } },
                { "type": "life", "who": [{ "what": path("npc", "hawk") }], "at": { "x": 550.0, "y": 6.0 } },
            ]),
        )
        .hero("field", 4.0, 6.0)
        .load_to_play();
    let mut sim = Sim::new(content.clone());
    sim.serve("field")
        .add((sleep::settle, held_ground::settle, spawner::tend).chain());
    let crows = |world: &mut World| -> Vec<f64> {
        let mut crows: Vec<f64> = world
            .query_filtered::<&Position, With<Npc>>()
            .iter(world)
            .map(|position| position.pos.x.round())
            .collect();
        crows.sort_by(f64::total_cmp);
        crows
    };

    let hero = sim.join(1);
    sim.tick();
    assert_eq!(
        crows(&mut sim.world),
        [10.0],
        "only what stands near the player"
    );
    assert!(held(&sim.world, Pos::new(20.0, 6.0)));
    assert!(!held(&sim.world, Pos::new(540.0, 6.0)));
    let field = content
        .by_path::<AreaDef>(&path("area", "field"))
        .expect("the area loads");
    let walks_held = || area::load(&content, field).walks_held().held;
    let (entities, ground, walks) = (
        sim.world.entities().len(),
        sim.world.resource::<HeldGround>().held(),
        walks_held(),
    );
    assert!(walks > 0, "where bodies walk on the ground held is held");

    sim.world
        .entity_mut(hero)
        .insert(Position::at(Pos::new(540.0, 6.0)));
    sim.tick_until(|world| crows(world) == [550.0]);
    assert!(held(&sim.world, Pos::new(540.0, 6.0)));
    assert!(!held(&sim.world, Pos::new(20.0, 6.0)));

    sim.world
        .entity_mut(hero)
        .insert(Position::at(Pos::new(4.0, 6.0)));
    // What stood on the ground come back to is back, once.
    sim.tick_until(|world| crows(world) == [10.0]);
    assert!(!held(&sim.world, Pos::new(540.0, 6.0)));
    assert_eq!(
        (
            sim.world.entities().len(),
            sim.world.resource::<HeldGround>().held(),
            walks_held(),
        ),
        (entities, ground, walks),
        "the round trip left nothing behind, and nothing held of the ground left"
    );
}

/// A town's worth of things on one spot comes to life over several ticks, never all on the
/// tick its ground is held, and whoever arrives there is put down only once all of it stands.
#[test]
fn ground_that_comes_to_be_held_comes_to_life_a_little_each_tick_and_an_arrival_waits_for_all_of_it()
 {
    const THINGS: usize = 60;
    let far = Pos::new(540.0, 6.0);
    let things: Vec<serde_json::Value> = (0..THINGS)
        .map(|nth| {
            json!({
                "type": "object",
                "shape": { "type": "point", "x": 530.0 + (nth % 20) as f64, "y": 3.0 + (nth / 20) as f64 },
                "title": "Crate",
            })
        })
        .collect();
    let content = Game::new()
        .area("field", &Map::open(600, 12), json!(things))
        .hero("field", 4.0, 6.0)
        .load_to_play();
    let mut sim = Sim::new(content.clone());
    sim.serve("field").accept::<AreaDrawn>().add((
        sleep::settle,
        held_ground::settle,
        area::warp::landings,
        player::arrival_holds,
    ));
    let field_id = sim.id::<AreaDef>("field");
    let hero = sim.join(1);
    sim.tick();
    let standing = |world: &mut World| world.query::<&AreaObject>().iter(world).count();
    assert_eq!(
        standing(&mut sim.world),
        0,
        "nothing stands where nobody is"
    );

    warp(&mut sim.world, hero, Place::ground(field_id, far)).expect("a warp within the area");
    let conn = sim.conn(1);
    sim.send(conn, AreaDrawn);
    let mut most_in_a_tick = 0;
    let mut waited = true;
    while standing(&mut sim.world) < THINGS {
        let stood = standing(&mut sim.world);
        sim.tick();
        most_in_a_tick = most_in_a_tick.max(standing(&mut sim.world) - stood);
        waited &= standing(&mut sim.world) == THINGS || commands_locked(&sim.world, hero);
    }
    assert!(
        most_in_a_tick < THINGS / 2,
        "{most_in_a_tick} of {THINGS} came to life on one tick"
    );
    assert!(waited, "put down before all of it stood");
    sim.tick();
    assert!(!commands_locked(&sim.world, hero), "never put down");
}

/// Worlds of one area share its ground. Each walks it as soon as it asks, whichever of them
/// works out where bodies walk there.
#[test]
fn every_world_of_an_area_walks_its_ground_at_once_whichever_of_them_works_it_out() {
    let content = Game::new()
        .area("field", &Map::open(600, 12), json!([]))
        .hero("field", 4.0, 6.0)
        .load_to_play();
    let field = area::load(&content, Sim::new(content.clone()).id::<AreaDef>("field"));
    for round in 0..16 {
        let far = Pos::new(40.0 + 35.0 * f64::from(round), 6.0);
        let underfoot: Vec<bool> = std::thread::scope(|scope| {
            let worlds: Vec<_> = (0..8)
                .map(|_| scope.spawn(|| field.walk().walkable(far)))
                .collect();
            worlds
                .into_iter()
                .map(|world| world.join().expect("a world walks its ground"))
                .collect()
        });
        assert!(
            underfoot.iter().all(|&walks| walks),
            "round {round}: {underfoot:?}"
        );
    }
}

#[test]
fn a_warp_to_ground_not_held_yet_puts_the_player_down_once_the_region_holds_it_the_tick_going_on() {
    let content = Game::new()
        .area("field", &Map::open(600, 12), json!([]))
        .hero("field", 4.0, 6.0)
        .load_to_play();
    let mut sim = Sim::new(content.clone());
    sim.serve("field").accept::<AreaDrawn>().add((
        sleep::settle,
        held_ground::settle,
        area::warp::landings,
        player::arrival_holds,
    ));
    let field_id = sim.id::<AreaDef>("field");
    let hero = sim.join(1);
    sim.tick();
    let far = Pos::new(540.0, 6.0);
    assert!(!held(&sim.world, far), "the far ground held already");

    warp(&mut sim.world, hero, Place::ground(field_id, far)).expect("a warp within the area");
    assert!(
        !held(&sim.world, far),
        "the warp held the far ground in the tick it was asked in"
    );
    assert_eq!(
        position(&sim.world, hero),
        Some(far),
        "stands there meanwhile"
    );
    let conn = sim.conn(1);
    sim.send(conn, AreaDrawn);
    sim.tick();
    assert!(
        commands_locked(&sim.world, hero),
        "let go before it was put down"
    );

    sim.tick_until(|world| !commands_locked(world, hero));
    assert!(held(&sim.world, far));
    assert_eq!(position(&sim.world, hero), Some(far));
}

/// A world stepped by the tick waits for its ground, however long the threads that work it out
/// take, so a player walking across a land meets everything on it on the same ticks every time.
#[test]
fn ground_a_player_crosses_comes_to_life_on_the_same_ticks_on_every_run() {
    let crow = |nth: u32| format!("crow_{nth}");
    let homes: Vec<serde_json::Value> = (0..12)
        .map(|nth| {
            json!({
                "type": "life",
                "who": [{ "what": path("npc", &crow(nth)) }],
                "at": { "x": 45.0 * f64::from(nth) + 5.0, "y": 6.0 },
            })
        })
        .collect();
    let content = (0..12)
        .fold(Game::new(), |game, nth| {
            game.npc(&crow(nth), 5.0, json!([]))
        })
        .area("field", &Map::open(600, 12), json!(homes))
        .hero("field", 4.0, 6.0)
        .load_to_play();
    let crossing = || -> Vec<Vec<u64>> {
        let mut sim = Sim::new(content.clone());
        sim.serve("field")
            .add((sleep::settle, held_ground::settle, spawner::tend).chain());
        let hero = sim.join(1);
        (0..140)
            .map(|step| {
                sim.world
                    .entity_mut(hero)
                    .insert(Position::at(Pos::new(4.0 + 4.0 * f64::from(step), 6.0)));
                sim.tick();
                let mut standing: Vec<u64> = sim
                    .world
                    .query_filtered::<&Position, With<Npc>>()
                    .iter(&sim.world)
                    .map(|position| position.pos.x.to_bits())
                    .collect();
                standing.sort_unstable();
                standing
            })
            .collect()
    };

    let first = crossing();
    assert!(
        first.iter().any(|standing| *standing != first[0]),
        "the crossing comes to other crows"
    );
    for run in 1..4 {
        assert_eq!(crossing(), first, "run {run}");
    }
}

/// Whether `world` holds the ground at `at`.
fn held(world: &World, at: Pos<Meters>) -> bool {
    held_ground::holds(world, Rect::new(at, Size::zero()))
}
