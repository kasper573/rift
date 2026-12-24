use editor::app::Editor;
use editor::project::RowSelection;
use editor::views::area::scene_tree;
use engine::core::content::ContentFile;
use engine::core::math::Rgb;
use engine::systems::area::{AreaDef, AreaModule};
use serde_json::json;
use testkit::{Map, path};
use ui::egui::{self, Key, Modifiers};

use crate::support::{self, Frames, area};

#[test]
fn the_panel_of_what_is_selected_calls_its_fields_by_the_designers_words() {
    let waiting = json!({
        "waits": true,
        "rounds": [{ "who": [{ "what": path("npc", "wolf") }], "count": 1 }],
    });
    let scene = json!([
        {
            "type": "thing",
            "at": { "x": 2.0, "y": 2.0 },
            "turn": 90.0,
            "lift": 0.5,
            "use": { "title": "Bell", "verb": "read" }
        },
        { "type": "life", "who": [{ "what": path("npc", "wolf") }], "at": { "x": 4.0, "y": 4.0 } },
        {
            "type": "place",
            "name": "quay",
            "shows_name": "border",
            "safe": true,
            "outlines": [testkit::box_border([1.0, 1.0, 3.0, 3.0])]
        },
        {
            "type": "place",
            "does": [{ "when_started": { "do": [{ "wake": { "life": "pack" } }] } }]
        },
        { "type": "life", "name": "pack", "waves": waiting.clone() },
        { "type": "life", "name": "strays", "waves": waiting }
    ]);
    let game =
        support::game()
            .npc("wolf", 10.0, json!({}))
            .area(support::AREA, &Map::open(8, 8), scene);
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut editor = support::open(game, &scratch);
    let mut frames = Frames::new(egui::vec2(1600.0, 1600.0));
    support::area_frames(&mut frames, &mut editor, &area(), Vec::new());

    let cases: [(&str, &[&str], &[&str]); 5] = [
        (
            "/0",
            &["Facing", "Size", "Height off the floor", "Can be used"],
            &["Turn", "Scale", "Lift", "Use", "Prop", "Storey"],
        ),
        (
            "/1",
            &[
                "One, here",
                "In this outline",
                "Everywhere in the area",
                "Comes back after",
                "Facing",
            ],
            &["Respawn", "More", "Count", "At", "Outline"],
        ),
        (
            "/2",
            &["Name", "Shown as", "a border", "Safe ground"],
            &["Shows name", "Safe", "More", "Outlines"],
        ),
        ("/4", &["Woken by"], &["Nothing wakes this yet"]),
        ("/5", &["Nothing wakes this yet"], &["Woken by"]),
    ];
    for (node, words, never) in cases {
        editor.selection = RowSelection::parts(AreaDef::TABLE, &area(), vec![node.to_owned()]);
        support::area_frames(&mut frames, &mut editor, &area(), Vec::new());
        let drawn = support::area_frames(&mut frames, &mut editor, &area(), Vec::new());
        for word in words {
            assert!(drawn.rect(word).is_some(), "{node} says {word}: {drawn:?}");
        }
        for word in never {
            assert!(
                drawn.rect(word).is_none(),
                "{node} never says {word}: {drawn:?}"
            );
        }
    }
}

/// What is added to a thing whose kind has none of it is whole at once: the game takes it as it
/// stands, and nothing on the panel says the kind has it. A condition is none until one
/// is typed on its line, so the thing stays where it is.
#[test]
fn what_a_kind_has_none_of_is_whole_when_added_and_a_condition_waits_until_it_is_typed() {
    let scene =
        json!([{ "type": "thing", "prop": path("prop", "crate"), "at": { "x": 4.0, "y": 4.0 } }]);
    let game = support::game()
        .prop("crate", testkit::box_footprint(1.0, 1.0))
        .area(support::AREA, &Map::open(8, 8), scene);
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut editor = support::open(game, &scratch);
    let mut frames = Frames::new(egui::vec2(1600.0, 1600.0));
    editor.selection = RowSelection::parts(AreaDef::TABLE, &area(), vec!["/0".to_owned()]);
    let mut frame = |editor: &mut Editor, events: Vec<egui::Event>| {
        support::area_frames(&mut frames, editor, &area(), events)
    };
    let add = |frame: &mut dyn FnMut(&mut Editor, Vec<egui::Event>) -> support::Drawn,
               editor: &mut Editor,
               part: &str| {
        frame(editor, Vec::new());
        let opener = frame(editor, Vec::new()).nth("Add", 0);
        for events in support::click(opener) {
            frame(editor, events);
        }
        frame(editor, vec![egui::Event::Text(part.to_owned())]);
        let offered = frame(editor, Vec::new()).choice(part);
        for events in support::click(offered) {
            frame(editor, events);
        }
        frame(editor, Vec::new())
    };
    let thing = |editor: &Editor| match support::scene(editor, &area())[0].as_module() {
        Some(AreaModule::Thing(thing)) => thing.clone(),
        _ => panic!("the scene holds the one thing"),
    };

    let drawn = add(&mut frame, &mut editor, "Only there when");
    let line = drawn.rect("always there");
    let line = line.unwrap_or_else(|| panic!("a line that says what holds without one: {drawn:?}"));
    assert!(
        thing(&editor).when.is_none(),
        "nothing is written of it yet"
    );
    for events in support::click(line.center()) {
        frame(&mut editor, events);
    }
    frame(
        &mut editor,
        vec![egui::Event::Text("level(me) >= 2".to_owned())],
    );
    frame(&mut editor, support::key(Key::Enter, Modifiers::NONE));
    let written = serde_json::to_value(thing(&editor).when).ok();
    let level = json!({ "type": "level" });
    let typed = json!({ "type": ">=", "a": level, "b": 2 });
    assert_eq!(written, Some(typed), "what was typed is written");

    for part in ["Light", "Can be used"] {
        let drawn = add(&mut frame, &mut editor, part);
        assert_eq!(support::refused(&mut editor), None, "{part}");
        let project = support::settled(&mut editor);
        assert!(project.gaps.is_empty(), "{part} lacks {:?}", project.gaps);
        assert!(
            !drawn.any(|text| text.starts_with("as its kind")),
            "{part}: its kind has none: {drawn:?}"
        );
    }
    let laid = thing(&editor);
    assert!(laid.used.is_some());
    let content = support::settled(&mut editor).content.clone();
    let light = laid.light(&content.expect("the game loads"));
    let color = light.expect("the light reads").map(|light| light.color);
    assert_eq!(color, Some(Rgb::WHITE), "it lights what it falls on");
}

/// What stands in an area goes by the name players read wherever the page names it: on its row,
/// and in the step that takes it away.
#[test]
fn what_is_placed_goes_by_the_name_players_read_on_its_row_and_in_its_step() {
    let scene = json!([
        { "type": "life", "who": [{ "what": path("npc", "wolf") }], "at": { "x": 4.0, "y": 4.0 } }
    ]);
    let game = support::game()
        .npc("wolf", 10.0, json!({}))
        .edit("npc", "wolf", |wolf| wolf["name"] = json!("Grey stalker"))
        .area(support::AREA, &Map::open(8, 8), scene);
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut editor = support::open(game, &scratch);
    let mut frames = Frames::new(egui::vec2(1600.0, 1600.0));
    support::area_frames(&mut frames, &mut editor, &area(), Vec::new());
    let drawn = support::area_frames(&mut frames, &mut editor, &area(), Vec::new());
    assert!(drawn.rect("Grey stalker").is_some(), "its row: {drawn:?}");

    let snapshot = support::shown(&mut editor, &area());
    scene_tree::delete_rows(&mut editor, &snapshot, &["/0".to_owned()]);
    let steps = &editor.project.as_ref().expect("a project").history;
    assert_eq!(
        steps.steps().last().expect("a step").words,
        "Grey stalker deleted"
    );
}
