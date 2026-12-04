use engine::core::ground::{GroundSize, PaintMap, SAMPLES_PER_METER};
use engine::core::math::Pos;
use engine::core::units::{MeterSize, Meters};
use engine::systems::area::{self, AreaDef, PropPlacement};
use serde_json::json;
use testkit::{Game, Map, path};

/// The ground the wood grows on: two tiles side by side, the western turf and the eastern wood.
const WIDE: u32 = 512;
const DEEP: u32 = 256;
const WOOD_FROM: f64 = 256.0;
const PER_SQUARE_METER: f64 = 0.01;
const ROCK: Pos<Meters> = Pos::new(380.0, 120.0);
const ROCK_RADIUS: f64 = 6.0;

#[test]
fn a_terrains_stand_grows_its_props_wherever_it_paints_the_ground_as_densely_as_it_says_alike_every_time_clear_of_placed_props_and_the_walk_goes_round_them()
 {
    let content = woodland().load_to_play();
    let id = content
        .by_path::<AreaDef>(&path("area", "wood"))
        .expect("the wood");
    let wood = area::load(&content, id);
    let bounds = wood.size.bounds();
    let grown = |area: &area::Area| -> Vec<PropPlacement> {
        area.stands
            .props_within(area.laid(), &area.scatter_clearing, bounds, bounds)
    };
    let trees = grown(wood);

    assert!(
        trees.iter().all(|tree| tree.at.x >= WOOD_FROM),
        "it grows only where its terrain paints the ground"
    );
    let expected = (f64::from(WIDE) - WOOD_FROM) * f64::from(DEEP) * PER_SQUARE_METER;
    let count = trees.len() as f64;
    assert!(
        (expected * 0.85..expected * 1.15).contains(&count),
        "as densely as it says: {count} where {expected} are due"
    );
    assert!(
        trees
            .iter()
            .all(|tree| tree.at.distance_to(ROCK) > ROCK_RADIUS),
        "none where a placed prop stands"
    );

    let again = woodland().load_to_play();
    let id_again = again
        .by_path::<AreaDef>(&path("area", "wood"))
        .expect("the wood");
    assert_eq!(
        grown(area::load(&again, id_again)),
        trees,
        "the same ground grows the same props on every reading"
    );

    let tree = trees
        .iter()
        .find(|tree| bounds.inflate(-8.0, -8.0).contains(tree.at))
        .expect("a tree away from the edges");
    let _held = wood.hold(wood.tiles_around(tree.at, Meters(1.0)));
    assert!(
        !wood.mesh().walkable(tree.at),
        "nobody walks through a tree it grows"
    );
}

/// Turf to the west, a wood to the east whose terrain grows a stand of trees, and a rock placed
/// in the wood.
fn woodland() -> Game {
    let size = GroundSize {
        width: WIDE,
        height: DEEP,
    };
    let paint = PaintMap::from_fn(size, |column, _| {
        u8::from(f64::from(column / SAMPLES_PER_METER) >= WOOD_FROM) * 2
    });
    Game::new()
        .terrains()
        .prop("tree", json!({ "type": "circle", "radius": 0.5 }))
        .prop("rock", json!({ "type": "circle", "radius": ROCK_RADIUS }))
        .row(
            "terrain",
            "woodland",
            json!({
                "name": "Woodland",
                "color": [60, 90, 40, 255],
                "surface": path("surface", testkit::TURF),
                "walk": "walkable",
                "stand": {
                    "props": [path("prop", "tree")],
                    "per_square_meter": PER_SQUARE_METER,
                    "seed": 7,
                },
            }),
        )
        .area(
            "wood",
            &Map::open(WIDE as usize, DEEP as usize),
            json!([{
                "type": "prop",
                "prop": path("prop", "rock"),
                "at": { "x": ROCK.x, "y": ROCK.y },
            }]),
        )
        .edit("area", "wood", |row| {
            row["terrains"] = json!([
                path("terrain", testkit::TURF),
                path("terrain", testkit::ROCK),
                path("terrain", "woodland"),
            ]);
        })
        .tiles("wood", area::PAINT, &paint)
        .hero("wood", 4.0, 50.0)
}
