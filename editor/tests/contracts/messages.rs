use editor::tabs::{EditorPage, page_in_front};
use serde_json::json;
use testkit::path;

use crate::support::{self, Window};

#[test]
fn the_line_shows_the_newest_message_counts_those_waiting_and_takes_no_room_without_one() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = support::game().npc("orc", 10.0, json!([]));
    let mut editor = support::open(game, &scratch);
    let mut window = Window::new(1600.0);
    let rail_at = |drawn: &support::Drawn| drawn.leftmost("World").y;
    let quiet = rail_at(&window.frame(&mut editor, Vec::new()));

    editor::rows::duplicate(&mut editor, &path("npc", "orc")).expect("a copy");
    editor.tell_undoable("Made a copy");
    editor.tell("Looked round");
    let told = window.frame(&mut editor, Vec::new());
    assert!(told.any(|text| text == "Looked round"));
    assert!(told.any(|text| text == "· 1 more"));
    assert!(rail_at(&told) > quiet, "the line takes its room");

    editor.warn("That won't do");
    let told = window.frame(&mut editor, Vec::new());
    assert!(told.any(|text| text == "That won't do"));
    assert!(
        told.any(|text| text == "· 1 more"),
        "what offers nothing to do doesn't wait"
    );

    editor.close_message();
    let told = window.frame(&mut editor, Vec::new());
    assert!(told.any(|text| text == "Made a copy"));
    window.click_at(
        &mut editor,
        told.at("Undo"),
        ui::egui::PointerButton::Primary,
    );
    assert_eq!(support::files(&mut editor).paths_of("npc").len(), 1);

    editor.close_message();
    let closed = window.frame(&mut editor, Vec::new());
    assert_eq!(rail_at(&closed), quiet, "and gives it back");
}

#[test]
fn the_state_of_the_game_counts_things_and_leads_to_what_is_wrong_with_each() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = support::game()
        .npc("orc", 10.0, json!([]))
        .edit("npc", "orc", |npc| {
            npc["appearance"]["model"] = json!(path("model", "gone"));
        });
    let mut editor = support::open_as_is(game, &scratch);
    let mut window = Window::new(1600.0);

    let drawn = window.frame(&mut editor, Vec::new());
    assert!(!drawn.any(|text| text == "No problems"));
    window.click(&mut editor, "1 to look at");

    assert_eq!(page_in_front(&editor), Some(EditorPage::Problems));
    let drawn = window.frame(&mut editor, Vec::new());
    assert!(drawn.any(|text| text.contains(&path("npc", "orc"))));
    window.click(&mut editor, "Go to it");
    assert_eq!(
        page_in_front(&editor).and_then(|page| page.file()),
        Some(path("npc", "orc"))
    );
}
