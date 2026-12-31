//! The page a thing is edited on: what each of its fields says of itself, and what each thing done
//! on it leaves in the thing's file.

use std::str::FromStr;

use editor::app::Editor;
use editor::forms;
use editor::lists;
use editor::project::ContentEdit;
use editor::row_form::{self, categories};
use editor::rows;
use editor::schema::{self, SchemaKind, SchemaShapes};
use editor::tabs::EditorPage;
use editor::views::area::scene_tree;
use engine::core::content::{ContentFile, SchemaMark, fields_file};
use engine::core::time::UnixMillis;
use engine::core::vfx::Stage;
use engine::systems::area::prop::PropLight;
use engine::systems::area::{AreaDef, AreaModuleKind};
use serde_json::{Map, Value, json};
use testkit::{Game, chain, path, script, told};
use ui::egui::{self, Key, Modifiers};
use ui::field::FieldState;
use ui::glyph::phosphor;

use crate::page::{Page, Sheet, file_of, node};
use crate::support::{self, Frames, Window, area, click, wheel_down};
use crate::valley::valley;

const BASE: &str = "burning";
const BASED: &str = "scorched";

/// A game of a status and another based on it, which states `own` besides its name.
fn statuses(own: Value) -> Game {
    let mut based = json!({ "based_on": path("status_effect", BASE), "name": "Scorched" });
    merge(&mut based, own);
    status_types(support::game())
        .file("icons/flame.png", testkit::png(32, 32))
        .row("status_effect", BASE, burning())
        .row("status_effect", BASED, based)
}

fn burning() -> Value {
    json!({
        "name": "Burning",
        "icon": "icons/flame.png",
        "kind": "fire",
        "description": "It burns",
        "pop_colour": [255, 0, 0],
    })
}

fn status_types(game: Game) -> Game {
    ["fire", "smoke"].into_iter().fold(game, |game, name| {
        game.row(
            "status_types",
            name,
            json!({ "name": name, "icon": "icons/flame.png", "harmful": true }),
        )
    })
}

/// A game of a skill and another based on it, which states `own` besides its name.
fn skills(own: Value) -> Game {
    let game = ["fire", "smoke"]
        .into_iter()
        .fold(support::game(), |game, name| {
            game.row(
                "skill_types",
                name,
                json!({ "name": name, "icon": "icons/flame.png" }),
            )
        });
    game.file("icons/flame.png", testkit::png(32, 32))
        .row(
            "skill",
            BASE,
            json!({ "name": "Strike", "icon": "icons/flame.png", "types": ["fire"] }),
        )
        .row("skill", BASED, based_skill(own))
}

fn based_skill(own: Value) -> Value {
    let mut based = json!({ "based_on": path("skill", BASE), "name": "Scorched" });
    merge(&mut based, own);
    based
}

fn merge(into: &mut Value, more: Value) {
    let (Value::Object(into), Value::Object(more)) = (into, more) else {
        panic!("two objects");
    };
    into.extend(more);
}

fn based(rest: Value) -> Value {
    let mut file = json!({ "based_on": path("status_effect", BASE), "name": "Scorched" });
    merge(&mut file, rest);
    file
}

#[test]
fn each_way_a_value_is_changed_on_a_page_leaves_exactly_that_in_the_file() {
    type Act = fn(&mut Page, &mut Editor);
    let take_off: Act = |page, editor| page.mark(editor, "/description");
    let set: Act = |page, editor| page.type_over(editor, "It burns", "It stings");
    let back: Act = |page, editor| {
        let shown = page.field("/description");
        assert!(
            matches!(shown.stands.state(), FieldState::Changed { back } if back.contains("It burns")),
            "it names the value that returns: {:?}",
            shown.stands
        );
        page.mark(editor, "/description");
    };
    let restore: Act = |page, editor| {
        let shown = page.field("/description");
        assert!(matches!(shown.stands.state(), FieldState::TakenOff { .. }));
        page.mark(editor, "/description");
    };
    let cases: [(&str, Value, Act, Value); 4] = [
        ("own", json!({}), set, json!({ "description": "It stings" })),
        (
            "taken off",
            json!({}),
            take_off,
            json!({ "description": null }),
        ),
        ("back", json!({ "description": "Mild" }), back, json!({})),
        (
            "restored",
            json!({ "description": null }),
            restore,
            json!({}),
        ),
    ];
    for (case, own, act, left) in cases {
        let scratch = tempfile::tempdir().expect("scratch");
        let mut editor = support::open(statuses(own), &scratch);
        let before = Page::of(&mut editor, "status_effect", BASED).file(&mut editor);
        let mut page = Page::of(&mut editor, "status_effect", BASED);

        act(&mut page, &mut editor);

        assert_eq!(page.file(&mut editor), based(left), "{case}");
        editor.undo();
        assert_eq!(
            page.file(&mut editor),
            before,
            "{case}: one undo takes it back"
        );
    }
}

#[test]
fn a_list_under_a_thing_is_written_whole_by_its_first_change_and_goes_back_whole() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(skills(json!({})), &scratch);
    let mut page = Page::of(&mut editor, "skill", BASED);
    assert!(matches!(
        page.field("/types").stands.state(),
        FieldState::Inherited { from, .. } if from.contains("Strike")
    ));

    page.click_on(&mut editor, "Type");
    page.pick(&mut editor, "smoke");

    let own = json!({ "types": ["fire", "smoke"] });
    assert_eq!(page.file(&mut editor), based_skill(own));
    assert!(
        page.drawn.rect("as Strike has it").is_some(),
        "{:?}",
        page.drawn
    );

    page.mark(&mut editor, "/types");
    assert_eq!(page.file(&mut editor), based_skill(json!({})));
}

#[test]
fn a_part_is_added_by_its_name_with_only_what_it_needs_and_its_cross_takes_it_off() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = status_types(support::game())
        .file("icons/flame.png", testkit::png(32, 32))
        .row("status_effect", BASE, burning())
        .prop("lamp", json!([]))
        .npc("wolf", 10.0, json!({}))
        .letters("low");
    let mut editor = support::open(game, &scratch);
    let mut page = Page::of(&mut editor, "prop", "lamp");
    let bare = page.file(&mut editor);
    assert!(page.drawn.rect("Light").is_none(), "{:?}", page.drawn);

    page.click_on(&mut editor, "+ Add");
    page.run(&mut editor, vec![egui::Event::Text("light".to_owned())]);
    page.settle(&mut editor);
    page.press(&mut editor, Key::Enter, Modifiers::NONE);

    let lit = page.file(&mut editor);
    let shapes = SchemaShapes::load();
    let root = shapes.shape_of("prop");
    let light = schema::at_pointer(root, root, &lit, "/light").expect("a prop may have a light");
    let written = lit.pointer("/light").expect("lit");
    let needed = schema::required(schema::non_null(root, light));
    let asked: Map<String, Value> = needed
        .iter()
        .map(|name| ((*name).to_owned(), written[*name].clone()))
        .collect();
    let only: PropLight = serde_json::from_value(Value::Object(asked)).expect("what it needs");
    let as_written = serde_json::to_value(only).expect("a light is written");
    assert_eq!(*written, as_written);
    assert!(page.drawn.rect("Light").is_some(), "{:?}", page.drawn);

    page.mark(&mut editor, "/light");
    assert_eq!(page.file(&mut editor), bare);

    let mut page = Page::of(&mut editor, "npc", "wolf");
    page.click_on(&mut editor, "+ Add");
    page.type_text(&mut editor, "voice");
    page.press(&mut editor, Key::Enter, Modifiers::NONE);
    assert_eq!(
        page.file(&mut editor)["voice"],
        json!({}),
        "how it speaks is the default's, and its letters are its own to say"
    );
    page.type_in(&mut editor, "/voice/pitch", "1.5");
    assert_eq!(page.file(&mut editor)["voice"], json!({ "pitch": 1.5 }));

    let mut page = Page::of(&mut editor, "status_effect", BASE);
    page.click_on(&mut editor, "+ Add");
    page.type_text(&mut editor, "harmful");
    page.press(&mut editor, Key::Enter, Modifiers::NONE);
    assert_eq!(
        page.file(&mut editor)["harmful"],
        json!(true),
        "it says what its kind has held until now"
    );
}

#[test]
fn every_look_of_a_card_starts_as_one_the_game_takes() {
    let scratch = tempfile::tempdir().expect("scratch");
    let finish = json!({ "icon": "icons/flame.png", "label": "Mark" });
    let game = skills(json!({ "finish": finish }));
    let mut editor = support::open(game, &scratch);
    let mut page = Page::of(&mut editor, "skill", BASED);
    let bare = page.file(&mut editor);
    let shapes = SchemaShapes::load();
    let root = shapes.shape_of("skill");
    let card = schema::at_pointer(root, root, &bare, "/finish").expect("a skill has a card");
    let looks = schema::properties(schema::non_null(root, card));
    // The card has the first two, and a style is another thing the game would need.
    let looks = looks
        .into_iter()
        .filter(|(name, _)| !["icon", "label", "based_on"].contains(&name.as_str()));

    for (name, field) in looks {
        let at = format!("/finish/{name}");
        let shape = schema::non_null(root, field);
        let words: Vec<(String, String)> = match schema::kind(root, shape) {
            SchemaKind::Union(kinds) => (kinds.into_iter())
                .map(|kind| (schema::title(&kind.tag), kind.tag))
                .collect(),
            _ => (schema::words_of(root, shape).into_iter())
                .map(|word| (schema::called(root, shape, &word), word))
                .collect(),
        };
        let stands = |page: &Page| page.thing.fields.iter().any(|field| field.pointer == at);
        let offered = !stands(&page);
        if offered {
            let within = page.field("/finish").label.clone();
            page.click_on(&mut editor, "+ Add");
            page.type_text(
                &mut editor,
                &format!("{within} › {}", schema::label(name, field)),
            );
            page.press(&mut editor, Key::Enter, Modifiers::NONE);
            assert!(
                !page.file(&mut editor)["finish"][name].is_null(),
                "{name} is added"
            );
        }
        let holds = |file: &Value| {
            let held = &file["finish"][name];
            held.get("type").unwrap_or(held).clone()
        };
        let is_plain = !matches!(schema::kind(root, shape), SchemaKind::Union(_));
        let first = holds(&page.file(&mut editor));
        let others = words.iter().filter(|(_, word)| first != *word);
        // Every word of a plain field is picked the same way: each kind begins as a shape of its own.
        for (title, word) in others.take(if is_plain { 1 } else { usize::MAX }) {
            let within = page.field(&at).rect;
            let place = |page: &Page, text: &str| {
                let mut drawn = page.drawn.0.iter();
                let found = drawn.find(|(said, at)| said == text && within.contains(at.center()));
                found.map(|(_, at)| at.center())
            };
            if place(&page, title).is_none() {
                let opens = place(&page, phosphor::CARET_DOWN).expect("a list of its kinds");
                page.click(&mut editor, opens);
                let offered = format!("{title}\n");
                if !page.drawn.any(|text| text.starts_with(&offered)) {
                    let list = opens + egui::vec2(-50.0, 100.0);
                    page.run(&mut editor, support::wheel_down(list));
                    page.settle(&mut editor);
                }
            }
            let choice = page.drawn.choice(title);
            page.click(&mut editor, choice);
            assert_eq!(holds(&page.file(&mut editor)), *word, "{name}");
        }
        while page.file(&mut editor) != bare {
            editor.undo();
            page.settle(&mut editor);
        }
    }
}

#[test]
fn the_triangle_beside_an_effect_plays_it_until_a_press_elsewhere() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut burning = burning();
    burning["effect"] = json!({ "effect": path("effect", "spark") });
    let game = status_types(support::game())
        .file("icons/flame.png", testkit::png(32, 32))
        .vfx("spark")
        .row("status_effect", BASE, burning);
    let mut editor = support::open(game, &scratch);
    editor.open_path(&path("status_effect", BASE));
    let mut window = Window::tall();
    let told = window.told(&mut editor);
    let fields = told.thing.map(|thing| thing.fields).unwrap_or_default();
    let picks = fields
        .iter()
        .find(|field| field.pointer == "/effect/effect");
    let picks = picks.expect("the box that picks the effect").rect;
    let drawn = window.frame(&mut editor, Vec::new());
    let triangle = |(text, at): &&(String, egui::Rect)| {
        text == phosphor::PLAY && picks.y_range().contains(at.center().y)
    };
    let triangle = drawn
        .0
        .iter()
        .find(triangle)
        .expect("a triangle")
        .1
        .center();
    let named = |drawn: &support::Drawn| {
        let names = drawn.0.iter().filter(|(text, _)| text == "Spark");
        names.count()
    };
    let at_rest = named(&drawn);
    let plays = |drawn: &support::Drawn| named(drawn) > at_rest;

    let mut press = |at: egui::Pos2| {
        let mut drawn = support::Drawn::default();
        for events in click(at) {
            drawn = window.frame(&mut editor, events);
        }
        drawn
    };
    assert!(plays(&press(triangle)));
    assert!(!plays(&press(triangle)), "pressed again, it ends");
    assert!(plays(&press(triangle)));
    assert!(!plays(&press(egui::pos2(picks.left() - 4.0, picks.top()))));
}

#[test]
fn a_value_that_cannot_be_stays_in_its_box_and_never_reaches_the_file() {
    let game = || {
        support::game()
            .row(
                "shop",
                "stall",
                json!({ "name": "Stall", "buys_back": 100 }),
            )
            .npc("wolf", 10.0, json!({}))
    };
    for (table, name, held, typed, why) in [
        ("shop", "stall", "100", "5.5", "an integer"),
        ("shop", "stall", "100", "many", "an integer"),
        ("shop", "stall", "100", "=-3", "0"),
        ("npc", "wolf", "8", "far", "a float"),
    ] {
        let scratch = tempfile::tempdir().expect("scratch");
        let mut editor = support::open(game(), &scratch);
        let mut page = Page::of(&mut editor, table, name);
        let before = page.file(&mut editor);

        page.type_over(&mut editor, held, typed);

        assert_eq!(page.file(&mut editor), before, "{typed}");
        assert!(
            editor.messages.newest().is_none(),
            "its place says it alone"
        );
        assert!(page.drawn.rect(typed).is_some(), "{:?}", page.drawn);
        let said = |text: &str| text.contains(why);
        assert!(page.drawn.any(said), "{typed}: {:?}", page.drawn);

        page.press(&mut editor, Key::Escape, Modifiers::NONE);
        assert!(page.drawn.rect(held).is_some(), "{:?}", page.drawn);
        assert!(page.drawn.rect(typed).is_none(), "{:?}", page.drawn);
    }
}

/// It moves with that value, and goes once another stands in its place or none does.
#[test]
fn what_cannot_be_belongs_to_the_value_it_was_typed_over() {
    const WRONG: &str = "zzz +";
    let shows = |page: &Page| -> Vec<String> {
        let lines = page.formulas.iter().filter(|line| line.text == WRONG);
        lines.map(|line| line.pointer.clone()).collect()
    };
    let type_wrong = |page: &mut Page, editor: &mut Editor, pointer: &str| {
        let mut lines = page.formulas.iter();
        let line = lines.find(|line| line.pointer == pointer);
        let at = line.expect("its box").rect.center();
        page.type_at(editor, at, WRONG);
        assert_eq!(shows(page), [pointer]);
    };
    let remove = |page: &mut Page, editor: &mut Editor, list: &str, index: usize| {
        let mut lists = page.thing.lists.iter();
        let list = lists.find(|shown| shown.pointer == list).expect("the list");
        let cross = list.rows[index].marks.remove.expect("its cross");
        page.click(editor, cross.center());
    };
    let nowhere: [&str; 0] = [];

    let ware = |item: &str| {
        let coin = json!([{ "item": path("item", "coin") }]);
        json!({ "item": path("item", item), "price": coin })
    };
    let stall = |wares: [&str; 2]| {
        let wares = wares.map(ware);
        let stall = json!({ "name": "Stall", "sells": wares });
        let game = support::game()
            .resource("coin", 100)
            .resource("ore", 100)
            .resource("coal", 100);
        game.row("shop", "stall", stall)
    };
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(stall(["ore", "coal"]), &scratch);
    let editor = &mut editor;
    let mut page = Page::of(editor, "shop", "stall");
    type_wrong(&mut page, editor, "/sells/1/requires");
    remove(&mut page, editor, "/sells", 0);
    assert_eq!(shows(&page), ["/sells/0/requires"], "one above is removed");
    type_wrong(&mut page, editor, "/sells/0/requires");
    editor.undo();
    page.settle(editor);
    assert_eq!(shows(&page), ["/sells/1/requires"], "and is back");
    remove(&mut page, editor, "/sells", 1);
    assert_eq!(shows(&page), nowhere, "its own is removed");
    editor.undo();
    page.settle(editor);
    assert_eq!(shows(&page), nowhere, "what was typed isn't of the game");
    type_wrong(&mut page, editor, "/sells/0/requires");
    remove(&mut page, editor, "/sells", 0);
    assert_eq!(shows(&page), nowhere, "another takes its place");

    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open_as_is(stall(["ore", "ore"]), &scratch);
    let editor = &mut editor;
    let mut page = Page::of(editor, "shop", "stall");
    type_wrong(&mut page, editor, "/sells/0/requires");
    remove(&mut page, editor, "/sells", 0);
    assert_eq!(page.file(editor)["sells"], json!([ware("ore")]));
    assert_eq!(shows(&page), nowhere, "one just like it takes its place");

    let given = script(json!({
        "talk": { "when_talked_to": {}, "to": { "next": "heal" } },
        "heal": { "heal": { "amount": "full", "who": { "type": "creature" } } },
    }));
    let game = support::game().npc("bram", 8.0, json!({ "script": given }));
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(game, &scratch);
    let editor = &mut editor;
    let mut page = Page::of(editor, "npc", "bram");
    let who = "/script/nodes/heal/heal/who";
    let pick = |page: &mut Page, editor: &mut Editor, word: &str| {
        let head = node(&page.thing, word).rect.center_top() + egui::vec2(0.0, 18.0);
        page.click(editor, head);
    };
    pick(&mut page, editor, "heal");
    type_wrong(&mut page, editor, who);
    let mut hands = node(&page.thing, "when_talked_to").hands.iter();
    let player = hands.find(|handed| handed.name == "player");
    let from = player.expect("whom it hands on").at;
    let mut lines = page.formulas.iter();
    let onto = lines.find(|line| line.pointer == who).expect("its box");
    let onto = onto.rect.center();
    let button = |at: egui::Pos2, pressed: bool| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    for event in [
        egui::Event::PointerMoved(from),
        button(from, true),
        egui::Event::PointerMoved(from.lerp(onto, 0.5)),
        egui::Event::PointerMoved(onto),
        button(onto, false),
    ] {
        page.run(editor, vec![event]);
        page.settle(editor);
    }
    assert_eq!(page.file(editor).pointer(who), Some(&told("player")));
    assert_eq!(shows(&page), nowhere, "another is let go on it");
    pick(&mut page, editor, "heal");
    assert_eq!(shows(&page), nowhere, "another is let go on it");
    type_wrong(&mut page, editor, who);
    editor.undo();
    page.settle(editor);
    assert_eq!(shows(&page), nowhere, "what it was typed over is undone");
    editor.redo();
    page.settle(editor);
    assert_eq!(shows(&page), nowhere, "and done again");
    type_wrong(&mut page, editor, who);
    pick(&mut page, editor, "heal");
    page.press(editor, Key::Delete, Modifiers::NONE);
    assert!(page.file(editor).pointer(who).is_none());
    pick(&mut page, editor, "when_talked_to");
    page.press(editor, Key::Slash, Modifiers::COMMAND);
    page.pick(editor, "Heal");
    let mut lines = page.formulas.iter();
    assert!(lines.any(|line| line.pointer == who), "one goes by its key");
    assert_eq!(shows(&page), nowhere, "one of its kind is added");

    let given = script(json!({
        "talk": { "when_talked_to": {}, "to": { "next": "dialogue" } },
        "dialogue": { "dialogue": {
            "text": "Welcome!",
            "answers": [{ "label": "A bed." }, { "label": "Goodbye." }],
        } },
    }));
    let answers = "/script/nodes/dialogue/dialogue/answers";
    for (typed, left) in [(0, None), (1, Some(format!("{answers}/0/requires")))] {
        let game = support::game().npc("bram", 8.0, json!({ "script": given }));
        let scratch = tempfile::tempdir().expect("scratch");
        let mut editor = support::open(game, &scratch);
        let editor = &mut editor;
        let mut page = Page::of(editor, "npc", "bram");
        page.click_on(editor, ["A bed.", "Goodbye."][typed]);
        page.press(editor, Key::Enter, Modifiers::ALT);
        type_wrong(&mut page, editor, &format!("{answers}/{typed}/requires"));
        remove(&mut page, editor, answers, 0);
        assert_eq!(
            shows(&page),
            Vec::from_iter(left),
            "typed on answer {typed}"
        );
        if typed == 0 {
            page.click_on(editor, "Goodbye.");
            page.press(editor, Key::Enter, Modifiers::ALT);
            assert_eq!(page.formulas.len(), 1, "the condition of what is left");
            assert_eq!(shows(&page), nowhere);
        }
    }

    let thing = |lift: f64| {
        let at = json!({ "x": 2.0 * lift, "y": 4.0 });
        json!({ "type": "thing", "prop": path("prop", "crate"), "at": at, "lift": lift })
    };
    let scene = json!([thing(1.0), thing(2.0), thing(3.0)]);
    let game = support::game()
        .prop("crate", testkit::box_footprint(1.0, 1.0))
        .edit_scene(support::AREA, |things| *things = scene);
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(game, &scratch);
    let editor = &mut editor;
    editor.open_page(EditorPage::for_row(AreaDef::TABLE, &area()));
    let mut window = Window::tall();
    support::shown(editor, &area());
    let lift_of = |window: &mut Window, editor: &mut Editor, node: &str| {
        editor.select_nodes(&area(), vec![node.to_owned()]);
        window.frame(editor, Vec::new());
        let fields = window.told(editor).thing.expect("its panel").fields;
        let at = format!("{node}/lift");
        let lift = fields.into_iter().find(|field| field.pointer == at);
        lift.expect("how high it hangs")
    };
    let lift = lift_of(&mut window, editor, "/1").rect.center();
    window.click_at(editor, lift, egui::PointerButton::Primary);
    window.press(editor, Key::A, Modifiers::COMMAND);
    window.type_text(editor, "many");
    window.press(editor, Key::Enter, Modifiers::NONE);
    let mut stands = |editor: &mut Editor| {
        ["/0", "/1"].map(|node| lift_of(&mut window, editor, node).refused.is_some())
    };
    assert_eq!(stands(editor), [false, true]);
    let snapshot = support::shown(editor, &area());
    scene_tree::delete_rows(editor, &snapshot, &["/0".to_owned()]);
    support::settled(editor);
    assert_eq!(
        stands(editor),
        [true, false],
        "what stood before it is deleted"
    );
    editor.undo();
    support::settled(editor);
    assert_eq!(stands(editor), [false, true], "and is back");
}

#[test]
fn a_number_typed_as_a_change_of_what_stood_there_is_worked_out() {
    for (typed, written) in [
        ("+5", 13.0),
        ("-2", 6.0),
        ("+25%", 10.0),
        ("*1.5", 12.0),
        ("=10", 10.0),
        ("8", 8.0),
    ] {
        let scratch = tempfile::tempdir().expect("scratch");
        let game = support::game().npc("wolf", 10.0, json!({}));
        let mut editor = support::open(game, &scratch);
        let mut page = Page::of(&mut editor, "npc", "wolf");

        page.type_over(&mut editor, "8", typed);

        let leash = page.file(&mut editor)["leash"].as_f64();
        assert_eq!(leash, Some(written), "{typed}");
    }
}

/// *On this page* names each heading of the page, not what lies within, wherever the page is
/// scrolled to.
#[test]
fn a_long_page_leads_to_each_of_its_parts() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(valley(), &scratch);
    let wolf = vec![path("npc", "wolf")];
    let window = egui::vec2(1000.0, 300.0);
    let mut page = Page::in_window(&mut editor, "npc", wolf, window);
    let parts = |page: &Page| -> Vec<String> {
        let legend = page.thing.legend.iter();
        legend.map(|(title, ..)| title.clone()).collect()
    };
    let all = parts(&page);
    let named = |title: &str| all.iter().any(|part| part == title);
    assert!(named("Behaviour") && named("Loot"), "{all:?}");
    assert!(!named("Items"), "{all:?}");
    for title in ["Loot", "Skills"] {
        let mut legend = page.thing.legend.iter();
        let part = legend.find(|(part, ..)| part == title);
        let (.., at) = part.expect("the part");
        page.click(&mut editor, at.center());
        assert!(page.drawn.any(|text| text == title), "{:?}", page.drawn);
        assert_eq!(parts(&page), all, "from {title}");
    }
    let places = |page: &Page| -> Vec<egui::Rect> {
        let legend = page.thing.legend.iter();
        legend.map(|(.., at)| *at).collect()
    };
    let in_view = |page: &Page| page.thing.legend.iter().position(|(_, lit, _)| *lit);
    for from in ["the legend", "the bar at the edge of the view"] {
        page.click(&mut editor, page.thing.legend[0].2.center());
        assert_eq!(in_view(&page), Some(0), "at the top");
        let before = places(&page);
        if from == "the legend" {
            page.run(&mut editor, wheel_down(before[1].center()));
            page.settle(&mut editor);
        } else {
            page.click(&mut editor, egui::pos2(window.x - 8.0, window.y - 16.0));
        }
        assert!(in_view(&page) > Some(0), "{from} scrolls the page");
        assert_eq!(places(&page), before, "it stands still, from {from}");
    }
}

/// *On this page* marks every part there is anything of in the window, and is gone where the whole
/// page is.
#[test]
fn on_this_page_marks_all_that_is_in_the_window() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(valley(), &scratch);
    let lit = |editor: &mut Editor, height: f32| -> Vec<bool> {
        let wolf = vec![path("npc", "wolf")];
        let window = egui::vec2(1000.0, height);
        let page = Page::in_window(editor, "npc", wolf, window);
        page.thing.legend.iter().map(|(_, lit, _)| *lit).collect()
    };
    let some = lit(&mut editor, 600.0);
    let first = some.iter().take_while(|lit| **lit).count();
    assert!(first > 1 && first < some.len(), "{some:?}");
    assert!(!some[first..].contains(&true), "one stretch: {some:?}");
    assert_eq!(lit(&mut editor, 6000.0), Vec::<bool>::new());
}

/// A row of a recipe takes more room than a page with a legend leaves in a narrow window.
#[test]
fn on_this_page_never_stands_on_a_field_however_narrow_the_window() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(valley(), &scratch);
    let mut beside = 0;
    for (table, name) in [("recipe_book", "furs"), ("shop", "stall"), ("npc", "wolf")] {
        for width in [1200.0, 1000.0, 900.0, 800.0, 700.0, 600.0] {
            let window = egui::vec2(width, 240.0);
            let page = Page::in_window(&mut editor, table, vec![path(table, name)], window);
            let legend = page.thing.legend.iter().map(|(.., at)| at.left());
            let Some(legend) = legend.reduce(f32::min) else {
                continue;
            };
            assert!(width > 600.0, "{name} has no room for both");
            beside += 1;
            for field in &page.thing.fields {
                let mark = field.mark.unwrap_or(field.rect);
                let ends = field.rect.right().max(mark.right());
                let at = &field.pointer;
                assert!(
                    ends <= legend,
                    "{name}{at} of {width}: {ends} over {legend}"
                );
            }
        }
    }
    assert!(beside > 5, "most windows have room for both: {beside}");
}

#[test]
fn opening_the_page_of_every_kind_and_leaving_it_writes_nothing() {
    let scratch = tempfile::tempdir().expect("scratch");
    let hostile = json!({ "set_attitude": { "attitude": "hostile" } });
    let hunts = json!({ "script": chain(json!({ "when_started": {} }), json!([hostile])) });
    let game = statuses(json!({}))
        .item("ore", json!({ "category": "material" }))
        .prop("lamp", json!([]))
        .quest("letter", json!({}))
        .vfx("spark")
        .shader("glow")
        .sword()
        .group("lamps", json!([{ "type": "thing", "prop": path("prop", "lamp"), "at": { "x": 0.0, "y": 0.0 } }]))
        .memory("bribed", "never")
        .routine("hunts", hunts);
    let mut editor = support::open(game, &scratch);
    let shapes = SchemaShapes::load();
    let mut opened = 0;
    for table in shapes.tables.keys() {
        let index = support::files(&mut editor).index();
        let Some(first) = index.paths_of(table).next().map(str::to_owned) else {
            continue;
        };
        opened += 1;
        let mut frames = Frames::new(egui::vec2(1000.0, 1400.0));
        support::settle(&mut editor, |editor| {
            frames.run(Vec::new(), |ui| {
                row_form::show_row(editor, ui, table, &first)
            });
        });
        support::files(&mut editor);
        let project = editor.project.as_ref().expect("a project");
        assert!(
            project.history.steps().is_empty(),
            "{table}: opening {first} wrote something"
        );
    }
    assert!(
        opened > 15,
        "the game holds a thing of most kinds: {opened}"
    );
}

/// A way to fight made from a creature's page takes the place of the one it had, as one step.
#[test]
fn a_creature_fights_a_new_way_made_on_its_page_in_place_of_its_own() {
    let scratch = tempfile::tempdir().expect("scratch");
    let hostile = json!({ "set_attitude": { "attitude": "hostile" } });
    let hunts = json!({ "script": chain(json!({ "when_started": {} }), json!([hostile])) });
    let shares = |routine: &str| json!({ "routine": path("routine", routine) });
    let wolf = json!({ "routines": [shares("hunts"), shares("barks")] });
    let barks = json!({ "script": chain(json!({ "when_told": {} }), json!([{ "wait": { "seconds": 1 } }])) });
    let game = support::game()
        .routine("hunts", hunts)
        .routine("barks", barks)
        .npc("wolf", 10.0, wolf);
    let mut editor = support::open(game, &scratch);
    let mut page = Page::of(&mut editor, "npc", "wolf");
    let before = page.file(&mut editor);
    let way = page.drawn.following("How it fights", "Hunts");
    page.click(&mut editor, way);
    let new = page.drawn.choice("New way to fight…");
    page.click(&mut editor, new);
    assert_eq!(support::refused(&mut editor), None);
    let file = page.file(&mut editor);
    let routines = file["routines"].as_array().expect("its routines").clone();
    let [made, kept] = routines.as_slice() else {
        panic!("one in place of the other: {file}");
    };
    assert_eq!(*kept, shares("barks"));
    assert!(*made != shares("hunts"), "{file}");
    assert!(
        page.drawn.rect("Doesn't fight").is_none(),
        "{:?}",
        page.drawn
    );
    editor.undo();
    assert_eq!(page.file(&mut editor), before, "one step brings it back");
}

/// Only the way it fights changes hands, in the place the one before had among its routines and
/// told by name: the new one takes over what both ask for, and says what it lacks where the one before had nothing to give.
#[test]
fn a_creature_put_to_fight_another_way_keeps_what_both_ask_for_and_its_other_routines() {
    let scratch = tempfile::tempdir().expect("scratch");
    let stands = json!({ "set_attitude": { "attitude": "hostile" } });
    let near = json!({ "type": "nearest", "among": "characters", "within": told("sight") });
    let attack = json!({ "attack": { "target": near, "within": 5, "priority": 5 } });
    let sight = json!({});
    let tether = json!({ "default": 20 });
    let starts = |steps: Value| chain(json!({ "when_started": {} }), steps);
    let answers = json!({ "attack": { "target": told("attacker"), "within": 5, "priority": 8 } });
    let shares = |routine: &str| json!({ "routine": path("routine", routine) });
    let sees =
        |routine: &str| json!({ "routine": path("routine", routine), "with": { "sight": 8 } });
    let game = support::game()
        .routine(
            "hunts",
            json!({ "asks": { "sight": sight, "tether": tether }, "script": starts(json!([stands, attack])) }),
        )
        .routine(
            "guards",
            json!({ "asks": { "sight": sight }, "script": starts(json!([stands, attack])) }),
        )
        .routine("idles", json!({ "script": starts(json!([stands])) }))
        .routine("reacts", json!({ "script": chain(json!({ "when_attacked": {} }), json!([answers])) }))
        .npc("wolf", 10.0, json!({ "routines": [sees("hunts"), shares("reacts")] }));
    let mut editor = support::open(game, &scratch);
    let narrow = egui::vec2(620.0, 3000.0);
    let mut page = Page::in_window(&mut editor, "npc", vec![path("npc", "wolf")], narrow);

    let label = page.drawn.rect("How it fights").expect("its label");
    let second = page.drawn.rect("Tether").expect("the second input");
    let first = page.drawn.rect("Sight").expect("the first input");
    assert!(second.top() > first.bottom(), "no room beside the first");
    for (text, rect) in &page.drawn.0 {
        assert!(
            *rect == label || !rect.intersects(label),
            "{text:?} lies on the label: {:?}",
            page.drawn
        );
    }

    let mut fights = "Hunts";
    for (way, held) in [
        ("Guards", sees("guards")),
        ("Idles", shares("idles")),
        ("Guards", shares("guards")),
    ] {
        let now = page.drawn.following("How it fights", fights);
        page.click(&mut editor, now);
        let picked = page.drawn.choice(way);
        page.click(&mut editor, picked);
        assert_eq!(support::refused(&mut editor), None, "{way}");
        let file = page.file(&mut editor);
        assert_eq!(file["routines"], json!([held, shares("reacts")]), "{way}");
        let project = editor.project.as_ref().expect("a project");
        let done = project.history.steps().last().expect("a step");
        assert_eq!(done.words, format!("wolf · {fights} → {way}"));
        fights = way;
    }
    let needs = page.problems(&mut editor);
    assert!(needs.contains("sight"), "{needs}");
}

/// A shader draws only in the place it is built for, so its page plays an effect's alone.
#[test]
fn a_shaders_page_plays_it_where_it_draws_an_effect_and_says_where_any_other_shows() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = support::game()
        .vfx("spark")
        .shader("glow")
        .shader_on("plate", Stage::TEXT);
    let mut editor = support::open(game, &scratch);
    for (name, plays) in [("glow", true), ("plate", false)] {
        editor.open_path(&path("shader", name));
        let drawn = Window::new(1600.0).frame(&mut editor, Vec::new());
        assert_eq!(
            drawn.any(|text| text == "Played on"),
            plays,
            "{name}: {drawn:?}"
        );
        let elsewhere = drawn.any(|text| text.contains("shows where it is used"));
        assert_eq!(elsewhere, !plays, "{name}: {drawn:?}");
    }
}

#[test]
fn basing_a_thing_on_another_and_making_it_stand_alone_change_no_value_it_has() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = statuses(json!({})).row(
        "status_effect",
        "aflame",
        json!({
            "name": "Aflame",
            "icon": "icons/flame.png",
            "kind": "smoke",
            "description": "It burns",
        }),
    );
    let mut editor = support::open(game, &scratch);
    let laid = |editor: &Editor, key: &str| {
        let mut fields = editor.fields_json(key).expect("the status");
        fields.as_object_mut().expect("fields").remove("based_on");
        fields
    };
    let mut page = Page::of(&mut editor, "status_effect", "aflame");
    let before = laid(&editor, page.key());

    page.click_on(&mut editor, "Based on —");
    page.click_on(&mut editor, "Burning");

    assert_eq!(laid(&editor, page.key()), before);
    let file = page.file(&mut editor);
    assert_eq!(
        file,
        json!({
            "based_on": path("status_effect", BASE),
            "name": "Aflame",
            "kind": "smoke",
            "pop_colour": null,
        })
    );

    let off = page.thing.based_on.as_ref().and_then(|based| based.off);
    page.click(&mut editor, off.expect("a cross beside the base").center());
    assert_eq!(laid(&editor, page.key()), before);
    assert_eq!(page.file(&mut editor)["based_on"], Value::Null);

    let page = Page::of(&mut editor, "status_effect", BASE);
    assert_eq!(page.thing.bases, [path("status_effect", BASED)]);
    assert!(
        page.drawn.rect("1 based on this").is_some(),
        "{:?}",
        page.drawn
    );
}

#[test]
fn a_thing_that_lacks_what_it_needs_is_set_right_on_its_page() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = statuses(json!({})).row(
        "status_effect",
        "chilled",
        json!({ "name": "Chilled", "description": "Cold" }),
    );
    let mut editor = support::open_as_is(game, &scratch);
    let mut page = Page::of(&mut editor, "status_effect", "chilled");
    let needs = page.problems(&mut editor);
    assert!(
        needs.contains("an icon") && needs.contains("a kind"),
        "{needs}"
    );
    assert!(matches!(
        page.field("/kind").stands.state(),
        FieldState::Needed
    ));

    page.type_over(&mut editor, "Cold", "Bitter cold");
    assert_eq!(page.file(&mut editor)["description"], "Bitter cold");
}

#[test]
fn a_page_stays_where_it_was_scrolled_to_as_the_check_says_what_its_thing_needs() {
    let scratch = tempfile::tempdir().expect("scratch");
    let line = |n: usize| format!("{n}{}", " bottles of beer on the wall".repeat(6));
    let mut says: Vec<Value> = (0..12)
        .map(|n| json!({ "dialogue": { "text": line(n) } }))
        .collect();
    says.push(json!({ "wait": { "seconds": 1 } }));
    let talks = chain(json!({ "when_talked_to": { "reach": 2.0 } }), json!(says));
    let game = support::game().npc("wolf", 10.0, json!({ "script": talks }));
    let mut editor = support::open(game, &scratch);
    let mut window = Window::new(1600.0);
    let wolf = path("npc", "wolf");
    editor.open_path(&wolf);
    let page = window.frame(&mut editor, Vec::new()).leftmost("Stats");
    for _ in 0..20 {
        window.frame(&mut editor, support::wheel_down(page));
    }
    let said = |drawn: &support::Drawn| drawn.seen("Script").map(|line| line.top());
    let stood = said(&window.frame(&mut editor, Vec::new()));
    assert!(stood.is_some(), "the end of the page is in view");

    let files = support::files(&mut editor).clone();
    let mut edit = ContentEdit::new("Wait for no time told");
    edit.update_json(&files, &fields_file(&wolf), |fields| {
        let waits = fields.pointer_mut("/script/nodes/wait/wait");
        *waits.expect("the wait after the last line") = json!({});
        Some(())
    })
    .expect("the wolf is there");
    editor.try_apply(edit).expect("applies");
    support::settled(&mut editor);

    let drawn = window.frame(&mut editor, Vec::new());
    assert!(drawn.any(|text| text == "Has problems."), "{drawn:?}");
    assert_eq!(said(&drawn), stood);
}

#[test]
fn what_is_typed_while_the_edit_before_it_is_still_checked_is_kept() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = support::game()
        .resource("ore", 10)
        .row("skill", "bite", json!({ "name": "Bite" }))
        .routine(
            "fights",
            json!({ "script": script(json!({
                "when_near": { "when_near": { "within": 5.0 }, "to": { "next": "use_skills" } },
                "use_skills": { "use_skills": { "on": told("approacher") } },
            })) }),
        )
        .npc(
            "wolf",
            10.0,
            json!({
                "skills": [{ "skill": path("skill", "bite") }],
                "routines": [{ "routine": path("routine", "fights") }],
                "drops": [{}],
            }),
        );
    let mut editor = support::open_as_is(game, &scratch);
    let mut window = Window::tall();
    let wolf = path("npc", "wolf");
    editor.open_path(&wolf);
    let told = window.told(&mut editor);
    let fields = told.thing.expect("the page").fields;
    let at = |pointer: &str| {
        let field = fields.iter().find(|field| field.pointer == pointer);
        field.expect("a box of the row").rect.center()
    };
    window.click_at(
        &mut editor,
        at("/drops/0/count"),
        egui::PointerButton::Primary,
    );
    window.press(&mut editor, Key::A, Modifiers::COMMAND);
    window.type_text(&mut editor, "2");
    window.press(&mut editor, Key::Enter, Modifiers::NONE);
    assert!(
        editor
            .project
            .as_ref()
            .is_some_and(|project| project.loading())
    );
    window.click_at(
        &mut editor,
        at("/drops/0/chance"),
        egui::PointerButton::Primary,
    );
    window.type_text(&mut editor, "25");

    // The page comes to say above the box that nothing uses the skills.
    let files = support::files(&mut editor).clone();
    let mut edit = ContentEdit::new("Take the routine");
    edit.update_json(&files, &fields_file(&wolf), |fields| {
        fields.as_object_mut()?.shift_remove("routines");
        Some(())
    })
    .expect("the wolf is there");
    let _ = editor.try_apply(edit);
    support::files(&mut editor);
    let drawn = window.frame(&mut editor, Vec::new());
    assert!(drawn.rect("Nothing uses these skills").is_some());
    window.press(&mut editor, Key::Enter, Modifiers::NONE);

    support::files(&mut editor);
    let row = file_of(&mut editor, &wolf)["drops"][0].clone();
    assert_eq!(row, json!({ "count": 2, "chance": 25.0 }));
}

#[test]
fn a_row_of_a_list_is_moved_copied_and_taken_away_by_the_keys() {
    let wares = |names: &[&str]| -> Value {
        let coin = json!([{ "item": path("item", "coin") }]);
        let ware = |name: &&str| json!({ "item": path("item", name), "price": coin });
        names.iter().map(ware).collect()
    };
    for (pressed, held, left) in [
        (Key::ArrowDown, Modifiers::ALT, ["coal", "ore"].as_slice()),
        (Key::Delete, Modifiers::NONE, &["coal"]),
    ] {
        let scratch = tempfile::tempdir().expect("scratch");
        let game = ["coin", "ore", "coal"]
            .into_iter()
            .fold(support::game(), |game, item| game.resource(item, 100))
            .row(
                "shop",
                "stall",
                json!({ "name": "Stall", "sells": wares(&["ore", "coal"]) }),
            );
        let mut editor = support::open(game, &scratch);
        let mut page = Page::of(&mut editor, "shop", "stall");
        let mut lists = page.thing.lists.iter();
        let sells = lists.find(|list| list.pointer == "/sells");
        let row = sells.expect("what it sells").rows[0].rect;

        page.click(&mut editor, row.right_bottom() - egui::vec2(3.0, 3.0));
        page.press(&mut editor, pressed, held);

        assert_eq!(page.file(&mut editor)["sells"], wares(left), "{pressed:?}");
    }

    let scratch = tempfile::tempdir().expect("scratch");
    let many = ["ore"].into_iter().chain(["coal"; 40]).collect::<Vec<_>>();
    let game = ["coin", "ore", "coal"]
        .into_iter()
        .fold(support::game(), |game, item| game.resource(item, 100))
        .row(
            "shop",
            "stall",
            json!({ "name": "Stall", "sells": wares(&many) }),
        );
    let mut editor = support::open(game, &scratch);
    let window = egui::vec2(1000.0, 500.0);
    let mut page = Page::in_window(&mut editor, "shop", vec![path("shop", "stall")], window);
    let first = |page: &Page| {
        let mut lists = page.thing.lists.iter();
        let sells = lists.find(|list| list.pointer == "/sells");
        sells.expect("what it sells").rows[0].rect
    };
    let row = first(&page);
    page.click(&mut editor, row.right_bottom() - egui::vec2(3.0, 3.0));
    for _ in 0..3 {
        page.run(&mut editor, wheel_down(egui::pos2(500.0, 250.0)));
        page.settle(&mut editor);
    }
    assert!(!first(&page).is_positive(), "it is out of sight");
    page.press(&mut editor, Key::Delete, Modifiers::NONE);
    assert_eq!(
        page.file(&mut editor)["sells"],
        wares(&many[1..]),
        "the row pressed is the one taken away wherever the page is scrolled to"
    );
}

#[test]
fn tab_walks_every_box_of_a_page_from_the_top_down_and_keeps_what_it_is_on_in_sight() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = support::game().npc("wolf", 10.0, json!({}));
    let mut editor = support::open(game, &scratch);
    let window = egui::vec2(1000.0, 500.0);
    let mut page = Page::in_window(&mut editor, "npc", vec![path("npc", "wolf")], window);
    let top = |pointer: &str| page.field(pointer).rect.top();
    let mut drawn = ["/size", "/stats/health", "/leash"];
    drawn.sort_by(|a, b| top(a).total_cmp(&top(b)));
    let mut reached: Vec<String> = Vec::new();
    for _ in 0..120 {
        page.press(&mut editor, Key::Tab, Modifiers::NONE);
        for _ in 0..20 {
            page.run(&mut editor, Vec::new());
        }
        let Some(at) = page.focused() else {
            continue;
        };
        assert!(
            (0.0..window.y).contains(&at.center().y),
            "out of sight at {at:?} after {reached:?}"
        );
        let on = page.thing.fields.iter();
        let on = on.filter(|field| field.rect.contains(at.center()));
        if let Some(field) = on.min_by(|a, b| a.rect.area().total_cmp(&b.rect.area()))
            && !reached.contains(&field.pointer)
        {
            reached.push(field.pointer.clone());
        }
    }
    let place = |pointer: &str| reached.iter().position(|reached| reached == pointer);
    let [size, health, leash] = ["/size", "/stats/health", "/leash"].map(|pointer| {
        place(pointer).unwrap_or_else(|| panic!("{pointer} is reached: {reached:?}"))
    });
    let mut down = [size, health, leash];
    down.sort_unstable();
    assert_eq!(drawn.map(|pointer| place(pointer).expect("reached")), down);
}

#[test]
fn every_value_of_every_kind_has_a_control_and_says_what_empty_means() {
    let shapes = SchemaShapes::load();
    let mut found = Vec::new();
    for (table, shape) in &shapes.tables {
        Walk::new(&shape.shape, &mut found).of(&shape.shape, table);
    }
    Walk::new(&shapes.settings, &mut found).of(&shapes.settings, "game.settings");
    Walk::new(&shapes.rules, &mut found).of(&shapes.rules, "rules");
    found.sort();
    found.dedup();
    assert!(
        found.is_empty(),
        "{} fields:\n{}",
        found.len(),
        found.join("\n")
    );
}

/// A field nobody sorted would stand under whatever heading happens to be the page's last.
#[test]
fn every_field_of_every_kind_stands_under_a_heading_of_its_page() {
    let shapes = SchemaShapes::load();
    let names = |root: &Value, shape: &Value| -> Vec<String> {
        let fields = schema::properties(schema::non_null(root, shape));
        fields.into_iter().map(|(name, _)| name.clone()).collect()
    };
    let mut unsorted = Vec::new();
    for (table, shape) in &shapes.tables {
        let fields = names(&shape.shape, &shape.shape);
        let has_heading = |field: &String| categories::heading_of(table, field).is_some();
        // A kind of few values, or one with a page of its own making, has no headings at all.
        if !fields.iter().any(has_heading) {
            continue;
        }
        let left = fields.into_iter().filter(|field| !has_heading(field));
        unsorted.extend(left.map(|field| format!("{table}/{field}")));
    }
    for module in shapes.scene_variants() {
        let kind = AreaModuleKind::from_str(&module.tag).expect("a kind of module");
        let fields = names(&shapes.scene_module, module.schema).into_iter();
        let own = fields.filter(|field| field != "type");
        let left = own.filter(|field| categories::placed_heading_of(kind, field).is_none());
        unsorted.extend(left.map(|field| format!("{}/{field}", module.tag)));
    }
    assert!(unsorted.is_empty(), "{}", unsorted.join("\n"));
}

/// Whether what stands at `at` is of a kind whose explanations are held to a designer's words.
fn in_plain_words(at: &str) -> bool {
    const KINDS: [&str; 9] = [
        "class",
        "game.settings",
        "item",
        "recipe_book",
        "rules",
        "shop",
        "skill",
        "status_effect",
        "test_character",
    ];
    at.split(['/', '<'])
        .next()
        .is_some_and(|kind| KINDS.contains(&kind))
}

/// A walk through every value a kind's type describes.
struct Walk<'a> {
    root: &'a Value,
    /// The types on the way to where it stands, as some hold themselves.
    within: Vec<&'a Value>,
    found: &'a mut Vec<String>,
}

impl<'a> Walk<'a> {
    fn new(root: &'a Value, found: &'a mut Vec<String>) -> Walk<'a> {
        Walk {
            root,
            within: Vec::new(),
            found,
        }
    }

    fn of(&mut self, schema: &'a Value, at: &str) {
        let schema = schema::non_null(self.root, schema);
        let within = self
            .within
            .iter()
            .any(|around| std::ptr::eq(*around, schema));
        if within || self.is_drawn_apart(schema) {
            return;
        }
        self.within.push(schema);
        if !forms::has_one_control(schema) {
            match schema::kind(self.root, schema) {
                SchemaKind::Object => self.fields(schema, at),
                SchemaKind::Array(_) if let Some(cells) = schema::cells(self.root, schema) => {
                    for cell in cells {
                        self.of(cell, &format!("{at}/*"));
                    }
                }
                SchemaKind::Array(items) => self.of(items, &format!("{at}/*")),
                SchemaKind::Map(values) => self.of(values, &format!("{at}/*")),
                SchemaKind::Union(variants) => {
                    for variant in variants {
                        let at = format!("{at}<{}>", variant.tag);
                        self.fields(schema::resolve(self.root, variant.schema), &at);
                    }
                }
                SchemaKind::Choice(among) => {
                    let alike: Vec<String> = among.iter().map(|one| schema::told_as(one)).collect();
                    for (index, choice) in among.into_iter().enumerate() {
                        let told = schema::told_as(choice);
                        if alike.iter().filter(|other| **other == told).count() > 1 {
                            self.found
                                .push(format!("{at}: two choices are both {told}"));
                        }
                        let at = format!("{at}<{index}>");
                        if told == "Object" {
                            self.found.push(format!("{at}: no name but {told}"));
                        }
                        self.of(choice, &at);
                    }
                }
                SchemaKind::Any | SchemaKind::Null => self.found.push(format!("{at}: no control")),
                _ => {}
            }
        }
        self.within.pop();
    }

    /// Whether `schema` is a vocabulary of what a thing does, or may be one: the nodes of a script
    /// are drawn by the view of it and what is worked out is typed as one line, neither as fields of
    /// a page.
    fn is_drawn_apart(&self, schema: &Value) -> bool {
        let vocabularies: Vec<&Value> = ["ScriptNode", "WhileRow", "Formula"]
            .iter()
            .filter_map(|vocabulary| self.root.pointer(&format!("/$defs/{vocabulary}")))
            .collect();
        let alternatives = ["anyOf", "oneOf"]
            .iter()
            .filter_map(|among| schema.get(*among)?.as_array())
            .flatten()
            .map(|alternative| schema::resolve(self.root, alternative));
        std::iter::once(schema).chain(alternatives).any(|held| {
            vocabularies
                .iter()
                .any(|defined| std::ptr::eq(*defined, held))
        })
    }

    fn fields(&mut self, schema: &'a Value, at: &str) {
        let tag = schema::tag_of(schema).map(|(tag, _)| tag);
        let required = schema::required(schema);
        for (name, field) in schema::properties(schema) {
            if tag.as_ref() == Some(name) || name == "based_on" || name == "id" {
                continue;
            }
            let at = format!("{at}/{name}");
            if let Some(said) = forms::explanation(self.root, field)
                && in_plain_words(&at)
                && said.contains(['`', '_'])
            {
                let said = format!("{at}: says it in the words of code: {said}");
                self.found.push(said);
            }
            let optional = !required.contains(&name.as_str()) || schema::is_optional(field);
            let essential = SchemaMark::Essential.is_on(field);
            let silent =
                schema::blank_words(self.root, field).is_none() && schema::usual(field).is_none();
            if optional && !essential && silent && forms::is_on_a_row(self.root, field) {
                self.found.push(format!("{at}: says not what empty means"));
            }
            self.of(field, &at);
        }
    }
}

/// A wolf that leaves ore as it falls, a cub that takes its drops, and a stray with drops of its own.
fn litter() -> Game {
    let drops = |amount: u32| json!([{ "item": path("item", "ore"), "count": amount }]);
    let based = |name: &str| json!({ "based_on": path("npc", "wolf"), "name": name });
    let mut stray = based("Stray");
    stray["drops"] = drops(3);
    support::game()
        .resource("ore", 10)
        .npc("wolf", 10.0, json!({ "drops": drops(1) }))
        .row("npc", "cub", based("Cub"))
        .row("npc", "stray", stray)
}

#[test]
fn a_list_under_a_creature_follows_its_base_whole_until_its_first_change_makes_the_list_its_own() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(litter(), &scratch);
    let mut page = Page::of(&mut editor, "npc", "cub");
    let stands = page.field("/drops").stands.clone();
    let from = matches!(stands.state(), FieldState::Inherited { from, .. } if from == "from wolf");
    assert!(from, "{stands:?}");
    assert!(page.drawn.rect("Its own list").is_none());

    page.add_to(&mut editor, "/drops");
    assert!(page.file(&mut editor)["drops"].is_array());
    assert!(
        page.drawn.rect("Its own list").is_some(),
        "{:?}",
        page.drawn
    );
    page.mark(&mut editor, "/drops");
    assert!(
        page.file(&mut editor).get("drops").is_none(),
        "it goes back whole"
    );
}

#[test]
fn a_row_added_to_a_list_others_take_asks_which_one_it_is_and_says_who_takes_it() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(litter(), &scratch);
    let mut page = Page::of(&mut editor, "npc", "wolf");
    let said = "Cub takes this row too. Stray has a list of its own.";
    assert!(page.drawn.rect(said).is_none());
    let under_the_head = |page: &Page| page.thing.fields.first().map(|field| field.rect.top());
    let stood = under_the_head(&page);

    page.add_to(&mut editor, "/drops");

    assert!(page.drawn.rect(said).is_some(), "{:?}", page.drawn);
    let asks = |page: &Page| page.picker.as_ref().map(|picker| picker.pointer.clone());
    let which = asks(&page);
    assert_eq!(which.as_deref(), Some("/drops/1/item"), "it lands asking");
    let added = page.file(&mut editor)["drops"][1].clone();
    assert!(
        added.get("item").is_none(),
        "{added}: only its maker knows which"
    );
    let needs = page.problems(&mut editor);
    assert!(needs.contains("an item"), "{needs}");
    assert_eq!(
        under_the_head(&page),
        stood,
        "the line that says so has its place kept, so nothing under it moves when it comes"
    );
    editor.open_path(&path("npc", "wolf"));
    let drawn = Window::new(1600.0).frame(&mut editor, Vec::new());
    let said = |(text, _): &&(String, egui::Rect)| text == "Has problems.";
    assert_eq!(
        drawn.0.iter().filter(said).count(),
        1,
        "its window says so once: {drawn:?}"
    );
    let drops = page
        .thing
        .lists
        .iter()
        .find(|list| list.pointer == "/drops");
    let grips = drops
        .expect("the drops")
        .rows
        .iter()
        .filter(|row| row.marks.grip.is_some());
    assert_eq!(grips.count(), 0, "its order means nothing");

    page.pick(&mut editor, "ore");
    let item = page.file(&mut editor)["drops"][1]["item"].clone();
    assert_eq!(item, json!(path("item", "ore")), "what is picked is it");

    let mut page = Page::of(&mut editor, "npc", "stray");
    page.add(&mut editor, "skills");
    let which = asks(&page);
    let first = Some("/skills/0/skill");
    assert_eq!(which.as_deref(), first, "so does the first row of a part");
    let skills = page.thing.lists.iter();
    let mut skills = skills.filter(|list| list.pointer == "/skills");
    let open = skills.next().and_then(|list| list.rows.first()?.open);
    assert_eq!(open, Some(true), "a row of more than its thing lands open");

    let scratch = tempfile::tempdir().expect("scratch");
    let game = litter().quest(
        "nets",
        json!({ "blurb": "Go.", "goals": [], "hand_over": "Done." }),
    );
    let mut editor = support::open(game, &scratch);
    let mut page = Page::of(&mut editor, "quest", "nets");
    page.add_to(&mut editor, "/goals");
    let goal = page.file(&mut editor)["goals"][0].clone();
    assert!(goal.get("bring").is_some(), "{goal}");
    assert!(
        !goal.to_string().contains(&path("item", "ore")),
        "{goal}: however deep it stands in the row"
    );
    assert_eq!(asks(&page).as_deref(), Some("/goals/0/bring/item"));
}

/// A number of a file is no measure to round: the game plays by every digit of it.
#[test]
fn a_number_is_said_as_its_file_writes_it_on_a_page_in_the_table_and_among_several() {
    let scratch = tempfile::tempdir().expect("scratch");
    let fast = |speed: f64| {
        let stats = json!({ "max_health": 10.0, "damage": 6.0, "attack_speed": speed });
        json!({ "stats": stats })
    };
    let game = support::game()
        .npc("wolf", 10.0, fast(1.9000001))
        .npc("boar", 10.0, fast(9.0));
    let mut editor = support::open(game, &scratch);
    let says = |page: &Page, at: &str| page.field(at).value.clone().unwrap_or_default();
    let speed = "/stats/attack_speed";

    let page = Page::of(&mut editor, "npc", "wolf");
    assert_eq!(says(&page, speed), "1.9000001", "every digit of it");
    let page = Page::of(&mut editor, "npc", "boar");
    assert_eq!(says(&page, speed), "9", "a whole one without decimals");

    let sheet = Sheet::of(&mut editor, "npc");
    let (wolf, _) = sheet.named("wolf");
    let cell = sheet.cell(&wolf, "Stats · Attack speed").0;
    assert_eq!(cell, "1.9000001", "in the table");

    let both = vec![path("npc", "wolf"), path("npc", "boar")];
    let page = Page::at(&mut editor, "npc", both);
    assert_eq!(says(&page, speed), "mixed · 1.9000001–9");
}

/// What a creature, a quest, a command and a routine are about stands on their pages from the
/// start, under the names their kinds give and with their name in the head alone, and the rest
/// is offered by name, in the order of the kind.
#[test]
fn the_pages_of_a_creature_a_quest_a_command_and_a_routine_start_with_what_they_are_about() {
    let scratch = tempfile::tempdir().expect("scratch");
    let pup = json!({
        "name": "Pup",
        "look": { "body": path("body", "wolf") },
        "stats": { "max_health": 12.0 },
    });
    let hunt = json!({
        "name": "Hunt",
        "blurb": "Thin them out.",
        "goals": [
            { "task": { "task": "read", "label": "Read it" } },
            { "defeat": { "npc": path("npc", "pup"), "count": 1 } },
        ],
        "reward": { "xp": 4 },
        "hand_over": "Done.",
    });
    let waits = |heading: &str| json!({ "script": chain(json!({ heading: {} }), json!([{ "wait": { "seconds": 1 } }])) });
    let game = support::game()
        .npc("wolf", 10.0, json!({}))
        .row("npc", "pup", pup)
        .quest("hunt", hunt)
        .row("command", "hello", waits("when_sent"))
        .routine("hunts", waits("when_started"))
        .edit_scene(support::AREA, |scene| {
            let ground =
                json!([{ "x": 1.0, "y": 1.0 }, { "x": 7.0, "y": 1.0 }, { "x": 7.0, "y": 7.0 }]);
            let den = json!({
                "type": "life",
                "name": "The den",
                "who": [{ "what": path("npc", "pup") }],
                "outline": ground,
                "count": 1,
            });
            scene.as_array_mut().expect("a scene").push(den);
        });
    let mut editor = support::open(game, &scratch);
    let labelled = |page: &Page, at: &str| page.field(at).label.clone();
    let stands = |page: &Page, at: &str| page.thing.fields.iter().any(|field| field.pointer == at);
    let offered = |page: &mut Page, editor: &mut Editor, typed: &str| {
        let stood = page.drawn.0.clone();
        page.click_on(editor, "+ Add");
        page.type_text(editor, typed);
        let opened = page.drawn.0.iter().filter(|text| !stood.contains(text));
        let names: Vec<&str> = opened.map(|(text, _)| text.as_str()).collect();
        let names = names.join(" · ");
        page.press(editor, Key::Escape, Modifiers::NONE);
        names
    };
    let in_order = |rest: &str, names: &[&str]| {
        let place = |name: &&str| rest.find(name).unwrap_or_else(|| panic!("{name}: {rest}"));
        let places: Vec<usize> = names.iter().map(place).collect();
        assert!(places.is_sorted(), "{names:?} in this order: {rest}");
    };

    let mut page = Page::of(&mut editor, "npc", "pup");
    assert_eq!(labelled(&page, "/stats/max_health"), "Max health");
    let rows = [
        "/name",
        "/look",
        "/size",
        "/stats/max_health",
        "/stats/damage",
        "/xp",
    ];
    let tops = rows.map(|at| page.field(at).rect.top());
    assert!(tops.is_sorted(), "{rows:?} in this order: {tops:?}");
    assert!(!stands(&page, "/leash"), "it waits to be added");
    in_order(
        &offered(&mut page, &mut editor, ""),
        &[
            "Nameplate",
            "In its hands",
            "Voice",
            "Skills",
            "Drops",
            "Climbs",
            "Leash",
            "Away at times",
            "While alive",
        ],
    );
    assert_eq!(labelled(&page, "/xp"), "Experience");
    page.type_in(&mut editor, "/xp", "8");
    let written = page.file(&mut editor);
    assert_eq!(written["xp"], json!(8));
    assert!(written.get("drops").is_none(), "{written}");
    assert_eq!(
        written["stats"],
        json!({ "max_health": 12.0 }),
        "nothing else"
    );

    let mut page = Page::of(&mut editor, "quest", "hunt");
    let titles = [
        ("/category", "Category"),
        ("/art", "Picture"),
        ("/blurb", "Text"),
        ("/hand_over", "Words when handing in"),
        ("/reward/xp", "Experience"),
    ];
    for (at, title) in titles {
        assert_eq!(labelled(&page, at), title);
    }
    let tops = titles.map(|(at, _)| page.field(at).rect.top());
    assert!(tops.is_sorted(), "in this order: {tops:?}");
    let rest = offered(&mut page, &mut editor, "");
    in_order(
        &rest,
        &[
            "Shown on the card",
            "Card",
            "Hidden until",
            "Refused unless",
            "Given at the start",
            "Time limit",
            "Every day",
            "Drops while on it",
            "Also takes",
            "Pick one",
        ],
    );
    let lasts = offered(&mut page, &mut editor, "while it");
    assert!(
        !lasts.contains("While it lasts"),
        "nothing of it lasts: {lasts}"
    );
    let does = page.drawn.rect("Behaviour");
    assert!(does.is_none(), "silent until it does: {:?}", page.drawn);

    let mut page = Page::of(&mut editor, "command", "hello");
    assert_eq!(labelled(&page, "/roles"), "Who may send it");
    assert_eq!(page.field("/roles").value.as_deref(), Some("everyone"));
    let rest = offered(&mut page, &mut editor, "");
    in_order(&rest, &["Refused unless", "Wait between"]);
    assert!(
        !rest.contains("While it lasts"),
        "nothing of it lasts: {rest}"
    );

    page.add_to(&mut editor, "/inputs");
    page.click(&mut editor, page.field("/inputs/0/takes").rect.center());
    for (takes, can) in [
        ("Integer", true),
        ("Player (in area)", true),
        ("Sound", false),
    ] {
        let offered = page.drawn.rect(takes).is_some();
        assert_eq!(offered, can, "a player types {takes}: {:?}", page.drawn);
    }

    page.click(
        &mut editor,
        page.drawn.rect("Integer").expect("integer").center(),
    );
    let left_out = |page: &Page| {
        page.thing
            .fields
            .iter()
            .any(|at| at.pointer == "/inputs/0/default")
    };
    assert!(!left_out(&page), "what has to be typed has no default");
    page.click_on(&mut editor, "Yes");
    assert!(left_out(&page));
    page.type_in(&mut editor, "/inputs/0/default", "3");
    let input = &page.file(&mut editor)["inputs"][0];
    assert_eq!(input["takes"], "integer");
    assert_eq!(
        (&input["optional"], &input["default"]),
        (&json!(true), &json!(3))
    );

    let mut page = Page::of(&mut editor, "routine", "hunts");
    for stands in ["Parameters", "+ Add", "Script"] {
        assert!(
            page.drawn.rect(stands).is_some(),
            "{stands}: {:?}",
            page.drawn
        );
    }
    assert!(offered(&mut page, &mut editor, "while").contains("While it lasts"));

    let from_the_start = [
        (
            "npc",
            &["/look", "/size", "/stats/max_health"][..],
            &["How it fights"][..],
        ),
        (
            "quest",
            &["/art", "/blurb", "/goals", "/reward", "/category"],
            &["Goal", "Item"],
        ),
        ("command", &["/roles", "/inputs"], &["Parameters"]),
        ("routine", &[], &["Parameters"]),
    ];
    for (kind, fields, words) in from_the_start {
        let made = rows::new_file(&mut editor, kind, "Fresh").expect("made");
        let page = Page::at(&mut editor, kind, vec![made.clone()]);
        let needs = page.problems(&mut editor);
        match kind {
            "npc" => assert!(needs.starts_with("Needs a look."), "{needs}"),
            "quest" => assert!(
                needs.starts_with("Needs a picture, a text and a goal."),
                "{needs}"
            ),
            _ => {}
        }
        for at in fields {
            assert!(stands(&page, at), "a new {kind} has {at}: {:?}", page.drawn);
        }
        for said in words {
            let drawn = page.drawn.rect(said).is_some();
            assert!(drawn, "a new {kind} says {said}: {:?}", page.drawn);
        }
    }
}

/// The headings of the quest log are the words its quests hold: one is picked from those in use, a
/// new one is there once a quest holds it, and quests marked together are brought under one.
#[test]
fn a_quests_category_is_picked_from_the_headings_in_use_or_made_by_the_quest_that_takes_it() {
    let scratch = tempfile::tempdir().expect("scratch");
    let quest = |category: &str| {
        json!({
            "name": category,
            "blurb": "Go.",
            "category": category,
            "goals": [{ "task": { "task": "read", "label": "Read it" } }],
            "hand_over": "Done.",
        })
    };
    let game = support::game()
        .quest("nets", quest("Harbour Errands"))
        .quest("tide", quest("Harbor Errands"))
        .quest("pike", quest("Harbor Errands"));
    let mut editor = support::open(game, &scratch);
    let open = |page: &mut Page, editor: &mut Editor| {
        let at = page.field("/category").rect;
        page.click(editor, at.left_center() + egui::vec2(180.0, 0.0));
        let picker = page.picker.as_ref().expect("the headings to pick from");
        let names = picker.rows.iter().map(|row| row.name.clone());
        names.collect::<Vec<_>>()
    };
    let category = |editor: &mut Editor, name: &str| {
        let file = crate::page::file_of(editor, &path("quest", name));
        file["category"].clone()
    };

    let mut page = Page::of(&mut editor, "quest", "nets");
    let headings = open(&mut page, &mut editor);
    assert_eq!(headings, ["Harbor Errands", "Harbour Errands"]);
    let counts = page.drawn.0.iter().filter(|(text, _)| text == "2");
    assert_eq!(counts.count(), 1, "how many each has: {:?}", page.drawn);
    page.pick(&mut editor, "Bounties");
    assert_eq!(category(&mut editor, "nets"), json!("Bounties"));

    let both = ["nets", "tide"].map(|name| path("quest", name));
    let mut page = Page::at(&mut editor, "quest", both.to_vec());
    let headings = open(&mut page, &mut editor);
    assert!(
        !headings.contains(&"Harbour Errands".to_owned()),
        "gone with the quest that held it: {headings:?}"
    );
    page.pick(&mut editor, "harbor");
    for name in ["nets", "tide", "pike"] {
        assert_eq!(
            category(&mut editor, name),
            json!("Harbor Errands"),
            "{name}"
        );
    }
}

/// A quest's card is offered only what the quest has to show.
#[test]
fn a_quests_card_shows_only_what_the_quest_has() {
    let scratch = tempfile::tempdir().expect("scratch");
    let quest = |requires: Value| {
        json!({
            "name": "Nets",
            "blurb": "Go.",
            "goals": [{ "task": { "task": "read", "label": "Read it" } }],
            "reward": { "xp": 5 },
            "hand_over": "Done.",
            "requires": requires,
            "reveal": ["gains"],
        })
    };
    let game = support::game()
        .quest("open", quest(Value::Null))
        .quest("barred", quest(json!({ "type": "in_combat" })));
    let mut editor = support::open(game, &scratch);
    let open = Page::of(&mut editor, "quest", "open");
    assert_eq!(
        open.drawn.rect("That it is locked"),
        None,
        "nobody is locked out of it"
    );

    let mut barred = Page::of(&mut editor, "quest", "barred");
    barred.click_on(&mut editor, "That it is locked");
    let shown = &barred.file(&mut editor)["reveal"];
    assert_eq!(*shown, json!(["gains", "locked"]));
    assert_eq!(support::refused(&mut editor), None);
}

#[test]
fn a_condition_added_holds_until_its_maker_says_otherwise_and_comes_in_sight() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(skills(json!({})), &scratch);
    let mut page = Page::of(&mut editor, "skill", BASED);

    page.click_on(&mut editor, "+ Add");
    page.type_text(&mut editor, "available to");
    page.press(&mut editor, Key::Enter, Modifiers::NONE);

    assert_eq!(
        page.file(&mut editor),
        based_skill(json!({ "requires": true }))
    );
    let (place, shown) = editor
        .form
        .landing
        .marked()
        .expect("what was added is marked");
    assert_eq!(place.pointer, "/requires");
    assert!(shown.is_some(), "and in sight");
}

/// A part added low on a page comes in sight with the fields it is added for, not its heading alone.
#[test]
fn a_part_added_to_a_row_comes_in_sight_with_its_fields() {
    let scratch = tempfile::tempdir().expect("scratch");
    let burns = json!({ "effects": [{ "play": { "effect": path("effect", "spark") } }] });
    let game = support::game()
        .vfx("spark")
        .prop_of("brazier", testkit::glb(&[]), burns);
    let mut editor = support::open(game, &scratch);
    let its_adder = |page: &Page| page.drawn.nth("Add", 0);
    let open = |editor: &mut Editor, tall: f32| {
        let size = egui::vec2(1000.0, tall);
        Page::in_window(editor, "prop", vec![path("prop", "brazier")], size)
    };
    let mut whole = open(&mut editor, 3000.0);
    whole.click_on(&mut editor, "Effect 1");
    let low = its_adder(&whole).y;

    let mut page = open(&mut editor, low + 24.0);
    page.click(&mut editor, its_adder(&page));
    page.type_text(&mut editor, "at");
    page.press(&mut editor, Key::Enter, Modifiers::NONE);

    let (place, _) = editor.form.landing.marked().expect("it is marked");
    assert_eq!(place.pointer, "/effects/0/at");
    for shown in ["At", "X", "Y", "Height"] {
        assert!(
            page.drawn.seen(shown).is_some(),
            "{shown}: {:?}",
            page.drawn
        );
    }
}

/// What a shop buys is one item or everything of a sort: a new row is asked which, and stands
/// whole once it is picked, whether it is the list's first or one more.
#[test]
fn what_a_shop_buys_is_asked_for_as_an_item_or_a_sort_and_lands_whole() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game =
        support::game()
            .resource("ore", 100)
            .row("shop", "stall", json!({ "name": "Stall" }));
    let mut editor = support::open(game, &scratch);
    let mut page = Page::of(&mut editor, "shop", "stall");

    page.add(&mut editor, "buys");
    assert!(page.picker.is_some(), "it asks which: {:?}", page.drawn);
    assert_eq!(page.file(&mut editor).get("buys"), None, "none until then");
    page.pick(&mut editor, "material");
    page.add_to(&mut editor, "/buys");
    page.pick(&mut editor, "ore");

    assert_eq!(support::refused(&mut editor), None);
    let buys = page.file(&mut editor)["buys"].clone();
    assert_eq!(buys[0]["sort"], json!("material"), "{buys}");
    assert_eq!(buys[0].get("item"), None, "{buys}");
    assert_eq!(buys[1]["item"], json!(path("item", "ore")), "{buys}");
    assert_eq!(buys[1].get("sort"), None, "{buys}");
}

/// A menu is as tall as its rows however few it last had, so each can be pressed all over.
#[test]
fn a_menu_narrowed_by_what_is_typed_grows_back_with_its_rows() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = support::game().npc("wolf", 10.0, json!({}));
    let mut editor = support::open(game, &scratch);
    let mut page = Page::of(&mut editor, "npc", "wolf");
    page.click_on(&mut editor, "+ Add");
    let in_view = |page: &Page| {
        let offered = ["Skills", "Drops", "Voice"].into_iter();
        offered
            .filter(|part| page.drawn.seen(part).is_some())
            .count()
    };
    let opened = in_view(&page);
    assert!(opened > 1, "{:?}", page.drawn);

    page.type_text(&mut editor, "nothing is called this");
    assert_eq!(in_view(&page), 0);
    page.press(&mut editor, Key::A, Modifiers::COMMAND);
    page.press(&mut editor, Key::Delete, Modifiers::NONE);

    assert_eq!(in_view(&page), opened, "{:?}", page.drawn);
}

/// The list a thing's *Used by* opens is as tall as its rows, while the window has room for them,
/// and its count is of all of them: what names the thing, and what reaches it by its kind.
#[test]
fn the_places_a_thing_is_used_by_all_show_at_once_while_there_is_room() {
    let scratch = tempfile::tempdir().expect("scratch");
    let plank = path("prop", "plank");
    let game = support::game().prop("plank", json!([]));
    let game = (1..=6).fold(game, |game, n| {
        let cap = json!({ "name": format!("Cap {n}"), "category": "material", "look": plank });
        game.item(&format!("cap_{n}"), cap)
    });
    let mut editor = support::open(game, &scratch);
    let mut page = Page::of(&mut editor, "prop", "plank");

    page.click_on(&mut editor, "Used by 6");

    for n in 1..=6 {
        let cap = format!("Cap {n}");
        assert!(page.drawn.seen(&cap).is_some(), "{cap}: {:?}", page.drawn);
    }

    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(valley(), &scratch);
    let mut page = Page::of(&mut editor, "status_effect", "burning");
    page.click_on(&mut editor, "Used by 3");
    for user in ["Scorch", "Salve", "Blessed"] {
        assert!(page.drawn.seen(user).is_some(), "{user}: {:?}", page.drawn);
    }
}

/// What an input is where whoever uses the routine leaves it out is filled in as they would fill
/// it: a thing of its kind picked by name, a number typed on a line.
#[test]
fn what_an_input_is_when_left_out_is_filled_in_the_box_of_what_it_takes() {
    let scratch = tempfile::tempdir().expect("scratch");
    let asks = json!({
        "prey": { "takes": "npc", "default": path("npc", "wolf") },
        "fee": { "default": 3 },
    });
    let hunts = json!({
        "asks": asks,
        "script": chain(json!({ "when_started": {} }), json!([{ "wait": { "seconds": 1 } }])),
    });
    let game = support::game()
        .npc("wolf", 10.0, json!({}))
        .npc(
            "boar",
            10.0,
            json!({ "routines": [{ "routine": path("routine", "hunts") }] }),
        )
        .routine("hunts", hunts);
    let mut editor = support::open(game, &scratch);
    let mut page = Page::of(&mut editor, "routine", "hunts");
    let fee = |page: &Page| {
        let mut lines = page.formulas.iter();
        let shown = lines.find(|line| line.pointer == "/asks/fee/default");
        shown
            .unwrap_or_else(|| panic!("a line: {:?}", page.drawn))
            .clone()
    };
    let prey = |page: &Page| {
        page.formulas
            .iter()
            .any(|line| line.pointer == "/asks/prey/default")
    };
    assert!(!prey(&page), "a creature is picked, not typed");
    page.type_at(&mut editor, fee(&page).rect.center(), "4");
    page.click_on(&mut editor, "wolf");
    page.pick(&mut editor, "boar");

    let file = page.file(&mut editor);
    assert_eq!(file["asks"]["fee"]["default"], json!(4), "{file}");
    assert_eq!(
        file["asks"]["prey"]["default"],
        json!(path("npc", "boar")),
        "{file}"
    );

    page.type_over(&mut editor, "New parameter", "leash");
    let file = page.file(&mut editor);
    assert!(file["asks"].get("leash").is_some(), "{file}");
    let sharer = editor::findings::of_thing(&mut editor, &path("npc", "boar"));
    let needs = sharer
        .expect("who shares it has to say it")
        .under_its_name();
    assert!(needs.contains("leash"), "{needs}");
}

#[test]
fn a_new_items_page_stands_with_what_lasts_while_it_is_borne_which_writes_nothing_while_empty() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = support::game().item("rag", json!({}));
    let mut editor = support::open(game, &scratch);
    let mut window = Window::tall();
    let standing = |window: &mut Window, editor: &mut Editor| {
        let drawn = window.frame(editor, Vec::new());
        drawn.any(|text| text == "While equipped or carried")
    };
    editor.open_path(&path("item", "rag"));
    assert!(!standing(&mut window, &mut editor));

    lists::show_list(&mut editor, lists::list_of_kind("item").expect("a list"));
    window.press(&mut editor, Key::N, Modifiers::COMMAND);
    window.type_text(&mut editor, "Ember blade");
    assert!(standing(&mut window, &mut editor), "as it is named");
    window.press(&mut editor, Key::Enter, Modifiers::NONE);
    assert!(standing(&mut window, &mut editor), "once it is made");
    let made = support::files(&mut editor).json(&path("item", "ember_blade"));
    assert_eq!(*made.expect("a file"), json!({ "name": "Ember blade" }));

    editor.open_path(&path("item", "rag"));
    assert!(!standing(&mut window, &mut editor));
    editor.open_path(&path("item", "ember_blade"));
    assert!(
        !standing(&mut window, &mut editor),
        "left empty, it is gone once the page is opened again"
    );
}

#[test]
fn a_creature_is_given_one_more_routine_of_those_a_creature_can_share() {
    let scratch = tempfile::tempdir().expect("scratch");
    let waits = |when: &str| {
        let waits = json!([{ "wait": { "seconds": 1 } }]);
        json!({ "script": chain(json!({ when: {} }), waits) })
    };
    let game = support::game()
        .routine("roams", waits("when_started"))
        .routine("sulks", waits("when_attacked"))
        .routine("crumbles", waits("when_harvested"))
        .npc("wolf", 10.0, json!({}));
    let mut editor = support::open(game, &scratch);
    let mut page = Page::of(&mut editor, "npc", "wolf");
    assert!(!page.drawn.any(|text| text == "Routines"), "none is shared");
    let shares = |routine: &str| json!({ "routine": path("routine", routine) });
    let mut held = Vec::new();
    for routine in ["Roams", "Sulks"] {
        page.add(&mut editor, "Routine");
        let offered = |name: &str| page.drawn.any(|text| text == name);
        assert!(offered(routine), "{:?}", page.drawn);
        assert!(!offered("Crumbles"), "a creature holds nothing to harvest");
        page.pick(&mut editor, routine);
        held.push(shares(&routine.to_lowercase()));
        assert_eq!(page.file(&mut editor)["routines"], json!(held));
        assert!(page.drawn.any(|text| text == "Routines"));
    }
}

#[test]
fn a_row_is_told_by_all_it_holds() {
    let scratch = tempfile::tempdir().expect("scratch");
    let but_reflexes = json!({ "skills": { "but": [path("skill_types", "reflex")] } });
    let bans = json!([{ "ban": { "acts": ["move", but_reflexes, "items"] } }]);
    let game = statuses(json!({ "while_active": bans })).row(
        "skill_types",
        "reflex",
        json!({ "name": "Reflex" }),
    );
    let mut editor = support::open(game, &scratch);
    let page = Page::of(&mut editor, "status_effect", BASED);
    let mut rows = page.thing.lists.iter().flat_map(|list| &list.rows);
    let ban = rows.find(|row| row.pointer == "/while_active/0");
    assert_eq!(
        ban.expect("the ban").said,
        "ban move, skills but Reflex, items"
    );
}

#[test]
fn the_sound_of_one_preview_is_that_of_every_other() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = statuses(json!({})).npc("wolf", 10.0, json!({}));
    let mut editor = support::open(game, &scratch);
    let mut window = Window::new(1600.0);
    editor.views.now = Some(UnixMillis(1_000_000));
    editor.open_path(&path("status_effect", BASE));
    let silent = window.frame(&mut editor, Vec::new());
    let muted = silent.rect(phosphor::SPEAKER_X);
    let muted = muted.unwrap_or_else(|| panic!("silent at first: {silent:?}"));
    window.click_at(&mut editor, muted.center(), egui::PointerButton::Primary);
    editor.open_path(&path("npc", "wolf"));
    let drawn = window.frame(&mut editor, Vec::new());
    assert!(drawn.rect(phosphor::SPEAKER_HIGH).is_some(), "{drawn:?}");
}
