//! What the world is built of: props, materials, walls, floors, ways, buildings and saved groups,
//! each worked on as any other thing is.

use std::collections::{BTreeMap, BTreeSet};

use bevy::math::Vec3;
use editor::app::Editor;
use editor::findings;
use editor::landing::PagePlace;
use editor::project::{ContentEdit, RowSelection};
use editor::row_form;
use editor::rows;
use editor::tabs::EditorPage;
use editor::views::area::kinds::{Armed, ReadyCard};
use editor::views::area::nodes;
use engine::core::content::{ContentFile, FieldsFile, default_file, fields_file};
use engine::core::math::Pos;
use engine::systems::area::AreaDef;
use engine::systems::area::scene::scene_file;
use serde_json::{Value, json};
use testkit::{Game, Map, chain, path, told};
use ui::egui::{Event, Key, Modifiers, PointerButton, vec2};
use ui::field::FieldState;

use crate::page::{Page, file_of};
use crate::support::{self, Drawn, Frames, Window, area};

/// Each kind, the one of it that stands in the area, and one that could stand in its place.
const KINDS: [(&str, &str, &str); 7] = [
    ("prop", "plank", "door"),
    ("material", "stone", "brick"),
    ("wall", "plain", "rough"),
    ("floor", "slab", "boards"),
    ("way", "lane", "track"),
    ("building", "house", "hut"),
    ("group", "pew", "bench"),
];

fn street() -> Game {
    let at = |x: f64, y: f64| json!({ "x": x, "y": y });
    let house = |stairs: f64| {
        json!({
            "door": path("prop", "door"),
            "walls": [path("wall", "plain"), path("wall", "block")],
            "inner": path("wall", "plain"),
            "floor": path("floor", "slab"),
            "roof": { "shape": "flat", "material": path("material", "stone") },
            "windows": null,
            "stairs": {
                "made_of": path("material", "stone"),
                "rise": 0.2,
                "going": 0.25,
                "width": stairs,
            },
        })
    };
    let way = |width: f64| {
        json!({
            "width": width,
            "terrain": path("terrain", testkit::TURF),
            "steepest": 8.0,
            "shoulder": 1.0,
        })
    };
    let scene = json!([
        { "type": "thing", "prop": path("prop", "plank"), "at": at(2.0, 2.0) },
        { "type": "wall", "wall": path("wall", "plain"), "points": [at(4.0, 2.0), at(8.0, 2.0)] },
        {
            "type": "floor",
            "floor": path("floor", "slab"),
            "outline": [at(10.0, 1.0), at(13.0, 1.0), at(13.0, 4.0), at(10.0, 4.0)],
            "height": 0.2,
        },
        { "type": "way", "way": path("way", "lane"), "points": [at(2.0, 28.0), at(14.0, 28.0)] },
        { "type": "group", "based_on": path("group", "pew"), "at": at(20.0, 4.0) },
    ]);
    let stone = json!({ "tile": 2.0, "drawn_by": { "shader": path("shader", "stone") } });
    let mut game = Game::new()
        .area(support::AREA, &Map::open(32, 32), scene)
        .hero(support::AREA, 1.0, 1.0)
        .engine_rows()
        .whole()
        .shader_on("stone", engine::systems::area::stages::PROP)
        .prop("plank", testkit::box_footprint(1.0, 0.2))
        .edit("prop", "plank", |plank| plank["lasts"] = json!(30.0))
        .prop_of("door", leaf(2.0), opening("shut"))
        .row("material", "stone", stone.clone())
        .row("material", "brick", stone);
    for (name, height) in [("plain", 3.0), ("rough", 2.5)] {
        let wall = json!({ "thick": 0.3, "height": height, "made_of": path("material", "stone") });
        game = game.row("wall", name, wall);
    }
    // What every building starts from takes the first of each kind, which nothing here takes away.
    let block = json!({ "thick": 0.3, "made_of": path("material", "brick") });
    let mut game = game.row("wall", "block", block);
    let slab = json!({ "made_of": path("material", "stone") });
    let boards = json!({ "thick": 0.1, "made_of": path("material", "brick") });
    game = game
        .row("floor", "slab", slab)
        .row("floor", "boards", boards);
    for (name, x) in [("pew", 0.5), ("bench", 1.0)] {
        let children =
            json!([{ "type": "thing", "prop": path("prop", "plank"), "at": at(x, 0.5) }]);
        game = game.group(name, children);
    }
    game.row("way", "lane", way(2.0))
        .row("way", "track", way(3.0))
        .row("building", "house", house(1.0))
        .row("building", "hut", house(1.2))
}

fn bytes_of(editor: &mut Editor) -> BTreeMap<String, Vec<u8>> {
    let files = support::files(editor);
    let held = files.paths().cloned().collect::<Vec<_>>().into_iter();
    held.filter_map(|file| Some((file.clone(), files.get(&file)?.to_vec())))
        .collect()
}

/// The files other than its own that name what is at `path`.
fn naming(files: &BTreeMap<String, Vec<u8>>, path: &str) -> Vec<String> {
    let quoted = format!("\"{path}\"");
    let names = |bytes: &[u8]| String::from_utf8_lossy(bytes).contains(&quoted);
    let named = files.iter().filter(|(_, bytes)| names(bytes));
    let named = named.map(|(file, _)| file.clone());
    named.filter(|file| !file.starts_with(path)).collect()
}

fn laid(editor: &Editor, key: &str) -> Value {
    let mut fields = editor.fields_json(key).expect("it reads");
    fields.as_object_mut().expect("fields").remove("based_on");
    fields
}

#[test]
fn each_kind_is_renamed_copied_based_on_another_and_deleted_with_all_that_names_it() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(street(), &scratch);
    let before = bytes_of(&mut editor);
    let undone = |editor: &mut Editor, what: &str| {
        support::settled(editor);
        editor.undo();
        assert_eq!(bytes_of(editor), before, "{what}: one undo");
        support::settled(editor);
    };
    for (table, name, other) in KINDS {
        let (key, other) = (path(table, name), path(table, other));
        let named = naming(&before, &key);
        let own = before.keys().filter(|file| file.starts_with(&key)).count();

        let moved = rows::rename(&mut editor, &key, "Great one").expect("renamed");
        assert_eq!(moved, path(table, "great_one"));
        support::settled(&mut editor);
        let after = bytes_of(&mut editor);
        assert_eq!(naming(&after, &moved), named, "{table}: all follow it");
        assert_eq!(naming(&after, &key), [] as [String; 0], "{table}");
        support::written_as_the_game_writes_it(&mut editor, &format!("{table} renamed"));
        undone(&mut editor, table);

        let copy = rows::duplicate(&mut editor, &key).expect("a copy");
        support::written_as_the_game_writes_it(&mut editor, &format!("{table} copied"));
        let after = bytes_of(&mut editor);
        let copied = after.keys().filter(|file| file.starts_with(&copy)).count();
        assert_eq!(copied, own, "{table}: every file of it");
        assert_eq!(laid(&editor, &copy), laid(&editor, &key), "{table}");
        undone(&mut editor, table);

        let was = laid(&editor, &key);
        let mut page = Page::of(&mut editor, table, name);
        page.click_on(&mut editor, "Based on —");
        let picker = page.picker.clone().expect("the list is open");
        let row = picker
            .rows
            .iter()
            .find(|row| row.file.as_ref() == Some(&other));
        page.click(&mut editor, row.expect("the other").rect.center());
        assert_eq!(page.file(&mut editor)["based_on"], json!(other), "{table}");
        assert_eq!(laid(&editor, &key), was, "{table}: no value changes");
        support::written_as_the_game_writes_it(&mut editor, &format!("{table} based on another"));
        undone(&mut editor, table);

        let told = support::delete(&mut editor, vec![key.clone()]);
        let after = bytes_of(&mut editor);
        let left = after.keys().find(|file| file.starts_with(&key));
        assert_eq!(left, None, "{table}: {told:?}");
        assert_eq!(naming(&after, &key), [] as [String; 0], "{table}");
        editor.undo();
        assert_eq!(bytes_of(&mut editor), before, "{table}: one undo");
        support::settled(&mut editor);
    }
}

#[test]
fn an_edit_of_each_kind_leaves_its_file_as_the_game_writes_it() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(street(), &scratch);
    for (table, name, pointer, typed) in [
        ("prop", "plank", "/lasts", 40.0),
        ("material", "stone", "/tile", 3.0),
        ("wall", "plain", "/height", 3.5),
        ("floor", "slab", "/thick", 0.4),
        ("way", "lane", "/steepest", 9.0),
        ("building", "house", "/stairs/width", 1.5),
    ] {
        let mut page = Page::of(&mut editor, table, name);
        page.type_in(&mut editor, pointer, &typed.to_string());
        assert_eq!(
            page.file(&mut editor).pointer(pointer),
            Some(&json!(typed)),
            "{table}"
        );
        let file = fields_file(page.key());
        let project = support::settled(&mut editor);
        let bytes = project.files.get(&file).expect("its file").to_vec();
        let written = project.reader().as_written(&file);
        assert_eq!(written, Some(FieldsFile::Holds(bytes)), "{table}");
    }
}

/// A prop of a model and nothing else has no file of fields, and one of no model is that file.
#[test]
fn a_prop_keeps_the_file_of_its_fields_only_while_it_says_any_or_is_nothing_else() {
    let scratch = tempfile::tempdir().expect("scratch");
    let lamp = json!({ "lasts": 30.0 });
    let game = street()
        .prop_of("crate", testkit::glb(&[]), lamp.clone())
        .row("prop", "lamp", lamp);
    let mut editor = support::open(game, &scratch);
    for (name, left) in [("crate", false), ("lamp", true)] {
        let key = path("prop", name);
        let before = bytes_of(&mut editor);
        let mut page = Page::of(&mut editor, "prop", name);
        page.mark(&mut editor, "/lasts");
        let files = support::files(&mut editor);
        assert!(files.index().is_content(&key), "{name} is still there");
        assert_eq!(files.contains(&fields_file(&key)), left, "{name}");
        editor.undo();
        assert_eq!(bytes_of(&mut editor), before, "{name}");
    }
}

#[test]
fn several_of_a_kind_are_edited_as_one() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(street(), &scratch);
    for (table, names, pointer, typed, left) in [
        ("wall", ["plain", "rough"], "/height", "+1", [4.0, 3.5]),
        ("floor", ["slab", "boards"], "/thick", "0.5", [0.5, 0.5]),
        ("way", ["lane", "track"], "/width", "+50%", [3.0, 4.5]),
        ("material", ["stone", "brick"], "/tile", "3", [3.0, 3.0]),
        (
            "building",
            ["house", "hut"],
            "/stairs/width",
            "2",
            [2.0, 2.0],
        ),
    ] {
        let keys = names.map(|name| path(table, name));
        let before = bytes_of(&mut editor);
        let mut page = Page::at(&mut editor, table, keys.to_vec());
        page.type_in(&mut editor, pointer, typed);
        let now = keys.clone().map(|key| {
            let fields = editor.fields_json(&key).expect("it reads");
            fields.pointer(pointer).and_then(Value::as_f64)
        });
        assert_eq!(now, left.map(Some), "{table}");
        support::settled(&mut editor);
        editor.undo();
        assert_eq!(bytes_of(&mut editor), before, "{table}: one undo");
    }

    let props = ["plank", "door"].map(|name| path("prop", name));
    let mut page = Page::at(&mut editor, "prop", props.to_vec());
    page.take_offer(&mut editor, "/lasts");
    let lasts = props.map(|key| file_of(&mut editor, &key)["lasts"].clone());
    assert_eq!(lasts, [json!(30.0), json!(30.0)], "added to all");
}

#[test]
fn the_default_of_each_kind_has_a_page_where_what_only_a_thing_can_say_takes_no_value() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(street(), &scratch);
    for (table, essential) in [
        ("prop", None),
        ("material", None),
        ("wall", Some("/made_of")),
        ("floor", None),
        ("way", Some("/width")),
        ("building", None),
    ] {
        let default = default_file(table);
        let page = Page::at(&mut editor, table, vec![default.clone()]);
        let things = support::files(&mut editor).index().paths_of(table).count();
        assert_eq!(page.thing.starts, Some(things), "{table}");
        if let Some(pointer) = essential {
            let stands = page.field(pointer).stands.state();
            assert!(matches!(stands, FieldState::NotHere { .. }), "{table}");
        }
    }

    let default = default_file("floor");
    let mut page = Page::at(&mut editor, "floor", vec![default]);
    page.type_in(&mut editor, "/thick", "0.7");
    support::settled(&mut editor);
    let slab = editor.fields_json(&path("floor", "slab")).expect("a floor");
    assert_eq!(slab["thick"], json!(0.7), "what it reaches loads with it");
}

#[test]
fn what_a_thing_is_built_of_is_made_from_where_it_is_picked() {
    for (table, name, pointer, kind) in [
        ("item", "cap", "/look", "prop"),
        ("wall", "plain", "/made_of", "material"),
        ("building", "house", "/inner", "wall"),
        ("building", "house", "/floor", "floor"),
        ("building", "house", "/door", "prop"),
    ] {
        let scratch = tempfile::tempdir().expect("scratch");
        let cap = json!({ "category": "material", "look": path("prop", "plank") });
        let mut editor = support::open(street().item("cap", cap), &scratch);
        let before = bytes_of(&mut editor);
        let mut page = Page::of(&mut editor, table, name);
        let held = laid(&editor, page.key());
        let held = held.pointer(pointer).and_then(Value::as_str).expect("one");
        let shown = editor.name_of(held);
        let field = page.field(pointer).rect;
        let mut drawn = page.drawn.0.iter();
        // A field can be called what it names, and says its own name first.
        let picker = drawn.rfind(|(text, at)| *text == shown && field.contains(at.center()));
        let at = picker.expect("what it names shows").1.center();
        page.click(&mut editor, at);
        page.type_text(&mut editor, "Fresh one");
        page.press(&mut editor, Key::Enter, Modifiers::NONE);

        let fresh = path(kind, "fresh_one");
        let file = page.file(&mut editor);
        let told = support::refused(&mut editor);
        assert_eq!(
            file.pointer(pointer),
            Some(&json!(fresh)),
            "{table}: {told:?}"
        );
        assert!(support::files(&mut editor).index().is_content(&fresh));
        editor.undo();
        assert_eq!(bytes_of(&mut editor), before, "{table}: one undo");
    }
}

#[test]
fn what_a_placed_thing_is_of_is_made_from_its_card() {
    for (node, table, field) in [
        ("/0", "prop", "prop"),
        ("/1", "wall", "wall"),
        ("/2", "floor", "floor"),
        ("/3", "way", "way"),
    ] {
        let scratch = tempfile::tempdir().expect("scratch");
        let mut editor = support::open(street(), &scratch);
        let before = bytes_of(&mut editor);
        let scene = format!("{}/scene.json", area());
        let held = support::files(&mut editor).json_owned(&scene);
        let held = held.expect("the scene").pointer(node).cloned();
        let held = held.expect("the node")[field].clone();
        let shown = editor.name_of(held.as_str().expect("a path"));
        editor.open_page(EditorPage::for_row(AreaDef::TABLE, &area()));
        let mut window = Window::new(1600.0);
        window.frame(&mut editor, Vec::new());
        support::shown(&mut editor, &area());
        editor.select_nodes(&area(), vec![node.to_owned()]);
        let drawn = window.frame(&mut editor, Vec::new());
        // The panel's head, the tag on the stage and the readout say the name too: the box
        // that picks it stands rightmost.
        let named = drawn.0.iter().filter(|(text, _)| *text == shown);
        let picker = named
            .map(|(_, rect)| rect.center())
            .max_by(|a, b| a.x.total_cmp(&b.x))
            .expect("what it is of shows");
        window.click_at(&mut editor, picker, PointerButton::Primary);
        let drawn = window.type_text(&mut editor, "Fresh one");
        let line = format!("New {table} “Fresh one”");
        assert!(drawn.any(|text| text == line), "{table}: {drawn:?}");
        window.press(&mut editor, Key::Enter, Modifiers::NONE);

        let fresh = path(table, "fresh_one");
        let nodes = support::files(&mut editor).json_owned(&scene);
        let nodes = nodes.expect("the scene");
        let told = support::refused(&mut editor);
        let named = &nodes.pointer(node).expect("it")[field];
        assert_eq!(*named, json!(fresh), "{told:?}");
        assert!(support::files(&mut editor).index().is_content(&fresh));
        editor.undo();
        assert_eq!(bytes_of(&mut editor), before, "{table}: one undo");

        // The next one to be laid is in no file yet that could name what is made.
        editor.select(RowSelection::default());
        let drawing = &mut editor.views.area.ensure_view(&area()).drawing;
        drawing.arm(Armed::Ready(ReadyCard::Scatter));
        window.frame(&mut editor, Vec::new());
        window.click(&mut editor, "Prop");
        let drawn = window.type_text(&mut editor, "Fresh one");
        assert!(drawn.any(|text| text == "Fresh one"), "{drawn:?}");
        assert!(!drawn.any(|text| text.starts_with("New ")), "{drawn:?}");
    }
}

/// Whatever a placed thing's panel offers to add to it as it stands, the game takes, and it is in
/// sight on the panel once picked: there, or a box waiting for what it is to say.
#[test]
fn whatever_is_added_to_a_placed_thing_is_taken_by_the_game() {
    let scratch = tempfile::tempdir().expect("scratch");
    let at = |x: f64, y: f64| json!({ "x": x, "y": y });
    let game = street()
        .asset("hum.wav", testkit::wav())
        .npc("wolf", 10.0, json!({}))
        .edit_scene(support::AREA, |scene| {
            let more = [
                json!({
                    "type": "building",
                    "building": path("building", "house"),
                    "at": at(14.0, 14.0),
                    "storeys": [{ "rooms": [[[0, 0], [8, 0], [8, 8], [0, 8]]] }],
                }),
                json!({ "type": "life", "who": [{ "what": path("npc", "wolf") }], "at": at(26.0, 10.0) }),
                json!({
                    "type": "place",
                    "script": chain(json!({ "when_entered": {} }), json!([
                        { "wait": { "seconds": 1 } },
                    ])),
                    "outlines": [[at(24.0, 20.0), at(28.0, 20.0), at(28.0, 24.0), at(24.0, 24.0)]],
                }),
            ];
            scene.as_array_mut().expect("a scene").extend(more);
        });
    let mut editor = support::open(game, &scratch);
    editor.open_page(EditorPage::for_row(AreaDef::TABLE, &area()));
    support::shown(&mut editor, &area());
    let mut window = Window::tall();
    let nodes = support::scene(&editor, &area()).len();
    let scene = |editor: &mut Editor| {
        support::files(editor)
            .get(&scene_file(&area()))
            .map(|held| held.to_vec())
    };
    let before = scene(&mut editor);
    let find = "Filter";
    let mut given = BTreeSet::new();
    for (node, nth) in (0..nodes).flat_map(|node| (0..2).map(move |nth| (format!("/{node}"), nth)))
    {
        let opened = |editor: &mut Editor, window: &mut Window| {
            window.press(editor, Key::Escape, Modifiers::NONE);
            editor.select_nodes(&area(), vec![node.clone()]);
            let shut = window.frame(editor, Vec::new());
            let adds = shut
                .0
                .iter()
                .filter(|(text, _)| ["+ Add", "Add"].contains(&text.as_str()));
            let add = adds.map(|(_, at)| at.center()).nth(nth)?;
            let open = window.click_at(editor, add, PointerButton::Primary);
            open.any(|text| text == find).then_some((shut, open))
        };
        let Some((shut, open)) = opened(&mut editor, &mut window) else {
            continue;
        };
        let is_new = |text: &str| text != find && !shut.any(|before| before == text);
        let opened_at = open.0.iter().filter(|(text, _)| is_new(text));
        let left = opened_at
            .map(|(_, at)| at.left())
            .fold(f32::INFINITY, f32::min);
        let titles = open.0.iter().filter(|(_, at)| at.left() < left + 2.0);
        let offered = titles.map(|(text, _)| text);
        for part in offered.filter(|text| *text != find && !shut.any(|before| before == **text)) {
            let part = part.lines().next().unwrap_or_default();
            opened(&mut editor, &mut window);
            window.type_text(&mut editor, part);
            window.press(&mut editor, Key::Enter, Modifiers::NONE);
            // A part that asks which thing it is of takes the first it is offered.
            if scene(&mut editor) == before {
                window.press(&mut editor, Key::Enter, Modifiers::NONE);
            }
            assert_eq!(support::refused(&mut editor), None, "{part} on {node}");
            let told = support::told(&editor);
            assert!(!told.contains("refused"), "{part} on {node}: {told}");
            let stands = window.frame(&mut editor, Vec::new());
            assert!(
                scene(&mut editor) != before || stands.any(|text| text == part),
                "{part} on {node} is there: {stands:?}"
            );
            if scene(&mut editor) != before {
                editor.undo();
                support::settled(&mut editor);
                assert_eq!(scene(&mut editor), before, "{part} on {node}: one undo");
                given.insert(node.clone());
            }
        }
    }
    let given: Vec<&str> = given.iter().map(String::as_str).collect();
    let [thing, way, house, wolf, yard] = ["/0", "/3", "/5", "/6", "/7"];
    assert_eq!(given, [thing, way, house, wolf, yard], "what has adds");
}

/// The street with a prop for each thing a wall can be cut for, and a wall of a prop.
fn street_with_openings() -> Game {
    let shed = json!({
        "door": path("prop", "door"),
        "walls": [path("wall", "plain")],
        "inner": path("wall", "plain"),
        "floor": path("floor", "slab"),
        "roof": { "shape": "flat", "material": path("material", "stone") },
    });
    let mut game = street()
        .row("building", "shed", shed)
        .row(
            "building",
            "lodge",
            json!({ "based_on": path("building", "house") }),
        )
        .row(
            "wall",
            "fence",
            json!({ "thick": 0.3, "made_of": path("prop", "plank") }),
        );
    for (name, tall, passes) in [("arch", 2.0, "open"), ("pane", 1.0, "sight")] {
        game = game.prop_of(name, leaf(tall), opening(passes));
    }
    game
}

/// The model of what is set in a wall, `tall` metres high.
fn leaf(tall: f32) -> Vec<u8> {
    testkit::box_glb(Vec3::new(1.0, tall, 0.1), "wood", [0.5, 0.5, 0.5, 1.0])
}

/// A prop set in a wall that lets through what `passes`.
fn opening(passes: &str) -> Value {
    json!({ "footprint": [], "opening": { "passes": passes } })
}

/// Whether the open list offers what lies at `path`.
fn offers(page: &Page, path: &str) -> bool {
    let picker = page.picker.as_ref().expect("the list is open");
    let mut rows = picker.rows.iter();
    rows.any(|row| row.file.as_deref() == Some(path))
}

#[test]
fn a_building_is_built_part_by_part_of_what_can_be_built_into_it() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(street_with_openings(), &scratch);
    let mut page = Page::of(&mut editor, "building", "house");
    let walls = |page: &Page, editor: &mut Editor| page.file(editor)["walls"].clone();
    let [plain, block, rough] = ["plain", "block", "rough"].map(|name| path("wall", name));

    page.add_to(&mut editor, "/walls");
    assert!(
        !offers(&page, &path("wall", "fence")),
        "it is made of a prop"
    );
    assert!(offers(&page, &rough));
    page.pick(&mut editor, "Rough");
    assert_eq!(walls(&page, &mut editor), json!([plain, block, rough]));

    let first = page
        .thing
        .lists
        .iter()
        .find(|list| list.pointer == "/walls");
    let first = first.expect("the walls").rows[0].rect;
    page.click(&mut editor, first.left_center() + ui::egui::vec2(4.0, 0.0));
    page.press(&mut editor, Key::Enter, Modifiers::NONE);
    page.pick(&mut editor, "Rough");
    let below = json!([plain, rough, block, rough]);
    assert_eq!(walls(&page, &mut editor), below, "below the one at hand");
    support::settled(&mut editor);

    let mut page = Page::of(&mut editor, "building", "house");
    let door = page.field("/door").rect;
    let door = page
        .drawn
        .0
        .iter()
        .rfind(|(text, at)| text == "Door" && door.contains(at.center()));
    page.click(&mut editor, door.expect("its door").1.center());
    let offered = ["plank", "door", "pane"].map(|name| offers(&page, &path("prop", name)));
    assert_eq!(offered, [false, true, true], "as the loader takes them");
    page.pick(&mut editor, "Arch");
    assert_eq!(page.file(&mut editor)["door"], json!(path("prop", "arch")));
    support::settled(&mut editor);

    page.add(&mut editor, "Dressing");
    assert_eq!(support::refused(&mut editor), None);
    assert_eq!(
        page.problems(&mut editor),
        "Needs a prop.",
        "once, however many are based on it"
    );
    page.add_to(&mut editor, "/dressing/0/scatter/props");
    page.pick(&mut editor, "Plank");
    let strewn = &page.file(&mut editor)["dressing"][0]["scatter"]["props"];
    assert_eq!(*strewn, json!([path("prop", "plank")]));
    support::settled(&mut editor);
}

#[test]
fn a_pick_the_game_refuses_says_why_in_sight_where_it_was_made() {
    let scratch = tempfile::tempdir().expect("scratch");
    let placed = json!([{
        "type": "building",
        "building": path("building", "shed"),
        "at": { "x": 4.0, "y": 4.0 },
        "storeys": [{
            "rooms": [[[0, 0], [8, 0], [8, 8], [0, 8]]],
            "openings": [{ "at": [4, 8] }],
        }],
    }]);
    let wide = testkit::box_glb(Vec3::new(8.0, 2.0, 0.4), "wood", [0.5, 0.5, 0.5, 1.0]);
    let game = street_with_openings()
        .prop_of("gate", wide, json!({ "opening": {} }))
        .area("close", &Map::open(24, 24), placed);
    let mut editor = support::open(game, &scratch);
    let tall = Page::of(&mut editor, "building", "shed");
    let foot = tall.field("/door").rect.bottom() + 2.0;
    let window = ui::egui::vec2(1000.0, foot);
    let shed = path("building", "shed");
    let mut page = Page::in_window(&mut editor, "building", vec![shed], window);
    let before = page.file(&mut editor);
    let row = page.field("/door").rect;
    let mut texts = page.drawn.0.iter();
    let door = texts.rfind(|(text, at)| text == "Door" && row.contains(at.center()));
    page.click(&mut editor, door.expect("its door").1.center());
    page.pick(&mut editor, "Gate");
    support::files(&mut editor);
    editor.tell_of_load();
    page.settle(&mut editor);
    page.settle(&mut editor);
    assert_eq!(page.file(&mut editor), before, "nothing is written");
    let mut texts = page.drawn.0.iter();
    let why = texts.find(|(text, _)| text.contains("wider or taller than its wall"));
    let (_, at) = why.unwrap_or_else(|| panic!("no reason in {:?}", page.drawn));
    assert!(
        at.bottom() <= foot,
        "{at:?} lies under the page's edge at {foot}"
    );
}

#[test]
fn an_act_says_what_it_leaves_wrong_with_other_things() {
    let scratch = tempfile::tempdir().expect("scratch");
    let narrow = testkit::box_glb(Vec3::new(1.0, 2.0, 0.4), "wood", [0.5, 0.5, 0.5, 1.0]);
    let game = street_with_openings()
        .prop_of("gap", narrow, json!({ "opening": {} }))
        .edit("building", "shed", |shed| {
            shed["windows"] = json!({ "prop": path("prop", "pane"), "apart": 3.0, "up": 1.0 });
        })
        .row(
            "building",
            "byre",
            json!({ "based_on": path("building", "shed"), "windows": { "up": 1.5 } }),
        )
        .area(
            "close",
            &Map::open(24, 24),
            json!([{
                "type": "building",
                "building": path("building", "hut"),
                "at": { "x": 4.0, "y": 4.0 },
                "storeys": [{
                    "rooms": [
                        [[0, 0], [8, 0], [8, 8], [0, 8]],
                        [[8, 0], [16, 0], [16, 8], [8, 8]],
                    ],
                    "openings": [{ "at": [4, 8] }],
                }],
            }]),
        )
        .prop("rock", json!([]))
        .plays("hero", json!({ "forge": "attack" }))
        .row("work", "forge", json!({ "move": "forge" }))
        .resource("ore", 20);
    let mut editor = support::open(game, &scratch);
    let mut page = Page::of(&mut editor, "building", "shed");
    page.mark(&mut editor, "/windows");
    support::settled(&mut editor);
    editor.tell_of_load();
    let message = editor.messages.newest().expect("told").clone();
    assert_eq!(
        message.text,
        "Byre is based on Shed and now needs a prop for its windows"
    );
    let places = message.places;
    assert_eq!(places[0].file, path("building", "byre"));
    editor.undo();
    let project = support::settled(&mut editor);
    assert_eq!(*project.gaps, [], "undone, nothing lacks anything");

    let hut = path("building", "hut");
    let mut page = Page::of(&mut editor, "building", "hut");
    let row = page.field("/door").rect;
    let mut texts = page.drawn.0.iter();
    let door = texts.rfind(|(text, at)| text == "Door" && row.contains(at.center()));
    page.click(&mut editor, door.expect("its door").1.center());
    page.pick(&mut editor, "Gap");
    support::settled(&mut editor);
    editor.tell_of_load();
    assert_eq!(
        file_of(&mut editor, &hut)["door"],
        json!(path("prop", "gap"))
    );
    let message = editor.messages.newest().expect("told").clone();
    let places = &message.places;
    assert_eq!(places.len(), 1, "{message:?}");
    assert_eq!(
        places[0].file,
        path("area", "close"),
        "a room is shut there"
    );
    let shut = "After this change close has a room no door leads to in Hut";
    assert_eq!(message.text, shut);

    editor.undo();
    support::settled(&mut editor);
    let scene = scene_file(&path("area", "close"));
    let laid = support::files(&mut editor).json_owned(&scene);
    let mut laid = laid.expect("the scene");
    laid[0]["storeys"][0]["openings"][0]["prop"] = json!(path("prop", "gap"));
    let mut edit = ContentEdit::new("Set a door that stands open");
    edit.write(scene, laid.to_string().into_bytes().into());
    assert!(editor.apply(edit));
    support::settled(&mut editor);
    editor.tell_of_load();
    let message = editor.messages.newest().expect("told");
    assert_eq!(message.text, shut, "of the very scene the act was made in");
    let (problems, warnings) = [findings::problems, findings::warnings]
        .map(|found| found(&mut editor).len())
        .into();
    assert_eq!(
        (problems, warnings),
        (0, 1),
        "the game can be played with it"
    );

    let mut told_of = |file: String, act: &dyn Fn(&mut Value)| {
        editor.undo();
        support::settled(&mut editor);
        let mut json = support::files(&mut editor)
            .json_owned(&file)
            .expect("it reads");
        act(&mut json);
        let mut edit = ContentEdit::new("Change it");
        edit.write(file, json.to_string().into_bytes().into());
        assert!(editor.apply(edit));
        support::settled(&mut editor);
        editor.tell_of_load();
        editor.messages.newest().map(|told| told.text.clone())
    };
    let harvested = told_of(fields_file(&path("prop", "rock")), &|rock| {
        rock["harvest"] = json!({
            "name": "Rock", "holds": 1, "work": "forge", "takes": 1.0,
            "drops": [{ "item": path("item", "ore"), "count": 2 }],
        });
    });
    assert_eq!(
        harvested, None,
        "what is merely unused needs nobody at once"
    );
    let unseen = told_of(scene_file(&path("area", "close")), &|scene| {
        scene.as_array_mut().expect("a scene").push(json!({
            "type": "place",
            "name": "Cellar door",
            "outlines": [testkit::box_border([20.0, 20.0, 1.0, 1.0])],
            "script": chain(json!({ "when_entered": { "who": "characters" } }), json!([{ "send_to": {
                "to": { "area": path("area", "close"), "x": 2.0, "y": 2.0 },
                "who": told("visitor"),
            } }])),
        }));
    });
    assert_eq!(
        unseen.as_deref(),
        Some("After this change players can't see Cellar door"),
        "what is worth a look about a warp"
    );
}

#[test]
fn a_click_on_a_part_of_a_building_in_its_picture_opens_its_row() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(street_with_openings(), &scratch);
    let house = path("building", "house");
    let mut frames = support::Frames::new(ui::egui::vec2(800.0, 600.0));
    let mut show = |editor: &mut Editor, events| {
        frames.run(events, |ui| {
            row_form::preview::show(editor, ui, "building", &house);
        });
    };
    support::settle(&mut editor, |editor| show(editor, Vec::new()));
    for events in support::click(ui::egui::pos2(400.0, 240.0)) {
        show(&mut editor, events);
    }
    let place = editor.form.landing.place().expect("a row opened");
    assert_eq!(place.file, fields_file(&house));
    assert_eq!(place.pointer, "/walls/1", "its upper storey faces the view");

    let mut page = Page::of(&mut editor, "building", "house");
    for part in ["/walls/1", "/inner", "/floor", "/door", "/roof"] {
        let place = PagePlace {
            file: fields_file(&house),
            pointer: part.to_owned(),
        };
        editor.open_at(&place, false);
        page.settle(&mut editor);
        let (_, shown) = editor.form.landing.marked().expect("a row opened");
        assert!(shown.is_some(), "the page shows its {part}");
    }
}

#[test]
fn a_part_of_a_building_begins_as_something_it_can_be() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(street_with_openings(), &scratch);
    let mut page = Page::of(&mut editor, "building", "shed");
    for part in ["Windows", "Stairs", "Posts"] {
        page.add(&mut editor, part);
        assert_eq!(support::refused(&mut editor), None, "{part}");
        let begun = &page.file(&mut editor)[part.to_lowercase()];
        assert!(begun.is_object(), "{part}: {begun}");
    }
    let windows = &page.file(&mut editor)["windows"]["prop"];
    assert_eq!(*windows, json!(path("prop", "pane")));
}

/// What only a slab has under it is not offered for a floor that is the ground levelled,
/// which slopes back to the ground around it.
#[test]
fn a_floor_and_a_roof_are_offered_only_what_they_can_have() {
    let scratch = tempfile::tempdir().expect("scratch");
    let quay = json!({ "made_of": path("terrain", testkit::TURF) });
    let flat = json!({
        "based_on": path("building", "hut"),
        "roof": { "shape": "flat", "height": null, "span": null },
    });
    let game = (street_with_openings().row("floor", "quay", quay))
        .edit("building", "hut", |hut| {
            hut["roof"]["shape"] = json!("gable");
            hut["roof"]["height"] = json!(2.0);
            hut["roof"]["span"] = json!(6.0);
        })
        .row("building", "shed", flat);
    let mut editor = support::open(game, &scratch);
    let mut page = Page::of(&mut editor, "floor", "quay");
    page.click_on(&mut editor, "+ Add");
    for part in ["Ground under it", "Posts"] {
        let offered = page.drawn.any(|text| text.starts_with(part));
        assert!(!offered, "{part}: {:?}", page.drawn);
    }
    page.pick(&mut editor, "Slope back to the ground");
    assert_eq!(support::refused(&mut editor), None);
    assert_eq!(page.file(&mut editor)["skirt"], json!(2.0));
    support::settled(&mut editor);

    let needs_a_ridge = "Only a gable roof has a ridge to span under";
    let mut page = Page::of(&mut editor, "building", "house");
    page.click_on(&mut editor, "+ Add");
    let offered = page.drawn.any(|text| text.ends_with("Span"));
    assert!(!offered, "never stated: {:?}", page.drawn);
    let page = Page::of(&mut editor, "building", "shed");
    let barred = page.drawn.any(|text| text == needs_a_ridge);
    assert!(barred, "taken off its kind's: {:?}", page.drawn);
}

#[test]
fn an_effect_of_a_prop_is_picked_and_its_colour_begins_as_the_effects() {
    let scratch = tempfile::tempdir().expect("scratch");
    let flame = json!({
        "lasts": 1.0,
        "params": { "tint": [255, 128, 0] },
        "layers": [{
            "type": "light",
            "color": { "color": "tint" },
            "intensity": { "keys": [[0.0, 1.0], [1.0, 0.0]] },
            "radius": 4.0,
        }],
    });
    let game = street().vfx("bats").row("effect", "flame", flame);
    let mut editor = support::open(game, &scratch);
    let mut page = Page::of(&mut editor, "prop", "plank");
    let before = page.file(&mut editor);
    page.add(&mut editor, "Effects");
    assert!(page.picker.is_some(), "it asks which");
    assert_eq!(page.file(&mut editor), before);
    page.pick(&mut editor, "Flame");
    support::settled(&mut editor);
    page.settle(&mut editor);
    let played = &page.file(&mut editor)["effects"][0]["play"];
    assert_eq!(*played, json!({ "effect": path("effect", "flame") }));

    let tint = "/effects/0/play/params/tint";
    assert!(page.drawn.rect("#ff8000").is_some(), "the effect's");
    assert!(page.field(tint).mark.is_none(), "nothing to take back");
    page.type_over(&mut editor, "#ff8000", "#0000ff");
    support::settled(&mut editor);
    page.settle(&mut editor);
    let played = &page.file(&mut editor)["effects"][0]["play"];
    assert_eq!(played["params"], json!({ "tint": [0, 0, 255] }));
    page.mark(&mut editor, tint);
    let played = &page.file(&mut editor)["effects"][0]["play"];
    assert_eq!(played["params"], Value::Null, "back to the effect's");
}

#[test]
fn a_new_building_is_a_whole_house() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(street_with_openings(), &scratch);
    let made = rows::new_file(&mut editor, "building", "Cottage").expect("made");
    support::settled(&mut editor);
    let cottage = laid(&editor, &made);
    assert_eq!(cottage["windows"]["prop"], json!(path("prop", "pane")));
    let house = laid(&editor, &path("building", "house"));
    assert_eq!(
        cottage["stairs"], house["stairs"],
        "as the game's others climb"
    );
}

#[test]
fn a_new_thing_shows_while_the_game_is_read_and_one_that_lacks_something_says_what() {
    let scratch = tempfile::tempdir().expect("scratch");
    let blessed = json!({ "name": "Blessed", "icon": "icons/halo.png", "kind": "buff" });
    let game = street_with_openings()
        .asset("icons/halo.png", testkit::png(8, 8))
        .status("blessed", blessed);
    let mut editor = support::open(game, &scratch);
    let beside = |editor: &mut Editor, table: &str, key: &str| {
        let mut frames = support::Frames::new(ui::egui::vec2(800.0, 600.0));
        support::settle(editor, |editor| {
            frames.run(Vec::new(), |ui| {
                row_form::preview::show(editor, ui, table, key)
            })
        })
    };
    let stands = |drawn: &support::Drawn| drawn.any(|text| text == "Loading the ground…");

    let plank = fields_file(&path("prop", "plank"));
    let mut lasting = file_of(&mut editor, &path("prop", "plank"));
    lasting["lasts"] = json!(12.0);
    let mut edit = ContentEdit::new("Last less");
    edit.write(plank, lasting.to_string().into_bytes().into());
    assert!(editor.apply(edit));
    let mut made = Vec::new();
    for table in ["building", "floor"] {
        let thing = rows::new_file(&mut editor, table, "Trial").expect("made");
        let drawn = beside(&mut editor, table, &thing);
        assert!(
            drawn.any(|text| text.ends_with('…')) && !stands(&drawn),
            "{table}: dark, naming what is waited on, until the game holds it: {drawn:?}"
        );
        support::followed(&mut editor);
        let drawn = beside(&mut editor, table, &thing);
        assert!(stands(&drawn), "{table}: {drawn:?}");
        made.push((table, thing));
    }
    let project = editor.project.as_mut().expect("a project");
    assert!(project.loading(), "the game isn't read with them yet");
    support::come(&project.work.clone(), "the load", || {
        project.poll().then_some(())
    });
    assert!(project.loading(), "what was read is from before them");
    for (table, thing) in &made {
        let drawn = beside(&mut editor, table, thing);
        assert!(stands(&drawn), "{table} stays: {drawn:?}");
    }

    let haste = path("status_effect", "haste");
    let mut edit = ContentEdit::new("New haste");
    let fields = json!({ "name": "Haste", "icon": "icons/halo.png", "kind": "buff" });
    edit.write(fields_file(&haste), fields.to_string().into_bytes().into());
    assert!(editor.apply(edit));
    support::followed(&mut editor);
    let drawn = beside(&mut editor, "status_effect", &haste);
    let shown = drawn.any(|text| text == "Players will read");
    assert!(shown, "one that starts from no default: {drawn:?}");

    let guard = rows::new_file(&mut editor, "npc", "Guard").expect("made");
    let wall = rows::new_file(&mut editor, "wall", "Trial").expect("made");
    support::followed(&mut editor);
    for (table, thing, said) in [
        ("npc", &guard, "Needs a look."),
        (
            "wall",
            &wall,
            "Needs something to be made of and a thickness.",
        ),
    ] {
        let drawn = beside(&mut editor, table, thing);
        assert!(
            drawn.any(|text| text.starts_with(said)),
            "{table}: {drawn:?}"
        );
    }
}

/// The brush names what holds the ground under it, also between an edit and the picture made of it.
#[test]
fn a_brush_names_what_holds_the_ground_whatever_was_edited_since() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(street(), &scratch);
    editor
        .views
        .area
        .ensure_view(&area())
        .drawing
        .arm(Armed::Shape);
    let mut frames = Frames::new(vec2(1400.0, 900.0));
    let lane = Pos::new(8.0, 28.0);
    let stage = support::stage_told(&mut frames, &mut editor, &area(), vec![lane], Vec::new());
    let at = stage.spots[0].expect("the lane shows on the stage");
    let over = || vec![Event::PointerMoved(at)];
    let said = |drawn: Drawn| {
        let mut texts = drawn.0.into_iter().map(|(text, _)| text);
        texts.find(|text| text.contains("holds this ground"))
    };
    support::area_frames(&mut frames, &mut editor, &area(), over());
    let before = said(support::area_frames(
        &mut frames,
        &mut editor,
        &area(),
        over(),
    ));
    assert!(before.is_some(), "the lane holds its ground");

    let removed = nodes::change_scene(&mut editor, &area(), |scene| {
        nodes::SceneTree::new(scene).remove(&["/0".to_owned()]);
        Some("Take the plank away".to_owned())
    });
    assert!(removed, "{}", support::told(&editor));
    let drawn = frames.run(over(), |ui| {
        support::scene_beside_stage(&mut editor, ui, &area());
    });
    assert_eq!(said(drawn), before);
}
