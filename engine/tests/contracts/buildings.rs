use bevy::math::{DVec2, DVec3, Vec3};
use engine::core::content::Content;
use engine::core::ground::{GroundSize, Heightfield, LiquidSurface, StoodOn};
use engine::core::math::{Pos, Rect, Size};
use engine::core::render::origin::WorldRay;
use engine::core::render::world::lids::{CardShape, GroundLids, UprightCard};
use engine::core::time::{DayClock, TimeCourse};
use engine::core::units::StoreyPos;
use engine::core::units::{HourOfDay, MeterSize, Meters, Storey};
use engine::core::work::wait_for;
use engine::systems::area::material::MaterialDef;
use engine::systems::area::practice::with_practice_ground;
use engine::systems::area::sky::SkyOver;
use engine::systems::area::{self, Area, AreaDef, BuiltKind, LaidModule, Pictured, ReachEnd};
use engine::systems::build::{
    Building, BuildingDef, BuildingPart, BuiltModel, BuiltPiece, Lattice, part_pointed_at,
};
use engine::systems::held_ground;
use engine::systems::movement::{self, MoveRequest, MoveSeq, position};
use serde_json::{Value, json};
use testkit::{Game, HEIGHTS, Map, Sim, box_glb, path};

const WIDE: f64 = 6.0;
const DEEP: f64 = 4.0;
const STOREY: f64 = 3.0;
const THICK: f64 = 0.2;
const RISE: f64 = 2.0;
const DOOR: Vec3 = Vec3::new(1.0, 2.0, 0.4);
const WINDOW: Vec3 = Vec3::new(0.6, 0.8, 0.3);
const AT: Pos<Meters> = Pos::new(8.0, 8.0);
const NEXT_AT: Pos<Meters> = Pos::new(20.0, 8.0);

#[test]
fn a_building_stands_as_its_storeys_under_a_roof_its_walls_cut_for_what_is_set_in_them() {
    let content = town(json!([
        house(AT, 2),
        house(NEXT_AT, 2),
        house(Pos::new(8.0, 20.0), 1)
    ]))
    .load();
    let town = standing(&content);

    let shapes: Vec<_> = town.built_shapes().collect();
    let models: Vec<BuiltModel> = shapes.iter().map(|shape| shape.model(&content)).collect();
    assert_eq!(
        shapes
            .iter()
            .map(|shape| shape.is_roof())
            .collect::<Vec<_>>(),
        [false, false, true, false, false, true, false, true],
        "each building is a piece for every storey, then its roof"
    );
    let top = |model: &BuiltModel| model.bounds().expect("a piece of something").1.y;
    assert!(
        (top(&models[0]) - STOREY as f32).abs() < 0.01
            && (top(&models[1]) - 2.0 * STOREY as f32).abs() < 0.01,
        "each storey stands on the one under it"
    );
    assert!(
        top(&models[2]) > 2.0 * STOREY as f32 + 1.0,
        "the roof rises over the top storey"
    );
    assert_eq!(
        shapes[..3]
            .iter()
            .map(|shape| shape.key)
            .collect::<Vec<_>>(),
        shapes[3..6]
            .iter()
            .map(|shape| shape.key)
            .collect::<Vec<_>>(),
        "the same building standing elsewhere is built as the same shapes"
    );
    assert_ne!(
        shapes[2].key, shapes[7].key,
        "a roof a storey lower is a shape of its own"
    );

    let front = south_face(&models[0]);
    let door = (
        WIDE / 2.0 - f64::from(DOOR.x) / 2.0,
        WIDE / 2.0 + f64::from(DOOR.x) / 2.0,
    );
    assert!(
        front.iter().all(|corners| {
            let middle = (corners[0] + corners[1] + corners[2]) / 3.0;
            let across = f64::from(middle.x);
            !(across > door.0 && across < door.1 && middle.y < DOOR.y)
        }),
        "no wall stands in the doorway"
    );
    let faced: f32 = front.iter().map(area_of).sum();
    let expected = (WIDE * STOREY) as f32 - DOOR.x * DOOR.y;
    assert!(
        (faced - expected).abs() < 0.01,
        "the wall's face is the wall less the doorway: {faced} against {expected}"
    );

    let set: Vec<_> = town
        .placed_props()
        .filter(|placed| placed.at.x < NEXT_AT.x - 1.0 && placed.at.y < AT.y + DEEP + 1.0)
        .collect();
    let door_path = path("prop", "door");
    let doors: Vec<_> = set
        .iter()
        .filter(|placed| placed.prop.path(&content) == door_path)
        .collect();
    assert_eq!(doors.len(), 1, "the door it sets stands in the area");
    assert!(
        (doors[0].at.x - (AT.x + WIDE / 2.0)).abs() < 1e-6
            && (doors[0].at.y - (AT.y + DEEP - THICK / 2.0)).abs() < 1e-6
            && doors[0].yaw.0.abs() < 1e-3
            && doors[0].rise.0.abs() < 1e-6,
        "the door stands in the middle of its wall on the floor, facing out: {:?}",
        doors[0]
    );
    let windows: Vec<_> = set
        .iter()
        .filter(|placed| placed.prop.path(&content) != door_path)
        .collect();
    assert_eq!(
        windows.len(),
        6,
        "the kind's windows stand along every outer wall of the storeys it names, one in \
         each stretch it asks for"
    );
    assert!(
        windows
            .iter()
            .all(|window| (window.rise.0 - (STOREY + 1.0)).abs() < 1e-6),
        "each as high over its storey's floor as the kind sets it"
    );
}

#[test]
fn roofs_that_meet_end_where_they_meet_and_a_wall_stands_under_only_the_ends_left_free() {
    let storey = |rooms: Value| json!({ "rooms": rooms });
    let building = |at: Pos<Meters>, storeys: Value| {
        json!({
            "type": "building",
            "building": path("building", "house"),
            "at": { "x": at.x, "y": at.y },
            "storeys": storeys,
        })
    };
    let round_a_corner = json!([[0, 0], [24, 0], [24, 12], [10, 12], [10, 26], [0, 26]]);
    let (main, wing) = (
        json!([[0, 0], [12, 0], [12, 16], [0, 16]]),
        json!([[12, 4], [22, 4], [22, 14], [12, 14]]),
    );
    let content = town(json!([
        building(AT, json!([storey(json!([round_a_corner]))])),
        building(
            NEXT_AT,
            json!([storey(json!([main, wing])), storey(json!([main]))])
        ),
    ]))
    .load();
    let town = standing(&content);
    let gables: Vec<Vec<&str>> = town
        .built_shapes()
        .map(|shape| gable_walls(&content, &shape.model(&content)).0)
        .collect();

    assert_eq!(
        gables[1],
        ["east", "south", "west"],
        "a wing's roof runs in under the roof of the range it stands against: a gable closes \
         each end of the range and the wing's free end, and none stands where they meet"
    );
    assert_eq!(
        gables[3],
        ["east"],
        "a lower wing's roof stands with the storey beside it and ends at that storey's wall"
    );
    assert_eq!(
        gables[4],
        ["north", "south"],
        "the storey above keeps its own"
    );
    let (beside, above) = (shapes_box(town, 3), shapes_box(town, 4));
    assert!(
        beside.1.x > above.1.x + 4.0,
        "and that storey fills as much room as the wing's roof takes beside it"
    );
}

#[test]
fn a_roof_takes_its_shape_from_its_kind_and_rises_as_high_as_it_is_set_to() {
    let roofed = |building: &dyn Fn(&mut Value), roof: &dyn Fn(&mut Value)| {
        let mut house = house(AT, 1);
        building(&mut house);
        let content = town(json!([house]))
            .edit("building", "house", |kind| roof(&mut kind["roof"]))
            .load();
        let shape = standing(&content).built_shapes().last().expect("a roof");
        let model = shape.model(&content);
        let walls = gable_walls(&content, &model);
        (model, walls)
    };
    let as_is = |_: &mut Value| {};
    let over_walls =
        |model: &BuiltModel| f64::from(model.bounds().expect("a roof of something").1.y) - STOREY;
    // How high the roof lies over the walls, over the middle of the house's depth.
    let over_middle = |model: &BuiltModel| {
        let highest = model
            .parts
            .iter()
            .flat_map(|part| &part.vertices)
            .filter(|vertex| (f64::from(vertex.position[2]) - DEEP / 2.0).abs() < 0.2)
            .map(|vertex| vertex.position[1])
            .fold(f32::MIN, f32::max);
        f64::from(highest) - STOREY
    };
    let near = |found: f64, wanted: f64| (found - wanted).abs() < 0.25;

    let (gabled, _) = roofed(&as_is, &as_is);
    assert!(
        near(over_walls(&gabled), RISE) && near(over_middle(&gabled), RISE),
        "a gable's ridge stands its height over the walls, along their middle"
    );
    let (raised, _) = roofed(&|house| house["roof"] = json!({ "height": 3.5 }), &as_is);
    assert!(
        near(over_walls(&raised), 3.5),
        "a building's own height for its roof lifts the same roof steeper: {} m",
        over_walls(&raised)
    );
    let (rows, _) = roofed(&as_is, &|roof| roof["span"] = json!(2.5));
    assert!(
        near(over_walls(&rows), RISE) && over_middle(&rows) < 0.5,
        "over ground wider than its span a gable lies in rows as high, a valley between them"
    );
    let (_, (ways, top)) = roofed(&as_is, &|roof| roof["shape"] = json!("lean_to"));
    assert_eq!(
        ways,
        ["east", "north", "west"],
        "a roof of one slope has a wall standing up to it along every side but the one it \
         falls to"
    );
    assert!(
        near(f64::from(top) - STOREY, RISE),
        "the wall along its high side its height over the walls"
    );
    let flat = |roof: &mut Value| {
        roof["shape"] = json!("flat");
        roof["height"] = Value::Null;
    };
    let (flat, _) = roofed(&as_is, &flat);
    assert!(
        over_walls(&flat) < 0.25,
        "a flat roof lies level on the walls"
    );
}

/// The side of a room that stands open has no wall: the roof over it rests on posts along that
/// side, where the kind of building has them, and keeps the weather off the ground under it.
#[test]
fn a_wall_put_in_a_room_crosses_its_middle_the_shorter_way() {
    let content = town(json!([])).load();
    let house = content.by_path::<BuildingDef>(&path("building", "house"));
    let house = house.expect("a kind of house");
    let corners = |at: &[(i32, i32)]| at.iter().map(|&(x, y)| Lattice(x, y)).collect::<Vec<_>>();
    let wide = corners(&[(0, 0), (12, 0), (12, 8), (0, 8)]);
    let deep = corners(&[(0, 0), (8, 0), (8, 12), (0, 12)]);
    let bent = [
        (0, 0),
        (12, 0),
        (12, 8),
        (8, 8),
        (8, 4),
        (4, 4),
        (4, 8),
        (0, 8),
    ];
    for (outline, wall) in [
        (wide, [(6, 0), (6, 8)]),
        (deep, [(0, 6), (8, 6)]),
        (corners(&bent), [(6, 0), (6, 4)]),
    ] {
        let mut building = Building::boxed(house, AT, Lattice(12, 8), 1);
        building.storeys[0].rooms = vec![outline];
        let nth = building.part_room(0, 0).expect("the room takes a wall");
        let put = &building.storeys[0].partitions[nth];
        assert_eq!([put.from, put.to], wall.map(|(x, y)| Lattice(x, y)));
    }
}

#[test]
fn a_roof_over_an_open_side_rests_on_posts_along_it() {
    let shed = |kind: &dyn Fn(&mut Value)| {
        let mut shed = house(AT, 1);
        shed["storeys"][0]["openings"] = json!([]);
        shed["storeys"][0]["open"] = json!([[6, 8]]);
        town(json!([shed]))
            .edit("building", "house", |house| {
                house["windows"] = Value::Null;
                kind(house);
            })
            .load()
    };
    let posts = json!({ "material": path("material", "stone"), "thick": 0.2, "apart": 2.0 });
    let content = shed(&|kind| kind["posts"] = posts.clone());
    let stood = standing(&content);
    let middle = Pos::new(AT.x + WIDE / 2.0, AT.y + DEEP / 2.0);
    assert!(
        stood.built_over(middle).is_some(),
        "it keeps the weather off the ground under it"
    );
    assert_eq!(
        stood.built_over(Pos::new(AT.x + WIDE / 2.0, AT.y + DEEP + 2.0)),
        None,
        "and off no other ground"
    );
    let along_the_open_side = |content: &Content| {
        let model = standing(content)
            .built_shapes()
            .next()
            .expect("the shed's ground storey")
            .model(content);
        let vertices = model.parts.iter().flat_map(|part| &part.vertices);
        vertices
            .filter(|vertex| {
                (f64::from(vertex.position[2]) - DEEP).abs() < 0.3
                    && (0.5..WIDE - 0.5).contains(&f64::from(vertex.position[0]))
            })
            .map(|vertex| f64::from(vertex.position[1]))
            .fold(0.0, f64::max)
    };
    assert!(
        along_the_open_side(&content) > STOREY - 0.5,
        "posts stand along the open side, up to the roof"
    );
    assert!(
        along_the_open_side(&shed(&|_| {})) < 0.5,
        "and nothing does where its kind has none"
    );
}

#[test]
fn a_building_that_cannot_be_built_is_refused() {
    let rules = |game: Game| -> Vec<&'static str> {
        let report = game.try_load().err().expect("refused");
        report
            .errors
            .iter()
            .map(|error| error.problem.rule)
            .collect()
    };
    let changed = |change: &dyn Fn(&mut Value)| {
        let mut house = house(AT, 2);
        change(&mut house);
        town(json!([house]))
    };

    assert_eq!(
        rules(changed(&|house| {
            house["storeys"][0]["openings"][0]["prop"] = json!(path("prop", "crate"));
        })),
        ["an opening no wall is cut for"]
    );
    assert_eq!(
        rules(changed(
            &|house| house["storeys"][0]["openings"][0]["up"] = json!(1.5)
        )),
        ["an opening wider or taller than its wall"]
    );
    assert_eq!(
        rules(changed(
            &|house| house["storeys"][0]["openings"][0]["at"] = json!([12, 8])
        )),
        ["a corner is on two walls"]
    );
    assert_eq!(
        rules(changed(
            &|house| house["storeys"][1]["rooms"] = json!([[[0, 0], [12, 0], [10, 6], [0, 8]]])
        )),
        ["a wall at a free angle"]
    );
    assert_eq!(
        rules(changed(&|house| {
            house["storeys"][1]["rooms"] = json!([[
                [0, 0],
                [12, 0],
                [12, 8],
                [4, 8],
                [4, -4],
                [8, -4],
                [8, 4],
                [0, 4]
            ]]);
        })),
        ["an outline that crosses itself"]
    );
    assert_eq!(
        rules(changed(
            &|house| house["roof"] = json!({ "shape": "flat", "height": 3.0 })
        )),
        ["a height for a roof that lies flat"]
    );
    assert_eq!(
        rules(
            town(json!([house(AT, 2)])).edit("building", "house", |kind| {
                kind["windows"]["prop"] = json!(path("prop", "crate"));
            })
        ),
        ["an opening no wall is cut for"]
    );
    let parted = |change: &dyn Fn(&mut Value)| {
        changed(&|house| {
            house["storeys"] = json!([{
                "rooms": [
                    [[0, 0], [6, 0], [6, 8], [0, 8]],
                    [[6, 0], [12, 0], [12, 8], [6, 8]],
                ],
                "openings": [{ "at": [3, 8] }],
            }]);
            change(house);
        })
    };
    let open = |house: &mut Value| {
        house["storeys"][0]["openings"][0]["passes"] = json!("open");
    };
    assert!(
        parted(&|_| {}).try_load().is_ok(),
        "a room no door leads to is a locked store while every door of the building is shut"
    );
    assert_eq!(
        rules(parted(&open)),
        ["a room no door leads to"],
        "once a door of the building stands open"
    );
    let led = |lead: &dyn Fn(&mut Value)| {
        parted(&|house| {
            open(house);
            lead(&mut house["storeys"][0]);
        })
        .try_load()
        .is_ok()
    };
    assert!(
        led(&|ground| ground["open"] = json!([[6, 4]])),
        "a side that stands open leads to the room beside it"
    );
    assert!(
        led(&|ground| {
            let door = json!({ "at": [6, 4] });
            ground["openings"] = json!([ground["openings"][0], door]);
        }),
        "a door that is shut leads to a store kept locked"
    );
    for (partition, rule) in [
        (
            json!({ "from": [2, 2], "to": [2, 2] }),
            "a partition of no length",
        ),
        (
            json!({ "from": [14, 2], "to": [20, 2] }),
            "a partition in no room",
        ),
    ] {
        assert_eq!(
            rules(changed(&|house| {
                house["storeys"][0]["partitions"] = json!([partition]);
            })),
            [rule]
        );
    }
}

/// The ground follows a building. Inside the building's outline it lies level at the building's
/// ground floor, which stands as high as the ground its files hold lies under the building's
/// middle, or as a floor laid there levels it. Out from the outline it comes back to the ground
/// as the files hold it over the skirt of its kind's floor, and past the skirt it lies as they
/// hold it: a bed cut across the building's plot ends at its skirt.
#[test]
fn the_ground_lies_level_under_a_building_and_comes_back_to_itself_over_its_floors_skirt() {
    let size = GroundSize {
        width: 32,
        height: 32,
    };
    let lay = |x: f64| 0.1 * (x + 0.5);
    let sampled = |index: u32| f64::from(index) / 2.0 - 0.5;
    let heights = Heightfield::from_fn(size, HEIGHTS, |column, _| Meters(lay(sampled(column))));
    let in_bed = |row: u32| (sampled(row) - 11.0).abs() <= 0.5;
    let cut = Heightfield::from_fn(size, HEIGHTS, |column, row| {
        Meters(lay(sampled(column)) - if in_bed(row) { 0.5 } else { 0.0 })
    });
    let brook = LiquidSurface::from_fn(size, HEIGHTS, |column, row| {
        if in_bed(row) {
            Meters(lay(sampled(column)) - 0.2)
        } else {
            HEIGHTS.lowest
        }
    });
    let skirt = 3.0;
    let content = town(json!([house(AT, 1)]))
        .pond()
        .ground("town", &cut)
        .liquid("town", &brook)
        .edit("floor", "slab", |floor| floor["skirt"] = json!(skirt))
        .load();
    let area = standing(&content);
    let foot = lay(AT.x + WIDE / 2.0);
    let lies = |x: f64, y: f64| {
        area.heights
            .whole(testkit::off())
            .height_at(Pos::new(x, y))
            .0
    };
    for (x, y) in [
        (AT.x + 0.5, AT.y + 0.5),
        (AT.x + WIDE - 0.5, AT.y + DEEP - 0.5),
        (AT.x + WIDE / 2.0, 11.0),
    ] {
        assert!(
            (lies(x, y) - foot).abs() <= 0.001,
            "inside the building the ground lies level at its ground floor, over a bed cut \
             across it too: {} m at {x}, {y} for {foot} m",
            lies(x, y)
        );
    }
    let north = AT.y - skirt - 1.0;
    for x in [
        AT.x - skirt - 1.0,
        AT.x + WIDE / 2.0,
        AT.x + WIDE + skirt + 1.0,
    ] {
        assert!(
            (lies(x, north) - lay(x)).abs() <= 0.001,
            "past the skirt the ground lies as its files hold it: {} m at {x}, {north}",
            lies(x, north)
        );
    }
    let within = lies(AT.x - skirt / 2.0, AT.y + 0.5);
    assert!(
        within > lay(AT.x - skirt / 2.0) + 0.01 && within < foot - 0.01,
        "over the skirt the ground comes back from the floor's height to its own: {within} m"
    );
    assert!(
        area.whole(testkit::off())
            .lying_at(Pos::new(AT.x + WIDE / 2.0, 11.0))
            .is_none()
            && area
                .whole(testkit::off())
                .lying_at(Pos::new(AT.x + WIDE + skirt + 2.0, 11.0))
                .is_some(),
        "the brook runs to the building's plot and lies nowhere under the building"
    );

    let terrace = 2.0;
    let corner = |x: f64, y: f64| json!({ "x": x, "y": y });
    let on_a_terrace = town(json!([
        {
            "type": "floor", "floor": path("floor", "terrace"), "height": terrace,
            "outline": [
                corner(AT.x - 4.0, AT.y - 4.0), corner(AT.x + WIDE + 4.0, AT.y - 4.0),
                corner(AT.x + WIDE + 4.0, AT.y + DEEP + 4.0), corner(AT.x - 4.0, AT.y + DEEP + 4.0),
            ],
        },
        house(AT, 1),
    ]))
    .row("floor", "terrace", json!({}))
    .ground("town", &heights)
    .load();
    let inside = standing(&on_a_terrace)
        .heights
        .whole(testkit::off())
        .height_at(Pos::new(AT.x + WIDE / 2.0, AT.y + DEEP / 2.0))
        .0;
    assert!(
        (inside - terrace).abs() <= 0.001,
        "a building drawn on a floor that is the ground stands on the floor, not on the ground \
         its files hold under it: {inside} m inside it on a terrace at {terrace} m"
    );
}

/// Nothing the ground grows stands up through what is built on it: neither in a house, its walls
/// among it, nor in a wall laid by itself or the one that holds up the edge of a floor laid as
/// ground, while what grows beside them stands, on the floor right up to its edge too: the coping
/// of the wall that holds it ends where the floor begins.
#[test]
fn nothing_grows_up_through_what_is_built() {
    let low = 0.3;
    let corner = |x: f64, y: f64| json!({ "x": x, "y": y });
    let content = town(json!([
        house(AT, 1),
        {
            "type": "wall", "wall": path("wall", "counter"),
            "points": [corner(18.0, 6.0), corner(18.0, 12.0), corner(24.0, 12.0)],
        },
        {
            "type": "floor", "floor": path("floor", "terrace"), "height": low,
            "outline": [
                corner(18.0, 18.0), corner(24.0, 18.0), corner(24.0, 24.0), corner(18.0, 24.0),
            ],
        },
    ]))
    .row("floor", "terrace", json!({ "edge": path("wall", "coped") }))
    .row("wall", "coped", {
        let stone = path("material", "stone");
        json!({ "made_of": stone, "thick": THICK, "cap": { "material": stone, "proud": 0.1 } })
    })
    .load();
    let area = standing(&content);
    let bounds = area.size.bounds();
    let masses = (area.pieces_over(bounds))
        .flat_map(|piece| piece.masses(&content))
        .collect();
    let lids = GroundLids::of(Vec::new(), masses, StoodOn::default());
    let stands_in = |x: f64, y: f64| {
        let at = Pos::new(x, y);
        let ground = area.heights.whole(testkit::off()).height_at(at).0;
        let near = Rect::new(at, Size::zero()).inflate(1.0, 1.0);
        lids.over(near).pierced_by(&UprightCard {
            foot: DVec3::new(x, ground, y),
            half: DVec2::ZERO,
            tall: 0.5,
            shape: CardShape::Blade,
        })
    };
    for (what, inside, beside) in [
        (
            "the house's wall",
            (AT.x + THICK / 2.0, AT.y + 1.0),
            (AT.x - 0.1, AT.y + 1.0),
        ),
        ("the wall", (18.0, 9.0), (18.0 + THICK, 9.0)),
        (
            "the wall's corner",
            (18.0, 12.0),
            (18.0 - THICK, 12.0 + THICK),
        ),
        (
            "the floor's edge",
            (18.0 - THICK / 2.0, 21.0),
            (18.0 - 0.3 - THICK, 21.0),
        ),
        (
            "the coping by the floor",
            (18.0 - 0.02, 21.0),
            (18.0 + 0.05, 21.0),
        ),
    ] {
        assert!(stands_in(inside.0, inside.1), "nothing grows in {what}");
        assert!(
            !stands_in(beside.0, beside.1),
            "what grows beside {what} stands"
        );
    }
}

/// A kind of building dresses each building of it as it says: what it strews along its shaded walls lies
/// only before the walls that face away from where the sun stands at noon, within its reach of
/// them, and what it strews by the door lies before the door. The same house is dressed alike
/// on every reading, and what is left out of the building leaves out the one prop nearest it.
#[test]
fn a_building_is_dressed_by_its_kind_along_its_shaded_walls_and_by_its_door() {
    let dressed = |left_out: Value| {
        let mut house = house(AT, 1);
        house["left_out"] = left_out;
        town(json!([house]))
            .prop("ivy", json!([]))
            .prop("barrel", json!([]))
            .edit("building", "house", |kind| {
                kind["dressing"] = json!([
                    {
                        "scatter": { "props": [path("prop", "ivy")], "per_square_meter": 2.0 },
                        "by": "shaded_walls", "reach": 1.0,
                    },
                    {
                        "scatter": { "props": [path("prop", "barrel")], "per_square_meter": 1.0 },
                        "by": "door", "reach": 2.0,
                    },
                ]);
            })
    };
    let strewn = |content: &Content, prop: &str| -> Vec<Pos<Meters>> {
        let town = standing(content);
        town.strewn_within(Rect::new(Pos::new(0.0, 0.0), Size::new(32.0, 32.0)))
            .filter(|(_, placed)| placed.prop.path(content) == path("prop", prop))
            .map(|(_, placed)| placed.at)
            .collect()
    };
    let content = dressed(json!([])).load();
    let (ivy, barrels) = (strewn(&content, "ivy"), strewn(&content, "barrel"));
    // The house stands from AT, WIDE east and DEEP south, under a sun standing south-west at noon.
    let (west, north, east, south) = (AT.x, AT.y, AT.x + WIDE, AT.y + DEEP);
    let face = THICK / 2.0;
    let before_north = |at: &Pos<Meters>| {
        (west..=east).contains(&at.x) && (north - face - 1.0..=north - face).contains(&at.y)
    };
    let before_east = |at: &Pos<Meters>| {
        (north..=south).contains(&at.y) && (east + face..=east + face + 1.0).contains(&at.x)
    };
    assert!(
        ivy.iter().any(before_north) && ivy.iter().any(before_east),
        "what it strews along its shaded walls lies before each wall turned from the sun"
    );
    assert!(
        ivy.iter().all(|at| before_north(at) || before_east(at)),
        "and nowhere else: {ivy:?}"
    );
    let door = AT.x + WIDE / 2.0;
    assert!(
        !barrels.is_empty()
            && barrels.iter().all(|at| {
                (door - 1.0..=door + 1.0).contains(&at.x)
                    && (south + face..=south + face + 2.0).contains(&at.y)
            }),
        "what it strews by the door lies before the door: {barrels:?}"
    );
    assert_eq!(
        strewn(&dressed(json!([])).load(), "ivy"),
        ivy,
        "the same house is dressed alike on every reading"
    );

    let left_out = ivy[0];
    let skipped = dressed(json!([{
        "x": left_out.x + 0.05, "y": left_out.y,
    }]))
    .load();
    let thinned = strewn(&skipped, "ivy");
    assert!(
        !thinned.contains(&left_out) && thinned.len() == ivy.len() - 1,
        "what is left out of the building is the one prop of its dressing nearest it"
    );
    assert_eq!(strewn(&skipped, "barrel"), barrels, "and no other");
}

/// The ways the faces of a model's plastered walls look, each once, and how high the walls reach.
fn gable_walls(content: &Content, model: &BuiltModel) -> (Vec<&'static str>, f32) {
    let plaster = content
        .by_path::<MaterialDef>(&path("material", "plaster"))
        .expect("the gables' plaster");
    let faces = || {
        model
            .parts
            .iter()
            .filter(|part| part.material == plaster)
            .flat_map(|part| &part.vertices)
    };
    let mut ways: Vec<&str> = faces()
        .map(|vertex| match vertex.normal {
            [x, _, _] if x > 0.9 => "east",
            [x, _, _] if x < -0.9 => "west",
            [_, _, z] if z > 0.9 => "south",
            [_, _, z] if z < -0.9 => "north",
            _ => "aslant",
        })
        .collect();
    ways.sort_unstable();
    ways.dedup();
    let top = faces()
        .map(|vertex| vertex.position[1])
        .fold(f32::MIN, f32::max);
    (ways, top)
}

/// The box the `at`th of the area's built shapes fills.
fn shapes_box(area: &Area, at: usize) -> (Vec3, Vec3) {
    let shape = area.built_shapes().nth(at).expect("a built shape");
    (shape.low, shape.high)
}

fn standing(content: &Content) -> &Area {
    let id = content
        .by_path::<AreaDef>(&path("area", "town"))
        .expect("the town");
    area::load(content, id)
}

/// A house is walked into through a door that stands open and through nothing else: its walls
/// keep a body out as a prop's footprint does, and a door that is shut is wall, out of the
/// house or between two of its rooms. A door that keeps hours is a gap while the sky
/// holds its condition and wall while it doesn't, to a body and to a line of reach alike, and
/// whoever set out for it while it stood open stops before it once it has shut. A wall inside
/// a room is walked round, and stops a line of reach only where it stands to the ceiling and
/// stops everything. Whoever asks for a spot past a wall is refused it, however they ask.
#[test]
fn nobody_walks_through_a_wall_or_a_door_that_is_shut() {
    let by_day = json!({ "type": "time_share", "time": "Day" });
    let door = |passes: &str| json!({ "at": [6, 8], "passes": passes });
    let timed = || json!({ "at": [6, 8], "passes": "open", "when": by_day });
    let between = |passes: &str| json!({ "at": [12, 4], "passes": passes });
    let rooms = json!([
        [[0, 0], [12, 0], [12, 8], [0, 8]],
        [[12, 0], [24, 0], [24, 8], [12, 8]],
    ]);
    let house = |openings: Value, partitions: Value| {
        json!([{
            "type": "building",
            "building": path("building", "house"),
            "at": { "x": AT.x, "y": AT.y },
            "storeys": [{ "rooms": rooms, "openings": openings, "partitions": partitions }],
        }])
    };
    let across = |wall: &str, to: i32| json!([{ "wall": path("wall", wall), "from": [0, 5], "to": [to, 5] }]);
    let outside: Pos<Meters> = Pos::new(AT.x + 3.0, AT.y + DEEP + 3.0);
    let hall: Pos<Meters> = Pos::new(AT.x + 3.0, AT.y + 2.0);
    let store: Pos<Meters> = Pos::new(AT.x + 9.0, AT.y + 2.0);
    let served = |openings: Value, partitions: Value, hour: f32| {
        let time = |name: &str, from: f32| json!({ "name": name, "from": from, "eases": 0.0, "color": [0, 0, 0], "icon": "icons/time.png" });
        let game = town(house(openings, partitions))
            .asset("icons/time.png", testkit::png(1, 1))
            .edit_settings(|settings| {
                settings["start"]["x"] = json!(outside.x);
                settings["start"]["y"] = json!(outside.y);
                settings["daylight"] = json!({
                    "day_length": 1200.0,
                    "start": NOON,
                    "times": [time("Day", 6.0), time("Night", 21.0)],
                });
            });
        let mut sim = Sim::new(game.load());
        sim.serve("town")
            .accept::<MoveRequest>()
            .add(area::weather::turn_sky)
            .add(movement::move_request)
            .plan(movement::AdvanceWalks::default());
        hold(&mut sim, hour);
        area::weather::turn_sky(&mut sim.world);
        held_ground::hold_whole(&mut sim.world);
        let player = sim.join(1);
        (sim, player)
    };
    let ask = |sim: &mut Sim, seq: u32, to: Pos<Meters>| {
        let conn = sim.conn(1);
        sim.send(
            conn,
            MoveRequest {
                pos: to,
                storey: Storey::GROUND,
                seq: MoveSeq(seq),
            },
        );
    };
    let inside = |at: Pos<Meters>, room: Pos<Meters>| {
        (at.x - room.x).abs() < 3.0 && (at.y - room.y).abs() < 2.0
    };
    let open = || json!([door("open"), between("shut")]);
    for (openings, partitions, hour, (enters, crosses, seen)) in [
        (
            json!([door("shut")]),
            json!([]),
            NOON,
            (false, false, false),
        ),
        (open(), json!([]), NOON, (true, false, true)),
        (
            json!([door("open"), between("open")]),
            json!([]),
            NOON,
            (true, true, true),
        ),
        (
            json!([timed(), between("shut")]),
            json!([]),
            NOON,
            (true, false, true),
        ),
        (
            json!([timed(), between("shut")]),
            json!([]),
            MIDNIGHT,
            (false, false, false),
        ),
        (open(), across("plain", 12), NOON, (false, false, false)),
        (open(), across("plain", 8), NOON, (true, false, false)),
        (open(), across("counter", 8), NOON, (true, false, true)),
    ] {
        let told = format!("{openings} and {partitions} at {hour}");
        let (mut sim, player) = served(openings, partitions, hour);
        let end = |at: Pos<Meters>| ReachEnd {
            at: StoreyPos::ground(at),
            over: Meters(1.0),
        };
        assert_eq!(
            standing(sim.content()).whole(testkit::off()).sees(
                end(outside),
                end(hall),
                SkyOver::of(&sim.world)
            ),
            seen,
            "a line of reach from before the door into the hall of a house with {told}"
        );
        let reaches = |sim: &mut Sim, seq: u32, to: Pos<Meters>| {
            ask(sim, seq, to);
            sim.run_until(8.0, |world| position(world, player) == Some(to))
        };
        assert_eq!(
            reaches(&mut sim, 1, hall),
            enters,
            "asking for a spot in the hall of a house with {told}"
        );
        assert_eq!(
            reaches(&mut sim, 2, store),
            crosses,
            "asking for a spot in the room past the hall of a house with {told}"
        );
        let area = standing(sim.content());
        let stands = position(&sim.world, player).expect("the player");
        assert!(
            (enters || !inside(stands, hall)) && (crosses || !inside(stands, store)),
            "nobody ends up past a wall no open door leads through: at {stands:?} with {told}"
        );
        assert!(
            area.whole(testkit::off()).walk().walkable(hall)
                && area.whole(testkit::off()).walk().walkable(store),
            "the rooms themselves are stood in"
        );
    }

    let counter = town(house(open(), across("counter", 8))).load();
    let hall_built = standing(&counter)
        .built_shapes()
        .next()
        .expect("the house's ground storey")
        .model(&counter);
    let (ways, top) = gable_walls(&counter, &hall_built);
    assert!(
        ["east", "north", "south", "west"]
            .iter()
            .all(|way| ways.contains(way))
            && (top - 1.0).abs() < 0.01,
        "a wall inside a room stands faced all round, as high as its kind: {ways:?} to {top}"
    );

    let (mut sim, player) = served(json!([timed(), between("shut")]), json!([]), NOON);
    ask(&mut sim, 1, hall);
    sim.tick();
    assert_ne!(
        position(&sim.world, player),
        Some(outside),
        "the walk sets out while the door stands open"
    );
    hold(&mut sim, MIDNIGHT);
    assert!(
        !sim.run_until(8.0, |world| position(world, player) == Some(hall)),
        "a door that shut on the way is walked through by nobody"
    );
    let stands = position(&sim.world, player).expect("the player");
    assert!(
        !inside(stands, hall) && stands.y > AT.y + DEEP,
        "the walk ends before the door: at {stands:?}"
    );
    hold(&mut sim, NOON);
    ask(&mut sim, 2, hall);
    assert!(
        sim.run_until(8.0, |world| position(world, player) == Some(hall)),
        "the door is walked through again once the day is back"
    );
}

const NOON: f32 = 12.0;
const MIDNIGHT: f32 = 0.0;

fn hold(sim: &mut Sim, hour: f32) {
    sim.world
        .insert_resource(DayClock(Some(TimeCourse::Held(HourOfDay(hour)))));
}

/// A house of `storeys` storeys, one room across each, a door in the middle of its south wall.
fn house(at: Pos<Meters>, storeys: usize) -> Value {
    let mut held = vec![json!({}); storeys];
    held[0]["rooms"] = json!([[[0, 0], [12, 0], [12, 8], [0, 8]]]);
    held[0]["openings"] = json!([{ "at": [6, 8] }]);
    json!({
        "type": "building",
        "building": path("building", "house"),
        "at": { "x": at.x, "y": at.y },
        "storeys": held,
    })
}

/// A town of level ground whose scene holds `scene`, with a kind of house of plain walls, a floor and a
/// roof to build houses of, windows along every wall above the ground storey.
fn town(scene: Value) -> Game {
    let grey = [0.5, 0.5, 0.5, 1.0];
    let stone = path("material", "stone");
    Game::new()
        .terrains()
        .sfx("creak")
        .shader_on("stone", engine::systems::area::stages::PROP)
        .row(
            "material",
            "stone",
            json!({
                "drawn_by": { "shader": path("shader", "stone") },
                "footstep": path("sound", "creak"),
            }),
        )
        .row(
            "wall",
            "plain",
            json!({ "made_of": stone, "height": STOREY, "thick": THICK }),
        )
        .row("floor", "slab", json!({ "made_of": stone }))
        .shader_on("plaster", engine::systems::area::stages::PROP)
        .row(
            "material",
            "plaster",
            json!({ "drawn_by": { "shader": path("shader", "plaster") } }),
        )
        .row(
            "wall",
            "counter",
            json!({
                "made_of": path("material", "plaster"), "height": 1.0, "thick": THICK,
                "stops": "on_foot",
            }),
        )
        .row(
            "wall",
            "gable",
            json!({
                "made_of": path("material", "plaster"), "height": STOREY, "thick": THICK,
            }),
        )
        .row(
            "building",
            "house",
            json!({
                "walls": [path("wall", "plain")],
                "inner": path("wall", "plain"),
                "floor": path("floor", "slab"),
                "roof": {
                    "shape": "gable", "height": RISE, "eaves": 0.5, "verge": 0.5,
                    "material": stone, "thick": 0.1, "gable": path("wall", "gable"),
                },
                "door": path("prop", "door"),
                "windows": {
                    "prop": path("prop", "window"),
                    "apart": 3.0,
                    "up": 1.0,
                    "from": 1,
                },
            }),
        )
        .prop_of(
            "door",
            box_glb(DOOR, "wood", grey),
            json!({ "footprint": [], "opening": { "passes": "shut" } }),
        )
        .prop_of(
            "window",
            box_glb(WINDOW, "wood", grey),
            json!({ "footprint": [], "opening": { "passes": "shut" } }),
        )
        .prop("crate", json!([]))
        .area("town", &Map::open(32, 32), scene)
        .hero("town", 2.0, 2.0)
}

/// What a designer is about to lay shows as what it will be: a house and a wall not laid yet
/// would stand every piece and every prop just where they do once they are, the wall open with
/// its gate where a way that lies there goes through it.
#[test]
fn what_is_in_hand_would_stand_as_it_does_once_laid() {
    let street = |laid: &[Value]| {
        let lane = json!({
            "type": "way",
            "way": path("way", "lane"),
            "points": [{ "x": 4.0, "y": 26.0 }, { "x": 28.0, "y": 26.0 }],
        });
        town(Value::Array([&[lane], laid].concat()))
            .prop("gate", json!([]))
            .row(
                "wall",
                "fence",
                json!({
                    "made_of": path("material", "stone"), "height": 1.5, "thick": THICK,
                    "gate": path("prop", "gate"),
                }),
            )
            .row(
                "way",
                "lane",
                json!({ "width": 3.0, "terrain": path("terrain", testkit::TURF) }),
            )
            .load()
    };
    let fence = json!({
        "type": "wall",
        "wall": path("wall", "fence"),
        "points": [{ "x": 22.0, "y": 21.0 }, { "x": 22.0, "y": 30.0 }],
    });
    let once_laid = street(&[house(Pos::new(8.0, 8.0), 2), fence]);
    let laid = standing(&once_laid);
    let town = once_laid.by_path::<AreaDef>(&path("area", "town"));
    let nodes = &town.expect("the town").get(&once_laid).scene[1..];

    let bare = street(&[]);
    let area = bare.by_path::<AreaDef>(&path("area", "town"));
    let placed = area::placed(&bare, area.expect("the town"));
    let ground = standing(&bare);
    let held = wait_for(|off| {
        let ground = ground.whole(off);
        let laid = ground.laid_in_hand(&bare, nodes);
        ground.stands_in_hand(&bare, placed.iter(), &laid)
    });

    let where_built = |piece: &BuiltPiece| (piece.shape.key, piece.at, piece.yaw, piece.foot);
    assert_eq!(
        held.pieces.iter().map(where_built).collect::<Vec<_>>(),
        (laid.pieces()).map(where_built).collect::<Vec<_>>(),
        "its storeys, its roof and the lengths of wall either side of the way"
    );
    assert_eq!(
        held.props,
        laid.placed_props().cloned().collect::<Vec<_>>(),
        "its door, its windows and the gate"
    );
    assert!(
        (held.props.iter()).any(|placed| placed.prop.path(&bare) == path("prop", "gate")),
        "the way goes through the wall"
    );
}

#[test]
fn a_ray_at_a_building_in_its_picture_tells_which_part_it_meets() {
    let content = town(json!([]))
        .prop_of(
            "barrel",
            box_glb(Vec3::splat(0.6), "wood", [0.5, 0.5, 0.5, 1.0]),
            json!({ "footprint": [] }),
        )
        .edit("building", "house", |kind| {
            kind["walls"] = json!([path("wall", "plain"), path("wall", "gable")]);
            kind["dressing"] = json!([{
                "scatter": { "props": [path("prop", "barrel")], "per_square_meter": 4.0 },
                "by": "door", "reach": 3.0,
            }]);
        })
        .load();
    let content = wait_for(|off| with_practice_ground(&content, off));
    let house = content.by_path::<BuildingDef>(&path("building", "house"));
    let pictured = Pictured::Built(BuiltKind::Building(house.expect("a kind of house")));
    let picture =
        wait_for(|off| area::picture(&content, pictured, area::Kept::All, off)).expect("a picture");
    let met = |origin: DVec3, direction: DVec3| {
        part_pointed_at(&content, &picture, WorldRay { origin, direction })
    };

    let middle = picture.area.size.bounds().center();
    let bounds = picture
        .placed
        .iter()
        .find_map(|placed| match &placed.module {
            LaidModule::Building(building) => Some(building.bounds()),
            _ => None,
        });
    let bounds = bounds.expect("the house stands in it");
    let door = bounds.center().x;
    let north = |x: f64, up: f64| met(DVec3::new(x, up, 100.0), DVec3::NEG_Z);
    let down = |x: f64, z: f64| met(DVec3::new(x, 100.0, z), DVec3::NEG_Y);
    let clear = STOREY - 0.2;
    assert_eq!(
        north(bounds.min_x() + 0.5, clear),
        Some(BuildingPart::Wall(0))
    );
    assert_eq!(
        north(bounds.min_x() + 0.5, STOREY + 0.5),
        Some(BuildingPart::Wall(1))
    );
    assert_eq!(
        north(bounds.min_x() + WIDE / 4.0, STOREY + 1.4),
        Some(BuildingPart::Windows)
    );
    assert_eq!(north(door, 1.8), Some(BuildingPart::Door));
    assert_eq!(
        down(middle.x, bounds.center().y + 0.5),
        Some(BuildingPart::Roof)
    );
    let west = met(
        DVec3::new(100.0, 2.0 * STOREY + 0.5, bounds.center().y),
        DVec3::NEG_X,
    );
    assert_eq!(west, Some(BuildingPart::Gable));
    let strewn = picture.area.strewn_within(picture.area.size.bounds());
    let barrel = strewn
        .map(|(_, placed)| placed.at)
        .max_by(|a, b| a.y.total_cmp(&b.y))
        .expect("a barrel by the door");
    assert_eq!(down(barrel.x, barrel.y), Some(BuildingPart::Dressing(0)));
    assert_eq!(down(bounds.min_x() - 3.0, bounds.max_y() + 3.0), None);
}

/// The faces of a storey that look south from its south wall's outer side, above its floor.
fn south_face(model: &BuiltModel) -> Vec<[Vec3; 3]> {
    model
        .parts
        .iter()
        .flat_map(|part| {
            part.indices.as_chunks::<3>().0.iter().map(|corners| {
                corners.map(|index| {
                    let vertex = &part.vertices[index as usize];
                    (
                        Vec3::from_array(vertex.position),
                        Vec3::from_array(vertex.normal),
                    )
                })
            })
        })
        .filter(|corners| {
            corners.iter().all(|(at, normal)| {
                normal.z > 0.9 && (f64::from(at.z) - DEEP).abs() < 1e-3 && at.y > -1e-3
            })
        })
        .map(|corners| corners.map(|(at, _)| at))
        .collect()
}

fn area_of(corners: &[Vec3; 3]) -> f32 {
    (corners[1] - corners[0])
        .cross(corners[2] - corners[0])
        .length()
        / 2.0
}
