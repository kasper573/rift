use engine::core::content::Content;
use engine::core::math::Pos;
use engine::core::script::ScriptDef;
use engine::core::time::{DayClock, TimeCourse, WallClock, WeatherClock};
use engine::core::units::{HourOfDay, MeterPos, Meters, Storey};
use engine::systems::area::AreaDef;
use engine::systems::area::Place;
use engine::systems::combat::{self, AttackRequest};
use engine::systems::held_ground;
use engine::systems::movement::{self, MoveRequest, position};
use engine::systems::npc::NpcDef;
use engine::systems::player::{self, AreaDrawn};
use engine::systems::staging::{Staging, stage};
use engine::systems::{GameSettings, ServerClocks, actor, npc, reach, skill, start_clocks, stat};
use serde_json::{Value, json};
use testkit::{Game, Map, Sim, hunting, path};

const SPAWN: Pos<Meters> = Pos::new(10.0, 4.0);

#[test]
fn a_bench_stages_what_a_test_character_does_through_its_own_requests_or_is_told_it_cannot() {
    let mut sim = sim();
    let player = sim.join(1);
    sim.equip(player, "sword");
    let conn = sim.conn(1);
    let raider = sim.npc("raider");

    let walk_to = SPAWN + engine::core::math::Offset::new(0.0, 3.0);
    stage(
        &mut sim.world,
        conn,
        Staging::Walk {
            to: walk_to,
            storey: Storey::GROUND,
        },
    )
    .expect("a walk");
    assert!(sim.run_until(10.0, |world| {
        position(world, player).is_some_and(|at| at.distance(walk_to) < Meters(0.1))
    }));

    let area = sim.id::<AreaDef>("yard");
    let away = Pos::new(16.0, 7.0);
    stage(
        &mut sim.world,
        conn,
        Staging::Place {
            place: Place::ground(area, away),
        },
    )
    .expect("a place");
    sim.tick();
    let placed = position(&sim.world, player).expect("a position");
    assert!(placed.distance(away) < Meters(1.5), "{placed:?}");
    sim.send(conn, AreaDrawn);
    player::arrival_holds(&mut sim.world);

    stage(&mut sim.world, conn, Staging::Fight).expect("a foe");
    assert!(sim.run_until(10.0, |world| reach::attacking(world, player)
        == Some(raider)));

    let script = sim.id::<ScriptDef>("told");
    stage(
        &mut sim.world,
        conn,
        Staging::Notify {
            script,
            step: "tell".to_owned(),
        },
    )
    .expect("a notice");
    let notice = sim.spoken(notice());
    assert!(sim.told(1).contains(&notice));

    let off_the_ground = Pos::new(100.0, 100.0);
    assert!(
        stage(
            &mut sim.world,
            conn,
            Staging::Walk {
                to: off_the_ground,
                storey: Storey::GROUND
            }
        )
        .is_err(),
        "a bench is told there is no walk off the ground"
    );
    engine::systems::npc::despawn(&mut sim.world, raider);
    assert!(
        stage(&mut sim.world, conn, Staging::Fight).is_err(),
        "nor a fight with no foe about"
    );
}

#[test]
fn a_bench_holds_an_areas_weather_at_a_named_spell_or_starts_its_course_anew_until_staged_again_or_restored()
 {
    let mut sim = Sim::new(
        Game::new()
            .area("yard", &Map::open(20, 9), json!([]))
            .weather(
                "yard",
                json!({
                    "turns": 10.0,
                    "spells": [
                        {
                            "name": "fair",
                            "clouds": 0.1,
                            "lasts": [60.0, 60.0],
                            "next": [{ "spell": "storm" }],
                        },
                        {
                            "name": "storm",
                            "clouds": 1.0, "water": 1.0, "rain": 1.0,
                            "lasts": [60.0, 60.0],
                            "next": [{ "spell": "fair" }],
                        },
                    ],
                }),
            )
            .rain("yard")
            .hero("yard", SPAWN.x, SPAWN.y)
            .load(),
    );
    sim.serve("yard");
    let served = ServerClocks {
        day: None,
        weather: TimeCourse::Since(sim.world.resource::<WallClock>().now),
    };
    start_clocks(&mut sim.world, served);
    sim.join(1);
    let conn = sim.conn(1);

    stage(
        &mut sim.world,
        conn,
        Staging::Weather {
            spell: "storm".to_owned(),
        },
    )
    .expect("a spell of the climate");
    assert_eq!(
        sim.world.resource::<WeatherClock>().0,
        Some(TimeCourse::Held(1))
    );
    sim.run_until(120.0, |_| false);
    assert_eq!(
        sim.world.resource::<WeatherClock>().0,
        Some(TimeCourse::Held(1)),
        "the spell holds however long the world runs"
    );
    assert!(
        stage(
            &mut sim.world,
            conn,
            Staging::Weather {
                spell: "monsoon".to_owned(),
            },
        )
        .is_err(),
        "a spell the climate lacks is refused"
    );

    stage(&mut sim.world, conn, Staging::WeatherCourse).expect("a course of the climate");
    let anew = sim.world.resource::<WallClock>().now;
    assert_eq!(
        sim.world.resource::<WeatherClock>().0,
        Some(TimeCourse::Since(anew)),
        "started anew, the weather runs its course from that moment"
    );
    assert_ne!(TimeCourse::Since(anew), served.weather);

    stage(&mut sim.world, conn, Staging::Restore).expect("a server's own weather");
    assert_eq!(
        sim.world.resource::<WeatherClock>().0,
        Some(served.weather),
        "restored, the weather runs its course as the server started it"
    );
}

#[test]
fn a_bench_sets_the_servers_day_to_an_hour_held_or_turning_on_from_it_until_restored() {
    let mut sim = Sim::new(
        Game::new()
            .area("yard", &Map::open(20, 9), json!([]))
            .hero("yard", SPAWN.x, SPAWN.y)
            .edit_settings(|settings| {
                settings["daylight"] = json!({ "day_length": 1200.0, "start": 10.0 });
            })
            .load(),
    );
    sim.serve("yard");
    start_clocks(
        &mut sim.world,
        ServerClocks {
            day: Some(TimeCourse::Held(HourOfDay(10.0))),
            weather: TimeCourse::Held(0),
        },
    );
    sim.join(1);
    let conn = sim.conn(1);
    let cycle = sim
        .world
        .resource::<Content>()
        .built::<GameSettings>()
        .daylight
        .clone()
        .expect("a day cycle");
    sim.later(cycle.day_length.0);
    let hour_now = |sim: &Sim| {
        let course = sim.world.resource::<DayClock>().0.expect("a day course");
        cycle.hour(course, sim.world.resource::<WallClock>().now).0
    };

    stage(
        &mut sim.world,
        conn,
        Staging::Day {
            hour: HourOfDay(18.0),
            turning: false,
        },
    )
    .expect("an hour of the day");
    sim.run(300.0);
    assert!(
        (hour_now(&sim) - 18.0).abs() < 0.01,
        "a held day stays at its hour however long the world runs"
    );

    stage(
        &mut sim.world,
        conn,
        Staging::Day {
            hour: HourOfDay(18.0),
            turning: true,
        },
    )
    .expect("an hour of the day");
    assert!(
        (hour_now(&sim) - 18.0).abs() < 0.01,
        "a turning day starts at its hour: {}",
        hour_now(&sim)
    );
    sim.run(150.0);
    assert!(
        (hour_now(&sim) - 21.0).abs() < 0.1,
        "a turning day turns on from its hour at the game's pace: {}",
        hour_now(&sim)
    );

    assert!(
        stage(
            &mut sim.world,
            conn,
            Staging::Day {
                hour: HourOfDay(25.0),
                turning: false,
            },
        )
        .is_err(),
        "an hour past the day is refused"
    );

    stage(&mut sim.world, conn, Staging::Restore).expect("a server's own day");
    sim.run(150.0);
    assert!(
        (hour_now(&sim) - 10.0).abs() < 0.01,
        "restored, the day runs as the server started it: {}",
        hour_now(&sim)
    );
}

fn notice() -> Value {
    json!({
        "text": "Something happened.",
        "as": { "narration": { "heading": "A notice" } },
    })
}

fn sim() -> Sim {
    let content = Game::new()
        .area("yard", &Map::open(20, 9), json!([]))
        .hero("yard", SPAWN.x, SPAWN.y)
        .sword()
        .npc(
            "raider",
            1_000.0,
            json!([{ "type": "script", "script": path("script", "raider_hunt") }]),
        )
        .row("script", "raider_hunt", hunting(1.0))
        .script(
            "told",
            "area",
            json!({
                "begin": { "type": "on", "event": "started", "next": "tell" },
                "tell": { "type": "notify", "notice": notice() },
            }),
        )
        .sfx("ui_refuse")
        .sfx("ui_close")
        .shader("damage_pop")
        .vfx("defeated")
        .load();
    let mut sim = Sim::new(content);
    sim.serve("yard")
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
            npc::ApproachWatchers::default(),
            engine::core::script::run::FlowRunner::default(),
            npc::body::DriveBodies::default(),
            movement::AdvanceWalks::default(),
        ))
        .plan(stat::SettleVitals::default())
        .add(combat::defeats)
        .plan(actor::SettleActions::default());
    engine::systems::spawn_scripts(&mut sim.world);
    held_ground::hold_whole(&mut sim.world);
    let raider = sim.id::<NpcDef>("raider");
    let area = sim.id::<AreaDef>("yard");
    npc::spawn(&mut sim.world, raider, Pos::new(18.0, 7.0), area, None);
    sim
}
