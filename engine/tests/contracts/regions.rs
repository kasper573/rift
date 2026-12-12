use engine::core::content::{Content, LoadReport};
use engine::core::math::{Pos, Rect, Size};
use engine::systems::area::{self, AreaDef};
use engine::systems::region::Whereabouts;
use serde_json::{Value, json};
use testkit::{Game, Map, path};

#[test]
fn a_place_is_named_by_the_deepest_region_holding_it_its_trail_running_through_parent_areas() {
    for loaded in [Game::load as fn(Game) -> Content, Game::load_to_play] {
        let content = loaded(nested());
        let land = area(&content, "land");
        let house = area(&content, "house");
        let named = |area, x: f64, y: f64| {
            let whereabouts = Whereabouts::at(&content, area, Pos::new(x, y));
            (whereabouts.label(&content), whereabouts.trail(&content))
        };

        assert_eq!(
            named(land, 15.0, 15.0),
            (
                "Mill".to_owned(),
                trail(&["Land", "Vale", "Hamlet", "Mill"])
            ),
            "the deepest region holding the spot names it"
        );
        assert_eq!(
            named(land, 7.0, 7.0),
            ("Hamlet".to_owned(), trail(&["Land", "Vale", "Hamlet"])),
            "a spot in no child of a region is named by the region"
        );
        assert_eq!(
            named(land, 34.0, 34.0),
            ("Land".to_owned(), trail(&["Land"])),
            "a spot in no region is named by its area"
        );
        assert_eq!(
            named(house, 2.0, 2.0),
            (
                "House".to_owned(),
                trail(&["Land", "Vale", "Hamlet", "Mill", "House"])
            ),
            "an area's trail runs through the region of the area it lies in"
        );
        assert_eq!(
            Whereabouts::anywhere_in(land).label(&content),
            "Land",
            "an area named at no spot is named by itself"
        );
    }
}

/// Naming the land draws the regions its file of names lays out: those that cover their parent
/// share it between them, one with a reach lies round its spot, and each is named within the
/// region it grew in. Naming it again draws them anew in place of those drawn before, and a
/// region a designer drew by a key of the file is theirs: it is left as they drew it.
#[test]
fn naming_the_land_draws_the_regions_its_file_lays_out_and_leaves_those_a_designer_drew() {
    let names = json!({
        "regions": [
            { "key": "north", "name": "North", "at": { "x": 128.0, "y": 40.0 } },
            {
                "key": "south", "name": "South", "at": { "x": 128.0, "y": 216.0 },
                "regions": [
                    { "key": "hamlet", "name": "Hamlet", "at": { "x": 128.0, "y": 180.0 }, "reach": 20.0 },
                ],
            },
        ],
    });
    let moor = |modules: Value| {
        Game::new()
            .area("moor", &Map::open(256, 256), modules)
            .edit("area", "moor", |moor| moor["name"] = json!("Moor"))
            .land_names("moor", names.clone())
            .hero("moor", 2.0, 2.0)
    };
    let named = |content: &Content, x: f64, y: f64| {
        Whereabouts::at(content, area(content, "moor"), Pos::new(x, y)).trail(content)
    };
    for times in [1, 2] {
        let game = (0..times).fold(moor(json!([])), |game, _| game.named("moor"));
        let content = game.load();
        assert_eq!(named(&content, 128.0, 20.0), trail(&["Moor", "North"]));
        assert_eq!(named(&content, 20.0, 110.0), trail(&["Moor", "North"]));
        assert_eq!(named(&content, 240.0, 146.0), trail(&["Moor", "South"]));
        assert_eq!(
            named(&content, 128.0, 180.0),
            trail(&["Moor", "South", "Hamlet"]),
            "named {times} times"
        );
        assert_eq!(
            named(&content, 128.0, 230.0),
            trail(&["Moor", "South"]),
            "a region with a reach lies only so far round its spot"
        );
    }
    let mut drawn = region(
        "hamlet",
        Some("south"),
        vec![[20.0, 220.0], [40.0, 220.0], [40.0, 240.0], [20.0, 240.0]],
    );
    drawn["within"] = json!("south");
    let content = moor(json!([drawn])).named("moor").load();
    assert_eq!(
        named(&content, 30.0, 230.0),
        trail(&["Moor", "South", "Hamlet"]),
        "the region a designer drew stays where they drew it"
    );
    assert_eq!(
        named(&content, 128.0, 180.0),
        trail(&["Moor", "South"]),
        "and is not drawn again from the land"
    );
}

#[test]
fn the_loader_refuses_regions_that_do_not_make_a_tree_of_borders() {
    let cases: [(&str, Value, &str); 5] = [
        (
            "a key two regions share",
            json!([
                region("vale", None, square(0.0, 30.0)),
                region("vale", None, square(31.0, 39.0))
            ]),
            "duplicate name",
        ),
        (
            "a region within one the area lacks",
            json!([region("vale", Some("nowhere"), square(0.0, 30.0))]),
            "unknown region",
        ),
        (
            "a border that crosses itself",
            json!([region(
                "vale",
                None,
                vec![[0.0, 0.0], [20.0, 20.0], [20.0, 0.0], [0.0, 20.0]]
            )]),
            "border crosses itself",
        ),
        (
            "a region that reaches past its parent",
            json!([
                region("vale", None, square(0.0, 20.0)),
                region("hamlet", Some("vale"), square(10.0, 30.0))
            ]),
            "region outside its parent",
        ),
        (
            "siblings that overlap",
            json!([
                region("vale", None, square(0.0, 20.0)),
                region("dale", None, square(10.0, 30.0))
            ]),
            "regions overlap",
        ),
    ];
    for (case, modules, rule) in cases {
        let report = refused(
            Game::new()
                .area("land", &Map::open(40, 40), modules)
                .hero("land", 2.0, 2.0),
        );
        assert!(
            rules(&report).contains(&rule),
            "{case}: {:?}",
            rules(&report)
        );
    }

    let shared = json!([
        region("vale", None, square(0.0, 30.0)),
        region(
            "dale",
            None,
            vec![[30.0, 0.0], [39.0, 0.0], [39.0, 30.0], [30.0, 30.0]]
        ),
        region(
            "hamlet",
            Some("vale"),
            vec![[0.0, 0.0], [30.0, 0.0], [30.0, 10.0], [0.0, 10.0]]
        ),
    ]);
    assert!(
        Game::new()
            .area("land", &Map::open(40, 40), shared)
            .try_load()
            .is_ok(),
        "neighbours sharing a border and a child along its parent's border load"
    );

    let looped = Game::new()
        .area("land", &Map::open(40, 40), json!([]))
        .area("house", &Map::open(8, 8), json!([]))
        .edit("area", "land", |land| {
            land["parent"] = json!({ "area": path("area", "house") });
        })
        .edit("area", "house", |house| {
            house["parent"] = json!({ "area": path("area", "land") });
        });
    assert!(
        rules(&refused(looped)).contains(&"areas within each other"),
        "areas that lie within each other"
    );
    let unknown = Game::new()
        .area("land", &Map::open(40, 40), json!([]))
        .area("house", &Map::open(8, 8), json!([]))
        .edit("area", "house", |house| {
            house["parent"] = json!({ "area": path("area", "land"), "region": "nowhere" });
        });
    assert!(
        rules(&refused(unknown)).contains(&"unknown region"),
        "a parent region the parent area lacks"
    );
}

/// Land with the Vale, the Hamlet in it and the Mill in that, and a House in the Mill.
#[test]
fn a_long_name_is_set_in_the_middle_of_its_region_where_it_fits_largest() {
    let arm_and_tower = vec![
        [0.0, 0.0],
        [100.0, 0.0],
        [100.0, 20.0],
        [30.0, 20.0],
        [30.0, 40.0],
        [0.0, 40.0],
    ];
    let content = Game::new()
        .area(
            "land",
            &Map::open(100, 40),
            json!([region("reach", None, arm_and_tower)]),
        )
        .hero("land", 2.0, 2.0)
        .load();
    let regions = &area::loaded(&content, area(&content, "land"))
        .expect("the land loaded")
        .regions;
    let reach = regions.ids().next().expect("the region");
    let lettering = regions
        .lettering(reach, 8.0, &[0.0])
        .expect("the name lettered");

    assert!(
        (40.0..60.0).contains(&lettering.at.x) && (5.0..15.0).contains(&lettering.at.y),
        "the name lies along the middle of the long arm, not in the tower's roomy corner: {:?}",
        lettering.at
    );
    assert!(
        lettering.height.0 > 10.0,
        "the name fills the arm's height: {:?}",
        lettering.height
    );
}

#[test]
fn a_border_neighbours_share_is_one_stretch_parting_both() {
    let content = Game::new()
        .area(
            "land",
            &Map::open(20, 10),
            json!([
                region(
                    "west",
                    None,
                    vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]]
                ),
                region(
                    "east",
                    None,
                    vec![[10.0, 0.0], [20.0, 0.0], [20.0, 10.0], [10.0, 10.0]]
                ),
            ]),
        )
        .hero("land", 2.0, 2.0)
        .load();
    let regions = &area::loaded(&content, area(&content, "land"))
        .expect("the land loaded")
        .regions;
    let stretches = regions.stretches(0);
    let segments: usize = stretches
        .iter()
        .map(|stretch| stretch.points.len() - 1)
        .sum();

    assert_eq!(
        segments, 7,
        "every segment of the two borders is in one stretch, the shared one once"
    );
    let shared: Vec<_> = stretches
        .iter()
        .filter(|stretch| stretch.sides.len() == 2)
        .collect();
    assert_eq!(shared.len(), 1, "the border between them is one stretch");
    let mut ends: Vec<(f64, f64)> = shared[0].points.iter().map(|at| (at.x, at.y)).collect();
    ends.sort_by(|a, b| a.partial_cmp(b).expect("no NaN"));
    assert_eq!(
        ends,
        vec![(10.0, 0.0), (10.0, 10.0)],
        "it runs from where the borders part to where they part again"
    );
}

#[test]
fn a_stretch_of_ground_is_named_by_the_smallest_place_holding_all_of_it() {
    let content = Game::load(nested());
    let land = area(&content, "land");
    let over = |from: f64, to: f64| {
        let rect = Rect::new(Pos::new(from, from), Size::new(to - from, to - from));
        Whereabouts::over(&content, land, rect).label(&content)
    };

    assert_eq!(
        over(12.0, 18.0),
        "Mill",
        "a stretch within one region names it"
    );
    assert_eq!(
        over(8.0, 18.0),
        "Hamlet",
        "a stretch reaching past a region names the one holding both"
    );
    assert_eq!(
        over(0.0, 40.0),
        "Land",
        "a stretch no region holds names the area"
    );
}

fn nested() -> Game {
    Game::new()
        .area(
            "land",
            &Map::open(40, 40),
            json!([
                region("vale", None, square(0.0, 30.0)),
                region("hamlet", Some("vale"), square(5.0, 25.0)),
                region("mill", Some("hamlet"), square(10.0, 20.0)),
            ]),
        )
        .area("house", &Map::open(8, 8), json!([]))
        .hero("land", 2.0, 2.0)
        .edit("area", "land", |land| land["name"] = json!("Land"))
        .edit("area", "house", |house| {
            house["name"] = json!("House");
            house["parent"] = json!({ "area": path("area", "land"), "region": "mill" });
        })
}

fn region(key: &str, within: Option<&str>, border: Vec<[f64; 2]>) -> Value {
    let name = format!("{}{}", key[..1].to_uppercase(), &key[1..]);
    let mut region = json!({
        "type": "region",
        "key": key,
        "name": name,
        "border": border.iter().map(|[x, y]| json!({ "x": x, "y": y })).collect::<Vec<_>>(),
    });
    if let Some(within) = within {
        region["within"] = json!(within);
    }
    region
}

fn square(from: f64, to: f64) -> Vec<[f64; 2]> {
    vec![[from, from], [to, from], [to, to], [from, to]]
}

fn area(content: &Content, name: &str) -> engine::systems::area::AreaId {
    content
        .by_path::<AreaDef>(&path("area", name))
        .unwrap_or_else(|| panic!("the area {name}"))
}

fn trail(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

fn refused(game: Game) -> LoadReport {
    match game.try_load() {
        Ok(_) => panic!("loaded"),
        Err(report) => report,
    }
}

fn rules(report: &LoadReport) -> Vec<&str> {
    report
        .errors
        .iter()
        .map(|error| error.problem.rule)
        .collect()
}
