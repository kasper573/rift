//! A talk written on the diagram of a script: its lines and the answers to them typed, moved,
//! styled and given conditions where they stand, by the keyboard and by the mouse.

use editor::app::Editor;
use serde_json::{Value, json};
use testkit::path;
use ui::egui::{self, Key, Modifiers};
use ui::glyph::phosphor;
use ui::list_row::RowMarks;

use crate::page::{Page, node};
use crate::support;

const ANSWERS: &str = "/script/nodes/dialogue/dialogue/answers";

/// A creature called bram on its page, whose script is `nodes`, beginning as he is talked to.
fn talk_of(nodes: Value, scratch: &tempfile::TempDir) -> (Editor, Page) {
    let script = laid(nodes);
    let game = support::game()
        .npc("bram", 8.0, json!({ "script": script }))
        .npc(
            "wren",
            8.0,
            json!({ "name": "Wren", "forms": { "lower": "the wren" } }),
        )
        .npc("tolls", 8.0, json!({ "name": "Tolls" }));
    let mut editor = support::open(game, scratch);
    let page = Page::of(&mut editor, "npc", "bram");
    (editor, page)
}

/// The script of `nodes`, which stand in two columns.
fn laid(nodes: Value) -> Value {
    let keys = nodes.as_object().expect("nodes by their keys").keys();
    let stands = keys.enumerate();
    let stands =
        stands.map(|(at, key)| (key.clone(), json!({ "at": [at % 2 * 240, at / 2 * 300] })));
    let layout: serde_json::Map<String, Value> = stands.collect();
    json!({ "nodes": nodes, "layout": layout })
}

/// A talk whose first line is `text` with `answers`.
fn said(text: &str, answers: &[&str]) -> Value {
    let mut line = json!({ "text": text });
    if !answers.is_empty() {
        let answers = answers.iter().map(|label| json!({ "label": label }));
        line["answers"] = answers.collect();
    }
    json!({
        "when_talked_to": { "when_talked_to": {}, "to": { "next": "dialogue" } },
        "dialogue": { "dialogue": line },
    })
}

impl Page {
    /// What the file says of the node at `key`.
    fn written(&self, editor: &mut Editor, key: &str) -> Value {
        self.file(editor)["script"]["nodes"][key].clone()
    }

    /// Picks the node written with `word` by its head.
    fn take_node(&mut self, editor: &mut Editor, word: &str) {
        let head = node(&self.thing, word).rect.center_top() + egui::vec2(0.0, 14.0);
        self.click(editor, head);
    }

    /// Where each answer to the first line stands, with its marks.
    fn answers(&self) -> Vec<(egui::Rect, RowMarks)> {
        let mut lists = self.thing.lists.iter();
        let list = lists.find(|list| list.pointer == ANSWERS);
        let rows = list.into_iter().flat_map(|list| &list.rows);
        rows.map(|row| (row.rect, row.marks)).collect()
    }

    fn remove_answer(&mut self, editor: &mut Editor, index: usize) {
        let cross = self.answers()[index].1.remove.expect("a cross");
        self.click(editor, cross.center());
    }

    fn tap(&mut self, editor: &mut Editor, key: Key) {
        self.press(editor, key, Modifiers::NONE);
    }

    /// Marks the `letters` before the caret.
    fn mark_back(&mut self, editor: &mut Editor, letters: usize) {
        for _ in 0..letters {
            self.press(editor, Key::ArrowLeft, Modifiers::SHIFT);
        }
    }
}

#[test]
fn a_talk_of_several_lines_and_answers_is_written_by_the_keyboard_alone() {
    let scratch = tempfile::tempdir().expect("scratch");
    let begins = json!({ "when_talked_to": { "when_talked_to": {} } });
    let (mut editor, mut page) = talk_of(begins, &scratch);
    let editor = &mut editor;
    page.take_node(editor, "when_talked_to");
    page.press(editor, Key::Slash, Modifiers::COMMAND);
    page.pick(editor, "Dialogue");
    page.type_text(editor, "Halt!");
    page.tap(editor, Key::Enter);
    assert_eq!(
        page.written(editor, "dialogue"),
        json!({ "dialogue": { "text": "Halt!" }, "to": { "next": "dialogue_2" } })
    );
    page.type_text(editor, "The gate is shut.");
    page.press(editor, Key::Enter, Modifiers::COMMAND);
    page.type_text(editor, "I have a pass.");
    page.tap(editor, Key::Enter);
    page.type_text(editor, "Who shut it?");
    page.tap(editor, Key::Enter);
    let answers = |page: &Page, editor: &mut Editor| {
        let answers = page.written(editor, "dialogue_2")["dialogue"]["answers"].clone();
        let answers = answers.as_array().cloned().unwrap_or_default();
        let said = answers.iter().map(|answer| answer["label"].as_str());
        said.map(|said| said.unwrap_or_default().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        answers(&page, editor),
        ["I have a pass.", "Who shut it?", ""]
    );

    page.tap(editor, Key::Backspace);
    assert_eq!(answers(&page, editor), ["I have a pass.", "Who shut it?"]);
    page.press(editor, Key::ArrowUp, Modifiers::ALT);
    assert_eq!(answers(&page, editor), ["Who shut it?", "I have a pass."]);
    page.press(editor, Key::ArrowDown, Modifiers::ALT);
    assert_eq!(answers(&page, editor), ["I have a pass.", "Who shut it?"]);
    page.press(editor, Key::ArrowUp, Modifiers::ALT);
    page.type_text(editor, " Tell me.");
    page.tap(editor, Key::ArrowDown);
    page.press(editor, Key::ArrowRight, Modifiers::COMMAND);
    assert_eq!(
        answers(&page, editor),
        ["Who shut it? Tell me.", "I have a pass."],
        "it kept the keyboard as it moved"
    );
    page.pick(editor, "Dialogue");
    page.type_text(editor, "Go on through.");
    page.tap(editor, Key::Enter);
    let pass = page.written(editor, "dialogue_2")["dialogue"]["answers"][1].clone();
    assert_eq!(pass["to"], "dialogue_3");
    assert_eq!(
        page.written(editor, "dialogue_3")["dialogue"],
        json!({ "text": "Go on through." })
    );

    page.tap(editor, Key::Enter);
    page.tap(editor, Key::F2);
    page.type_text(editor, "The way in");
    page.tap(editor, Key::Enter);
    assert_eq!(page.written(editor, "dialogue_4")["name"], "The way in");

    page.tap(editor, Key::ArrowLeft);
    page.tap(editor, Key::ArrowLeft);
    page.tap(editor, Key::Enter);
    page.tap(editor, Key::ArrowDown);
    page.tap(editor, Key::ArrowDown);
    page.press(editor, Key::ArrowRight, Modifiers::COMMAND);
    let picked = |page: &Page| {
        let nodes = page.thing.scripts[0].nodes.iter();
        let mut picked = nodes.filter(|node| node.picked);
        picked.next().map(|node| node.pointer.clone())
    };
    assert_eq!(
        picked(&page).as_deref(),
        Some("/script/nodes/dialogue_3"),
        "the answer goes to where it leads"
    );
    page.press(editor, Key::ArrowRight, Modifiers::COMMAND);
    page.tap(editor, Key::Enter);
    page.press(editor, Key::Enter, Modifiers::COMMAND);
    page.type_text(editor, "Open up!");
    page.tap(editor, Key::ArrowUp);
    assert_eq!(
        page.written(editor, "dialogue_4")["dialogue"],
        json!({ "answers": [{ "label": "Open up!" }] }),
        "answers to nothing said"
    );
    assert_eq!(support::refused(editor), None);
}

#[test]
fn a_talk_is_written_by_the_mouse_alone_but_for_its_words() {
    let scratch = tempfile::tempdir().expect("scratch");
    let (mut editor, mut page) = talk_of(said("Halt!", &["I have a pass."]), &scratch);
    let editor = &mut editor;
    let before = page.file(editor);
    let size = node(&page.thing, "dialogue").rect.size();
    page.click_on(editor, "Halt!");
    assert_eq!(node(&page.thing, "dialogue").rect.size(), size);
    page.tap(editor, Key::End);
    page.type_text(editor, " Who goes?");
    page.add_to(editor, ANSWERS);
    page.type_text(editor, "Nobody.");
    let [first, second] = page.answers()[..] else {
        panic!("two answers show");
    };
    let grip = second.1.grip.expect("a grip").center();
    page.drag(editor, grip, first.0.center_top(), Modifiers::NONE);
    assert_eq!(
        page.written(editor, "dialogue")["dialogue"],
        json!({
            "text": "Halt! Who goes?",
            "answers": [{ "label": "Nobody." }, { "label": "I have a pass." }],
        })
    );

    let dot = node(&page.thing, "dialogue").dots[0].at;
    page.drag(editor, dot, dot + egui::vec2(60.0, 0.0), Modifiers::NONE);
    page.pick(editor, "Dialogue");
    page.type_text(editor, "Very funny.");
    let mut nodes = page.thing.scripts[0].nodes.iter();
    let topic = nodes.find(|node| node.pointer.ends_with("/dialogue_2"));
    let there = topic.expect("the new node").rect.center_top() + egui::vec2(0.0, 14.0);
    let dot = node(&page.thing, "dialogue").dots[1].at;
    page.drag(editor, dot, there, Modifiers::NONE);
    let led = page.written(editor, "dialogue")["dialogue"]["answers"].clone();
    let led = [&led[0]["to"], &led[1]["to"]];
    assert_eq!(led, ["dialogue_2", "dialogue_2"], "a topic both lead to");
    page.remove_answer(editor, 1);
    assert_eq!(
        page.written(editor, "dialogue")["dialogue"]["answers"],
        json!([{ "label": "Nobody.", "to": "dialogue_2" }])
    );
    assert_eq!(
        page.written(editor, "dialogue_2")["dialogue"],
        json!({ "text": "Very funny." })
    );
    while page.file(editor) != before {
        editor.undo();
        page.settle(editor);
    }
}

#[test]
fn a_line_that_led_on_leads_on_by_its_first_answer_and_again_by_itself_without_one() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut nodes = said("Halt!", &[]);
    nodes["dialogue"]["to"] = json!({ "next": "wait" });
    nodes["wait"] = json!({ "wait": { "seconds": 1 } });
    let (mut editor, mut page) = talk_of(nodes, &scratch);
    let editor = &mut editor;
    let before = page.file(editor);
    for by_key in [false, true] {
        page.add_to(editor, ANSWERS);
        page.type_text(editor, "Why?");
        page.tap(editor, Key::ArrowUp);
        let node = page.written(editor, "dialogue");
        assert_eq!(node["to"], Value::Null);
        assert_eq!(node["dialogue"]["answers"][0]["to"], "wait");
        if by_key {
            let grip = page.answers()[0].1.grip.expect("a grip");
            page.click(editor, grip.center());
            page.tap(editor, Key::Delete);
        } else {
            page.remove_answer(editor, 0);
        }
        assert_eq!(page.file(editor), before);
    }
}

/// A thing that says nothing by itself has nobody to say its lines until a designer tells who does,
/// before or after what is said.
#[test]
fn a_line_that_nobody_says_yet_is_written_in_any_order() {
    let speaker = "/script/nodes/dialogue/dialogue/by";
    let words = |page: &mut Page, editor: &mut Editor| {
        page.click_on(editor, "Line");
        page.type_text(editor, "It rings.");
        page.tap(editor, Key::Tab);
    };
    let says_who = |page: &mut Page, editor: &mut Editor| {
        let at = page.field(speaker).rect.center();
        page.click(editor, at);
        page.pick(editor, "Wren");
    };
    for words_first in [true, false] {
        let scratch = tempfile::tempdir().expect("scratch");
        let game = support::game()
            .item("bell", json!({ "category": "material" }))
            .npc("wren", 8.0, json!({ "name": "Wren" }));
        let mut editor = support::open(game, &scratch);
        let editor = &mut editor;
        let mut page = Page::of(editor, "item", "bell");
        page.add(editor, "Script");
        page.pick(editor, "When used");
        page.tap(editor, Key::Escape);
        page.press(editor, Key::ArrowRight, Modifiers::COMMAND);
        page.pick(editor, "Dialogue");
        page.tap(editor, Key::Tab);

        if words_first {
            words(&mut page, editor);
        } else {
            says_who(&mut page, editor);
        }
        assert_eq!(support::refused(editor), None);
        assert!(!page.problems(editor).is_empty(), "it is unfinished");
        if words_first {
            says_who(&mut page, editor);
        } else {
            words(&mut page, editor);
        }
        assert_eq!(support::refused(editor), None);
        assert_eq!(page.problems(editor), "");
        assert_eq!(
            page.written(editor, "dialogue")["dialogue"],
            json!({ "text": "It rings.", "by": path("npc", "wren") })
        );
    }
}

#[test]
fn a_line_said_in_passing_is_offered_no_answer() {
    let scratch = tempfile::tempdir().expect("scratch");
    let stall = json!({ "name": "Stall", "buys_back": 100 });
    let mut editor = support::open(support::game().row("shop", "stall", stall), &scratch);
    let editor = &mut editor;
    let mut page = Page::of(editor, "shop", "stall");
    page.add(editor, "Script");
    page.pick(editor, "When someone trades");
    page.tap(editor, Key::Escape);
    page.press(editor, Key::ArrowRight, Modifiers::COMMAND);
    page.pick(editor, "Dialogue");
    page.type_text(editor, "Thank you kindly.");
    assert!(page.drawn.any(|text| text == "another node"), "its keys");
    assert!(
        !page
            .drawn
            .any(|text| text == "Answer" || text == "an answer")
    );
    page.press(editor, Key::Enter, Modifiers::COMMAND);
    page.tap(editor, Key::Tab);
    assert_eq!(
        page.written(editor, "dialogue")["dialogue"],
        json!({ "text": "Thank you kindly." })
    );
    assert_eq!(support::refused(editor), None);
}

#[test]
fn an_answer_is_given_a_condition_and_what_it_tells_and_both_are_taken_away() {
    let scratch = tempfile::tempdir().expect("scratch");
    let nodes = said("Welcome!", &["A bed for the night.", "Goodbye."]);
    let (mut editor, mut page) = talk_of(nodes, &scratch);
    let editor = &mut editor;
    let before = page.file(editor);
    let at = format!("{ANSWERS}/0");
    page.click_on(editor, "A bed for the night.");
    page.press(editor, Key::Enter, Modifiers::ALT);
    assert!(page.formulas[0].typing, "its condition has the keyboard");
    page.type_text(editor, "level(player) > 3");
    page.tap(editor, Key::Enter);
    let file = page.file(editor);
    let requires = file.pointer(&format!("{at}/requires"));
    let given = requires.expect("the condition is written");
    assert_eq!(given["type"], ">");
    page.press(editor, Key::Enter, Modifiers::ALT);
    assert!(page.drawn.any(|text| text == "Conditional"));
    assert!(!page.drawn.any(|text| text == "Condition"), "it is closed");

    let opens = page
        .drawn
        .following("A bed for the night.", phosphor::CARET_RIGHT);
    page.click(editor, opens);
    page.switch(editor, "nothing", "what it costs");
    page.tap(editor, Key::Escape);
    let file = page.file(editor);
    let tells = file.pointer(&format!("{at}/reveal"));
    assert_eq!(tells, Some(&json!(["costs"])));
    assert!(page.drawn.any(|text| text == "Tells"));

    let condition = page.formulas[0].rect.center();
    page.click(editor, condition);
    page.press(editor, Key::A, Modifiers::COMMAND);
    page.tap(editor, Key::Backspace);
    page.tap(editor, Key::Enter);
    assert!(page.drawn.any(|text| text == "always"));
    page.switch(editor, "what it costs", "what it costs");
    assert_eq!(page.file(editor), before);
}

#[test]
fn words_are_styled_from_the_menu_that_marking_them_brings_and_hold_keys_and_pauses() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut nodes = said("Care for a little game", &[]);
    nodes["dialogue"]["dialogue"]["by"] = json!("narrator");
    nodes["when_talked_to"]["to"]["next"] = json!("keep");
    nodes["keep"] = json!({
        "keep": { "name": "tolls", "value": 3 },
        "to": { "next": "dialogue" },
    });
    nodes["dialogue"]["reads"] = json!({ "tolls": { "keep": "tolls" } });
    let (mut editor, mut page) = talk_of(nodes, &scratch);
    let editor = &mut editor;
    let text = |page: &Page, editor: &mut Editor| {
        page.written(editor, "dialogue")["dialogue"]["text"]
            .as_str()
            .expect("its words")
            .to_owned()
    };
    let line = page.drawn.rect("Care for a little game").expect("the line");
    page.drag(
        editor,
        line.left_center(),
        line.right_center(),
        Modifiers::NONE,
    );
    page.switch(editor, "Voice", "Whisper");
    assert_eq!(
        text(&page, editor),
        "<whisper>Care for a little game</whisper>"
    );
    page.click_on(editor, "Clear");

    page.click_on(editor, "Care for a little game");
    page.tap(editor, Key::End);
    page.mark_back(editor, "game".len());
    page.press(editor, Key::ArrowDown, Modifiers::ALT);
    page.tap(editor, Key::Enter);
    page.pick(editor, "Item");
    assert_eq!(text(&page, editor), "Care for a little <item>game</item>");
    page.switch(editor, "Motion", "Wave");
    assert_eq!(
        text(&page, editor),
        "Care for a little <item><wave>game</wave></item>",
        "the words stay marked"
    );
    page.click_on(editor, "Clear");
    assert_eq!(text(&page, editor), "Care for a little game");

    page.tap(editor, Key::End);
    page.type_text(editor, "? {pau");
    page.tap(editor, Key::Enter);
    page.type_text(editor, "Press {inter");
    page.tap(editor, Key::Enter);
    page.type_text(editor, " by {tol");
    assert!(
        !page.drawn.any(|text| text == "Tolls"),
        "a value goes before a thing of the same name"
    );
    page.tap(editor, Key::Enter);
    page.type_text(editor, " or {wre");
    page.tap(editor, Key::Enter);
    page.type_text(editor, "{wren}");
    page.type_text(editor, ", don't {wait} <b>, says '{' tolls'");
    page.tap(editor, Key::Enter);
    let pause = "Care for a little game? <pause>0.5</pause>";
    let wren = "<ref>wren.npc.json</ref>";
    let rest = format!(
        "Press <key>interact</key> by {{tolls}} or {wren}{wren}, \
         don't '{{'wait'}}' '<'b'>', says '''{{''' tolls''"
    );
    assert_eq!(text(&page, editor), format!("{pause}{rest}"));
    page.take_node(editor, "dialogue");
    page.click_on(editor, "Wren");
    let lower = page.drawn.choice("the wren");
    page.click(editor, lower);
    let rest = rest.replace(&format!("{wren},"), "<ref>wren.npc.json, lower</ref>,");
    assert_eq!(text(&page, editor), format!("{pause}{rest}"));
    assert!(
        page.drawn.any(|text| text == "the wren"),
        "as players read it"
    );

    let mark = page.pauses[0].center();
    page.click(editor, mark);
    page.press(editor, Key::A, Modifiers::COMMAND);
    page.type_text(editor, "1.2");
    page.tap(editor, Key::Enter);
    let longer = "Care for a little game? <pause>1.2</pause>";
    assert_eq!(text(&page, editor), format!("{longer}{rest}"));
}

#[test]
fn a_notice_is_offered_only_the_styles_it_takes() {
    let scratch = tempfile::tempdir().expect("scratch");
    let notice =
        |look: &str| json!({ "text": "Low tide", "as": { look: { "heading": "The pier" } } });
    let steps = json!({
        "when_talked_to": { "when_talked_to": {}, "to": { "next": "notify" } },
        "notify": {
            "notify": { "notice": notice("intro"), "who": testkit::told("player") },
            "reads": { "player": { "when_talked_to": "player" } },
        },
    });
    let (mut editor, mut page) = talk_of(steps, &scratch);
    let editor = &mut editor;
    page.take_node(editor, "notify");
    page.click_on(editor, "The pier");
    page.tap(editor, Key::End);
    page.mark_back(editor, "pier".len());
    assert!(!page.drawn.any(|text| text == "Ink" || text == "Voice"));
    page.switch(editor, "Motion", "Wave");
    let notice = page.written(editor, "notify")["notify"]["notice"].clone();
    assert_eq!(
        notice["as"]["intro"]["heading"], "<wave>The pier</wave>",
        "it moves as one"
    );
    page.click_on(editor, "The pier");
    page.tap(editor, Key::End);
    page.type_text(editor, "!");
    page.tap(editor, Key::Home);
    page.type_text(editor, "By {jum");
    assert!(!page.drawn.any(|text| text == "jump"), "no key moves");
    page.mark_back(editor, "{jum".len());
    page.tap(editor, Key::Delete);
    page.tap(editor, Key::Enter);
    let notice = page.written(editor, "notify")["notify"]["notice"].clone();
    assert_eq!(
        notice["as"]["intro"]["heading"], "<wave>By The pier!</wave>",
        "what is added to it moves with it"
    );
    assert_eq!(support::refused(editor), None);
    page.click_on(editor, "Low tide");
    page.tap(editor, Key::End);
    page.type_text(editor, " {pau");
    assert!(!page.drawn.any(|text| text == "pause"));
}

#[test]
fn a_quest_is_offered_and_handed_in_by_the_words_it_has_itself() {
    let scratch = tempfile::tempdir().expect("scratch");
    let quest = |more: Value| {
        let mut quest = json!({
            "name": "Low tide",
            "blurb": "The boats sail at dusk.",
            "category": "The pier",
            "goals": [{ "bring": { "item": path("item", "pike"), "count": 2 } }],
        });
        let more = more.as_object().expect("fields").clone();
        quest.as_object_mut().expect("fields").extend(more);
        quest
    };
    let picks = json!([{ "item": path("item", "pike"), "count": 1 }, { "item": path("item", "pike"), "count": 12 }]);
    let game = support::game()
        .item("pike", json!({ "name": "Pike", "category": "material" }))
        .quest("tide", quest(json!({ "pick_one": picks })))
        .npc(
            "bram",
            8.0,
            json!({ "script": laid(said("Two pike.", &[])) }),
        );
    let mut editor = support::open(game, &scratch);
    let mut page = Page::of(&mut editor, "npc", "bram");
    let editor = &mut editor;
    let tide = path("quest", "tide");
    page.click_on(editor, "Two pike.");
    page.tap(editor, Key::Escape);
    page.press(editor, Key::Slash, Modifiers::COMMAND);
    page.pick(editor, "Offer a quest");
    page.pick(editor, "Low tide");
    let ways = |page: &Page, word: &str| {
        let dots = node(&page.thing, word).dots.iter();
        dots.map(|dot| dot.said.clone()).collect::<Vec<_>>()
    };
    assert_eq!(
        ways(&page, "offer_quest"),
        ["accepted", "declined", "if unable"]
    );
    page.tap(editor, Key::Escape);
    page.press(editor, Key::Slash, Modifiers::COMMAND);
    page.pick(editor, "Hand in a quest");
    page.pick(editor, "Low tide");
    assert_eq!(
        ways(&page, "hand_in"),
        ["handed in", "not yet", "if unable"]
    );
    assert_eq!(
        page.written(editor, "offer_quest")["offer_quest"]["quest"],
        json!(tide)
    );
    assert_eq!(
        page.written(editor, "offer_quest")["to"],
        json!({ "accepted": "hand_in" })
    );
    assert_eq!(
        page.written(editor, "hand_in")["hand_in"]["quest"],
        json!(tide)
    );
    assert!(page.drawn.any(|text| text == "Rewards to choose from"));
    assert!(page.drawn.any(|text| text.contains("12 Pike")));
}
