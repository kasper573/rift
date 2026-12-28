use engine::core::content::{Content, ErrorPlace, LoadReport};
use engine::core::math::{Pos, Rect, Size};
use engine::core::units::{Degrees, Meters};
use engine::systems::area::{self, AreaDef, AreaId, LaidModule};
use serde_json::{Value, json};
use testkit::{Game, path};

use crate::following::{InHand, loaded};
use crate::support::game;

/// The scene an area comes to holds exactly its things in the order they are written: an ordinary
/// group dissolves, and a copy of a saved group brings what its file holds, copies in it and all.
#[test]
fn a_scene_comes_to_exactly_its_things_in_order_groups_dissolved_and_copies_laid_out() {
    let content = placing(
        with_rock()
            .group("tree", json!([rock_at_x(0.0)]))
            .group("grove", json!([rock_at_x(0.0), copy("tree", 2.0, 1.0)])),
        json!([copy("grove", 6.0, 4.0), copy("tree", 2.0, 2.0)]),
    )
    .load();
    let placed = area::placed(&content, start(&content));
    let parts: Vec<(&str, usize, Pos<Meters>)> = placed
        .iter()
        .map(|part| {
            let copies = part.chain.len();
            (&**placed.origin_of(part), copies, prop_at(&part.module).0)
        })
        .collect();
    assert_eq!(
        parts,
        [
            ("/1", 1, Pos::new(6.0, 4.0)),
            ("/1", 2, Pos::new(8.0, 5.0)),
            ("/2", 1, Pos::new(2.0, 2.0)),
        ]
    );

    let content = placing(
        with_rock(),
        json!([
            { "type": "group", "name": "Rocks", "children": [
                rock_at_x(4.0),
                { "type": "group", "name": "More", "children": [rock_at_x(5.0)] },
            ] },
            rock_at_x(6.0),
        ]),
    )
    .load();
    let placed = area::placed(&content, start(&content));
    let order: Vec<(f64, &str)> = placed
        .iter()
        .map(|part| (prop_at(&part.module).0.x, &**placed.origin_of(part)))
        .collect();
    assert_eq!(
        order,
        [
            (4.0, "/1/children/0"),
            (5.0, "/1/children/1/children/0"),
            (6.0, "/2")
        ]
    );
}

/// A load that has an earlier one's lays by themselves, and holds to their rules, only the saved groups an
/// edit reaches: the one it is of, and those that hold a copy of it.
#[test]
fn a_load_lays_again_the_saved_groups_an_edit_reaches_alone() {
    let game = |others: usize, x: f32| {
        let game = with_rock()
            .engine_rows()
            .group("tree", json!([rock_at_x(x)]))
            .group("grove", json!([rock_at_x(0.0), copy("tree", 2.0, 1.0)]));
        let game = (0..others).fold(game, |game, nth| {
            game.group(&format!("other{nth}"), json!([rock_at_x(0.0)]))
        });
        placing(game, json!([copy("grove", 6.0, 4.0)])).folder()
    };
    for others in [2, 20] {
        let before = loaded(&game(others, 0.0), None).expect("the game loads");
        let after = loaded(&game(others, 1.0), Some(&InHand::opened(&before)));
        let after = after.expect("the game loads after the edit");
        let laid = area::work_since(&after, &before, &[]);
        let laid: Vec<(usize, usize)> = laid.values().map(|work| (work.made, work.nodes)).collect();
        assert_eq!(laid, [(2, others + 2); 3]);
    }
}

/// A copy turns what it brings about its foot, by any angle.
#[test]
fn a_copy_turns_all_it_brings_about_its_foot() {
    let turned = |turn: f32| {
        let content = placing(
            with_rock().group(
                "camp",
                json!([
                    { "type": "thing", "prop": path("prop", "rock"), "at": { "x": 2.0, "y": 1.0 }, "turn": 30.0 },
                    { "type": "place", "safe": true, "outlines": [testkit::box_border([1.0, 0.0, 2.0, 1.0])] },
                    { "type": "life", "who": [{ "what": path("npc", "wren") }], "at": { "x": 1.0, "y": 0.0 }, "facing": 350.0 },
                    { "type": "thing", "name": "chest", "use": { "title": "Chest" }, "at": { "x": 3.0, "y": 2.0 }, "turn": 10.0 },
                ]),
            ),
            json!([turned_copy("camp", 4.0, 4.0, turn)]),
        )
        .npc("wren", 10.0, json!({}))
        .load();
        let placed = area::placed(&content, start(&content));
        let (at, yaw) = prop_at(&placed[0].module);
        let safe = match &placed[1].module {
            LaidModule::Safe(ground) => ground.bounds,
            _ => panic!("not safe ground"),
        };
        let home = match &placed[2].module {
            LaidModule::Resident(resident) => (resident.at, resident.facing),
            _ => panic!("not a resident"),
        };
        let chest = match &placed[3].module {
            LaidModule::Object(object) => (object.shape.center(), object.yaw),
            _ => panic!("not an object"),
        };
        (at, yaw, safe, home, chest)
    };
    assert_eq!(
        turned(0.0),
        (
            Pos::new(6.0, 5.0),
            Degrees(30.0),
            Rect::new(Pos::new(5.0, 4.0), Size::new(2.0, 1.0)),
            (Pos::new(5.0, 4.0), Degrees(350.0)),
            (Pos::new(7.0, 6.0), Degrees(10.0)),
        )
    );
    assert_eq!(
        turned(90.0),
        (
            Pos::new(3.0, 6.0),
            Degrees(120.0),
            Rect::new(Pos::new(3.0, 5.0), Size::new(1.0, 2.0)),
            (Pos::new(4.0, 5.0), Degrees(80.0)),
            (Pos::new(2.0, 7.0), Degrees(100.0)),
        )
    );
    assert_eq!(
        turned(180.0),
        (
            Pos::new(2.0, 3.0),
            Degrees(210.0),
            Rect::new(Pos::new(1.0, 3.0), Size::new(2.0, 1.0)),
            (Pos::new(3.0, 4.0), Degrees(170.0)),
            (Pos::new(1.0, 2.0), Degrees(190.0)),
        )
    );

    let aslant = |children: Value| {
        placing(
            with_rock().group("bank", children),
            json!([turned_copy("bank", 6.0, 4.0, 45.0)]),
        )
    };
    let content = aslant(json!([
        rock_at_x(2.0),
        {
            "type": "place",
            "outlines": [testkit::box_border([0.0, 0.0, 2.0, 2.0])],
            "fog": { "sight": 40.0, "depth": 4.0, "edge": 1.0 },
        },
    ]))
    .load();
    let placed = area::placed(&content, start(&content));
    let (at, yaw) = prop_at(&placed[0].module);
    let aside = 2.0 * std::f64::consts::FRAC_1_SQRT_2;
    assert!(
        (at - Pos::new(6.0 + aside, 4.0 + aside)).length() < 1e-6 && yaw == Degrees(45.0),
        "a rock two metres off is turned half a quarter about the foot: {at:?}, {yaw:?}"
    );
    let LaidModule::Fog(bank) = &placed[1].module else {
        panic!("not fog");
    };
    let (below, beside) = (Pos::new(6.0, 4.0 + aside), Pos::new(6.0 + aside, 4.5));
    assert!(
        bank.over.holds(below) && !bank.over.holds(beside),
        "the fog lies in its box turned as the copy is"
    );
}

/// A copy holds what differs from its file by the names of the things in it, and follows the file
/// in all else: a field, a thing left out, an ordinary group with all in it, and what a copy
/// inside it says of its own.
#[test]
fn a_copy_holds_what_differs_and_follows_its_file_in_the_rest() {
    let content = placing(
        with_rock()
            .prop_of("lamp", testkit::glb(&[]), json!({ "light": light(10.0) }))
            .group(
                "well",
                json!([
                    { "type": "thing", "name": "bucket", "prop": path("prop", "rock"), "at": { "x": 1.0, "y": 0.0 } },
                    { "type": "thing", "name": "sign", "prop": path("prop", "rock"), "at": { "x": 0.0, "y": 1.0 },
                      "use": { "title": "Well", "verb": "read" } },
                    { "type": "group", "name": "lights", "children": [
                        { "type": "thing", "name": "lamp", "prop": path("prop", "lamp"), "at": { "x": 0.0, "y": 0.0 } },
                    ] },
                ]),
            )
            .group("square", json!([named(copy("well", 2.0, 0.0), "inner")])),
        json!([
            copy("well", 2.0, 2.0),
            with_own(copy("well", 5.0, 2.0), json!({
                "bucket": null,
                "sign": { "use": { "title": "Dry well" }, "turn": 20.0 },
                "lamp": { "light": null },
            })),
            with_own(copy("well", 7.0, 2.0), json!({ "lights": null, "bucket": { "at": { "x": 1.5, "y": 0.0 } } })),
            with_own(copy("square", 6.0, 4.0), json!({
                "inner": { "own": { "sign": { "use": { "title": "Fountain" } }, "bucket": null, "lights": null } },
            })),
        ]),
    )
    .load();
    let laid = |node: &str| -> Vec<(Pos<Meters>, Option<String>, bool)> {
        let placed = area::placed(&content, start(&content));
        placed
            .iter()
            .filter(|part| **placed.origin_of(part) == *node)
            .map(|part| match &part.module {
                LaidModule::Prop(prop) => (prop.at, None, part.light.is_some()),
                LaidModule::Object(object) => (
                    object.shape.center(),
                    object.title().map(str::to_owned),
                    part.light.is_some(),
                ),
                other => panic!("{}", serde_json::to_value(other).expect("json")),
            })
            .collect()
    };
    let titled = |x: f64, y: f64, title: &str| (Pos::new(x, y), Some(title.to_owned()), false);
    assert_eq!(
        laid("/1"),
        [
            (Pos::new(3.0, 2.0), None, false),
            titled(2.0, 3.0, "Well"),
            (Pos::new(2.0, 2.0), None, true),
        ],
        "one that says nothing is as its file"
    );
    assert_eq!(
        laid("/2"),
        [
            titled(5.0, 3.0, "Dry well"),
            (Pos::new(5.0, 2.0), None, false),
        ],
        "a thing left out is gone, a title of its own is read over it, and a light taken off is out"
    );
    assert_eq!(
        laid("/3"),
        [(Pos::new(8.5, 2.0), None, false), titled(7.0, 3.0, "Well"),],
        "a group left out takes all in it along, and a place of its own is in the file's metres"
    );
    assert_eq!(
        laid("/4"),
        [titled(8.0, 5.0, "Fountain")],
        "a copy inside is differed from through its own"
    );

    let verb = area::objects(area::placed(&content, start(&content)))
        .filter_map(|(_, object)| object.used.as_ref())
        .find(|used| used.title.as_deref() == Some("Dry well"))
        .map(|used| serde_json::to_value(used.verb).expect("a word"));
    assert_eq!(
        verb,
        Some(json!("read")),
        "and follows its file in the rest"
    );
}

/// What a floor and a building of a saved group say of heights counts from the ground under the
/// copy's foot, so a terrace stands right wherever its copy is laid.
#[test]
fn a_terrace_in_a_copy_stands_as_high_over_the_ground_there_as_its_file_says() {
    let sloping = |column: u32, _: u32| Meters(f64::from(column) * 0.1);
    let size = engine::core::ground::GroundSize {
        width: 32,
        height: 32,
    };
    let heights = engine::core::ground::Heightfield::from_fn(size, testkit::HEIGHTS, sloping);
    let corner = |x: f64, y: f64| json!({ "x": x, "y": y });
    let content = game()
        .area(
            "hill",
            &testkit::Map::open(32, 32),
            json!([copy("terrace", 8.0, 16.0), copy("terrace", 24.0, 16.0)]),
        )
        .ground("hill", &heights)
        .row("floor", "turf", json!({}))
        .group(
            "terrace",
            json!([{
                "type": "floor", "floor": path("floor", "turf"), "height": 0.5,
                "outline": [corner(-2.0, -2.0), corner(2.0, -2.0), corner(2.0, 2.0), corner(-2.0, 2.0)],
            }]),
        )
        .load();
    let hill = content
        .by_path::<AreaDef>(&path("area", "hill"))
        .expect("the hill");
    let laid = area::load(&content, hill);
    for foot in [Pos::new(8.0, 16.0), Pos::new(24.0, 16.0)] {
        let ground = heights.whole(testkit::off()).height_at(foot).0;
        let stands = laid.heights.whole(testkit::off()).height_at(foot).0;
        assert!(
            (stands - ground - 0.5).abs() < 0.01,
            "half a metre over the {ground} m of ground at {foot:?}: {stands}"
        );
    }
}

/// What a copy or a group's file can't hold is told where it is written, in words that name what
/// is there.
#[test]
fn what_a_copy_or_a_groups_file_cannot_hold_is_refused_where_it_is_written() {
    let scene = |pointer: &str| ("start.area/scene.json".to_owned(), pointer.to_owned());
    let file = |pointer: &str| ("tree.group.json".to_owned(), pointer.to_owned());
    let trees = |nodes: Value| {
        placing(
            with_rock().group(
                "tree",
                json!([named(rock_at_x(0.0), "trunk"), rock_at_x(1.0)]),
            ),
            nodes,
        )
    };
    let owning = |own: Value| trees(json!([with_own(copy("tree", 2.0, 2.0), own)]));
    let holding = |children: Value| with_rock().group("tree", children);
    let mut footless = copy("tree", 2.0, 2.0);
    footless.as_object_mut().expect("a node").remove("at");
    let mut stuffed = copy("tree", 2.0, 2.0);
    stuffed["children"] = json!([rock_at_x(1.0)]);
    let folder =
        json!({ "type": "group", "at": { "x": 1.0, "y": 1.0 }, "children": [rock_at_x(1.0)] });
    for (case, game, rule, at) in [
        (
            "a part past the edge",
            trees(json!([copy("tree", 12.0, 3.0)])),
            "outside the terrain",
            scene("/1"),
        ),
        (
            "a copy with no place",
            trees(json!([footless])),
            "missing field",
            scene("/1"),
        ),
        (
            "things beside the file's",
            trees(json!([stuffed])),
            "wrong type",
            scene("/1/children"),
        ),
        (
            "a place for an ordinary group",
            trees(json!([folder])),
            "wrong type",
            scene("/1/at"),
        ),
        (
            "a name the file has not",
            owning(json!({ "trnk": null })),
            "no such thing",
            scene("/1/own/trnk"),
        ),
        (
            "another kind",
            owning(json!({ "trunk": { "type": "wall" } })),
            "another kind",
            scene("/1/own/trunk/type"),
        ),
        (
            "a field its kind has not",
            owning(json!({ "trunk": { "trun": 3.0 } })),
            "unknown field",
            scene("/1/own/trunk/trun"),
        ),
        (
            "a value that breaks a rule of its kind",
            owning(json!({ "trunk": { "scale": 90.0 } })),
            "out of range",
            scene("/1/own/trunk/scale"),
        ),
        (
            "two things of one name",
            holding(json!([
                named(rock_at_x(0.0), "trunk"),
                named(rock_at_x(1.0), "Trunk")
            ])),
            "duplicate name",
            file("/children/1/name"),
        ),
        (
            "a file laid by no area",
            holding(json!([{ "type": "thing", "at": { "x": 0.0, "y": 0.0 } }])),
            "needed",
            file("/children/0/prop"),
        ),
    ] {
        let report = game
            .try_load()
            .err()
            .unwrap_or_else(|| panic!("{case} is refused"));
        let told: Vec<(&str, (String, String))> = report
            .errors
            .iter()
            .map(|error| (error.problem.rule, place(error)))
            .collect();
        assert!(
            told.contains(&(rule, at.clone())),
            "{case}: {rule} at {at:?}\n{report}"
        );
    }

    let mut bad = rock_at_x(0.0);
    bad["prop"] = json!("nowhere.prop");
    let report = placing(
        with_rock().group("bad", json!([bad])),
        json!([copy("bad", 2.0, 2.0)]),
    );
    assert_eq!(
        told(report, "missing file"),
        [("bad.group.json".to_owned(), "/children/0/prop".to_owned())],
        "what a file says wrong is told once, at the file"
    );
}

#[test]
fn copies_lie_in_one_another_up_to_eight_deep_and_never_in_themselves() {
    let nest = |top: usize| {
        let game = (top..=area::group::MAX_DEPTH).fold(with_rock(), |game, depth| {
            let inside = if depth == area::group::MAX_DEPTH {
                rock_at_x(0.0)
            } else {
                copy(&format!("level{}", depth + 1), 0.0, 0.0)
            };
            game.group(&format!("level{depth}"), json!([inside]))
        });
        placing(game, json!([copy(&format!("level{top}"), 2.0, 2.0)]))
    };
    let content = nest(1).load();
    assert_eq!(area::placed(&content, start(&content)).len(), 1);
    let report = nest(0).try_load().err().expect("refused");
    assert!(rules(&report).contains(&"nested too deep"), "{report}");
    assert!(
        !rules(&report).contains(&"a group that holds itself"),
        "{report}"
    );

    let looped = placing(
        with_rock()
            .group("camp", json!([copy("well", 1.0, 0.0)]))
            .group("well", json!([rock_at_x(0.0), copy("camp", 1.0, 0.0)])),
        json!([copy("camp", 2.0, 2.0)]),
    );
    let report = looped.try_load().err().expect("refused");
    assert!(
        rules(&report).contains(&"a group that holds itself"),
        "{report}"
    );
}

fn with_rock() -> Game {
    game().prop("rock", json!([]))
}

fn light(brightness: f64) -> Value {
    json!({ "color": [255, 220, 160], "brightness": brightness, "radius": 4.0, "height": 1.0 })
}

fn rock_at_x(x: f32) -> Value {
    json!({ "type": "thing", "prop": path("prop", "rock"), "at": { "x": x, "y": 0.0 } })
}

fn copy(group: &str, x: f32, y: f32) -> Value {
    json!({ "type": "group", "based_on": path("group", group), "at": { "x": x, "y": y } })
}

fn turned_copy(group: &str, x: f32, y: f32, turn: f32) -> Value {
    let mut node = copy(group, x, y);
    node["turn"] = json!(turn);
    node
}

fn with_own(mut copy: Value, own: Value) -> Value {
    copy["own"] = own;
    copy
}

fn named(mut node: Value, name: &str) -> Value {
    node["name"] = json!(name);
    node
}

/// The start area with `nodes` in its scene after an empty group, so every node's pointer starts
/// at one.
fn placing(game: Game, nodes: Value) -> Game {
    game.edit_scene("start", |scene| {
        let mut nodes = nodes.as_array().expect("nodes").clone();
        nodes.insert(0, json!({ "type": "group", "name": "Ground" }));
        *scene = Value::Array(nodes);
    })
}

fn start(content: &Content) -> AreaId {
    content
        .by_path::<AreaDef>(&path("area", "start"))
        .expect("start")
}

/// Where `game` is refused by `rule`: the file and the pointer in it.
fn told(game: Game, rule: &str) -> Vec<(String, String)> {
    let report = game.try_load().err().expect("refused");
    let errors = report.errors.iter();
    errors
        .filter(|error| error.problem.rule == rule)
        .map(place)
        .collect()
}

fn place(error: &engine::core::content::LoadError) -> (String, String) {
    let pointer = match &error.at {
        ErrorPlace::Json { pointer, .. } => pointer.clone(),
        _ => String::new(),
    };
    (error.file.clone(), pointer)
}

fn rules(report: &LoadReport) -> Vec<&str> {
    let errors = report.errors.iter();
    errors.map(|error| error.problem.rule).collect()
}

fn prop_at(module: &LaidModule) -> (Pos<Meters>, Degrees) {
    match module {
        LaidModule::Prop(prop) => (prop.at, prop.yaw),
        other => panic!("not a prop: {}", serde_json::to_value(other).expect("json")),
    }
}
