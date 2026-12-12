use bevy_ecs::entity_disabling::Disabled;
use bevy_ecs::prelude::*;
use bevy_ecs::query::Allow;
use engine::core::chunk::ChunkSpan;
use engine::core::ground::{GroundSize, PaintMap, SAMPLES_PER_METER};
use engine::core::math::{Pos, Rect, Size};
use engine::core::units::{GROUND_ORIGIN, Meters};
use engine::systems::area;
use engine::systems::combat;
use engine::systems::movement::Position;
use engine::systems::npc::{self, Npc};
use engine::systems::population::{self, Inhabits};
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
