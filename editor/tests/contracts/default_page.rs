//! The page of what every thing of a kind starts from.

use editor::app::Editor;
use engine::systems::npc::NpcDef;
use serde_json::{Value, json};
use testkit::{Game, path};
use ui::egui::{Key, Modifiers};
use ui::field::FieldState;

use crate::page::{Page, file_of};
use crate::support;

const CREATURE_DEFAULT: &str = "starter/default.npc.json";

/// A wolf that says its own leash, and a deer that says none.
fn herd() -> Game {
    support::game()
        .npc("wolf", 10.0, json!({}))
        .npc("deer", 10.0, json!({}))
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

/// A default takes a list of things as a thing does, but for this: no row of its lists waits for
/// its thing, so each asks which one before the row lands. What can't be added says why beside
/// its adder, and nowhere else.
#[test]
fn a_default_takes_a_row_of_things_once_asked_which_one_and_what_states_none_follows() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = herd().file("icons/flame.png", testkit::png(32, 32)).row(
        "skill_types",
        "fire",
        json!({ "name": "fire", "icon": "icons/flame.png" }),
    );
    let game = game
        .stance("sword", "main_hand")
        .equipment("blade", json!({ "stance": "sword" }));
    let game = ["Bite", "Howl"].into_iter().fold(game, |game, name| {
        let skill = json!({ "name": name, "icon": "icons/flame.png", "types": ["fire"] });
        game.row("skill", &name.to_lowercase(), skill)
    });
    let mut editor = support::open(game, &scratch);
    let mut page = Page::at(&mut editor, "npc", vec![CREATURE_DEFAULT.to_owned()]);
    let before = page.file(&mut editor);
    let answer = |page: &mut Page, editor: &mut Editor, typed: &str| {
        page.type_text(editor, typed);
        page.press(editor, Key::Enter, Modifiers::NONE);
    };
    let skills = |page: &Page, editor: &mut Editor| -> Vec<Value> {
        let listed = page.file(editor)["skills"].clone();
        let listed = listed.as_array().cloned().unwrap_or_default();
        listed.iter().map(|row| row["skill"].clone()).collect()
    };

    page.click_on(&mut editor, "Add");
    answer(&mut page, &mut editor, "skills");
    assert_eq!(page.file(&mut editor), before, "no row lands unasked");
    assert!(page.picker.is_some(), "it asks which skill");
    answer(&mut page, &mut editor, "Howl");
    assert_eq!(skills(&page, &mut editor), [json!(path("skill", "howl"))]);

    let adder = |page: &Page| {
        let lists = page.thing.lists.iter();
        let adder = lists
            .filter(|list| list.pointer == "/skills")
            .find_map(|list| list.add);
        adder.expect("the list's own adder").center()
    };
    page.click(&mut editor, adder(&page));
    assert!(page.picker.is_some(), "so does the list's own adder");
    answer(&mut page, &mut editor, "Bite");
    let both = ["howl", "bite"].map(|name| json!(path("skill", name)));
    assert_eq!(skills(&page, &mut editor), both);

    page.click(&mut editor, adder(&page));
    answer(&mut page, &mut editor, "Bite");
    assert_eq!(skills(&page, &mut editor), both, "a skill is listed once");
    let why = "Bite, where there must be each skill listed once";
    assert!(
        page.drawn.0.iter().any(|(text, _)| text.contains(why)),
        "what can't be added says why beside its adder: {:?}",
        page.drawn
    );
    let on_the_line = editor.messages.newest().filter(|told| told.alarming);
    assert_eq!(on_the_line.map(|told| told.text.as_str()), None);
    support::content(&mut editor);
    let deer = editor.read::<NpcDef>(&path("npc", "deer"));
    let deer = deer.expect("a project").expect("the deer");
    assert_eq!(deer.skills.len(), 2, "what states no skills takes these");

    page.click_on(&mut editor, "Add");
    answer(&mut page, &mut editor, "in its hands");
    assert!(
        page.picker.is_some(),
        "a list of things themselves asks too"
    );
    let held = page.file(&mut editor).get("held").cloned();
    assert_eq!(held, None, "and tries none unasked");
}

/// What the starter's default states too is what the kind needs: it can be changed, never taken
/// off. What was added besides has a cross, which says whom it reaches.
#[test]
fn a_default_has_a_cross_only_on_what_was_added_and_the_cross_says_whom_it_reaches() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = herd().edit_default("npc", |default| {
        default["stats"]["damage"] = json!(4.0);
        default["stats"]["armor"] = json!(2.0);
    });
    let mut editor = support::open(game, &scratch);
    let mut page = Page::at(&mut editor, "npc", vec![CREATURE_DEFAULT.to_owned()]);

    let damage = page.field("/stats/damage");
    assert!(
        matches!(damage.stands.state(), FieldState::Set { off: false }),
        "{:?}",
        damage.stands
    );
    assert!(damage.mark.is_none(), "as the starter has it");
    let armor = page.field("/stats/armor");
    let says = "Take armor off every creature";
    assert!(
        matches!(armor.stands.state(), FieldState::SetForAll { off } if off == says),
        "{:?}",
        armor.stands
    );

    page.mark(&mut editor, "/stats/armor");
    let stats = page.file(&mut editor)["stats"].clone();
    assert_eq!(stats.get("armor"), None);
    assert_eq!(stats["damage"], 4.0);
}
