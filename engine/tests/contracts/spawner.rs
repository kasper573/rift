use bevy_ecs::entity_disabling::Disabled;
use bevy_ecs::prelude::*;
use bevy_ecs::query::Allow;
use engine::core::math::{Pos, Rect, Size};
use engine::core::time::{DayClock, TimeCourse};
use engine::core::units::{HourOfDay, Meters};
use engine::systems::combat::Blow;
use engine::systems::movement::{self, position};
use engine::systems::npc::{self, Npc, NpcDef};
use engine::systems::spawner::{self, Spawned};
use engine::systems::{GameSettings, actor, area, combat, held_ground, sleep, stat};
use serde_json::{Value, json};
use testkit::{Game, Map, Sim, path};

const COUNT: usize = 40;
const WAIT: f32 = 20.0;
const CORPSES_LINGER: f32 = 5.0;

#[test]
fn a_freed_entry_is_filled_again_after_the_spawners_wait_by_a_fresh_draw_from_its_mix() {
    let mut sim = wilds(Some(WAIT));
    let first = standing(&mut sim);
    assert_eq!(first.len(), COUNT);
    assert_eq!(
        kinds(&mut sim, &first),
        [true, true],
        "the first fill drew one kind only"
    );

    let victim = first[0];
    stat::apply_damage(&mut sim.world, victim, 10_000.0);
    sim.run(CORPSES_LINGER + 0.5);
    assert_eq!(
        standing(&mut sim).len(),
        COUNT - 1,
        "the body still stands in its entry"
    );
    sim.run(WAIT - 1.0);
    assert_eq!(
        standing(&mut sim).len(),
        COUNT - 1,
        "the entry was filled before its wait was over"
    );
    sim.run(1.5);
    let refilled = standing(&mut sim);
    assert_eq!(refilled.len(), COUNT);
    assert!(!refilled.contains(&victim));

    for &npc in &refilled {
        stat::apply_damage(&mut sim.world, npc, 10_000.0);
    }
    sim.run(CORPSES_LINGER + WAIT + 1.0);
    let second = standing(&mut sim);
    assert_eq!(second.len(), COUNT);
    assert!(second.iter().all(|npc| !refilled.contains(npc)));
    assert_eq!(
        kinds(&mut sim, &second),
        [true, true],
        "the refill drew one kind only"
    );
    let within = Rect::new(Pos::new(2.0, 2.0), Size::new(36.0, 26.0));
    for &npc in &second {
        let at = position(&sim.world, npc).expect("it stands somewhere");
        assert!(within.contains(at), "{at:?} is outside the spawner's rect");
    }

    let mut once = wilds(None);
    let only = standing(&mut once);
    stat::apply_damage(&mut once.world, only[0], 10_000.0);
    once.run(CORPSES_LINGER + 60.0);
    assert_eq!(
        standing(&mut once).len(),
        COUNT - 1,
        "a spawner with no wait filled an entry again"
    );
}

#[test]
fn a_spawner_turns_with_the_sky_from_one_share_to_the_next_over_its_wait_but_for_a_fight() {
    const LONG: usize = 160;
    const SIGHT: f64 = 24.0;
    let during = |time: &str| json!({ "type": "during", "time": time });
    let mut sim = field(
        LONG,
        json!({
            "type": "life",
            "respawn": WAIT,
            "waves": { "rounds": [{
                "who": [
                    { "what": path("npc", "boar"), "when": during("Day") },
                    { "what": path("npc", "wolf"), "when": during("Night") },
                ],
                "count": "endless",
                "at_once": COUNT,
            }] },
        }),
        NOON,
    );
    sim.add(sleep::settle).add(movement::file_by_chunk);
    let player = sim.join(1);
    let seen = |sim: &Sim, npc: Entity| {
        let from = position(&sim.world, player).expect("the player stands somewhere");
        position(&sim.world, npc).is_some_and(|at| at.distance_to(from) <= SIGHT)
    };
    let by_day = standing(&mut sim);
    assert_eq!(by_day.len(), COUNT);
    assert_eq!(kinds(&mut sim, &by_day), [false, true], "by day");
    let boar = sim.id::<NpcDef>("boar");
    let boars = |sim: &mut Sim| -> Vec<Entity> {
        standing(sim)
            .into_iter()
            .filter(|&npc| sim.world.get::<Npc>(npc).is_some_and(|npc| npc.def == boar))
            .collect()
    };
    let fighting = boars(&mut sim)[0];
    combat::strike(&mut sim.world, Blow::plain(fighting, Some(player), 1.0));

    hold(&mut sim, MIDNIGHT);
    sim.run(0.5);
    assert_eq!(
        boars(&mut sim),
        [fighting],
        "at nightfall every boar leaves, seen or not, but the one in a fight"
    );
    assert!(
        standing(&mut sim).len() < COUNT,
        "a spawner turned at a stroke as night fell"
    );
    sim.run(WAIT + 1.0);
    let by_night = standing(&mut sim);
    assert_eq!(
        by_night.len(),
        COUNT,
        "the freed entries fill over the wait"
    );
    for &npc in by_night.iter().filter(|&&npc| npc != fighting) {
        assert_eq!(kinds(&mut sim, &[npc]), [true, false], "by night");
        assert!(!seen(&sim, npc), "a wolf arrived in the player's sight");
    }

    let fight_lasts = sim.world.resource::<GameSettings>().claims_last.0;
    sim.run(fight_lasts + WAIT + 1.0);
    let wolves = standing(&mut sim);
    assert_eq!(wolves.len(), COUNT);
    assert_eq!(
        kinds(&mut sim, &wolves),
        [true, false],
        "the boar leaves once its fight is over"
    );

    hold(&mut sim, DUSK);
    sim.run(0.5);
    assert!(
        standing(&mut sim).is_empty(),
        "under a sky none of its shares holds a spawner stands empty"
    );
    hold(&mut sim, NOON);
    sim.run(0.5);
    assert!(
        standing(&mut sim).len() < COUNT,
        "a spawner filled at a stroke as its share came on"
    );
    sim.run(WAIT + 1.0);
    assert_eq!(standing(&mut sim).len(), COUNT);
}

const NOON: f32 = 12.0;
const DUSK: f32 = 19.0;
const MIDNIGHT: f32 = 0.0;

fn hold(sim: &mut Sim, hour: f32) {
    sim.world
        .insert_resource(DayClock(Some(TimeCourse::Held(HourOfDay(hour)))));
}

/// A field where so many wolves and boars live, three wolves to a boar, each back after `respawn`.
fn wilds(respawn: Option<f32>) -> Sim {
    let pack = json!({
        "type": "life",
        "who": [{ "what": path("npc", "wolf"), "share": 3 }, { "what": path("npc", "boar") }],
        "count": COUNT,
        "outline": testkit::box_border([2.0, 2.0, 36.0, 26.0]),
        "respawn": respawn,
    });
    field(40, pack, NOON)
}

/// A field `width` metres wide where `pack` of the wolves and boars lives, its day held at `hour`.
fn field(width: usize, pack: Value, hour: f32) -> Sim {
    let time = |name: &str, from: f32| json!({ "name": name, "from": from, "eases": 0.0, "color": [0, 0, 0], "icon": "icons/time.png" });
    let game = beasts(Game::new().area("wilds", &Map::open(width, 30), json!([pack])))
        .hero("wilds", 1.0, 1.0)
        .asset("icons/time.png", testkit::png(1, 1))
        .edit_settings(|settings| {
            settings["daylight"] = json!({
                "day_length": 1200.0,
                "start": NOON,
                "times": [time("Day", 6.0), time("Dusk", 18.0), time("Night", 21.0)],
            });
        });
    served(game, "wilds", hour)
}

/// Wolves, boars and hawks, and what their falls show.
fn beasts(game: Game) -> Game {
    game.npc("wolf", 20.0, json!([]))
        .npc("boar", 30.0, json!([]))
        .npc("hawk", 5.0, json!([]))
        .shader("damage_pop")
        .vfx("defeated")
}

/// The server of `area` in `game`, its spawners kept and its scripts running, its day held at
/// `hour`.
fn served(game: Game, area: &str, hour: f32) -> Sim {
    let mut sim = Sim::new(game.load());
    sim.serve(area)
        .plan(stat::SettleVitals::default())
        .add((
            area::weather::turn_sky,
            combat::defeats,
            (npc::clear_fallen, spawner::tend).chain(),
        ))
        .plan((
            actor::SettleActions::default(),
            engine::core::script::run::FlowRunner::default(),
        ));
    hold(&mut sim, hour);
    area::weather::turn_sky(&mut sim.world);
    held_ground::hold_whole(&mut sim.world);
    engine::systems::spawn_scripts(&mut sim.world);
    sim
}

/// Every living npc a spawner keeps, asleep or awake, in the order they came to life.
fn standing(sim: &mut Sim) -> Vec<Entity> {
    let mut spawned = sim
        .world
        .query_filtered::<Entity, (With<Spawned>, With<Npc>, Allow<Disabled>)>();
    let mut all: Vec<Entity> = spawned.iter(&sim.world).collect();
    all.sort_unstable();
    all.into_iter()
        .filter(|&npc| !stat::is_dead(&sim.world, npc))
        .collect()
}

/// Whether there is a wolf, and a boar, among `npcs`.
fn kinds(sim: &mut Sim, npcs: &[Entity]) -> [bool; 2] {
    ["wolf", "boar"].map(|kind| {
        let def = sim.id::<NpcDef>(kind);
        npcs.iter()
            .any(|&npc| sim.world.get::<Npc>(npc).is_some_and(|npc| npc.def == def))
    })
}

#[test]
fn what_a_spawner_and_a_home_stand_goes_with_their_ground_and_is_back_when_a_player_returns_but_for_what_fell()
 {
    const RESPAWN: f32 = 10.0;
    const HOME: Pos<Meters> = Pos::new(550.0, 6.0);
    let time = |name: &str, from: f32| json!({ "name": name, "from": from, "eases": 0.0, "color": [0, 0, 0], "icon": "icons/time.png" });
    let content = Game::new()
        .npc("hawk", 5.0, json!([]))
        .npc(
            "keeper",
            40.0,
            json!([{ "type": "absence", "spans": [{ "time": "Night" }] }]),
        )
        .area(
            "field",
            &Map::open(600, 12),
            json!([
                {
                    "type": "life",
                    "who": [{ "what": path("npc", "hawk") }],
                    "count": 1,
                    "outline": testkit::box_border([540.0, 2.0, 20.0, 8.0]),
                    "respawn": RESPAWN,
                },
                { "type": "life", "who": [{ "what": path("npc", "keeper") }], "at": { "x": HOME.x, "y": HOME.y } },
            ]),
        )
        .hero("field", 4.0, 6.0)
        .asset("icons/time.png", testkit::png(1, 1))
        .edit_settings(|settings| {
            settings["daylight"] = json!({
                "day_length": 1200.0,
                "start": NOON,
                "times": [time("Day", 6.0), time("Night", 21.0)],
            });
        })
        .load_to_play();
    let mut sim = Sim::new(content.clone());
    sim.serve("field").add(
        (
            area::weather::turn_sky,
            sleep::settle,
            held_ground::settle,
            spawner::tend,
        )
            .chain(),
    );
    hold(&mut sim, NOON);
    let hero = sim.join(1);
    let go_to = |sim: &mut Sim, x: f64, until: &dyn Fn(&mut Sim) -> bool| {
        sim.world
            .entity_mut(hero)
            .insert(movement::Position::at(Pos::new(x, 6.0)));
        while !until(sim) {
            sim.tick();
        }
    };

    go_to(&mut sim, 545.0, &|sim| standing(sim).len() == 2);
    let hawk = sim.npc("hawk");
    sim.world.despawn(hawk);
    go_to(&mut sim, 4.0, &|sim| {
        !held_ground::holds(&sim.world, Rect::new(HOME, Size::zero()))
    });
    assert!(
        standing(&mut sim).is_empty(),
        "what stood on the ground let go is gone with it"
    );

    sim.run(RESPAWN / 2.0);
    go_to(&mut sim, 545.0, &|sim| standing(sim).len() == 1);
    let keeper = sim.npc("keeper");
    assert_eq!(
        (sim.npcs("hawk").len(), position(&sim.world, keeper)),
        (0, Some(HOME)),
        "a player back, the resident stands at its home at once, and what fell stays down for \
         its wait, which the leave didn't cut short"
    );
    sim.run(RESPAWN);
    assert_eq!(sim.npcs("hawk").len(), 1, "its wait over, it is back");
}

#[test]
fn a_lifes_rounds_come_one_after_another_and_its_area_hears_of_each() {
    const DELAY: f32 = 8.0;
    let round =
        |npc: &str, count: u32| json!({ "who": [{ "what": path("npc", npc) }], "count": count });
    let game = |more: Value| {
        let mut waves = json!({ "pause": DELAY, "rounds": [round("wolf", 2), round("boar", 1)] });
        waves
            .as_object_mut()
            .expect("the rounds")
            .extend(more.as_object().expect("fields").clone());
        beasts(Game::new().area(
            "vault",
            &Map::open(20, 20),
            json!([
                { "type": "script", "script": "vault_waves.script.json" },
                { "type": "life", "name": "waves", "waves": waves },
                {
                    "type": "life",
                    "name": "reward",
                    "waves": { "waits": true, "rounds": [round("hawk", 1)] },
                },
            ]),
        ))
        .script(
            "vault_waves",
            "area",
            json!({
                "done": { "type": "on", "event": "rounds_over", "life": "waves", "next": "reward" },
                "reward": { "type": "wake_life", "life": "reward" },
            }),
        )
        .hero("vault", 1.0, 1.0)
    };
    let fell = |sim: &mut Sim| {
        for npc in standing(sim) {
            stat::apply_damage(&mut sim.world, npc, 10_000.0);
        }
        sim.run(0.5);
    };

    let mut sim = served(game(json!({ "waits": true })), "vault", NOON);
    sim.run(2.0);
    assert_eq!(named(&mut sim), [""; 0], "a life that waits brings nothing");
    spawner::wake(&mut sim.world, "waves");
    sim.run(0.5);
    assert_eq!(
        named(&mut sim),
        ["wolf", "wolf"],
        "woken, its first round comes"
    );
    fell(&mut sim);
    sim.run(DELAY - 1.0);
    assert_eq!(
        named(&mut sim),
        [""; 0],
        "the next waits out the pause between them"
    );
    sim.run(1.5);
    assert_eq!(named(&mut sim), ["boar"], "then the next round comes");
    fell(&mut sim);
    sim.run(0.5);
    assert_eq!(
        named(&mut sim),
        ["hawk"],
        "the area's script heard the rounds were over and woke the next life"
    );
    sim.run(DELAY * 3.0);
    assert_eq!(
        named(&mut sim),
        ["hawk"],
        "a life whose rounds don't come again is spent"
    );

    let mut sim = served(game(json!({ "again": true })), "vault", NOON);
    sim.run(0.5);
    assert_eq!(
        named(&mut sim),
        ["wolf", "wolf"],
        "a life that doesn't wait begins at once"
    );
    fell(&mut sim);
    sim.run(DELAY + 0.5);
    fell(&mut sim);
    sim.run(DELAY + 0.5);
    assert_eq!(
        named(&mut sim),
        ["wolf", "wolf"],
        "a life whose rounds come again goes round them again"
    );
}

/// A round is cleared once however its last fall: two felled in one tick, as two players do it
/// who strike together, clear it once, so what its area gives for a round is given once.
#[test]
fn a_round_whose_last_two_fall_in_one_tick_is_cleared_once() {
    let round =
        |npc: &str, count: u32| json!({ "who": [{ "what": path("npc", npc) }], "count": count });
    let rewarded = json!({ "waits": true, "again": true, "rounds": [round("hawk", 1)] });
    let game = beasts(Game::new().area(
        "vault",
        &Map::open(20, 20),
        json!([
            { "type": "script", "script": "vault_rounds.script.json" },
            {
                "type": "life",
                "name": "waves",
                "outline": testkit::box_border([2.0, 2.0, 16.0, 16.0]),
                "waves": { "pause": 60.0, "rounds": [round("wolf", 2), round("boar", 1)] },
            },
            { "type": "life", "name": "reward", "waves": rewarded },
        ]),
    ))
    .prop("chest", json!({ "type": "none" }))
    .row(
        "spawnable",
        "chest",
        json!({ "title": "Chest", "look": path("prop", "chest") }),
    )
    .script(
        "vault_rounds",
        "area",
        json!({
            "cleared": { "type": "on", "event": "round_cleared", "life": "waves", "next": "give" },
            "give": {
                "type": "spawn_object",
                "spawnable": path("spawnable", "chest"),
                "at": { "type": "event", "event": "at" },
            },
        }),
    )
    .hero("vault", 1.0, 1.0);
    let mut sim = served(game, "vault", NOON);
    sim.run(0.5);
    let wolves = standing(&mut sim);
    assert_eq!(wolves.len(), 2);
    let chests = |sim: &mut Sim| {
        let mut stood = sim.world.query::<&area::AreaObject>();
        stood
            .iter(&sim.world)
            .filter(|object| object.title.as_deref() == Some("Chest"))
            .count()
    };
    assert_eq!(chests(&mut sim), 0);
    for wolf in wolves {
        stat::apply_damage(&mut sim.world, wolf, 10_000.0);
    }
    sim.run(5.0);
    assert_eq!(chests(&mut sim), 1, "the round's reward is given once");
}

/// The kind of every living npc a life keeps, in order.
fn named(sim: &mut Sim) -> Vec<&'static str> {
    let npcs = standing(sim);
    let mut names: Vec<&'static str> = npcs
        .iter()
        .filter_map(|&npc| {
            let def = sim.world.get::<Npc>(npc)?.def;
            ["wolf", "boar", "hawk"]
                .into_iter()
                .find(|kind| sim.id::<NpcDef>(kind) == def)
        })
        .collect();
    names.sort_unstable();
    names
}
