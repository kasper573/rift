use bevy_ecs::entity_disabling::Disabled;
use bevy_ecs::prelude::*;
use bevy_ecs::query::Allow;
use engine::core::chunk::ChunkSpan;
use engine::core::geometry::inside_outline;
use engine::core::ground::{GroundSize, PaintMap, SAMPLES_PER_METER};
use engine::core::math::{Pos, Rect, Size};
use engine::core::time::{DayClock, TimeCourse};
use engine::core::units::{GROUND_ORIGIN, HourOfDay, Meters};
use engine::systems::area;
use engine::systems::combat;
use engine::systems::movement::Position;
use engine::systems::npc::{self, Npc, NpcDef};
use engine::systems::population::{self, Inhabits};
use engine::systems::spawner::Spawned;
use engine::systems::{GameSettings, held_ground, sleep, stat};
use serde_json::{Value, json};
use testkit::{Game, Map, Sim, path};

/// The strip of land the wolves live on, the western part of it turf and the rest moss.
const WIDE: u32 = 1280;
const DEEP: u32 = 96;
const MOSS_FROM: f64 = 512.0;
/// The moss the wolves' patch is laid over: whole chunks of it, twenty-three across and two deep.
const HOME: Rect<Meters> = Rect::new(Pos::new(544.0, 0.0), Size::new(704.0, 64.0));
/// One wolf to a chunk of moss: a chunk is 32 m a side.
const DENSITY: f64 = 1_000_000.0 / (32.0 * 32.0);
const RESPAWN: f32 = 20.0;

#[test]
fn a_population_lives_on_its_terrains_as_thickly_as_it_says_on_the_ground_a_player_is_near_and_goes_with_it()
 {
    let corner = |x: f64, y: f64| json!({ "x": x, "y": y });
    let mut sim = wilds(json!({
        "type": "population",
        "as": "patch",
        "population": path("population", "wolves"),
        "outline": [
            corner(HOME.min_x(), HOME.min_y()),
            corner(HOME.max_x(), HOME.min_y()),
            corner(HOME.max_x(), HOME.max_y()),
            corner(HOME.min_x(), HOME.max_y()),
        ],
    }));
    let hero = sim.join(1);
    settle(&mut sim, |wolves| wolves.is_empty());
    assert!(wolves(&mut sim.world).is_empty(), "none lives on turf");

    walk(&mut sim, hero, Pos::new(1270.0, 50.0));
    settle(&mut sim, |wolves| !wolves.is_empty());
    let first = wolves(&mut sim.world);
    let held = held_moss(&sim.world);
    assert!(held > 0 && held < 22 * 2, "the moss held: {held} chunks");
    assert_eq!(
        first.len(),
        held,
        "as many as the density gives the moss the world holds"
    );
    assert!(
        first.iter().all(
            |(_, at)| held_ground::holds(&sim.world, Rect::new(*at, Size::zero()))
                && at.x >= MOSS_FROM + GROUND_ORIGIN.x
        ),
        "they live on the ground the player is near, on moss: {first:?}"
    );

    let (victim, _) = first[0];
    stat::apply_damage(&mut sim.world, victim, 10_000.0);
    let linger = sim.world.resource::<GameSettings>().corpses_linger.0;
    sim.run(linger + RESPAWN - 1.0);
    assert_eq!(
        wolves(&mut sim.world).len(),
        held - 1,
        "its place stays empty for its wait"
    );
    sim.run(2.0);
    let refilled = wolves(&mut sim.world);
    assert_eq!(refilled.len(), held, "its place is lived in again");
    assert!(refilled.iter().all(|(wolf, _)| *wolf != victim));

    walk(&mut sim, hero, Pos::new(4.0, 50.0));
    settle(&mut sim, |wolves| wolves.is_empty());
    assert!(
        wolves(&mut sim.world).is_empty(),
        "the ground let go, they go with it"
    );

    walk(&mut sim, hero, Pos::new(1270.0, 50.0));
    settle(&mut sim, |wolves| wolves.len() == held);
    assert_eq!(
        wolves(&mut sim.world).len(),
        held,
        "the ground come to again is lived on afresh"
    );
}

#[test]
fn a_population_lives_only_on_terrains_its_area_paints() {
    let report = wolves_on_moss(Game::new())
        .area(
            "wilds",
            &Map::open(40, 40),
            json!([{
                "type": "population",
                "as": "everywhere",
                "population": path("population", "wolves"),
            }]),
        )
        .hero("wilds", 1.0, 1.0)
        .try_load()
        .err()
        .expect("a population on a terrain the area never paints");
    let rules: Vec<&str> = report
        .errors
        .iter()
        .map(|error| error.problem.rule)
        .collect();
    assert_eq!(rules, ["lives on terrains the area doesn't paint"]);
}

/// A lair keeps its count of a population within its ring, and a patch with a count keeps that
/// many inside its outline; neither has a creature stand on safe ground.
#[test]
fn a_lair_keeps_its_count_about_its_spot_and_a_counted_patch_inside_its_outline_off_safe_ground() {
    const DEN: Pos<Meters> = Pos::new(8.0, 10.0);
    const WITHIN: f64 = 4.0;
    let patch = [
        Pos::new(20.0, 2.0),
        Pos::new(38.0, 2.0),
        Pos::new(38.0, 18.0),
    ];
    let wolves = path("population", "wolves");
    let game = Game::new()
        .npc("wolf", 20.0, json!([]))
        .population(
            "wolves",
            json!({ "spawns": [{ "type": "npc", "npc": path("npc", "wolf") }] }),
        )
        .area(
            "glade",
            &Map::open(40, 20),
            json!([
                {
                    "type": "population", "as": "lair", "population": wolves,
                    "at": { "x": DEN.x, "y": DEN.y }, "count": 5, "within": WITHIN,
                },
                {
                    "type": "population", "as": "patch", "population": wolves,
                    "outline": patch.map(|corner| json!({ "x": corner.x, "y": corner.y })),
                    "count": 9,
                },
                { "type": "region", "safe": true, "border": testkit::box_border([28.0, 2.0, 10.0, 6.0]) },
            ]),
        )
        .hero("glade", 1.0, 1.0);
    let mut sim = Sim::new(game.load());
    sim.serve("glade");
    held_ground::hold_whole(&mut sim.world);
    let content = sim.content().clone();
    let glade = area::load(&content, sim.id::<area::AreaDef>("glade"));
    let mut kept = sim
        .world
        .query_filtered::<&Position, (With<Spawned>, With<Npc>)>();
    let (denned, roaming): (Vec<Pos<Meters>>, Vec<Pos<Meters>>) = kept
        .iter(&sim.world)
        .map(|position| position.pos)
        .partition(|at| at.x < 15.0);
    assert_eq!(denned.len(), 5, "the lair's count: {denned:?}");
    assert!(
        denned.iter().all(|at| at.distance_to(DEN) <= WITHIN),
        "each within the lair's ring: {denned:?}"
    );
    assert_eq!(roaming.len(), 9, "the patch's count: {roaming:?}");
    assert!(
        roaming
            .iter()
            .all(|&at| inside_outline(&patch, at) && !glade.safe(at)),
        "each inside the patch, off safe ground: {roaming:?}"
    );
}

/// What a population laid by its thickness is made of follows the sky as a spawner's does: at
/// nightfall what is out by day leaves, and its places are lived on by what is out by night.
#[test]
fn a_population_laid_by_its_thickness_turns_with_the_sky() {
    let time = |name: &str, from: f32| json!({ "name": name, "from": from, "eases": 0.0, "color": [0, 0, 0], "icon": "icons/time.png" });
    let during = |time: &str| json!({ "type": "during", "time": time });
    let game = Game::new()
        .npc("wolf", 20.0, json!([]))
        .npc("boar", 30.0, json!([]))
        .shader("damage_pop")
        .vfx("defeated")
        .population(
            "beasts",
            json!({
                "spawns": [
                    { "type": "npc", "npc": path("npc", "boar"), "when": during("Day") },
                    { "type": "npc", "npc": path("npc", "wolf"), "when": during("Night") },
                ],
                "per_square_km": 10_000.0,
                "respawn": RESPAWN,
            }),
        )
        .area(
            "heath",
            &Map::open(64, 64),
            json!([{ "type": "population", "as": "everywhere", "population": path("population", "beasts") }]),
        )
        .hero("heath", 1.0, 1.0)
        .asset("icons/time.png", testkit::png(1, 1))
        .edit_settings(|settings| {
            settings["daylight"] = json!({
                "day_length": 1200.0,
                "start": 12.0,
                "times": [time("Day", 6.0), time("Night", 21.0)],
            });
        });
    let mut sim = Sim::new(game.load());
    sim.serve("heath").add((
        area::weather::turn_sky,
        combat::defeats,
        (npc::clear_fallen, population::tend).chain(),
    ));
    let hold = |sim: &mut Sim, hour: f32| {
        sim.world
            .insert_resource(DayClock(Some(TimeCourse::Held(HourOfDay(hour)))));
    };
    hold(&mut sim, 12.0);
    area::weather::turn_sky(&mut sim.world);
    held_ground::hold_whole(&mut sim.world);
    let boar = sim.id::<NpcDef>("boar");
    let living = |sim: &mut Sim| -> (usize, usize) {
        let mut living = sim
            .world
            .query_filtered::<&Npc, (With<Inhabits>, Allow<Disabled>)>();
        let boars = living
            .iter(&sim.world)
            .filter(|npc| npc.def == boar)
            .count();
        (boars, living.iter(&sim.world).count() - boars)
    };
    let (by_day, wolves) = living(&mut sim);
    assert!(
        by_day >= 30 && wolves == 0,
        "by day the heath is lived on by boars alone, as thickly as it says: {by_day} boars, {wolves} wolves"
    );

    hold(&mut sim, 0.0);
    sim.run(0.5);
    assert_eq!(living(&mut sim).0, 0, "at nightfall every boar leaves");
    sim.run(RESPAWN + 1.0);
    assert_eq!(
        living(&mut sim),
        (0, by_day),
        "and its place is lived on by a wolf"
    );
}

/// A strip of turf and moss where `lives` lays the wolves, served.
fn wilds(lives: Value) -> Sim {
    let size = GroundSize {
        width: WIDE,
        height: DEEP,
    };
    let paint = PaintMap::from_fn(size, |column, _| {
        u8::from(f64::from(column / SAMPLES_PER_METER) >= MOSS_FROM) * 2
    });
    let game = wolves_on_moss(Game::new())
        .shader("damage_pop")
        .vfx("defeated")
        .area(
            "wilds",
            &Map::open(WIDE as usize, DEEP as usize),
            json!([lives]),
        )
        .edit("area", "wilds", |row| {
            row["terrains"] = json!([
                path("terrain", testkit::TURF),
                path("terrain", testkit::ROCK),
                path("terrain", "moss"),
            ]);
        })
        .tiles("wilds", area::PAINT, &paint)
        .hero("wilds", 4.0, 50.0);
    let mut sim = Sim::new(game.load_to_play());
    sim.serve("wilds").add((
        sleep::settle,
        held_ground::settle,
        combat::defeats,
        (npc::clear_fallen, population::tend).chain(),
    ));
    sim
}

/// Wolves that live a wolf to a chunk of moss: a terrain as walkable as turf, that only the
/// areas that list it paint.
fn wolves_on_moss(game: Game) -> Game {
    game.npc("wolf", 20.0, json!([]))
        .population(
            "wolves",
            json!({
                "spawns": [{ "type": "npc", "npc": path("npc", "wolf") }],
                "lives_on": { "terrains": [path("terrain", "moss")] },
                "per_square_km": DENSITY,
                "respawn": RESPAWN,
            }),
        )
        .terrains()
        .row(
            "terrain",
            "moss",
            json!({
                "name": "Moss",
                "color": [70, 110, 60, 255],
                "surface": path("surface", testkit::TURF),
                "walk": "walkable",
            }),
        )
}

/// Every living wolf, asleep or awake, by where it stands.
fn wolves(world: &mut World) -> Vec<(Entity, Pos<Meters>)> {
    let mut living =
        world.query_filtered::<(Entity, &Position), (With<Inhabits>, With<Npc>, Allow<Disabled>)>();
    let mut all: Vec<(Entity, Pos<_>)> = living
        .iter(world)
        .map(|(wolf, position)| (wolf, position.pos))
        .collect();
    all.sort_unstable_by_key(|(wolf, _)| *wolf);
    all.into_iter()
        .filter(|(wolf, _)| !stat::is_dead(world, *wolf))
        .collect()
}

fn walk(sim: &mut Sim, hero: Entity, to: Pos<Meters>) {
    sim.world.entity_mut(hero).insert(Position::at(to));
}

/// How many chunks of the wolves' moss the world holds.
fn held_moss(world: &World) -> usize {
    ChunkSpan::holding(HOME)
        .chunks()
        .filter(|chunk| held_ground::holds(world, chunk.rect()))
        .count()
}

/// Runs until the wolves are as `done` wants them; the ground is held beside the tick, which
/// takes real time, not the world's.
fn settle(sim: &mut Sim, mut done: impl FnMut(&[(Entity, Pos<Meters>)]) -> bool) {
    let settled = sim.run_until(5.0, |world| {
        std::thread::sleep(std::time::Duration::from_millis(5));
        held_ground::settled(world) && done(&wolves(world))
    });
    assert!(settled, "the wolves: {:?}", wolves(&mut sim.world));
}
