use editor::app::Editor;
use editor::project::ContentEdit;
use engine::core::content::SETTINGS_FILE;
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
    editor.warn_undoable("The copy went wrong");
    editor.warn_undoable("So did its name");
    let told = window.frame(&mut editor, Vec::new());
    assert!(told.any(|text| text == "So did its name"));
    assert!(told.any(|text| text == "· 1 more"));
    assert_eq!(rail_at(&told), quiet, "nothing under it moves");

    editor.warn("That won't do");
    let told = window.frame(&mut editor, Vec::new());
    assert!(told.any(|text| text == "That won't do"));
    assert!(
        told.any(|text| text == "· 2 more"),
        "what can still be taken back waits"
    );

    editor.close_message();
    let told = window.frame(&mut editor, Vec::new());
    assert!(told.any(|text| text == "So did its name"));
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

#[test]
fn a_line_of_an_act_goes_with_the_next_and_one_of_how_things_stand_stays_until_that_is_over() {
    let scratch = tempfile::tempdir().expect("scratch");
    support::game().write_to(&scratch.path().join("game"));
    let mut editor = support::start(&scratch);
    let line = |editor: &Editor| editor.messages.newest().map(|told| told.text.clone());
    let note = |file: &str| {
        let mut edit = ContentEdit::new("A note");
        edit.write(file, b"Dig".as_slice().into());
        edit
    };

    editor.warn("Can't stand on the floor");
    editor.try_apply(note("a.md")).expect("applies");
    assert_eq!(line(&editor), None, "why the one before was refused");
    editor.warn_undoable("It left a gap");
    editor.warn("Can't stand on the floor");
    editor.close_message();
    assert_eq!(line(&editor).as_deref(), Some("It left a gap"), "it waited");
    editor.try_apply(note("b.md")).expect("applies");
    assert_eq!(line(&editor), None, "what the one before did");
    editor.warn("Can't stand on the floor");
    let mut unread = ContentEdit::new("Break it");
    unread.write(SETTINGS_FILE, b"[]".as_slice().into());
    editor.try_apply(unread).expect_err("refused");
    assert_eq!(line(&editor), None, "a refusal ends it as well");

    let in_the_way = scratch.path().join("game/plans");
    std::fs::write(&in_the_way, "in the way").expect("written");
    editor.try_apply(note("plans/dig.md")).expect("applies");
    let write = |editor: &mut Editor| {
        let project = editor.project.as_mut().expect("a project");
        let written = project.write_out().is_ok();
        editor.tell_write_failure();
        written
    };
    assert!(!write(&mut editor));
    let stuck = line(&editor).expect("the line says so");
    editor.warn("Can't stand on the floor");
    editor.try_apply(note("c.md")).expect("applies");
    assert_eq!(line(&editor), Some(stuck), "it still can't be written");
    std::fs::remove_file(&in_the_way).expect("out of the way");
    assert!(write(&mut editor));
    assert_eq!(line(&editor), None);
}
