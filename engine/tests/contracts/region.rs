use bevy_ecs::prelude::*;
use engine::core::math::{Pos, Rect, Size};
use engine::core::units::Meters;
use engine::systems::area::warp::warp;
use engine::systems::area::{self, Area, AreaDef, Place};
use engine::systems::movement::{Position, position};
use engine::systems::npc::Npc;
use engine::systems::player::{self, AreaDrawn, commands_locked};
use engine::systems::{region, sleep};
use serde_json::json;
use testkit::{Game, Map, Sim, path};

#[test]
fn an_areas_ground_and_what_stands_on_it_come_to_life_as_a_player_comes_near_and_the_ground_is_let_go_as_they_leave()
 {
    let content = Game::new()
        .npc("crow", 5.0, json!([]))
        .npc("hawk", 5.0, json!([]))
        .area(
            "field",
            &Map::open(600, 12),
            json!([
                { "type": "resident", "npc": path("npc", "crow"), "at": { "x": 10.0, "y": 6.0 } },
                { "type": "resident", "npc": path("npc", "hawk"), "at": { "x": 550.0, "y": 6.0 } },
            ]),
        )
        .hero("field", 4.0, 6.0)
        .load_to_play();
    let mut sim = Sim::new(content.clone());
    sim.serve("field").add((sleep::settle, region::settle));
    let field = area::load(&content, sim.id::<AreaDef>("field"));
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
    assert!(held(&sim.world, field, Pos::new(20.0, 6.0)));
    assert!(!held(&sim.world, field, Pos::new(540.0, 6.0)));

    sim.world
        .entity_mut(hero)
        .insert(Position::at(Pos::new(540.0, 6.0)));
    // The ground is held on a thread of its own, which takes real time, not the world's.
    assert!(
        sim.run_until(5.0, |world| {
            std::thread::sleep(std::time::Duration::from_millis(5));
            crows(world).len() == 2
        }),
        "the far ground reached: {:?}",
        crows(&mut sim.world)
    );
    assert_eq!(crows(&mut sim.world), [10.0, 550.0]);
    assert!(held(&sim.world, field, Pos::new(540.0, 6.0)));

    sim.world
        .entity_mut(hero)
        .insert(Position::at(Pos::new(4.0, 6.0)));
    assert!(
        sim.run_until(5.0, |world| {
            std::thread::sleep(std::time::Duration::from_millis(5));
            !held(world, field, Pos::new(540.0, 6.0))
        }),
        "the ground left behind is let go"
    );
    assert!(held(&sim.world, field, Pos::new(20.0, 6.0)));
    assert_eq!(
        crows(&mut sim.world),
        [10.0, 550.0],
        "what came to life stays, once"
    );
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
        region::settle,
        area::warp::landings,
        player::arrival_holds,
    ));
    let field_id = sim.id::<AreaDef>("field");
    let field = area::load(&content, field_id);
    let hero = sim.join(1);
    sim.tick();
    let far = Pos::new(540.0, 6.0);
    assert!(!held(&sim.world, field, far), "the far ground held already");

    warp(
        &mut sim.world,
        hero,
        Place {
            area: field_id,
            at: far,
        },
    )
    .expect("a warp within the area");
    assert!(
        !held(&sim.world, field, far),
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

    // The ground is held on a thread of its own, which takes real time, not the world's.
    assert!(
        sim.run_until(5.0, |world| {
            std::thread::sleep(std::time::Duration::from_millis(5));
            !commands_locked(world, hero)
        }),
        "never put down"
    );
    assert!(held(&sim.world, field, far));
    assert_eq!(position(&sim.world, hero), Some(far));
}

/// Whether `world` holds the ground of `area` at `at`.
fn held(world: &World, area: &Area, at: Pos<Meters>) -> bool {
    region::holds(world, area, Rect::new(at, Size::zero()))
}
