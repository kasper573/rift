//! Where a thing appears, as its page says it: what gives, sells, teaches, places or names it, and
//! what puts it in one more thing from there.

use std::collections::BTreeMap;

use bevy::math::Vec3;
use editor::app::Editor;
use editor::landing::PagePlace;
use editor::shown::{ShownAppearance, ShownAppears};
use editor::tabs::{EditorPage, page_in_front};
use engine::core::content::{RULES_FILE, default_file};
use engine::core::ground::{GroundSize, LiquidSurface};
use engine::core::units::Meters;
use serde_json::{Value, json};
use testkit::{Game, Map, POND, TURF, path, said};
use ui::egui::Pos2;

use crate::page::{TallPage, file_of};
use crate::support;

/// The experience the valley's one class reaches its second level at.
pub const SECOND_LEVEL: u32 = 10;

/// A valley where a wolf drops its pelt, a smith sells and works it, asks for more of it and is
/// taught by it.
pub fn valley() -> Game {
    let named = |name: &str| {
        let name = name.to_owned();
        move |row: &mut Value| row["name"] = json!(name)
    };
    let loot = |rows: Value| json!([{ "type": "loot", "xp": 0, "items": rows }]);
    let based = |name: &str| json!({ "based_on": path("npc", "wolf"), "name": name });
    let mut barrow = based("Barrow Wolf");
    barrow["modules"] = loot(json!([{ "item": path("item", "fang") }]));
    let skill = |name: &str| json!({ "name": name, "icon": "icons/skill.png", "points": [1] });
    let mut scorch = skill("Scorch");
    scorch["target"] = json!("enemy");
    scorch["scripts"] = json!([{ "script": path("script", "scorches") }]);
    let status =
        |name: &str, kind: &str| json!({ "name": name, "icon": "icons/skill.png", "kind": kind });
    let mut blessed = status("Blessed", "buff");
    blessed["scripts"] = json!([{ "script": path("script", "blesses") }]);
    let talks = json!([{ "type": "script", "script": path("script", "smith_talk") }]);
    let shop = |name: &str, sells: Value| json!({ "mark": testkit::mark("sign"), "buys_back": 12, "name": name, "sells": sells });
    let recipe = json!({
        "key": "cap", "makes": [{ "item": path("item", "cap") }],
        "from": [{ "item": path("item", "pelt"), "count": 3 }], "takes": 1.0,
    });
    let vein = json!({
        "name": "Vein", "holds": 1, "work": "forge", "takes": 1.0,
        "drops": [{ "item": path("item", "ore"), "count": 2 }],
    });
    support::game()
        .asset("icons/skill.png", testkit::png(16, 16))
        .mark("sign")
        .plays("hero", json!({ "forge": "attack" }))
        .row("work", "forge", json!({ "move": "forge" }))
        .resource("pelt", 20)
        .edit("item", "pelt", named("Pelt"))
        .resource("fang", 20)
        .edit("item", "fang", named("Fang"))
        .resource("ore", 20)
        .edit("item", "ore", named("Ore"))
        .resource("cap", 20)
        .edit("item", "cap", named("Cap"))
        .equipment("blade", json!({ "name": "Blade", "skills": [path("skill", "scorch")] }))
        .equipment("club", json!({ "name": "Club" }))
        .item(
            "salve",
            json!({
                "name": "Salve", "category": "material", "stack": 5,
                "scripts": [{ "script": path("script", "soothes") }],
            }),
        )
        .item(
            "scroll",
            json!({ "name": "Scroll", "category": "material", "stack": 5, "casts": path("skill", "scorch") }),
        )
        .prop_of("vein", testkit::glb(&[]), json!({ "harvest": vein }))
        .prop("rock", json!([]))
        .npc(
            "wolf",
            8.0,
            loot(json!([{ "item": path("item", "pelt"), "chance": 3.0 }])),
        )
        .edit("npc", "wolf", named("Wolf"))
        .edit("npc", "wolf", |wolf| {
            wolf["skills"] = json!([{ "skill": path("skill", "scorch"), "rank": 1 }]);
        })
        .row("npc", "dire_wolf", based("Dire Wolf"))
        .row("npc", "barrow_wolf", barrow)
        .npc("smith", 8.0, talks)
        .edit("npc", "smith", named("Smith"))
        .script(
            "smith_talk",
            "npc",
            json!({
                "interacted": { "type": "on", "event": "interacted", "verb": "talk", "reach": 2.0, "next": "hello" },
                "hello": said("Bring me pelts.", "offer"),
                "offer": { "type": "offer_quest", "quest": path("quest", "hunt"), "accepted": "hand" },
                "hand": { "type": "turn_in", "quest": path("quest", "hunt"), "done": "shop" },
                "shop": { "type": "open_shop", "shop": path("shop", "furs"), "closed": "stall" },
                "stall": { "type": "open_shop", "shop": path("shop", "stall"), "closed": "craft" },
                "craft": {
                    "type": "open_crafting", "title": "Furs",
                    "from": [{ "type": "book", "book": path("recipe_book", "furs") }],
                },
            }),
        )
        .row(
            "shop",
            "furs",
            shop("Furs", json!([{ "item": path("item", "pelt"), "price": [{ "item": path("item", "ore"), "count": 6 }] }])),
        )
        .row("shop", "stall", shop("Stall", json!([{ "item": path("item", "ore"), "price": [] }])))
        .row(
            "recipe_book",
            "furs",
            json!({ "mark": testkit::mark("sign"), "work": "forge", "recipes": [recipe] }),
        )
        .quest(
            "hunt",
            json!({ "title": "The Hunt", "blurb": "Thin them out.", "modules": [
                { "type": "defeat", "npc": path("npc", "wolf"), "count": 2 },
                { "type": "hand_over", "text": "Well done." },
                { "type": "reward", "items": [{ "item": path("item", "cap") }] },
            ] }),
        )
        .row("skill", "guard", skill("Guard"))
        .row("skill", "brace", skill("Brace"))
        .row("skill", "scorch", scorch)
        .script(
            "scorches",
            "skill",
            json!({
                "used": { "type": "on", "event": "used", "next": "burn" },
                "burn": {
                    "type": "apply_status", "who": { "type": "skill_targets" },
                    "effect": path("status_effect", "burning"),
                },
            }),
        )
        .status("burning", status("Burning", "debuff"))
        .status("blessed", blessed)
        .script(
            "blesses",
            "status_effect",
            json!({ "begins": { "type": "on", "event": "activated", "next": "keeps" },
                    "keeps": { "type": "ward", "category": "debuff" } }),
        )
        .script(
            "soothes",
            "item",
            json!({ "used": { "type": "on", "event": "used", "next": "cools" },
                    "cools": { "type": "remove_status", "category": "debuff" } }),
        )
        .edit("class", "hero", |hero| {
            hero["xp"] = json!([0, SECOND_LEVEL]);
            hero["skill_points"] = json!([1, 1]);
            hero["tree"] = json!([
                { "key": "guard", "skill": path("skill", "guard"), "at": [0.0, -0.428571] },
                { "key": "brace", "skill": path("skill", "brace"), "at": [0.0, 0.285714],
                  "after": [{ "skill": path("skill", "guard"), "rank": 1 }] },
            ]);
        })
        .edit_scene(support::AREA, |scene| {
            let lives = |name: &str, x: f64| json!({ "type": "life", "who": [{ "what": path("npc", name) }], "at": { "x": x, "y": 3.0 } });
            scene.as_array_mut().expect("a scene").extend([
                lives("wolf", 5.0),
                lives("smith", 3.0),
                json!({ "type": "life", "who": [{ "what": path("prop", "vein") }], "at": { "x": 6.0, "y": 6.0 } }),
            ]);
        })
}

/// Props of one material, more than fit beside each other on a page.
const PLANKS: [&str; 16] = [
    "plank_a", "plank_b", "plank_c", "plank_d", "plank_e", "plank_f", "plank_g", "plank_h",
    "plank_i", "plank_j", "plank_k", "plank_l", "plank_m", "plank_n", "plank_o", "plank_p",
];

/// The valley with a moor beside it, which has a pond and copies of a saved group, and what is seen,
/// heard and built of. A heath has the ground of the moor it is based on, and a fen that of any area that
/// names none.
fn moor() -> Game {
    let size = GroundSize {
        width: 24,
        height: 12,
    };
    let pond = LiquidSurface::from_fn(size, testkit::HEIGHTS, |_, _| Meters(0.5));
    let lives = |what: String, on: String| {
        json!({
            "type": "life", "who": [{ "what": what }],
            "lives_on": [on], "per_square_km": 9000.0,
        })
    };
    let pew = |x: f64| json!({ "type": "group", "based_on": path("group", "pew"), "at": { "x": x, "y": 3.0 } });
    let scene = json!([
        pew(4.0),
        pew(9.0),
        lives(path("npc", "bat"), path("terrain", TURF)),
        lives(path("prop", "reeds"), path("liquid", POND)),
    ]);
    let plank = testkit::box_glb(Vec3::ONE, "wood", [1.0; 4]);
    let planked = PLANKS.iter().fold(valley(), |game, name| {
        let of_stone = json!({ "materials": { "wood": path("material", "stone") } });
        game.prop_of(name, plank.clone(), of_stone)
    });
    planked
        .terrains()
        .npc("bat", 8.0, json!([]))
        .prop_of(
            "reeds",
            testkit::glb(&[]),
            json!({ "harvest": {
                "name": "Reeds", "holds": 1, "work": "forge", "takes": 1.0,
                "drops": [{ "item": path("item", "ore") }],
            } }),
        )
        .shader_on("stone", engine::systems::area::stages::PROP)
        .row(
            "material",
            "stone",
            json!({ "tile": 2.0, "drawn_by": { "shader": path("shader", "stone") } }),
        )
        .row(
            "wall",
            "plain",
            json!({ "thick": 0.3, "height": 3.0, "made_of": path("material", "stone") }),
        )
        .row(
            "way",
            "lane",
            json!({ "width": 2.0, "terrain": path("terrain", TURF), "steepest": 8.0, "shoulder": 1.0 }),
        )
        .group(
            "pew",
            json!([{ "type": "thing", "prop": path("prop", PLANKS[0]), "at": { "x": 0.5, "y": 0.5 } }]),
        )
        .area("moor", &Map::open(24, 12), scene)
        .liquid("moor", &pond)
        .area("heath", &Map::open(24, 12), json!([]))
        .edit("area", "heath", |heath| {
            heath["based_on"] = json!(path("area", "moor"));
            heath.as_object_mut().expect("fields").remove("terrains");
        })
        .row(
            "terrain",
            "clay",
            json!({ "color": [150, 90, 60, 255], "footstep": path("sound", testkit::STEP) }),
        )
        .edit_default("area", |area| {
            area["terrains"] = json!({ "0": path("terrain", "clay") });
            area["weather"] = json!(path("weather", "calm"));
        })
        .weather("calm", json!({}))
        .area("fen", &Map::open(24, 12), json!([]))
        .edit("area", "fen", |fen| {
            let fen = fen.as_object_mut().expect("fields");
            fen.remove("terrains");
            fen.remove("weather");
        })
        .row("liquid", "ice", testkit::still_liquid())
        .edit("liquid", POND, |pond| {
            pond["freezes"] = json!({ "below": 0.0, "into": path("liquid", "ice") });
        })
        .vfx("sparks")
        .edit("body", "hero", |hero| {
            hero["effects"] = json!([{ "effect": path("effect", "sparks") }]);
        })
        .edit("script", "soothes", |script| {
            script["nodes"]["cools"]["next"] = json!("show");
            script["nodes"]["show"] = json!({ "type": "vfx", "effect": path("effect", "sparks") });
        })
        .vfx("unseen")
}

#[test]
fn a_page_says_where_its_thing_appears_under_its_kinds_headings() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(moor(), &scratch);
    let planks = PLANKS.map(|name| format!("Plank {}: ", &name[name.len() - 1..]));
    for (table, name, headings) in [
        (
            "item",
            "pelt",
            vec![
                ("Held by", vec!["Held by nobody yet"]),
                ("Dropped by", vec!["Wolf: 3 % · about 1 in 33"]),
                ("Sold by", vec!["Furs: for 6 Ore"]),
                ("Made in", vec!["Made in nothing yet"]),
                ("Won in", vec!["Won in nothing yet"]),
                ("Harvested from", vec!["Harvested from nothing yet"]),
            ],
        ),
        (
            "item",
            "cap",
            vec![
                ("Held by", vec!["Held by nobody yet"]),
                ("Dropped by", vec!["Dropped by nobody yet"]),
                ("Sold by", vec!["Sold by nobody yet"]),
                ("Made in", vec!["Furs: from 3 Pelt"]),
                ("Won in", vec!["The Hunt: "]),
                ("Harvested from", vec!["Harvested from nothing yet"]),
            ],
        ),
        (
            "skill",
            "brace",
            vec![
                ("Taught by", vec!["Hero: after Guard"]),
                ("Used by", vec!["No creature yet"]),
                ("Cast by", vec!["No item casts it yet"]),
            ],
        ),
        (
            "skill",
            "scorch",
            vec![
                ("Taught by", vec!["Blade: while it is worn or held"]),
                (
                    "Used by",
                    vec![
                        "Barrow Wolf: at rank 1",
                        "Dire Wolf: at rank 1",
                        "Wolf: at rank 1",
                    ],
                ),
                ("Cast by", vec!["Scroll: "]),
            ],
        ),
        (
            "status_effect",
            "burning",
            vec![
                ("Given by", vec!["Scorch: "]),
                ("Taken off by", vec!["Salve: with any debuff"]),
                ("Kept off by", vec!["Blessed: with any debuff"]),
            ],
        ),
        ("shop", "furs", vec![("Opened by", vec!["Smith: "])]),
        (
            "recipe_book",
            "furs",
            vec![
                ("Opened by", vec!["Smith: "]),
                ("Mastered by", vec!["No skill masters its recipes"]),
            ],
        ),
        (
            "quest",
            "hunt",
            vec![
                ("Offered by", vec!["Smith: "]),
                ("Handed in to", vec!["Smith: "]),
            ],
        ),
        (
            "npc",
            "wolf",
            vec![
                ("Lives in", vec!["start: "]),
                ("Wanted by", vec!["The Hunt: 2 of them"]),
            ],
        ),
        (
            "prop",
            "vein",
            vec![
                ("Stands in", vec!["start: "]),
                ("Grows on", vec!["No terrain grows it"]),
                ("In saved groups", vec!["In no saved group"]),
                ("The look of", vec!["No item looks like it"]),
                ("Built with", vec!["Nothing is built with it"]),
            ],
        ),
        ("class", "hero", vec![]),
        (
            "terrain",
            TURF,
            vec![
                (
                    "Painted in",
                    vec!["character_select: ", "heath: ", "moor: ", "start: "],
                ),
                ("Lives on it", vec!["bat: in moor"]),
                ("Laid by", vec!["Lane: "]),
            ],
        ),
        (
            "terrain",
            "clay",
            vec![
                ("Painted in", vec!["fen: "]),
                ("Lives on it", vec!["Nothing lives on it alone"]),
                ("Laid by", vec!["No way or floor lays it"]),
            ],
        ),
        (
            "liquid",
            POND,
            vec![
                ("Lies in", vec!["heath: ", "moor: "]),
                ("Frozen from", vec!["No liquid freezes into it"]),
                ("Lives on it", vec!["Reeds: in moor"]),
            ],
        ),
        (
            "liquid",
            "ice",
            vec![
                ("Lies in", vec!["Lies nowhere yet"]),
                ("Frozen from", vec!["Pond: "]),
                ("Lives on it", vec!["Nothing lives on it alone"]),
            ],
        ),
        ("weather", "moor", vec![("The weather of", vec!["moor: "])]),
        ("weather", "calm", vec![("The weather of", vec!["fen: "])]),
        (
            "material",
            "stone",
            vec![
                ("On props", planks.iter().map(String::as_str).collect()),
                ("Built of it", vec!["Plain: "]),
            ],
        ),
        (
            "prop",
            PLANKS[0],
            vec![
                ("Stands in", vec!["Stands nowhere yet"]),
                ("Grows on", vec!["No terrain grows it"]),
                ("In saved groups", vec!["Pew: "]),
                ("The look of", vec!["No item looks like it"]),
                ("Built with", vec!["Nothing is built with it"]),
            ],
        ),
        ("group", "pew", vec![("Copies of it", vec!["moor: × 2"])]),
        (
            "effect",
            "sparks",
            vec![
                ("Items", vec!["Salve: by its script"]),
                ("Bodies", vec!["Hero: "]),
            ],
        ),
        (
            "effect",
            "unseen",
            vec![("Anywhere", vec!["Nothing plays it yet"])],
        ),
        ("sound", POND, vec![("The world", vec!["Ice: ", "Pond: "])]),
    ] {
        let page = TallPage::of(&mut editor, EditorPage::for_row(table, &path(table, name)));
        let said: Vec<_> = page.thing.appears.iter().map(told).collect();
        let headings: Vec<(String, Vec<String>)> = headings
            .into_iter()
            .map(|(title, rows)| {
                (
                    title.to_owned(),
                    rows.into_iter().map(str::to_owned).collect(),
                )
            })
            .collect();
        assert_eq!(said, headings, "{name}");
        let mut rows = page.thing.appears.iter().flat_map(|group| &group.rows);
        assert!(
            rows.all(|row| row.rect.is_positive()),
            "{name}: in the page"
        );
    }
    let every = default_file("item");
    let mut page = TallPage::of(&mut editor, EditorPage::for_row("item", &every));
    assert!(page.thing.appears.is_empty(), "no thing is every item");
    let pew = PagePlace {
        file: path("group", "pew"),
        pointer: String::new(),
    };
    editor.open_at(&pew, false);
    page.settle(&mut editor);
    let copies = group(&page, "Copies of it");
    assert_eq!(copies.rows.len(), 1, "as the search opens a thing whole");
}

#[test]
fn a_name_where_a_thing_appears_opens_what_it_names() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(valley(), &scratch);
    for (table, name, title, opens) in [
        ("item", "pelt", "Dropped by", path("npc", "wolf")),
        ("skill", "brace", "Taught by", path("class", "hero")),
        ("quest", "hunt", "Offered by", path("npc", "smith")),
        ("npc", "wolf", "Lives in", support::area()),
    ] {
        let mut page = TallPage::of(&mut editor, EditorPage::for_row(table, &path(table, name)));
        let at = group(&page, title).rows[0].rect.center();
        page.click(&mut editor, at);
        let front = page_in_front(&editor).and_then(|page| page.file());
        assert_eq!(front, Some(opens), "{title} of {name}");
    }
}

/// Each add of the page of a thing writes what it is put in, as that thing's own page would, and
/// one step takes it back.
#[test]
fn an_add_writes_the_other_thing_and_is_taken_back_in_one_step() {
    for (table, name, add, picked, other, pointer, holds) in [
        (
            "item",
            "pelt",
            "from a creature…",
            vec!["Smith"],
            path("npc", "smith"),
            "/modules/1",
            json!({ "type": "loot", "items": [{ "item": path("item", "pelt") }] }),
        ),
        (
            "item",
            "pelt",
            "in a shop…",
            vec!["Stall"],
            path("shop", "stall"),
            "/sells/1",
            json!({ "item": path("item", "pelt"), "price": [] }),
        ),
        (
            "item",
            "fang",
            "in a recipe book…",
            vec!["Furs", "Ore"],
            path("recipe_book", "furs"),
            "/recipes/1/from",
            json!([{ "item": path("item", "ore") }]),
        ),
        (
            "item",
            "pelt",
            "in a quest…",
            vec!["The Hunt"],
            path("quest", "hunt"),
            "/modules/2/items/1",
            json!({ "item": path("item", "pelt") }),
        ),
        (
            "item",
            "pelt",
            "from a prop…",
            vec!["Vein"],
            path("prop", "vein"),
            "/harvest/drops/1",
            json!({ "item": path("item", "pelt") }),
        ),
        (
            "skill",
            "scorch",
            "in a class…",
            vec!["Hero"],
            path("class", "hero"),
            "/tree/2/skill",
            json!(path("skill", "scorch")),
        ),
        (
            "skill",
            "scorch",
            "by an item or a category…",
            vec!["Club"],
            path("item", "club"),
            "/skills",
            json!([path("skill", "scorch")]),
        ),
        (
            "skill",
            "guard",
            "by a creature…",
            vec!["Smith"],
            path("npc", "smith"),
            "/skills",
            json!([{ "skill": path("skill", "guard") }]),
        ),
    ] {
        let scratch = tempfile::tempdir().expect("scratch");
        let mut editor = support::open(valley(), &scratch);
        let before = bytes(&mut editor);
        let mut page = TallPage::of(&mut editor, EditorPage::for_row(table, &path(table, name)));
        let at = adds(&page, add);
        page.click(&mut editor, at);
        pick(&mut page, &mut editor, picked[0]);
        if let Some(from) = picked.get(1) {
            let at = page.drawn.at("Choose an item");
            page.click(&mut editor, at);
            pick(&mut page, &mut editor, from);
        }

        let file = file_of(&mut editor, &other);
        assert_eq!(
            file.pointer(pointer),
            Some(&holds),
            "{add} {name}: {file:#}"
        );
        assert!(support::written_as_the_game_writes_it(&mut editor, add) > 0);
        let put = page.thing.appears.iter().flat_map(|group| &group.rows);
        let open: Vec<_> = put.filter(|row| row.open.is_some()).collect();
        assert_eq!(open.len(), 1, "{add}: the row put there stays open");
        assert_eq!(open[0].path, other);

        editor.undo();
        assert_eq!(bytes(&mut editor), before, "{add}: one step");
        page.settle(&mut editor);
        let mut rows = page.thing.appears.iter().flat_map(|group| &group.rows);
        assert!(rows.all(|row| row.open.is_none()), "{add}");
    }
}

/// A category is a row of the rules, so it is written there.
#[test]
fn a_skill_is_taught_by_every_item_of_a_category() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(valley(), &scratch);
    let guard = path("skill", "guard");
    let mut page = TallPage::of(&mut editor, EditorPage::for_row("skill", &guard));
    let at = adds(&page, "by an item or a category…");
    page.click(&mut editor, at);
    pick(&mut page, &mut editor, testkit::GEAR);
    let rules = file_of(&mut editor, RULES_FILE);
    let gear = rules["categories"]
        .as_array()
        .and_then(|rows| rows.iter().find(|row| row["skills"] == json!([guard])));
    assert!(gear.is_some(), "{rules:#}");
    assert!(support::written_as_the_game_writes_it(&mut editor, "teach") > 0);
}

/// The row put in another thing keeps what it is changed to while its page is left, says who
/// else has the list it is in, and is taken out where it was put.
#[test]
fn a_row_put_in_another_thing_stays_open_to_be_changed_and_taken_out() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(valley(), &scratch);
    let (fang, wolf) = (path("item", "fang"), path("npc", "wolf"));
    let of_fang = EditorPage::for_row("item", &fang);
    let mut page = TallPage::of(&mut editor, of_fang.clone());
    let at = adds(&page, "from a creature…");
    page.click(&mut editor, at);
    pick(&mut page, &mut editor, "Wolf");
    assert!(
        page.drawn
            .any(|text| text == "also by Dire Wolf, which has Wolf's list"),
        "{:?}",
        page.drawn
    );

    let (whole, at) = row_of(&page, &wolf)
        .open
        .clone()
        .and_then(|open| open.chance)
        .expect("a chance");
    assert_eq!(whole, 100.0);
    page.type_at(&mut editor, at.center(), "3");
    let loot = |editor: &mut Editor| file_of(editor, &wolf)["modules"][0]["items"].clone();
    let pelt = json!({ "item": path("item", "pelt"), "chance": 3.0 });
    assert_eq!(
        loot(&mut editor),
        json!([pelt, { "item": fang, "chance": 3.0 }])
    );
    assert!(
        page.drawn.any(|text| text == "about 1 in 33"),
        "{:?}",
        page.drawn
    );
    assert_eq!(row_of(&page, &wolf).note, "1 of it · about 1 in 33");

    let opens = row_of(&page, &wolf).rect.center();
    page.click(&mut editor, opens);
    assert_eq!(
        page_in_front(&editor).and_then(|page| page.file()),
        Some(wolf.clone())
    );
    editor.go_back();
    page.settle(&mut editor);
    let open = row_of(&page, &wolf).open.clone().expect("still open");
    page.click(&mut editor, open.remove.center());
    assert_eq!(loot(&mut editor), json!([pelt]));
    let mut rows = group(&page, "Dropped by").rows.iter();
    assert!(rows.all(|row| row.path != wolf));
}

fn told(group: &ShownAppears) -> (String, Vec<String>) {
    let rows = group
        .rows
        .iter()
        .map(|row| format!("{}: {}", row.name, row.note));
    (
        group.title.clone(),
        rows.chain(group.none.clone()).collect(),
    )
}

fn group<'p>(page: &'p TallPage, title: &str) -> &'p ShownAppears {
    let mut groups = page.thing.appears.iter();
    let group = groups.find(|group| group.title == title);
    group.unwrap_or_else(|| panic!("{title} in {:?}", page.drawn))
}

fn row_of<'p>(page: &'p TallPage, other: &str) -> &'p ShownAppearance {
    let mut rows = page.thing.appears.iter().flat_map(|group| &group.rows);
    let row = rows.find(|row| row.path == other);
    row.unwrap_or_else(|| panic!("{other} in {:?}", page.drawn))
}

fn adds(page: &TallPage, says: &str) -> Pos2 {
    let mut adds = page.thing.appears.iter().flat_map(|group| &group.adds);
    let add = adds.find(|(add, _)| *add == says);
    let (_, rect) = add.unwrap_or_else(|| panic!("{says} in {:?}", page.drawn));
    rect.center()
}

/// Presses the thing called `name` in the list the page has open.
fn pick(page: &mut TallPage, editor: &mut Editor, name: &str) {
    let picker = page.picker.as_ref().expect("a list to pick from");
    let row = picker.rows.iter().find(|row| row.name == name);
    let row = row.unwrap_or_else(|| panic!("{name} in {:?}", page.drawn));
    assert_eq!(row.refused, None, "{name}");
    let at = row.rect.center();
    page.click(editor, at);
}

fn bytes(editor: &mut Editor) -> BTreeMap<String, Vec<u8>> {
    let files = support::files(editor);
    let paths = files.paths();
    paths
        .filter_map(|file| Some((file.clone(), files.get(file)?.to_vec())))
        .collect()
}
