//! What the world is built of: props, materials, walls, floors, ways, buildings and saved groups,
//! each worked on as any other thing is.

use std::collections::BTreeMap;

use editor::app::Editor;
use editor::project::RowSelection;
use editor::rows;
use editor::tabs::EditorPage;
use engine::core::content::{ContentFile, FieldsFile, default_file, fields_file};
use engine::systems::area::AreaDef;
use serde_json::{Value, json};
use testkit::{Game, Map, path};
use ui::egui::{Key, Modifiers, PointerButton};
use ui::field::FieldState;

use crate::page::{Page, file_of};
use crate::support::{self, Window, area};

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
        .prop("door", json!([]))
        .edit("prop", "door", |door| {
            door["opening"] = json!({ "passes": "shut" })
        })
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

        let told = support::delete(&mut editor, vec![key.clone()]).text;
        let after = bytes_of(&mut editor);
        let left = after.keys().find(|file| file.starts_with(&key));
        assert_eq!(left, None, "{table}: {told}");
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
        editor.selection = RowSelection::parts(AreaDef::TABLE, &area(), vec![node.to_owned()]);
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
    }
}
