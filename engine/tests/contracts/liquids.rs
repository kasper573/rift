use bevy_ecs::entity::Entity;
use engine::core::ground::{Air, GroundSize, Heightfield, LiquidSurface};
use engine::core::math::Pos;
use engine::core::units::{Celsius, Meters};
use engine::systems::area::{self, AreaDef, Climate};
use engine::systems::held_ground;
use engine::systems::liquid::LiquidDef;
use engine::systems::liquid::immerse::Immerse;
use engine::systems::movement::{self, MoveRequest, MoveSeq, position};
use engine::systems::status::{self, StatusEffectDef};
use serde_json::{Value, json};
use testkit::{Game, HEIGHTS, Map, POND, Sim, path};

const WIDTH: u32 = 41;
const HEIGHT: u32 = 19;
/// Where the pool lies across the field: dry ground west and east of it.
const POOL: std::ops::Range<f64> = 10.0..20.0;
/// How long what the pool carries holds once out of it.
const LASTS: f64 = 1.0;
const TICK: f64 = 1.0 / 30.0;

/// Whoever stands in a liquid deep enough carries what it carries, a creature as a player does,
/// for as long as they stand there and a while after: the server reads the liquid under a body
/// where the body is, so no way of asking for a spot crosses it without, and nothing a client
/// says of a spot it stands on keeps it off.
#[test]
fn whoever_stands_in_a_liquid_deep_enough_carries_what_it_carries_however_they_ask_to_go() {
    for (deep, deeper_than, burns) in [(0.4, 0.0, true), (0.3, 0.5, false), (0.8, 0.5, true)] {
        let mut field = Field::on(pool(wolf(), deep, |lava| {
            lava["carries"] = json!([{
                "status": path("status_effect", "burning"),
                "deeper_than": deeper_than,
                "lasts": LASTS,
            }]);
        }));
        let burning = field.sim.id::<StatusEffectDef>("burning");
        let wolf = field.sim.npc("wolf");
        field.sim.tick();
        assert_eq!(
            status::has(&field.sim.world, wolf, burning),
            burns,
            "a creature standing in {deep} m of a liquid that burns deeper than {deeper_than} m"
        );

        field.ask(Pos::new(POOL.end + 6.0, 9.0));
        let mut burned_in_pool = Vec::new();
        while field.at().x < POOL.end + 5.0 {
            field.sim.tick();
            if POOL.contains(&field.at().x) {
                burned_in_pool.push(status::has(&field.sim.world, field.player, burning));
            }
        }
        assert!(
            burned_in_pool.len() > 30 && burned_in_pool.iter().all(|burned| *burned == burns),
            "a walker asking only for the far bank crosses {deep} m of it burning on every tick \
             of the way, where it burns deeper than {deeper_than} m: {burned_in_pool:?}"
        );
        field.sim.run((LASTS + 1.0) as f32);
        assert!(
            !status::has(&field.sim.world, field.player, burning),
            "what the liquid gave wears off once out of it"
        );

        let wading = Pos::new(POOL.start + 1.0, 9.0);
        field.ask(wading);
        field
            .sim
            .tick_until(|world| position(world, field.player) == Some(wading));
        for _ in 0..(3.0 * LASTS / TICK) as usize {
            field.ask(wading);
            field.sim.tick();
            assert_eq!(
                status::has(&field.sim.world, field.player, burning),
                burns,
                "standing in it and asking for the same spot again and again changes nothing"
            );
        }
    }
}

/// A liquid that runs carries whoever stands in it as deep as it is waded down its fall, as far as
/// it says it carries them, and whoever walks with it goes no faster than their own pace and the
/// push together, however often they ask.
#[test]
fn a_liquid_that_runs_carries_whoever_stands_in_it_and_nobody_rides_it_faster_than_it_runs() {
    let (fall, pace, carries) = (0.05, 4.0, 0.5);
    let pushed = pace * f64::sqrt(fall) * carries;
    let stream = |carries: f64| {
        let size = GroundSize {
            width: WIDTH,
            height: HEIGHT,
        };
        let level = move |column: u32| 4.0 - fall * f64::from(column) / 2.0;
        let bed = Heightfield::from_fn(size, HEIGHTS, |column, _| Meters(level(column) - 0.5));
        let surface = LiquidSurface::from_fn(size, HEIGHTS, |column, _| Meters(level(column)));
        field(json!([]))
            .ground("field", &bed)
            .liquid("field", &surface)
            .edit("liquid", POND, |brook| {
                brook["flow"] = json!({ "pace": pace, "carries": carries });
                brook["footing"] =
                    json!({ "type": "waded", "slowest": 1.0, "deepest": 0.5, "too_deep": 2.0 });
            })
    };
    let mut stood = Field::on(stream(carries));
    let from = stood.at();
    stood.sim.run(2.0);
    let drifted = stood.at() - from;
    assert!(
        (drifted.x - pushed * 2.0).abs() < 0.1 && drifted.y.abs() < 0.01,
        "a body standing in a brook is carried {pushed} m/s down its fall: it drifted {drifted:?} in two seconds"
    );

    let fastest = |carries: f64, asks_every_tick: bool| {
        let mut walker = Field::on(stream(carries));
        let goal = Pos::new(14.0, 9.0);
        walker.ask(goal);
        let mut fastest: f64 = 0.0;
        for _ in 0..60 {
            let before = walker.at();
            if asks_every_tick {
                walker.ask(goal);
            }
            walker.sim.tick();
            fastest = fastest.max((walker.at() - before).length() / TICK);
        }
        fastest
    };
    let own = fastest(0.0, false);
    for asks_every_tick in [false, true] {
        let with = fastest(carries, asks_every_tick);
        assert!(
            (with - own - pushed).abs() < 0.05,
            "walking with a brook goes one's own pace, {own} m/s, and its push, {pushed} m/s, \
             however often one asks: {with}"
        );
    }
}

/// A liquid that freezes lies as the liquid it freezes into wherever the air over it is colder
/// than it freezes at, and as itself where it is warmer: ice walked on as ground is carries a
/// walker over a lake too deep to wade, standing on its surface.
#[test]
fn a_liquid_lies_as_what_it_freezes_into_where_the_air_over_it_is_cold() {
    let deep = 3.0;
    for (warmth, frozen) in [(-5.0, true), (5.0, false)] {
        let game = pool(json!([]), deep, |lake| {
            lake["footing"] =
                json!({ "type": "waded", "slowest": 0.5, "deepest": 1.0, "too_deep": 1.4 });
            lake["freezes"] = json!({ "below": 0.0, "into": path("liquid", "ice") });
        })
        .row("liquid", "ice", {
            let mut ice = testkit::still_liquid("Ice");
            ice["footing"] = json!({ "type": "solid" });
            ice
        })
        .edit("area", "field", |field| {
            field["climate"] = json!(Climate {
                air: Some(Air {
                    warmth: Celsius(warmth),
                    lapse: Celsius(6.5),
                }),
                ..Climate::default()
            });
        });
        let mut field = Field::on(game);
        let content = field.sim.content().clone();
        let area = area::load(&content, field.sim.id::<AreaDef>("field"));
        let out = Pos::new((POOL.start + POOL.end) / 2.0, 9.0);
        let lying = area.lying_at(out).expect("liquid lies on the pool");
        let (lake, ice) = (
            field.sim.id::<LiquidDef>(POND),
            field.sim.id::<LiquidDef>("ice"),
        );
        assert_eq!(
            lying.liquid,
            if frozen { ice } else { lake },
            "under air of {warmth} °C a lake that freezes below 0 °C lies as itself or as its ice"
        );
        assert_eq!(
            area.stood_at(out),
            Meters(if frozen { deep } else { 0.0 }),
            "what stands on the ice stands on its surface, and on the bed of open liquid"
        );
        field.ask(Pos::new(POOL.start + 4.0, 9.0));
        field.sim.run(4.0);
        assert_eq!(
            field.at().x > POOL.start + 3.0,
            frozen,
            "a walker crosses the ice at {warmth} °C and stops at the edge of open liquid too \
             deep to wade: {:?}",
            field.at()
        );
    }
}

struct Field {
    sim: Sim,
    conn: Entity,
    player: Entity,
    asked: MoveSeq,
}

impl Field {
    fn on(game: Game) -> Field {
        let mut sim = Sim::new(game.load());
        sim.serve("field")
            .accept::<MoveRequest>()
            .add(status::expire)
            .add(movement::move_request)
            .plan(movement::AdvanceWalks::default())
            .plan(Immerse::default());
        held_ground::hold_whole(&mut sim.world);
        let player = sim.join(1);
        let conn = sim.conn(1);
        Field {
            sim,
            conn,
            player,
            asked: MoveSeq::default(),
        }
    }

    fn ask(&mut self, pos: Pos<Meters>) {
        self.asked = MoveSeq(self.asked.0 + 1);
        self.sim.send(
            self.conn,
            MoveRequest {
                pos,
                seq: self.asked,
            },
        );
    }

    fn at(&self) -> Pos<Meters> {
        position(&self.sim.world, self.player).expect("the player")
    }
}

/// A field a hero stands at the west end of, `scene` on it.
fn field(scene: Value) -> Game {
    Game::new()
        .area("field", &Map::open(WIDTH as usize, HEIGHT as usize), scene)
        .hero("field", 2.0, 9.0)
}

/// A wolf standing where the pool lies.
fn wolf() -> Value {
    json!([{
        "type": "resident",
        "npc": path("npc", "wolf"),
        "at": { "x": (POOL.start + POOL.end) / 2.0, "y": 4.0 },
    }])
}

/// The field holding `scene` with a pool `deep` across its middle, of the pond as `liquid`
/// changes it, and the status a liquid may carry.
fn pool(scene: Value, deep: f64, liquid: impl FnOnce(&mut Value)) -> Game {
    let size = GroundSize {
        width: WIDTH,
        height: HEIGHT,
    };
    let surface = LiquidSurface::from_fn(size, HEIGHTS, |column, _| {
        Meters(if POOL.contains(&(f64::from(column) / 2.0)) {
            deep
        } else {
            0.0
        })
    });
    field(scene)
        .npc("wolf", 100.0, json!([]))
        .asset("icons/status.png", testkit::png(1, 1))
        .row(
            "status_effect",
            "burning",
            json!({ "name": "Burning", "icon": "icons/status.png", "category": "debuff" }),
        )
        .liquid("field", &surface)
        .edit("liquid", POND, liquid)
}
