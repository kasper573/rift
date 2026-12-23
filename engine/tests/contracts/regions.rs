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

#[test]
fn the_loader_refuses_regions_that_do_not_make_a_tree_of_borders() {
    let cases: [(&str, Value, &str); 5] = [
        (
            "a name two places share",
            json!([
                region("Vale", None, square(0.0, 30.0)),
                region("Vale", None, square(31.0, 39.0))
            ]),
            "duplicate name",
        ),
        (
            "a region within one the area lacks",
            json!([region("Vale", Some("Nowhere"), square(0.0, 30.0))]),
            "unknown place",
        ),
        (
            "a border that crosses itself",
            json!([region(
                "Vale",
                None,
                vec![[0.0, 0.0], [20.0, 20.0], [20.0, 0.0], [0.0, 20.0]]
            )]),
            "outline crosses itself",
        ),
        (
            "a region that reaches past its parent",
            json!([
                region("Vale", None, square(0.0, 20.0)),
                region("Hamlet", Some("Vale"), square(10.0, 30.0))
            ]),
            "place outside what it lies in",
        ),
        (
            "siblings that overlap",
            json!([
                region("Vale", None, square(0.0, 20.0)),
                region("Dale", None, square(10.0, 30.0))
            ]),
            "places overlap",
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
        region("Vale", None, square(0.0, 30.0)),
        region(
            "Dale",
            None,
            vec![[30.0, 0.0], [39.0, 0.0], [39.0, 30.0], [30.0, 30.0]]
        ),
        region(
            "Hamlet",
            Some("Vale"),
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
            land["inside"] = json!({ "area": path("area", "house") });
        })
        .edit("area", "house", |house| {
            house["inside"] = json!({ "area": path("area", "land") });
        });
    assert!(
        rules(&refused(looped)).contains(&"areas within each other"),
        "areas that lie within each other"
    );
    let unknown = Game::new()
        .area("land", &Map::open(40, 40), json!([]))
        .area("house", &Map::open(8, 8), json!([]))
        .edit("area", "house", |house| {
            house["inside"] = json!({ "area": path("area", "land"), "place": "Nowhere" });
        });
    assert!(
        rules(&refused(unknown)).contains(&"unknown place"),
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
            json!([region("Reach", None, arm_and_tower)]),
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
                    "West",
                    None,
                    vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]]
                ),
                region(
                    "East",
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

/// What a place lies in is the smallest that holds it, where it doesn't say: `none` lays it in the
/// area itself, and a place of several pieces lies in what holds them all.
#[test]
fn a_place_lies_in_the_smallest_place_holding_it_unless_it_says_otherwise() {
    let pieces = vec![square(16.0, 18.0), square(20.0, 24.0)];
    let content = Game::new()
        .area(
            "land",
            &Map::open(40, 40),
            json!([
                region("Vale", None, square(0.0, 30.0)),
                region("Hamlet", None, square(5.0, 15.0)),
                place("Orchards", None, pieces),
                region("Outland", Some("none"), square(31.0, 39.0)),
            ]),
        )
        .hero("land", 2.0, 2.0)
        .edit("area", "land", |land| land["name"] = json!("Land"))
        .load();
    let land = area(&content, "land");
    let trail_at = |x: f64, y: f64| Whereabouts::at(&content, land, Pos::new(x, y)).trail(&content);
    assert_eq!(trail_at(10.0, 10.0), trail(&["Land", "Vale", "Hamlet"]));
    assert_eq!(
        trail_at(22.0, 22.0),
        trail(&["Land", "Vale", "Orchards"]),
        "a place of several pieces lies in what holds them all"
    );
    assert_eq!(trail_at(35.0, 35.0), trail(&["Land", "Outland"]));
}

fn nested() -> Game {
    Game::new()
        .area(
            "land",
            &Map::open(40, 40),
            json!([
                region("Vale", None, square(0.0, 30.0)),
                region("Hamlet", Some("Vale"), square(5.0, 25.0)),
                region("Mill", Some("Hamlet"), square(10.0, 20.0)),
            ]),
        )
        .area("house", &Map::open(8, 8), json!([]))
        .hero("land", 2.0, 2.0)
        .edit("area", "land", |land| land["name"] = json!("Land"))
        .edit("area", "house", |house| {
            house["name"] = json!("House");
            house["inside"] = json!({ "area": path("area", "land"), "place": "Mill" });
        })
}

/// The place `name`, shown by its border, stating what it lies `inside` where it does.
fn region(name: &str, inside: Option<&str>, outline: Vec<[f64; 2]>) -> Value {
    place(name, inside, vec![outline])
}

fn place(name: &str, inside: Option<&str>, outlines: Vec<Vec<[f64; 2]>>) -> Value {
    let points = |outline: &Vec<[f64; 2]>| -> Value {
        let points = outline.iter().map(|[x, y]| json!({ "x": x, "y": y }));
        points.collect()
    };
    let mut place = json!({
        "type": "place",
        "name": name,
        "shows_name": "border",
        "outlines": outlines.iter().map(points).collect::<Vec<_>>(),
    });
    if let Some(inside) = inside {
        place["inside"] = json!(inside);
    }
    place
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
