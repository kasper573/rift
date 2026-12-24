//! A body's clothes worked on where they show: a piece dragged to another group, and a look copied
//! from one creature and pasted on another whose body lacks some of it.

use editor::app::Editor;
use editor::views::body::clothes;
use editor::views::look_paste::{self, PastedOn};
use engine::core::content::ContentFile;
use engine::systems::actor::BodyDef;
use engine::systems::actor::skeleton::{ClothesGroup, PieceKey};
use engine::systems::npc::NpcDef;
use serde_json::json;
use testkit::{Game, path};
use ui::egui;

use crate::support::{self, Window};

fn game() -> Game {
    let looks = |body: &str, wears: &[&str]| json!({ "body": path("body", body), "wears": wears });
    support::game()
        .body_of("human", &testkit::body_clips(), json!({}))
        .clothes("human", "head", &["cap", "crown"])
        .clothes("human", "chest", &["shirt"])
        .body_of("orc", &testkit::body_clips(), json!({}))
        .clothes("orc", "head", &["bone_helm", "hide_hood"])
        .npc("guard", 10.0, json!({}))
        .edit("npc", "guard", |npc| {
            npc["look"] = looks("human", &["cap", "shirt"])
        })
        .npc("raider", 10.0, json!({}))
        .edit("npc", "raider", |npc| npc["look"] = looks("orc", &[]))
}

fn wears(editor: &mut Editor, npc: &str) -> (String, Vec<String>) {
    support::settled(editor);
    let reader = editor.reader().expect("a reader");
    let npc = editor.read::<NpcDef>(&path("npc", npc));
    let npc = npc.expect("there").expect("reads");
    let body = npc.look.body.and_then(|body| reader.path_of(body));
    let worn = npc.look.wears.iter().flatten();
    (
        body.unwrap_or_default().to_owned(),
        worn.map(ToString::to_string).collect(),
    )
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
            let pieces = body.wardrobe[&ClothesGroup::new(group)].pieces.keys();
            pieces.map(ToString::to_string).collect::<Vec<_>>()
        })
    };
    let was = [vec!["cap", "crown"], vec!["shirt"]];
    assert_eq!(groups(&mut editor), [vec!["cap"], vec!["shirt", "crown"]]);
    editor.undo();
    assert_eq!(groups(&mut editor), was);

    let (head, gone) = (ClothesGroup::new("head"), ClothesGroup::new("gone"));
    let cap = PieceKey::new("cap");
    assert!(!clothes::move_piece(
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

#[test]
fn a_pasted_look_asks_once_for_each_piece_the_other_body_lacks() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(game(), &scratch);
    let (guard, raider) = (path("npc", "guard"), [path("npc", "raider")]);
    let paste = |editor: &mut Editor, on: PastedOn| {
        look_paste::paste(editor, NpcDef::TABLE, &raider, &on);
    };
    look_paste::copy(&mut editor, &guard).expect("a look to copy");
    paste(&mut editor, PastedOn::TheOwnBody);
    let orc = path("body", "orc");
    let before = (orc.clone(), Vec::new());
    assert_eq!(
        wears(&mut editor, "raider"),
        before,
        "nothing before an answer"
    );

    editor.open_row("npc", &raider[0]);
    let mut window = Window::tall();
    let drawn = window.frame(&mut editor, Vec::new());
    for asked in ["cap", "shirt"] {
        let times = drawn.0.iter().filter(|(text, _)| text == asked).count();
        assert_eq!(times, 1, "{asked} is asked about once: {drawn:?}");
    }
    window.click(&mut editor, "Apply");
    assert_eq!(
        wears(&mut editor, "raider"),
        before,
        "it waits for every answer"
    );
    window.click(&mut editor, "Cancel");
    assert_eq!(wears(&mut editor, "raider"), before);
    assert!(
        !window
            .frame(&mut editor, Vec::new())
            .any(|text| text == "Apply")
    );

    paste(&mut editor, PastedOn::TheOwnBody);
    let first = window
        .frame(&mut editor, Vec::new())
        .following("cap", "Choose…");
    let offered = window.click_at(&mut editor, first, egui::PointerButton::Primary);
    assert!(
        offered.any(|text| text == "hide_hood"),
        "all that hang where the cap does"
    );
    window.click(&mut editor, "bone_helm");
    let leave = window.frame(&mut editor, Vec::new()).at("Leave it out");
    window.click_at(&mut editor, leave, egui::PointerButton::Primary);
    window.click(&mut editor, "Apply");
    let dressed = (orc, vec!["bone_helm".to_owned()]);
    assert_eq!(wears(&mut editor, "raider"), dressed);
    assert_eq!(
        support::written_as_the_game_writes_it(&mut editor, "a look pasted"),
        1
    );
    editor.undo();
    assert_eq!(wears(&mut editor, "raider"), before, "one step");

    paste(&mut editor, PastedOn::TheOwnBody);
    window.click(&mut editor, "Apply");
    assert_eq!(
        wears(&mut editor, "raider"),
        dressed,
        "what was answered stays so"
    );

    paste(&mut editor, PastedOn::ItsBody);
    let whole = (
        path("body", "human"),
        vec!["cap".to_owned(), "shirt".to_owned()],
    );
    assert_eq!(
        wears(&mut editor, "raider"),
        whole,
        "with its body it lacks nothing"
    );
}
