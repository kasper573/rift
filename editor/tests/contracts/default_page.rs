//! The page of what every thing of a kind starts from.

use editor::app::Editor;
use engine::systems::npc::NpcDef;
use serde_json::{Value, json};
use testkit::{Game, path};
use ui::field::FieldState;

use crate::page::{Page, file_of};
use crate::support;

const CREATURE_DEFAULT: &str = "starter/default.npc.json";

/// A wolf that says its own leash, and a deer that says none.
fn herd() -> Game {
    support::game()
        .npc("wolf", 10.0, json!([]))
        .npc("deer", 10.0, json!([]))
        .edit("npc", "deer", |deer| {
            deer.as_object_mut().expect("fields").remove("leash");
        })
        .edit_default("npc", |default| default["leash"] = json!(20.0))
}

fn leash(editor: &mut Editor, name: &str) -> f64 {
    support::content(editor);
    let npc = editor.read::<NpcDef>(&path("npc", name));
    let npc = npc.expect("a project").expect("an npc");
    npc.leash.0
}

#[test]
fn a_default_says_how_many_take_each_value_and_an_edit_there_changes_what_those_load() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(herd(), &scratch);
    let mut page = Page::at(&mut editor, "npc", vec![CREATURE_DEFAULT.to_owned()]);
    assert_eq!(page.thing.starts, Some(2));
    let uses = page.field("/leash").uses.expect("counted");
    assert_eq!((uses.taken, uses.own), (1, 1));
    assert!(
        page.drawn
            .any(|text| text.starts_with("1 of 2 use it · 1 says its own"))
    );

    page.type_in(&mut editor, "/leash", "5");
    assert_eq!(leash(&mut editor, "deer"), 5.0);
    assert_eq!(leash(&mut editor, "wolf"), 8.0, "its own stays");
    editor.undo();
    assert_eq!(leash(&mut editor, "deer"), 20.0, "one undo");

    page.settle(&mut editor);
    page.type_in(&mut editor, "/leash", "8");
    page.type_in(&mut editor, "/leash", "9");
    let stands = page.field("/leash").stands.state();
    let back = "8, from the starter's";
    assert!(
        matches!(stands, FieldState::Changed { back: says } if says == back),
        "{:?}",
        page.field("/leash").stands
    );
    page.mark(&mut editor, "/leash");
    assert_eq!(file_of(&mut editor, CREATURE_DEFAULT)["leash"], 8.0);
}

#[test]
fn what_only_a_thing_itself_can_say_takes_no_value_on_its_default() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(herd(), &scratch);
    let mut page = Page::at(&mut editor, "npc", vec![CREATURE_DEFAULT.to_owned()]);
    let before = page.file(&mut editor);
    let name = page.field("/name");
    let own = "each creature says its own";
    assert!(matches!(name.stands.state(), FieldState::NotHere { said } if said == own));
    assert!(name.mark.is_none() && name.offer.is_none());

    let across = [0.3, 0.5, 0.8].map(|part| name.rect.lerp_inside(ui::egui::vec2(part, 0.5)));
    for at in across {
        page.click(&mut editor, at);
        page.type_text(&mut editor, "Everyone");
    }
    assert_eq!(page.file(&mut editor), before);
}

#[test]
fn a_default_that_lacks_a_value_is_set_right_on_its_page_and_its_things_load_again() {
    type Act = fn(&mut Page, &mut Editor);
    let take: Act = |page, editor| page.take_offer(editor, "/leash");
    let typed: Act = |page, editor| page.type_in(editor, "/leash", "6");
    for (act, left) in [(take, 8.0), (typed, 6.0)] {
        let scratch = tempfile::tempdir().expect("scratch");
        let game = herd().edit_default("npc", |default| {
            default.as_object_mut().expect("fields").remove("leash");
        });
        let mut editor = support::open_as_is(game, &scratch);
        let mut page = Page::at(&mut editor, "npc", vec![CREATURE_DEFAULT.to_owned()]);
        assert!(matches!(
            page.field("/leash").stands.state(),
            FieldState::Lacking { offered: true }
        ));
        assert!(
            page.drawn
                .any(|text| text.contains("starter") && text.contains('8')),
            "it says what the starter has: {:?}",
            page.drawn
        );

        assert_eq!(leash(&mut editor, "wolf"), 8.0, "what lacks nothing loads");

        act(&mut page, &mut editor);

        let file = page.file(&mut editor);
        assert_eq!(file["leash"].as_f64(), Some(left));
        assert_ne!(file["stats"], Value::Null, "the rest stands");
        assert_eq!(leash(&mut editor, "deer"), left);
        assert_eq!(leash(&mut editor, "wolf"), 8.0);
    }
}
