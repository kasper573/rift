use editor::project::RowSelection;
use editor::views::area::scene_tree;
use engine::core::content::ContentFile;
use engine::systems::area::AreaDef;
use serde_json::json;
use testkit::{Map, path};
use ui::egui;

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
        { "type": "script", "script": path("script", "alarm") },
        { "type": "life", "name": "pack", "waves": waiting.clone() },
        { "type": "life", "name": "strays", "waves": waiting }
    ]);
    let game = support::game()
        .npc("wolf", 10.0, json!([]))
        .script(
            "alarm",
            "area",
            json!({
                "begun": { "type": "on", "event": "started", "next": "wake" },
                "wake": { "type": "wake_life", "life": "pack" },
            }),
        )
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

/// What stands in an area goes by the name players read wherever the page names it: on its row,
/// and in the step that takes it away.
#[test]
fn what_is_placed_goes_by_the_name_players_read_on_its_row_and_in_its_step() {
    let scene = json!([
        { "type": "life", "who": [{ "what": path("npc", "wolf") }], "at": { "x": 4.0, "y": 4.0 } }
    ]);
    let game = support::game()
        .npc("wolf", 10.0, json!([]))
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
