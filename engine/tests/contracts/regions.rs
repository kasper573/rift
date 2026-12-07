use engine::core::content::{Content, LoadReport};
use engine::core::math::Pos;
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
