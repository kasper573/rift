use editor::app::Editor;
use editor::play::PlayedGame;
use editor::project::{ContentEdit, EditViewpoint, Project};
use serde_json::json;
use testkit::path;
use ui::egui::{Event, Key, Modifiers, PointerButton};

use crate::support::{self, Drawn, Window};

/// A play lacks the edits that brought the files from how it started on them to how they are:
/// those taken back since count like those made, and an edit that leaves the files as they were
/// played counts no more.
#[test]
fn the_edits_a_play_lacks_are_told_by_its_files() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(support::game(), &scratch);
    let project = editor.project.as_mut().expect("a project");
    note(project, "plan.md", "The first plan");
    let content = project.content.clone().expect("the game loads");
    let played = PlayedGame::of(&content, project.files.clone(), &project.history);
    let lacks = |project: &Project| played.lacks(&project.files, &project.history);

    assert_eq!(lacks(project), 0);
    note(project, "plan.md", "Another plan");
    note(project, "todo.md", "Dig");
    assert_eq!(lacks(project), 2);
    project.undo();
    project.undo();
    assert_eq!(lacks(project), 0, "taken back, the files are those played");
    project.undo();
    assert_eq!(lacks(project), 1, "an edit the play has was taken back");
    note(project, "todo.md", "Dig deeper");
    assert_eq!(
        lacks(project),
        2,
        "one made, and one taken back that the history lets go of"
    );
}

/// Beside *Play* is who it plays as: a new character of the first class, a test character, those
/// played as last before all of them, or one yet to be made.
#[test]
fn who_to_play_as_is_picked_beside_play() {
    let scratch = tempfile::tempdir().expect("scratch");
    let hero = path("class", "hero");
    let game = ["wren", "tess"].iter().fold(support::game(), |game, name| {
        game.row(
            "test_character",
            name,
            json!({ "name": name, "class": hero }),
        )
    });
    let mut editor = support::open(game, &scratch);
    let mut window = Window::new(1600.0);

    let offered = open_who(&mut window, &mut editor);
    for said in ["Play as", "level 1", "All 2…", "+ New test character"] {
        assert!(offered.any(|text| text == said), "{said} in {offered:?}");
    }
    assert!(!offered.any(|text| text == "Used last"), "{offered:?}");

    window.click(&mut editor, "All 2…");
    window.click(&mut editor, "Wren");
    let offered = open_who(&mut window, &mut editor);
    assert!(offered.any(|text| text == "Used last"), "{offered:?}");
    let first = offered.any(|text| text == "Wren") && !offered.any(|text| text == "Tess");
    assert!(first, "only who was played as: {offered:?}");

    window.click(&mut editor, "+ New test character");
    window.type_text(&mut editor, "mira");
    window.press(&mut editor, Key::Enter, Modifiers::NONE);
    let made = support::files(&mut editor)
        .paths()
        .any(|file| *file == path("test_character", "mira"));
    assert!(made, "named, it is made");
}

/// Opens the list beside *Play*, by the arrow that says what it is for once pointed at.
fn open_who(window: &mut Window, editor: &mut Editor) -> Drawn {
    let play = window.frame(editor, Vec::new()).rect("Play").expect("Play");
    let mut at = play.right_center();
    for _ in 0..20 {
        at.x += 4.0;
        window.frame(editor, vec![Event::PointerMoved(at)]);
        let mut drawn = window.frame(editor, Vec::new());
        for _ in 0..4 {
            drawn = window.frame(editor, Vec::new());
        }
        if drawn.any(|text| text == "Who to play as") {
            return window.click_at(editor, at, PointerButton::Primary);
        }
    }
    panic!("nothing beside Play says who to play as");
}

fn note(project: &mut Project, file: &str, text: &str) {
    let mut edit = ContentEdit::new(format!("{file}: {text}"));
    edit.write(file, text.as_bytes().into());
    project
        .apply(edit, EditViewpoint::default())
        .expect("applies");
    project.settle();
}
