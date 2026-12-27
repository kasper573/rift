//! The pages of what the engine asks of every game: its interface, its controls and its words.

use editor::app::Editor;
use editor::project::ContentEdit;
use editor::tabs::EditorPage;
use engine::core::content::SETTINGS_FILE;
use engine::systems::input::map::InputAction;
use engine::systems::messages::{self, MESSAGES_FILE};
use serde_json::{Value, json};
use testkit::{path, png};
use ui::egui::{self, Key, Modifiers};
use ui::field::FieldState;

use crate::page::TallPage;
use crate::support::{self, key};

fn states(editor: &mut Editor, file: &str) -> Value {
    let held = support::files(editor).json(file).expect("the file reads");
    Value::clone(&held)
}

#[test]
fn a_slot_of_the_interface_is_changed_and_put_back_and_never_taken_away() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = support::game()
        .file("icons/flag.png", png(4, 4))
        .edit_settings(|settings| {
            settings["interface"] = json!({ "icons": { "map": "icons/flag.png" } });
        });
    let mut editor = support::open(game, &scratch);
    let mut page = TallPage::of(&mut editor, EditorPage::Interface);

    let left_alone = page.field("/interface/icons/mail");
    assert!(matches!(
        left_alone.stands.state(),
        FieldState::Inherited { .. }
    ));
    assert_eq!(left_alone.mark, None, "nothing takes the starter's away");

    let changed = page.field("/interface/icons/map");
    assert!(matches!(changed.stands.state(), FieldState::Changed { .. }));
    let back = changed.mark.expect("the way back").center();
    page.click(&mut editor, back);

    assert!(matches!(
        page.field("/interface/icons/map").stands.state(),
        FieldState::Inherited { .. }
    ));
    assert_eq!(
        states(&mut editor, SETTINGS_FILE).pointer("/interface/icons/map"),
        None
    );
}

#[test]
fn a_param_the_game_sets_keeps_its_name_and_form_and_the_page_says_so() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(support::game(), &scratch);
    let page = TallPage::of(&mut editor, EditorPage::Interface);
    assert!(
        page.drawn
            .any(|text| text.contains("Set by the game") && text.contains("melee"))
    );

    let effect = path("effect", "skill_area");
    let file = engine::core::content::fields_file(&effect);
    let before = states(&mut editor, &file);
    for params in [
        json!({ "hostile": false }),
        json!({ "hostile": false, "melee": 1.0 }),
    ] {
        let mut without = before.clone();
        without["params"] = params;
        let mut edit = ContentEdit::new("Take the param away");
        let bytes = serde_json::to_vec(&without).expect("JSON");
        edit.write(file.as_str(), bytes.into());
        let _ = editor.try_apply(edit);
        assert_eq!(states(&mut editor, &file), before);
    }
}

#[test]
fn an_action_takes_the_next_key_pressed_beside_those_it_has_and_keeps_its_last() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(support::game(), &scratch);
    let mut page = TallPage::of(&mut editor, EditorPage::Controls);
    let pointer = InputAction::Dismiss.pointer();

    let called = support::content(&mut editor);
    let called = messages::of(called)
        .controls
        .of(InputAction::Dismiss)
        .to_owned();
    page.click_on(&mut editor, &called);
    assert!(
        !page.drawn.any(|text| text == "Take the key off"),
        "its only key has no cross"
    );
    let add = page.drawn.at("Key");
    page.click(&mut editor, add);
    page.click(&mut editor, add);
    page.run(&mut editor, key(Key::J, Modifiers::NONE));
    page.click(&mut editor, add);
    page.run(&mut editor, key(Key::K, Modifiers::NONE));
    page.settle(&mut editor);

    let bound = states(&mut editor, SETTINGS_FILE);
    let bound = bound.pointer(&pointer).and_then(Value::as_array).cloned();
    let inputs: Vec<Value> = bound
        .expect("the action states its own keys")
        .iter()
        .map(|binding| binding["input"].clone())
        .collect();
    assert_eq!(
        inputs,
        [json!("KeyA"), json!("KeyK")],
        "pressed again, what adds a key takes none"
    );
}

#[test]
fn an_action_the_mouse_can_do_takes_the_next_button_and_not_the_click_that_asked() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(support::game(), &scratch);
    let mut page = TallPage::of(&mut editor, EditorPage::Controls);
    let action = InputAction::OpenQuests;
    let pointer = action.pointer();
    let called = support::content(&mut editor);
    let called = messages::of(called).controls.of(action).to_owned();
    let keys = |editor: &mut Editor| {
        let laid = editor.fields_json(SETTINGS_FILE).expect("the settings");
        laid.pointer(&pointer)
            .and_then(Value::as_array)
            .cloned()
            .expect("its keys")
    };
    let before = keys(&mut editor);
    page.click_on(&mut editor, &called);

    page.click_on(&mut editor, "Key");
    assert_eq!(keys(&mut editor), before, "it waits for the next");
    let aside = page.drawn.at(&called);
    page.run(
        &mut editor,
        [true, false]
            .map(|pressed| egui::Event::PointerButton {
                pos: aside,
                button: egui::PointerButton::Middle,
                pressed,
                modifiers: Modifiers::NONE,
            })
            .to_vec(),
    );
    page.settle(&mut editor);

    let after = keys(&mut editor);
    assert_eq!(after.len(), before.len() + 1);
    assert_eq!(
        after.last().expect("a button")["input"],
        json!("mouse_middle")
    );
}

#[test]
fn a_message_is_found_by_its_words_reworded_within_what_it_takes_and_put_back() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(support::game(), &scratch);
    let pointer = "/interface/back";
    let said = editor
        .fields_json(MESSAGES_FILE)
        .and_then(|laid| Some(laid.pointer(pointer)?.as_str()?.to_owned()))
        .expect("the starter says it");
    let catalog = EditorPage::for_row("messages", MESSAGES_FILE);
    let mut page = TallPage::of(&mut editor, catalog);

    page.click_on(&mut editor, "Words as they read in the game");
    page.run(&mut editor, vec![egui::Event::Text(said.clone())]);
    page.settle(&mut editor);
    let row = page.field(pointer).rect.center();
    page.click(&mut editor, row);
    let typed = page.drawn.nth(&said, 1);
    page.click(&mut editor, typed);
    page.run(&mut editor, key(Key::End, Modifiers::NONE));
    page.run(
        &mut editor,
        vec![egui::Event::Text(" {nothing}".to_owned())],
    );
    page.settle(&mut editor);
    assert!(
        page.drawn
            .any(|text| text.contains("{nothing}") && text != format!("{said} {{nothing}}")),
        "an argument it doesn't take is refused as it is typed"
    );
    for _ in ["nothing", "the space before it"] {
        page.run(&mut editor, key(Key::Backspace, Modifiers::NONE));
    }
    page.run(&mut editor, vec![egui::Event::Text(" it".to_owned())]);
    page.run(&mut editor, key(Key::Enter, Modifiers::COMMAND));
    page.settle(&mut editor);
    assert_eq!(
        states(&mut editor, MESSAGES_FILE).pointer(pointer),
        Some(&json!(format!("{said} it")))
    );

    page.click_on(&mut editor, "Back to inherited");
    assert_eq!(states(&mut editor, MESSAGES_FILE).pointer(pointer), None);

    editor.undo();
    page.settle(&mut editor);
    let again = format!("{said} it");
    let shown = [0, 1, 2].map(|before| page.drawn.nth(&again, before).y);
    assert!(
        shown.is_sorted(),
        "its box, the line a player reads and its row say it again: {shown:?}"
    );
}
