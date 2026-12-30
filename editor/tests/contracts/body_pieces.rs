//! A body's pieces worked on where they show: a piece dragged to another group, and one deleted.

use editor::app::Editor;
use editor::views::body::pieces;
use engine::systems::actor::BodyDef;
use engine::systems::actor::skeleton::{PieceGroupKey, PieceKey};
use serde_json::json;
use testkit::{Game, path};
use ui::egui;

use crate::support::{self, Window};

fn game() -> Game {
    support::game()
        .body_of("human", &testkit::body_clips(), json!({}))
        .pieces("human", "head", &["cap", "crown"])
        .pieces("human", "chest", &["shirt"])
}

#[test]
fn a_piece_dragged_onto_another_group_hangs_there_as_it_was() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(game(), &scratch);
    let human = path("body", "human");
    editor.open_row("body", &human);
    let mut window = Window::tall();
    let cap = window.frame(&mut editor, Vec::new()).at("crown");
    let button = |at: egui::Pos2, pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    window.frame(&mut editor, vec![egui::Event::PointerMoved(cap)]);
    window.frame(&mut editor, vec![button(cap, true)]);
    let moved = egui::Event::PointerMoved(cap + egui::vec2(30.0, 0.0));
    let drawn = window.frame(&mut editor, vec![moved]);
    let words = "Let go on the group it goes to";
    let hint = drawn.rect(words).expect("the other groups show");
    let onto = drawn
        .0
        .iter()
        .rev()
        .find(|(text, rect)| text.eq_ignore_ascii_case("chest") && rect.top() >= hint.bottom());
    let onto = onto.expect("the other group").1.center();
    window.frame(&mut editor, vec![egui::Event::PointerMoved(onto)]);
    window.frame(&mut editor, vec![button(onto, false)]);
    assert_eq!(support::refused(&mut editor), None);
    assert_eq!(
        support::written_as_the_game_writes_it(&mut editor, "a piece moved"),
        1
    );

    let groups = |editor: &mut Editor| {
        support::settled(editor);
        let body = editor
            .read::<BodyDef>(&human)
            .expect("there")
            .expect("reads");
        ["head", "chest"].map(|group| {
            let pieces = body.wardrobe[&PieceGroupKey::new(group)].pieces.keys();
            pieces.map(ToString::to_string).collect::<Vec<_>>()
        })
    };
    let was = [vec!["cap", "crown"], vec!["shirt"]];
    assert_eq!(groups(&mut editor), [vec!["cap"], vec!["shirt", "crown"]]);
    editor.undo();
    assert_eq!(groups(&mut editor), was);

    let (head, gone) = (PieceGroupKey::new("head"), PieceGroupKey::new("gone"));
    let cap = PieceKey::new("cap");
    assert!(!pieces::move_piece(
        &mut editor,
        &human,
        (&cap, &head),
        &gone
    ));
    assert_eq!(groups(&mut editor), was);
}

#[test]
fn delete_on_a_piece_takes_the_piece_and_leaves_the_body() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(game(), &scratch);
    let human = path("body", "human");
    editor.open_row("body", &human);
    let mut window = Window::tall();
    let crown = window.frame(&mut editor, Vec::new()).at("crown");
    window.click_at(&mut editor, crown, egui::PointerButton::Primary);
    window.press(&mut editor, egui::Key::Delete, egui::Modifiers::NONE);
    support::settled(&mut editor);
    let body = editor
        .read::<BodyDef>(&human)
        .expect("there")
        .expect("reads");
    let pieces: Vec<&str> = body.pieces().map(|(_, piece, _)| piece.as_str()).collect();
    assert_eq!(pieces, ["cap", "shirt"]);
    let project = editor.project.as_ref().expect("a project");
    assert_eq!(project.history.applied(), 1, "one step");
    let told = support::told(&editor);
    assert!(!told.contains("delete"), "nothing else was tried: {told}");
}
