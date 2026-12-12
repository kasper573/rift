use bevy_ecs::entity::Entity;
use engine::core::ground::{Air, GroundSize, Heightfield, LiquidSurface};
use engine::core::math::Pos;
use engine::core::units::{Celsius, Meters, Storey};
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

/// A body drawn on an area fills the hollow round its point up to its level: it lies wherever
/// the ground of that hollow lies under the level, as deep as it lies under it, and nowhere else,
/// however low other ground lies. A patch kept dry holds none of the liquid the area's tiles
/// lay. And a body the ground doesn't hold is refused: one drawn where the ground lies over its
/// level, and one whose hollow runs on past its reach.
#[test]
fn a_body_drawn_on_an_area_fills_the_hollow_round_its_point_and_a_patch_is_kept_dry() {
    let size = GroundSize {
        width: WIDTH,
        height: HEIGHT,
    };
    let hollows = [8.0..14.0, 24.0..30.0];
    let sunk = 2.0;
    let heights = Heightfield::from_fn(size, HEIGHTS, |column, _| {
        let x = f64::from(column) / 2.0;
        Meters(if hollows.iter().any(|hollow| hollow.contains(&x)) {
            -sunk
        } else {
            0.0
        })
    });
    let level = -0.5;
    let body = |at: f64, level: f64, within: f64| {
        json!({
            "type": "liquid", "as": "body", "liquid": path("liquid", POND),
            "at": { "x": at, "y": 9.0 }, "level": level, "within": within,
        })
    };
    let hollowed = |scene: Value| field(scene).pond().ground("field", &heights);
    let content = hollowed(json!([body(11.0, level, 12.0)])).load();
    let area = area::load(
        &content,
        content.by_path::<AreaDef>(&path("area", "field")).unwrap(),
    );
    let pond = content.by_path::<LiquidDef>(&path("liquid", POND)).unwrap();
    let lying = area
        .lying_at(Pos::new(11.0, 9.0))
        .expect("the body lies in the hollow round its point");
    assert_eq!(
        (lying.liquid, lying.depth),
        (pond, Meters(sunk + level)),
        "as the liquid it names, as deep as the ground lies under its level"
    );
    for (dry, why) in [
        (
            27.0,
            "another hollow, as low, that no ground under the level joins to it",
        ),
        (4.0, "ground over its level"),
    ] {
        assert_eq!(
            area.lying_at(Pos::new(dry, 9.0)).map(|lying| lying.depth),
            None,
            "the body lies nowhere on {why}"
        );
    }

    let drained = pool(
        json!([{
            "type": "liquid", "as": "dry",
            "outline": [
                { "x": 14.0, "y": -1.0 }, { "x": 17.0, "y": -1.0 },
                { "x": 17.0, "y": 20.0 }, { "x": 14.0, "y": 20.0 },
            ],
        }]),
        1.0,
        |_| {},
    )
    .load();
    let area = area::load(
        &drained,
        drained.by_path::<AreaDef>(&path("area", "field")).unwrap(),
    );
    assert_eq!(
        [12.0, 15.5, 18.5].map(|x| area.lying_at(Pos::new(x, 9.0)).is_some()),
        [true, false, true],
        "a patch kept dry holds none of the pool that lies on either side of it"
    );

    let rules = |scene: Value| -> Vec<&'static str> {
        let report = hollowed(scene).try_load().err().expect("refused");
        report
            .errors
            .iter()
            .map(|error| error.problem.rule)
            .collect()
    };
    assert_eq!(
        rules(json!([body(4.0, level, 12.0)])),
        ["a body that holds no liquid"],
        "a body drawn where the ground lies over its level"
    );
    assert_eq!(
        rules(json!([body(11.0, level, 2.0)])),
        ["a body that spills"],
        "a body whose hollow runs on under its level past its reach"
    );
}

/// A path drawn on an area is its bed: the ground is cut along it, as deep under the liquid's
/// surface as the path says all the way across it, and comes back to the ground as it lay over
/// the path's banks. The liquid lies along the whole path and its surface never rises on the
/// way down, so over a rise the bed is cut deeper, and a path whose bed would have to be cut
/// deeper than it may is refused. A path that ends in a body runs down to the body's level.
#[test]
fn a_path_drawn_on_an_area_cuts_the_bed_its_liquid_runs_down() {
    let size = GroundSize {
        width: WIDTH,
        height: HEIGHT,
    };
    let rise = 18.0..22.0;
    let lay = |x: f64| 1.0 - 0.02 * x + if rise.contains(&x) { 0.6 } else { 0.0 };
    let heights = Heightfield::from_fn(size, HEIGHTS, |column, _| {
        Meters(lay(f64::from(column) / 2.0))
    });
    let (width, depth, bank) = (2.0, 0.5, 1.5);
    let path_of = |from: f64, to: f64, deepest: f64| {
        json!([{
            "type": "liquid", "as": "path", "liquid": path("liquid", POND),
            "points": [{ "x": from, "y": 9.0 }, { "x": to, "y": 9.0 }],
            "width": width, "depth": depth, "bank": bank, "deepest_cut": deepest,
        }])
    };
    let sloped = |scene: Value| field(scene).pond().ground("field", &heights);
    let content = sloped(path_of(4.0, 36.0, 3.0)).load();
    let area = area::load(
        &content,
        content.by_path::<AreaDef>(&path("area", "field")).unwrap(),
    );
    let mut upstream = f64::MAX;
    for x in (4..=36).map(f64::from) {
        let at = Pos::new(x, 9.0);
        let surface = area.liquid.height_at(at).0;
        assert!(
            surface <= upstream + 0.001,
            "the surface never rises on the way down: {surface} m at {x} under {upstream} m"
        );
        upstream = surface;
        let lying = area.lying_at(at).expect("liquid lies all along the path");
        assert!(
            (lying.depth.0 - depth).abs() <= 0.002,
            "the bed lies the path's depth under the surface in its middle: {} m at {x}",
            lying.depth.0
        );
        assert!(
            surface <= lay(x) + 0.001,
            "the surface stands no higher than the ground lay: {surface} m at {x}"
        );
        let beyond = Pos::new(x, 9.0 + width / 2.0 + bank + 1.0);
        assert_eq!(
            (
                area.heights.height_at(beyond),
                area.lying_at(beyond).is_some()
            ),
            (heights.height_at(beyond), false),
            "past its banks the ground lies as it lay, dry"
        );
    }
    let report = sloped(path_of(4.0, 36.0, 0.8))
        .try_load()
        .err()
        .expect("refused");
    assert_eq!(
        report
            .errors
            .iter()
            .map(|error| error.problem.rule)
            .collect::<Vec<_>>(),
        ["a path cut too deep"],
        "a path over a rise its bed may not be cut through"
    );

    let hollow = 8.0..14.0;
    let (sunk, level) = (2.0, -0.5);
    let hollowed = Heightfield::from_fn(size, HEIGHTS, |column, _| {
        Meters(if hollow.contains(&(f64::from(column) / 2.0)) {
            -sunk
        } else {
            0.0
        })
    });
    let mut scene = path_of(22.0, 11.0, 3.0);
    scene.as_array_mut().unwrap().push(json!({
        "type": "liquid", "as": "body", "liquid": path("liquid", POND),
        "at": { "x": 11.0, "y": 9.0 }, "level": level, "within": 12.0,
    }));
    let content = field(scene).pond().ground("field", &hollowed).load();
    let area = area::load(
        &content,
        content.by_path::<AreaDef>(&path("area", "field")).unwrap(),
    );
    assert_eq!(
        [18.0, 12.0].map(|x| {
            let at = Pos::new(x, 9.0);
            (
                area.liquid.height_at(at),
                area.lying_at(at).map(|lying| lying.depth),
            )
        }),
        [
            (Meters(0.0), Some(Meters(depth))),
            (Meters(level), Some(Meters(sunk + level))),
        ],
        "a path runs along the ground and then down to the level of the body it ends in"
    );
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
                storey: Storey::GROUND,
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
