use bevy::math::Vec3;
use engine::core::content::Content;
use engine::core::ground::{GroundSize, Heightfield};
use engine::core::math::{Pos, Rect, Size};
use engine::core::time::{DayClock, TimeCourse};
use engine::core::units::StoreyPos;
use engine::core::units::{HourOfDay, Meters, Storey};
use engine::systems::area::prop_material::PropMaterialDef;
use engine::systems::area::sky::SkyOver;
use engine::systems::area::{self, Area, AreaDef, ReachEnd};
use engine::systems::build::BuiltModel;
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

    let shapes: Vec<_> = town.built.shapes().collect();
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
        "the style's windows stand along every outer wall of the storeys it names, one in \
         each stretch it asks for"
    );
    assert!(
        windows
            .iter()
            .all(|window| (window.rise.0 - (STOREY + 1.0)).abs() < 1e-6),
        "each as high over its storey's floor as the style sets it"
    );
}

#[test]
fn roofs_that_meet_end_where_they_meet_and_a_wall_stands_under_only_the_ends_left_free() {
    let storey = |rooms: Value| json!({ "rooms": rooms });
    let building = |at: Pos<Meters>, storeys: Value| {
        json!({
            "type": "building",
            "style": path("building_style", "house"),
            "at": { "x": at.x, "y": at.y },
            "storeys": storeys,
        })
    };
    let round_a_corner = json!([[0, 0], [24, 0], [24, 12], [10, 12], [10, 26], [0, 26]]);
    let (main, wing) = (
        json!({ "outline": [[0, 0], [12, 0], [12, 16], [0, 16]] }),
        json!({ "outline": [[12, 4], [22, 4], [22, 14], [12, 14]] }),
    );
    let content = town(json!([
        building(AT, json!([storey(json!([{ "outline": round_a_corner }]))])),
        building(
            NEXT_AT,
            json!([storey(json!([main, wing])), storey(json!([main]))])
        ),
    ]))
    .load();
    let town = standing(&content);
    let gables: Vec<Vec<&str>> = town
        .built
        .shapes()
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
        let content = town(json!([house])).edit("roof", "gable", roof).load();
        let shape = standing(&content).built.shapes().last().expect("a roof");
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
    let (raised, _) = roofed(&|house| house["roof_height"] = json!(3.5), &as_is);
    assert!(
        near(over_walls(&raised), 3.5),
        "a building's own height for its roof lifts the same roof steeper: {} m",
        over_walls(&raised)
    );
    let (rows, _) = roofed(&as_is, &|roof| roof["shape"]["span"] = json!(2.5));
    assert!(
        near(over_walls(&rows), RISE) && over_middle(&rows) < 0.5,
        "over ground wider than its span a gable lies in rows as high, a valley between them"
    );
    let (_, (ways, top)) = roofed(&as_is, &|roof| {
        roof["shape"] = json!({ "type": "mono_pitch", "height": RISE })
    });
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
    let (flat, _) = roofed(&as_is, &|roof| roof["shape"] = json!({ "type": "flat" }));
    assert!(
        over_walls(&flat) < 0.25,
        "a flat roof lies level on the walls"
    );
}

/// A roof laid by itself over a box rests on the walls that run under its edges, stands on its
/// kind's posts along the edges no wall runs under, and keeps the weather off the ground under
/// it. A kind with no posts is refused where no wall holds an edge.
#[test]
fn a_roof_laid_by_itself_rests_on_the_walls_under_it_and_on_its_posts_along_the_rest() {
    let wall = json!({
        "type": "wall",
        "wall": path("wall", "plain"),
        "points": [{ "x": AT.x - 1.0, "y": AT.y }, { "x": AT.x + WIDE + 1.0, "y": AT.y }],
    });
    let roof = json!({
        "type": "roof",
        "roof": path("roof", "gable"),
        "at": { "x": AT.x, "y": AT.y },
        "across": [(WIDE * 2.0) as i32, (DEEP * 2.0) as i32],
    });
    let posts = |roof: &mut Value| {
        roof["posts"] = json!({
            "material": path("prop_material", "stone"),
            "tile": 2.0, "thick": 0.2, "every": 2.0, "height": 2.5,
        });
    };
    let content = town(json!([wall, roof]))
        .edit("roof", "gable", posts)
        .load();
    let stood = standing(&content);
    let middle = Pos::new(AT.x + WIDE / 2.0, AT.y + DEEP / 2.0);
    let ground = stood.heights.height_at(middle).0;
    let rests = stood
        .built_over(middle)
        .expect("the roof over its middle")
        .0;
    assert!(
        (rests - (ground + STOREY)).abs() < 0.01,
        "it rests as high as the wall under its edge stands: {rests}"
    );
    assert_eq!(
        stood.built_over(Pos::new(AT.x + WIDE / 2.0, AT.y + DEEP + 2.0)),
        None,
        "it keeps the weather off only the ground under it"
    );
    let posts: Vec<_> = stood
        .built
        .shapes()
        .filter(|shape| !shape.is_roof())
        .map(|shape| shape.model(&content))
        .collect();
    let along = |south: f32| {
        posts
            .iter()
            .flat_map(|model| &model.parts)
            .flat_map(|part| &part.vertices)
            .any(|vertex| (vertex.position[2] - south).abs() < 0.3)
    };
    assert!(
        along(DEEP as f32 / 2.0) && !along(-(DEEP as f32) / 2.0),
        "posts stand along the edges no wall runs under, and none along the wall"
    );

    let bare = Game::try_load(town(json!([json!({
        "type": "roof",
        "roof": path("roof", "gable"),
        "at": { "x": AT.x, "y": AT.y },
        "across": [12, 8],
    })])))
    .err()
    .expect("a roof on nothing is refused");
    assert!(
        bare.errors
            .iter()
            .any(|error| error.problem.rule == "a roof stands on walls or on posts"),
        "it says what a roof stands on"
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
            &|house| house["storeys"][0]["openings"][0]["along"] = json!(0)
        )),
        ["an opening wider or taller than its wall"]
    );
    assert_eq!(
        rules(changed(
            &|house| house["storeys"][1]["rooms"][0]["outline"][2] = json!([10, 6])
        )),
        ["a wall at a free angle"]
    );
    assert_eq!(
        rules(changed(&|house| {
            house["storeys"][1]["rooms"][0]["outline"] = json!([
                [0, 0],
                [12, 0],
                [12, 8],
                [4, 8],
                [4, -4],
                [8, -4],
                [8, 4],
                [0, 4]
            ]);
        })),
        ["an outline that crosses itself"]
    );
    assert_eq!(
        rules(
            changed(&|house| house["roof_height"] = json!(3.0))
                .edit("roof", "gable", |roof| roof["shape"] =
                    json!({ "type": "flat" }))
        ),
        ["a height for a roof that lies flat"]
    );
    assert_eq!(
        rules(
            town(json!([house(AT, 2)])).edit("building_style", "house", |style| {
                style["windows"]["prop"] = json!(path("prop", "crate"));
            })
        ),
        ["an opening no wall is cut for"]
    );
    let parted = |change: &dyn Fn(&mut Value)| {
        changed(&|house| {
            house["storeys"] = json!([{
                "rooms": [
                    { "outline": [[0, 0], [6, 0], [6, 8], [0, 8]] },
                    { "outline": [[6, 0], [12, 0], [12, 8], [6, 8]] },
                ],
                "openings": [{ "prop": path("prop", "door"), "side": 2, "along": 3 }],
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
        led(&|ground| ground["rooms"][1]["open"] = json!([3])),
        "a side that stands open leads to the room beside it"
    );
    assert!(
        led(&|ground| {
            let door = json!({ "prop": path("prop", "door"), "room": 1, "side": 3, "along": 4 });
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
/// as the files hold it over the skirt of the style's floor, and past the skirt it lies as they
/// hold it. What levels the ground is worked in after what cuts it: a bed cut across the
/// building's plot ends at its skirt.
#[test]
fn the_ground_lies_level_under_a_building_and_comes_back_to_itself_over_its_floors_skirt() {
    let size = GroundSize {
        width: 32,
        height: 32,
    };
    let lay = |x: f64| 0.1 * (x + 0.5);
    let heights = Heightfield::from_fn(size, HEIGHTS, |column, _| {
        Meters(lay(f64::from(column) / 2.0 - 0.5))
    });
    let skirt = 3.0;
    let brook = json!({
        "type": "liquid", "as": "path", "liquid": path("liquid", testkit::POND),
        "points": [{ "x": 30.0, "y": 10.0 }, { "x": 2.0, "y": 10.0 }],
        "width": 1.0, "depth": 0.5, "bank": 1.0, "deepest_cut": 4.0,
    });
    let content = town(json!([house(AT, 1), brook]))
        .pond()
        .ground("town", &heights)
        .edit("floor", "slab", |floor| floor["skirt"] = json!(skirt))
        .load();
    let area = standing(&content);
    let foot = lay(AT.x + WIDE / 2.0);
    let lies = |x: f64, y: f64| area.heights.height_at(Pos::new(x, y)).0;
    for (x, y) in [
        (AT.x + 0.5, AT.y + 0.5),
        (AT.x + WIDE - 0.5, AT.y + DEEP - 0.5),
        (AT.x + WIDE / 2.0, 10.0),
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
        area.lying_at(Pos::new(AT.x + WIDE / 2.0, 10.0)).is_none()
            && area
                .lying_at(Pos::new(AT.x + WIDE + skirt + 2.0, 10.0))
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
    .row(
        "floor",
        "terrace",
        json!({ "name": "Terrace", "look": { "type": "ground" } }),
    )
    .ground("town", &heights)
    .load();
    let inside = standing(&on_a_terrace)
        .heights
        .height_at(Pos::new(AT.x + WIDE / 2.0, AT.y + DEEP / 2.0))
        .0;
    assert!(
        (inside - terrace).abs() <= 0.001,
        "a building drawn on a floor that is the ground stands on the floor, not on the ground \
         its files hold under it: {inside} m inside it on a terrace at {terrace} m"
    );
}

/// The ways the faces of a model's plastered walls look, each once, and how high the walls reach.
/// A style dresses each building of it as it says: what it strews along its shaded walls lies
/// only before the walls that face away from where the sun stands at noon, within its reach of
/// them, and what it strews by the door lies before the door. The same house is dressed alike
/// on every reading, and a skip of the building's leaves out the one prop nearest it.
#[test]
fn a_building_is_dressed_by_its_style_along_its_shaded_walls_and_by_its_door() {
    let dressed = |skips: Value| {
        let mut house = house(AT, 1);
        house["skips"] = skips;
        town(json!([house]))
            .prop("ivy", json!({ "type": "none" }))
            .prop("barrel", json!({ "type": "none" }))
            .row(
                "strew",
                "ivy",
                json!({ "name": "Ivy", "mix": { "props": [path("prop", "ivy")], "per_square_meter": 2.0 } }),
            )
            .row(
                "strew",
                "barrels",
                json!({ "name": "Barrels", "mix": { "props": [path("prop", "barrel")], "per_square_meter": 1.0 } }),
            )
            .edit("building_style", "house", |style| {
                style["dressing"] = json!([
                    { "strew": path("strew", "ivy"), "by": "shaded_walls", "reach": 1.0 },
                    { "strew": path("strew", "barrels"), "by": "door", "reach": 2.0 },
                ]);
            })
    };
    let strewn = |content: &Content, prop: &str| -> Vec<Pos<Meters>> {
        let town = standing(content);
        town.strewn_within(Rect::new(Pos::new(0.0, 0.0), Size::new(32.0, 32.0)))
            .into_iter()
            .filter(|placed| placed.prop.path(content) == path("prop", prop))
            .map(|placed| placed.at)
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
        "at": { "x": left_out.x + 0.05, "y": left_out.y },
        "piece": "prop",
    }]))
    .load();
    let thinned = strewn(&skipped, "ivy");
    assert!(
        !thinned.contains(&left_out) && thinned.len() == ivy.len() - 1,
        "a skip of the building's leaves out the one prop of its dressing nearest it"
    );
    assert_eq!(strewn(&skipped, "barrel"), barrels, "and no other");
}

fn gable_walls(content: &Content, model: &BuiltModel) -> (Vec<&'static str>, f32) {
    let plaster = content
        .by_path::<PropMaterialDef>(&path("prop_material", "plaster"))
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
    let shape = area.built.shapes().nth(at).expect("a built shape");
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
    let by_day = json!({ "when": { "type": "time_share", "time": "Day" } });
    let door = |passes: Value| json!({ "prop": path("prop", "door"), "side": 2, "along": 6, "passes": passes });
    let between = |passes: &str| json!({ "prop": path("prop", "door"), "room": 1, "side": 3, "along": 4, "passes": passes });
    let rooms = json!([
        { "outline": [[0, 0], [12, 0], [12, 8], [0, 8]] },
        { "outline": [[12, 0], [24, 0], [24, 8], [12, 8]] },
    ]);
    let house = |openings: Value, partitions: Value| {
        json!([{
            "type": "building",
            "style": path("building_style", "house"),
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
                settings["initial_spawn"]["x"] = json!(outside.x);
                settings["initial_spawn"]["y"] = json!(outside.y);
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
    let open = || json!([door(json!("open")), between("shut")]);
    for (openings, partitions, hour, (enters, crosses, seen)) in [
        (
            json!([door(json!("shut"))]),
            json!([]),
            NOON,
            (false, false, false),
        ),
        (open(), json!([]), NOON, (true, false, true)),
        (
            json!([door(json!("open")), between("open")]),
            json!([]),
            NOON,
            (true, true, true),
        ),
        (
            json!([door(by_day.clone()), between("shut")]),
            json!([]),
            NOON,
            (true, false, true),
        ),
        (
            json!([door(by_day.clone()), between("shut")]),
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
            standing(sim.content()).sees(end(outside), end(hall), SkyOver::of(&sim.world)),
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
            area.walk().walkable(hall) && area.walk().walkable(store),
            "the rooms themselves are stood in"
        );
    }

    let counter = town(house(open(), across("counter", 8))).load();
    let hall_built = standing(&counter)
        .built
        .shapes()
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

    let (mut sim, player) = served(json!([door(by_day), between("shut")]), json!([]), NOON);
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
    let room = json!({ "outline": [[0, 0], [12, 0], [12, 8], [0, 8]] });
    let mut held = vec![json!({ "rooms": [room] }); storeys];
    held[0]["openings"] = json!([{ "prop": path("prop", "door"), "side": 2, "along": 6 }]);
    json!({
        "type": "building",
        "style": path("building_style", "house"),
        "at": { "x": at.x, "y": at.y },
        "storeys": held,
    })
}

/// A town of level ground whose scene holds `scene`, with a style of plain walls, a floor and a
/// roof to build houses of, windows along every wall above the ground storey.
fn town(scene: Value) -> Game {
    let grey = [0.5, 0.5, 0.5, 1.0];
    let stone = path("prop_material", "stone");
    Game::new()
        .terrains()
        .sfx("creak")
        .row(
            "surface",
            "boards",
            json!({ "name": "Boards", "footstep": path("sfx", "creak") }),
        )
        .shader_on("stone", engine::systems::area::stages::PROP)
        .row(
            "prop_material",
            "stone",
            json!({ "shader": path("vfx_shader", "stone") }),
        )
        .row(
            "wall",
            "plain",
            json!({
                "name": "Plain wall",
                "height": STOREY,
                "thick": THICK,
                "look": { "type": "faced", "material": stone, "tile": 2.0 },
            }),
        )
        .row(
            "floor",
            "slab",
            json!({
                "name": "Slab",
                "look": {
                    "type": "slab", "material": stone, "tile": 2.0, "thick": 0.2,
                    "surface": path("surface", "boards"),
                },
            }),
        )
        .row(
            "roof",
            "gable",
            json!({
                "name": "Gable",
                "shape": { "type": "gable", "height": RISE },
                "eaves": 0.5,
                "verge": 0.5,
                "cover": { "type": "sheet", "material": stone, "tile": 2.0, "thick": 0.1 },
                "gable": path("wall", "gable"),
            }),
        )
        .shader_on("plaster", engine::systems::area::stages::PROP)
        .row(
            "prop_material",
            "plaster",
            json!({ "shader": path("vfx_shader", "plaster") }),
        )
        .row(
            "wall",
            "counter",
            json!({
                "name": "Counter",
                "height": 1.0,
                "thick": THICK,
                "look": { "type": "faced", "material": path("prop_material", "plaster"), "tile": 2.0 },
                "stops": "on_foot",
            }),
        )
        .row(
            "wall",
            "gable",
            json!({
                "name": "Gable wall",
                "height": STOREY,
                "thick": THICK,
                "look": { "type": "faced", "material": path("prop_material", "plaster"), "tile": 2.0 },
            }),
        )
        .row(
            "building_style",
            "house",
            json!({
                "name": "House",
                "walls": [path("wall", "plain")],
                "inner": path("wall", "plain"),
                "floor": path("floor", "slab"),
                "roof": path("roof", "gable"),
                "door": path("prop", "door"),
                "windows": {
                    "prop": path("prop", "window"),
                    "every": 3.0,
                    "up": 1.0,
                    "from": 1,
                },
            }),
        )
        .prop_of(
            "door",
            box_glb(DOOR, "wood", grey),
            json!({ "footprint": { "type": "none" }, "opening": { "through": "z" } }),
        )
        .prop_of(
            "window",
            box_glb(WINDOW, "wood", grey),
            json!({ "footprint": { "type": "none" }, "opening": { "through": "z" } }),
        )
        .prop("crate", json!({ "type": "none" }))
        .area("town", &Map::open(32, 32), scene)
        .hero("town", 2.0, 2.0)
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
