use serde_json::json;
use testkit::path;

use crate::support::{self, Window};

#[test]
fn the_line_shows_the_newest_message_counts_those_waiting_and_moves_nothing_as_it_comes_and_goes() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = support::game().npc("orc", 10.0, json!({}));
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
    assert_eq!(rail_at(&told), quiet, "nothing under it moves");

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
    assert_eq!(rail_at(&closed), quiet, "nor as it goes");
}
