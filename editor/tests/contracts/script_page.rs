//! The script of a thing on its page: a diagram its nodes are added, wired, arranged and worded on,
//! each act of it written into the thing's file and taken back by undo.

use editor::app::Editor;
use editor::does::row;
use editor::lists;
use editor::schema::{self, SchemaKind};
use editor::shown::{ShownPickerRow, ShownScriptWire};
use editor::tabs::EditorPage;
use engine::core::script::{ScriptNode, Vocabulary, WhileRow};
use serde_json::{Value, json};
use testkit::{chain, path, script, told};
use ui::egui::{self, Key, Modifiers, Pos2};

use crate::page::{Page, TallPage, node};
use crate::support;

/// A creature called bram whose script begins as he is talked to and goes on by `steps`, one after
/// another, on its page.
fn page_of(steps: Value, scratch: &tempfile::TempDir) -> (Editor, Page) {
    let talk = json!({ "when_talked_to": { "reach": 2.0 } });
    let does = json!({ "script": chain(talk, steps) });
    let game = support::game()
        .resource("coin", 20)
        .npc("bram", 8.0, does)
        .npc("mo", 8.0, json!({ "name": "Mo" }));
    let mut editor = support::open(game, scratch);
    let page = Page::of(&mut editor, "npc", "bram");
    (editor, page)
}

/// bram takes a coin of whom talks to him, and waits.
fn toll(scratch: &tempfile::TempDir) -> (Editor, Page) {
    let coin = json!([{ "item": path("item", "coin") }]);
    let steps = json!([
        { "take": { "items": coin, "who": told("player") } },
        { "wait": { "seconds": 4 } },
    ]);
    let talk = json!({ "when_talked_to": { "reach": 2.0 } });
    let mut does = json!({ "script": chain(talk, steps) });
    does["script"]["layout"] = json!({
        "when_talked_to": { "at": [0, 0] },
        "take": { "at": [270, 0] },
        "wait": { "at": [500, 270] },
    });
    let game = support::game()
        .item("coin", json!({}))
        .npc("bram", 8.0, does);
    let mut editor = support::open(game, scratch);
    let page = Page::of(&mut editor, "npc", "bram");
    (editor, page)
}

impl Page {
    /// Picks the node written with `word` by its head.
    fn pick_node(&mut self, editor: &mut Editor, word: &str) {
        let head = node(&self.thing, word).rect.center_top() + egui::vec2(0.0, 18.0);
        self.click(editor, head);
    }

    /// Empties the box at `at`.
    fn clear_at(&mut self, editor: &mut Editor, at: Pos2) {
        self.click(editor, at);
        self.press(editor, Key::A, Modifiers::COMMAND);
        self.press(editor, Key::Backspace, Modifiers::NONE);
        self.press(editor, Key::Enter, Modifiers::NONE);
    }

    /// The dot by which the node written with `word` goes on by `way`.
    fn dot(&self, word: &str, way: &str) -> Pos2 {
        let dots = &node(&self.thing, word).dots;
        let dot = dots.iter().find(|dot| dot.way == format!("/to/{way}"));
        let shown = || dots.iter().map(|dot| &dot.way).collect::<Vec<_>>();
        dot.unwrap_or_else(|| panic!("{word} shows its {way} among {:?}", shown()))
            .at
    }

    /// The dot by which the node written with `word` hands on `value`.
    fn value_dot(&self, word: &str, value: &str) -> Pos2 {
        let mut hands = node(&self.thing, word).hands.iter();
        let dot = hands.find(|handed| handed.name == value);
        dot.unwrap_or_else(|| panic!("{word} hands on {value}")).at
    }

    /// The wires that bring the node written with `word` values, each by the word of the
    /// node it leaves, what that calls the value and the name it is read by.
    fn brought(&self, word: &str) -> Vec<(&str, &str, &str)> {
        let script = &self.thing.scripts[0];
        let to = &node(&self.thing, word).pointer;
        let wires = script.wires.iter().filter(|wire| wire.to == *to);
        let values = wires.filter_map(|wire| {
            let mut nodes = script.nodes.iter();
            let from = nodes.find(|node| node.pointer == wire.from)?;
            Some((
                from.word.as_str(),
                wire.way.as_str(),
                wire.read_as.as_deref()?,
            ))
        });
        values.collect()
    }

    /// The box the formula at `pointer` is typed in, where it shows.
    fn formula(&self, pointer: &str) -> Option<egui::Rect> {
        let mut lines = self.formulas.iter();
        let line = lines.find(|line| line.pointer == pointer)?;
        Some(line.rect)
    }

    /// Takes hold of the value at the dot `from` and holds it over `onto`.
    fn hold(&mut self, editor: &mut Editor, from: Pos2, onto: Pos2) {
        self.run(editor, vec![egui::Event::PointerMoved(from)]);
        self.run(editor, vec![pressed_at(from, true)]);
        self.hold_over(editor, from.lerp(onto, 0.5));
        self.hold_over(editor, onto);
    }

    fn hold_over(&mut self, editor: &mut Editor, onto: Pos2) {
        self.run(editor, vec![egui::Event::PointerMoved(onto)]);
        self.settle(editor);
    }

    fn let_go(&mut self, editor: &mut Editor, at: Pos2) {
        self.run(editor, vec![pressed_at(at, false)]);
        self.settle(editor);
    }

    /// A spot of the wire that no node lies over.
    fn uncovered(&self, wire: &ShownScriptWire) -> Pos2 {
        let nodes = &self.thing.scripts[0].nodes;
        let covers = |at: Pos2| nodes.iter().any(|node| node.rect.expand(16.0).contains(at));
        let parts = wire.points.windows(2);
        let mut spots =
            parts.flat_map(|part| (0..=8).map(|n| part[0].lerp(part[1], n as f32 / 8.0)));
        spots
            .find(|at| !covers(*at))
            .expect("some of it is in sight")
    }

    /// The wire that leaves the node written with `word`.
    fn wire(&self, word: &str) -> &ShownScriptWire {
        let from = &node(&self.thing, word).pointer;
        let mut wires = self.thing.scripts[0].wires.iter();
        wires
            .find(|wire| wire.from == *from)
            .unwrap_or_else(|| panic!("a wire leaves {word}"))
    }

    /// Where the node at `key` of the file leads, by the names of its ways.
    fn leads(&self, editor: &mut Editor, key: &str) -> Value {
        self.file(editor)["script"]["nodes"][key]["to"].clone()
    }

    /// Takes back the last act, which leaves the file as it was `before`.
    fn undo_to(&mut self, editor: &mut Editor, before: &Value) {
        editor.undo();
        self.settle(editor);
        assert_eq!(self.file(editor), *before);
    }
}

fn pressed_at(pos: Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    }
}

/// Halfway along the wire.
fn middle(wire: &ShownScriptWire) -> Pos2 {
    let parts = wire.points.windows(2).map(|part| (part[0], part[1]));
    let long: f32 = parts.clone().map(|(from, to)| from.distance(to)).sum();
    let mut left = long / 2.0;
    for (from, to) in parts {
        let part = from.distance(to);
        if part >= left && part > 0.0 {
            return from.lerp(to, left / part);
        }
        left -= part;
    }
    wire.points[0]
}

#[test]
fn a_script_is_begun_and_grows_by_the_list_of_nodes() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = support::game().npc("bram", 8.0, json!({}));
    let mut editor = support::open(game, &scratch);
    let mut page = Page::of(&mut editor, "npc", "bram");
    let without = page.file(&mut editor);
    page.add(&mut editor, "Script");
    let list = page.picker.clone().expect("a script begins with the list");
    assert_eq!(list.groups[0].0, "Triggers");
    page.type_text(&mut editor, "When used");
    let list = page.picker.clone().expect("the list");
    let is_used = |row: &ShownPickerRow| row.name == "When used";
    assert!(!list.rows.iter().any(is_used), "nobody uses a creature");
    page.press(&mut editor, Key::A, Modifiers::COMMAND);
    page.pick(&mut editor, "When talked to");
    let begun = page.file(&mut editor);
    assert!(begun["script"]["nodes"]["when_talked_to"].is_object());

    page.press(&mut editor, Key::Escape, Modifiers::NONE);
    page.press(&mut editor, Key::ArrowRight, Modifiers::COMMAND);
    let list = page.picker.clone().expect("a way that leads nowhere asks");
    assert_ne!(list.groups[0].0, "Triggers", "a wire leads to none");
    page.pick(&mut editor, "Damage");
    assert_eq!(
        page.leads(&mut editor, "when_talked_to"),
        json!({ "next": "damage" })
    );
    let new = node(&page.thing, "damage").clone();
    assert_eq!(
        new.said, "damage player, by [   ]",
        "it is for whom it is about"
    );
    assert!(new.picked);
    assert!(page.thing.scripts[0].rect.contains_rect(new.rect));
    let grown = page.file(&mut editor);

    page.press(&mut editor, Key::Escape, Modifiers::NONE);
    page.press(&mut editor, Key::ArrowLeft, Modifiers::NONE);
    let damage = node(&page.thing, "damage").rect.center_top() + egui::vec2(0.0, 18.0);
    page.drag(&mut editor, damage, damage, Modifiers::COMMAND);
    page.press(&mut editor, Key::D, Modifiers::COMMAND);
    assert_eq!(
        page.leads(&mut editor, "when_talked_to_2"),
        json!({ "next": "damage_2" }),
        "copies lead to copies"
    );
    assert_eq!(
        page.leads(&mut editor, "when_talked_to"),
        json!({ "next": "damage" })
    );
    page.undo_to(&mut editor, &grown);

    page.pick_node(&mut editor, "damage");
    page.press(&mut editor, Key::Slash, Modifiers::COMMAND);
    page.pick(&mut editor, "Wait");
    let waits = page.file(&mut editor);
    page.press(&mut editor, Key::A, Modifiers::COMMAND);
    page.pick(&mut editor, "9");
    let seconds = page.file(&mut editor)["script"]["nodes"]["wait"]["wait"]["seconds"].clone();
    assert_eq!(seconds, json!(9), "its first field has the keys");

    page.undo_to(&mut editor, &waits);
    page.undo_to(&mut editor, &grown);
    page.undo_to(&mut editor, &begun);
    page.undo_to(&mut editor, &without);
}

#[test]
fn a_new_node_is_about_the_one_a_script_belongs_to_where_nobody_else_is_told() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(support::game().item("herb", json!({})), &scratch);
    let mut page = Page::of(&mut editor, "item", "herb");
    page.add(&mut editor, "Script");
    page.pick(&mut editor, "When used");
    page.press(&mut editor, Key::Escape, Modifiers::NONE);
    page.press(&mut editor, Key::ArrowRight, Modifiers::COMMAND);
    page.pick(&mut editor, "Heal");
    assert_eq!(node(&page.thing, "heal").said, "heal user full");
    assert_eq!(support::refused(&mut editor), None);
}

#[test]
fn what_is_read_from_a_node_stays_while_that_is_unfinished() {
    let scratch = tempfile::tempdir().expect("scratch");
    let given = script(json!({
        "near": { "when_near": { "within": 4 }, "to": { "next": "mend" } },
        "mend": {
            "heal": { "amount": "full", "who": told("guest") },
            "reads": { "guest": { "near": "approacher" } },
        },
    }));
    let game = support::game().npc("bram", 8.0, json!({ "script": given }));
    let mut editor = support::open(game, &scratch);
    let mut page = Page::of(&mut editor, "npc", "bram");
    page.pick_node(&mut editor, "when_near");
    let within = "/script/nodes/near/when_near/within";
    let four = page.drawn.at("4");
    page.clear_at(&mut editor, four);
    assert_eq!(page.file(&mut editor).pointer(within), None);
    page.pick_node(&mut editor, "heal");
    page.press(&mut editor, Key::Slash, Modifiers::COMMAND);
    page.pick(&mut editor, "Wait");
    assert_eq!(page.leads(&mut editor, "mend"), json!({ "next": "wait" }));
    let from_near = [("when_near", "approacher", "guest")];
    assert_eq!(page.brought("heal"), from_near);

    let mut page = Page::of(&mut editor, "npc", "bram");
    page.click_on(&mut editor, "Fit");
    page.pick_node(&mut editor, "heal");
    page.press(&mut editor, Key::Escape, Modifiers::NONE);
    page.press(&mut editor, Key::Slash, Modifiers::COMMAND);
    page.pick(&mut editor, "When told");
    page.press(&mut editor, Key::Escape, Modifiers::NONE);
    page.press(&mut editor, Key::ArrowRight, Modifiers::COMMAND);
    page.pick(&mut editor, "Damage");
    let new = &node(&page.thing, "damage").said;
    assert!(new.starts_with("damage speaker"), "whoever tells it: {new}");
}

#[test]
fn a_page_comes_to_the_script_begun_on_it() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(support::game().npc("bram", 8.0, json!({})), &scratch);
    let of = EditorPage::for_row("npc", &path("npc", "bram"));
    let mut page = TallPage::in_window(&mut editor, of, egui::vec2(1500.0, 700.0));
    for _ in 0..20 {
        page.run(&mut editor, support::wheel_down(egui::pos2(700.0, 500.0)));
    }
    page.settle(&mut editor);
    page.click_on(&mut editor, "+ Add");
    page.type_text(&mut editor, "Script");
    page.press(&mut editor, Key::Enter, Modifiers::NONE);
    let window = egui::Rect::from_min_size(Pos2::ZERO, egui::vec2(1500.0, 700.0));
    let frame = page.thing.scripts[0].rect;
    assert!(window.contains_rect(frame), "{frame:?}");
    let list = page.picker.as_ref().expect("the list it begins with");
    assert!(window.contains_rect(list.search), "{:?}", list.search);
}

#[test]
fn a_way_a_node_goes_on_by_is_wired_by_its_dot() {
    let scratch = tempfile::tempdir().expect("scratch");
    let (mut editor, mut page) = toll(&scratch);
    let before = page.file(&mut editor);
    page.pick_node(&mut editor, "take");
    let unable = page.dot("take", "if_unable");
    let onto = node(&page.thing, "wait").rect.center();
    page.drag(&mut editor, unable, onto, Modifiers::NONE);
    assert_eq!(
        page.leads(&mut editor, "take"),
        json!({ "next": "wait", "if_unable": "wait" })
    );
    let wired = page.file(&mut editor);
    page.undo_to(&mut editor, &before);
    editor.redo();
    page.settle(&mut editor);
    assert_eq!(page.file(&mut editor), wired);
    page.undo_to(&mut editor, &before);

    let unable = page.dot("take", "if_unable");
    let nothing = page.thing.scripts[0].rect.left_bottom() + egui::vec2(60.0, -60.0);
    page.drag(&mut editor, unable, nothing, Modifiers::NONE);
    page.pick(&mut editor, "Call out");
    assert_eq!(
        page.leads(&mut editor, "take"),
        json!({ "next": "wait", "if_unable": "call_out" })
    );
    page.pick_node(&mut editor, "when_talked_to");
    page.dot("take", "if_unable");
    page.undo_to(&mut editor, &before);

    let unable = page.dot("take", "if_unable");
    page.drag(&mut editor, unable, nothing, Modifiers::NONE);
    page.type_text(&mut editor, "wait 4");
    let list = page.picker.as_ref().expect("the list").rows.iter();
    let there: Vec<_> = list.map(|row| (row.group.as_deref(), &*row.name)).collect();
    assert_eq!(there, [(Some("In this script"), "wait 4 s")]);
    page.press(&mut editor, Key::Enter, Modifiers::NONE);
    assert_eq!(
        page.file(&mut editor),
        wired,
        "it leads to the one there is"
    );
}

#[test]
fn what_a_step_was_unable_for_is_asked_by_a_condition_on_its_reason() {
    let scratch = tempfile::tempdir().expect("scratch");
    let (mut editor, mut page) = toll(&scratch);
    page.pick_node(&mut editor, "take");
    let reason = page.value_dot("take", "reason");
    assert!(reason.y > page.dot("take", "if_unable").y);
    let unable = page.dot("take", "if_unable");
    let nothing = page.thing.scripts[0].rect.left_bottom() + egui::vec2(60.0, -60.0);
    page.drag(&mut editor, unable, nothing, Modifiers::NONE);
    page.pick(&mut editor, "If");
    let holds = "/script/nodes/if/if/holds";
    let asks = page.formula(holds).expect("what it asks").center();
    page.click(&mut editor, asks);
    page.type_text(&mut editor, "rea");
    let means = "Why the step it comes from was unable";
    assert!(page.drawn.seen(means).is_some(), "{:?}", page.drawn);
    page.type_at(&mut editor, asks, "reason is missing items");
    let asks = &page.file(&mut editor)["script"]["nodes"]["if"];
    let is_missing = json!({ "type": "is", "value": "reason", "is": "missing_items" });
    assert_eq!(asks["if"]["holds"], is_missing);
    assert_eq!(asks["reads"], json!({ "reason": { "take": "reason" } }));
    assert_eq!(support::refused(&mut editor), None);
}

#[test]
fn a_step_takes_and_gives_items_as_a_count_beside_the_item_it_is_of() {
    let scratch = tempfile::tempdir().expect("scratch");
    let coin = path("item", "coin");
    let talk = json!({ "when_talked_to": { "reach": 2.0 } });
    let steps = json!([
        { "take": { "items": [{ "item": coin }], "who": told("player") } },
        { "give": { "item": coin, "who": told("player") } },
    ]);
    let mut does = json!({ "script": chain(talk, steps) });
    does["script"]["layout"] = json!({
        "when_talked_to": { "at": [0, 0] },
        "take": { "at": [270, 0] },
        "give": { "at": [270, 270] },
    });
    let game = support::game()
        .item("coin", json!({}))
        .item("gem", json!({}))
        .npc("bram", 8.0, does);
    let mut editor = support::open(game, &scratch);
    let mut page = Page::of(&mut editor, "npc", "bram");

    page.pick_node(&mut editor, "take");
    let items = "/script/nodes/take/take/items";
    let counted = |page: &Page, count: &str| {
        let count = page.formula(count).unwrap_or_else(|| {
            panic!(
                "{count}: {:?} {:?}",
                page.formulas.iter().map(|f| &f.pointer).collect::<Vec<_>>(),
                page.drawn
            )
        });
        let mut shown = page.drawn.0.iter().filter(|(text, _)| text == "coin");
        let on_its_line = |at: egui::Rect| (at.center().y - count.center().y).abs() < 4.0;
        assert!(
            shown.any(|(_, at)| at.min.x > count.max.x && on_its_line(*at)),
            "the item stands right of its count: {:?}",
            page.drawn
        );
        count.center()
    };
    let count = counted(&page, &format!("{items}/0/count"));
    page.type_at(&mut editor, count, "2 + random(1, 3)");
    page.add_to(&mut editor, items);
    assert_eq!(page.drawn.seen("This"), None, "bram is no item");
    page.pick(&mut editor, "gem");
    page.type_text(&mut editor, "3");
    page.press(&mut editor, Key::Enter, Modifiers::NONE);
    let taken = page.file(&mut editor)["script"]["nodes"]["take"]["take"]["items"].clone();
    let random = json!({ "type": "random", "a": 1, "b": 3 });
    let worked_out = json!({ "type": "+", "a": 2, "b": random });
    let gem = path("item", "gem");
    assert_eq!(
        taken,
        json!([{ "item": coin, "count": worked_out }, { "item": gem, "count": 3 }])
    );

    page.pick_node(&mut editor, "give");
    let count = counted(&page, "/script/nodes/give/give/count");
    page.type_at(&mut editor, count, "5");
    let given = &page.file(&mut editor)["script"]["nodes"]["give"]["give"];
    assert_eq!(given["count"], json!(5));
    assert_eq!(support::refused(&mut editor), None);
}

#[test]
fn a_node_goes_between_two_and_its_neighbours_join_when_it_is_removed() {
    let scratch = tempfile::tempdir().expect("scratch");
    let (mut editor, mut page) = toll(&scratch);
    let before = page.file(&mut editor);
    page.pick_node(&mut editor, "take");
    page.press(&mut editor, Key::Delete, Modifiers::NONE);
    assert_eq!(
        page.leads(&mut editor, "when_talked_to"),
        json!({ "next": "wait" })
    );
    page.undo_to(&mut editor, &before);

    page.pick_node(&mut editor, "when_talked_to");
    page.press(&mut editor, Key::Slash, Modifiers::COMMAND);
    page.pick(&mut editor, "Call out");
    assert_eq!(
        page.leads(&mut editor, "when_talked_to"),
        json!({ "next": "call_out" })
    );
    assert_eq!(
        page.leads(&mut editor, "call_out"),
        json!({ "next": "take" })
    );
    page.undo_to(&mut editor, &before);

    let wire = middle(page.wire("take"));
    page.click(&mut editor, wire);
    page.press(&mut editor, Key::Delete, Modifiers::NONE);
    assert_eq!(page.leads(&mut editor, "take"), Value::Null);
    let nothing = page.thing.scripts[0].rect.left_bottom() + egui::vec2(60.0, -60.0);
    page.click(&mut editor, nothing);
    page.click_on(&mut editor, "Fit");
    let grip = node(&page.thing, "wait").grip.center();
    let onto = middle(page.wire("when_talked_to"));
    page.drag(&mut editor, grip, onto, Modifiers::NONE);
    assert_eq!(
        page.leads(&mut editor, "when_talked_to"),
        json!({ "next": "wait" })
    );
    assert_eq!(page.leads(&mut editor, "wait"), json!({ "next": "take" }));
}

#[test]
fn a_bent_wire_and_a_tidied_script_are_kept_in_the_file() {
    let scratch = tempfile::tempdir().expect("scratch");
    let (mut editor, mut page) = toll(&scratch);
    let before = page.file(&mut editor);
    let wire = middle(page.wire("take"));
    page.drag(
        &mut editor,
        wire,
        wire + egui::vec2(0.0, 80.0),
        Modifiers::NONE,
    );
    let bent = page.file(&mut editor);
    let bends = &bent["script"]["layout"]["take"]["bends"]["next"];
    assert_eq!(bends.as_array().map(Vec::len), Some(1), "{bent}");
    page.click_on(&mut editor, "Tidy up");
    let tidied = page.file(&mut editor);
    assert_eq!(tidied["script"]["layout"]["take"]["bends"], Value::Null);
    page.undo_to(&mut editor, &bent);
    page.undo_to(&mut editor, &before);

    let mut wires = page.thing.scripts[0].wires.iter();
    let value = wires.find(|wire| wire.read_as.is_some());
    let value = page.uncovered(value.expect("the wire of whom it takes from"));
    let down = value + egui::vec2(0.0, 80.0);
    page.drag(&mut editor, value, down, Modifiers::NONE);
    let bent = page.file(&mut editor);
    let bends = &bent["script"]["layout"]["take"]["reads"]["player"]["when_talked_to"];
    assert_eq!(bends.as_array().map(Vec::len), Some(1), "{bent}");
    page.undo_to(&mut editor, &before);
}

/// A game merged by hand may lay out a node that is gone and none in its place.
#[test]
fn bending_a_wire_places_every_node_that_has_no_place() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut given = chain(
        json!({ "when_talked_to": {} }),
        json!([{ "wait": { "seconds": 4 } }]),
    );
    given["layout"] = json!({ "when_talked_to": { "at": [0, 0] }, "gone": { "at": [270, 0] } });
    let game = support::game().npc("bram", 8.0, json!({ "script": given }));
    let mut editor = support::open_as_is(game, &scratch);
    let mut page = Page::of(&mut editor, "npc", "bram");
    let wire = middle(page.wire("when_talked_to"));
    let down = wire + egui::vec2(0.0, 80.0);
    page.drag(&mut editor, wire, down, Modifiers::NONE);
    let layout = &page.file(&mut editor)["script"]["layout"];
    let bends = &layout["when_talked_to"]["bends"]["next"];
    assert_eq!(bends.as_array().map(Vec::len), Some(1), "{layout}");
    assert!(layout["wait"]["at"].is_array(), "{layout}");
    assert_eq!(layout["gone"], Value::Null, "{layout}");
}

#[test]
fn a_node_two_triggers_lead_to_reads_whom_each_is_about() {
    let scratch = tempfile::tempdir().expect("scratch");
    let given = {
        let coin = json!([{ "item": path("item", "coin") }]);
        script(json!({
            "talk": { "when_talked_to": {}, "to": { "next": "take" } },
            "near": { "when_near": { "within": 4 }, "to": {} },
            "take": { "take": { "items": coin, "who": told("player") } },
        }))
    };
    let does = json!({ "script": given });
    let game = support::game()
        .item("coin", json!({}))
        .npc("bram", 8.0, does);
    let mut editor = support::open(game, &scratch);
    let mut page = Page::of(&mut editor, "npc", "bram");
    let reads = |page: &Page, editor: &mut Editor| {
        page.file(editor)["script"]["nodes"]["take"]["reads"]["player"].clone()
    };
    let from_talk = json!({ "talk": "player" });
    assert_eq!(reads(&page, &mut editor), from_talk);
    let dot = page.dot("when_near", "next");
    let onto = node(&page.thing, "take").rect.center();
    page.drag(&mut editor, dot, onto, Modifiers::NONE);
    assert_eq!(
        reads(&page, &mut editor),
        json!({ "talk": "player", "near": "approacher" })
    );
    assert_eq!(support::refused(&mut editor), None);
    let wire = middle(page.wire("when_near"));
    page.click(&mut editor, wire);
    page.press(&mut editor, Key::Delete, Modifiers::NONE);
    assert_eq!(reads(&page, &mut editor), from_talk);
}

#[test]
fn a_value_is_wired_by_dragging_it_onto_a_field_and_by_typing_its_name() {
    let scratch = tempfile::tempdir().expect("scratch");
    let itself = json!({ "type": "creature" });
    let given = script(json!({
        "talk": { "when_talked_to": {}, "to": { "next": "mend" } },
        "near": { "when_near": { "within": 4 }, "to": { "next": "pause" } },
        "pause": { "wait": { "seconds": 1 } },
        "mend": { "heal": { "amount": "full", "who": itself } },
    }));
    let game = support::game().npc("bram", 8.0, json!({ "script": given }));
    let mut editor = support::open(game, &scratch);
    let mut page = Page::of(&mut editor, "npc", "bram");
    let before = page.file(&mut editor);
    let mend = "/script/nodes/mend/heal/who";

    let player = page.value_dot("when_talked_to", "player");
    let over = node(&page.thing, "heal").rect.center();
    page.hold(&mut editor, player, over);
    let field = page.formula(mend);
    let field = field.expect("a node shows what of it takes the value held over it");
    page.hold_over(&mut editor, field.center());
    page.let_go(&mut editor, field.center());
    let file = page.file(&mut editor);
    assert_eq!(file.pointer(mend), Some(&told("player")));
    let from_talk = [("when_talked_to", "player", "player")];
    assert_eq!(page.brought("heal"), from_talk);
    assert_eq!(support::refused(&mut editor), None);
    assert_eq!(page.formula(mend), None, "it was not picked");
    page.undo_to(&mut editor, &before);

    let nothing = page.thing.scripts[0].rect.right_bottom() - egui::vec2(40.0, 40.0);
    page.click(&mut editor, nothing);
    let approacher = page.value_dot("when_near", "approacher");
    let over = node(&page.thing, "heal").rect.center();
    page.hold(&mut editor, approacher, over);
    assert_eq!(page.formula(mend), None, "nothing it is handed on to");
    page.let_go(&mut editor, over);
    assert_eq!(page.file(&mut editor), before);

    page.pick_node(&mut editor, "heal");
    let field = page.formula(mend).expect("whom it heals");
    page.type_at(&mut editor, field.center(), "player");
    assert_eq!(page.brought("heal"), from_talk);
    assert_eq!(support::refused(&mut editor), None);
    let typed = page.file(&mut editor);
    let mut wires = page.thing.scripts[0].wires.iter();
    let value = wires.find(|wire| wire.read_as.is_some());
    let value = page.uncovered(value.expect("the wire of the player"));
    page.click(&mut editor, value);
    page.press(&mut editor, Key::Delete, Modifiers::NONE);
    assert_eq!(page.brought("heal"), [], "what it says waits for one");
    page.pick_node(&mut editor, "heal");
    let field = page.formula(mend).expect("whom it heals");
    page.type_at(&mut editor, field.center(), "player");
    let again = page.file(&mut editor);
    let (again, typed) = (&again["script"]["nodes"], &typed["script"]["nodes"]);
    assert_eq!(again, typed, "said again, it is wired again");
    editor.undo();
    editor.undo();
    page.undo_to(&mut editor, &before);
    assert_eq!(page.brought("heal"), []);
}

#[test]
fn an_input_called_something_else_is_read_and_filled_in_by_its_new_name() {
    let scratch = tempfile::tempdir().expect("scratch");
    let ends = json!([{ "heal": { "amount": told("size"), "who": told("whom") } }]);
    let mut part = chain(json!({ "when_run": {} }), ends);
    part["nodes"]["heal"]["reads"] =
        json!({ "size": { "when_run": "size" }, "whom": { "when_run": "whom" } });
    let mends = json!({
        "asks": { "size": {}, "whom": { "takes": "player_in_area" } },
        "script": part,
    });
    let runs = json!([{ "run": {
        "routine": path("routine", "mends"),
        "part": "when_run",
        "with": { "size": 5, "whom": told("player") },
    } }]);
    let given = script(json!({
        "sent": { "when_sent": {}, "to": { "next": "wait" } },
        "wait": { "wait": { "seconds": told("pause") }, "reads": { "pause": { "sent": "secs" } } },
    }));
    let secs = json!({ "name": "secs", "takes": "float" });
    let game = support::game()
        .routine("mends", mends)
        .npc(
            "bram",
            8.0,
            json!({ "script": chain(json!({ "when_talked_to": {} }), runs) }),
        )
        .row(
            "command",
            "rest",
            json!({ "inputs": [secs], "script": given }),
        );
    let mut editor = support::open(game, &scratch);

    let mut page = Page::of(&mut editor, "command", "rest");
    page.type_in(&mut editor, "/inputs/0/name", "time");
    assert_eq!(support::refused(&mut editor), None);
    let command = page.file(&mut editor);
    assert_eq!(command["inputs"][0]["name"], "time");
    let reads = &command["script"]["nodes"]["wait"]["reads"];
    assert_eq!(*reads, json!({ "pause": { "sent": "time" } }));

    let bram = |editor: &mut Editor| Page::of(editor, "npc", "bram").file(editor);
    let before = bram(&mut editor);
    let mut page = Page::of(&mut editor, "routine", "mends");
    let routine = page.file(&mut editor);
    let size = page.drawn.rect("size").expect("the box of its name");
    page.type_at(&mut editor, size.center(), "much");
    assert_eq!(support::refused(&mut editor), None);
    let renamed = page.file(&mut editor);
    assert!(renamed["asks"]["much"].is_object(), "{renamed}");
    let reads = &renamed["script"]["nodes"]["heal"]["reads"]["size"];
    assert_eq!(*reads, json!({ "when_run": "much" }));
    let filled = &bram(&mut editor)["script"]["nodes"]["run"]["run"]["with"];
    assert_eq!(*filled, json!({ "much": 5, "whom": told("player") }));
    page.undo_to(&mut editor, &routine);
    assert_eq!(bram(&mut editor), before, "in one step");
}

#[test]
fn a_node_goes_one_of_as_many_ways_as_the_game_takes() {
    let scratch = tempfile::tempdir().expect("scratch");
    let way = |share: u32, to: &str| json!({ "share": share, "to": to });
    let wait = json!({ "wait": { "seconds": 1 } });
    let given = script(json!({
        "talk": { "when_talked_to": {}, "to": { "next": "pick" } },
        "pick": { "one_of": [way(1, "left"), way(2, "right")] },
        "left": wait,
        "right": wait,
    }));
    let game = support::game().npc("bram", 8.0, json!({ "script": given }));
    let mut editor = support::open(game, &scratch);
    let mut page = Page::of(&mut editor, "npc", "bram");
    let ways = |page: &Page, editor: &mut Editor| {
        page.file(editor)["script"]["nodes"]["pick"]["one_of"].clone()
    };
    let before = page.file(&mut editor);
    page.click_on(&mut editor, "share");
    page.press(&mut editor, Key::Delete, Modifiers::NONE);
    assert_eq!(
        page.file(&mut editor),
        before,
        "it goes one of two at least"
    );

    page.press(&mut editor, Key::ArrowDown, Modifiers::ALT);
    let moved = json!([way(2, "right"), way(1, "left")]);
    assert_eq!(ways(&page, &mut editor), moved);
    page.press(&mut editor, Key::Enter, Modifiers::NONE);
    let held = ways(&page, &mut editor);
    assert_eq!(held.as_array().map(Vec::len), Some(3), "{held}");
    page.press(&mut editor, Key::Delete, Modifiers::NONE);
    assert_eq!(ways(&page, &mut editor), moved, "the new one had the keys");
    for _ in 0..6 {
        page.click_on(&mut editor, "Way");
    }
    let most = page.file(&mut editor);
    assert_eq!(ways(&page, &mut editor).as_array().map(Vec::len), Some(8));
    assert_eq!(page.drawn.rect("Way"), None, "the game takes no more");
    page.click_on(&mut editor, "shares");
    page.press(&mut editor, Key::Enter, Modifiers::NONE);
    assert_eq!(page.file(&mut editor), most);
    assert_eq!(support::refused(&mut editor), None);
}

#[test]
fn any_node_is_given_a_name_and_loses_it_where_it_stands() {
    let scratch = tempfile::tempdir().expect("scratch");
    let (mut editor, mut page) = toll(&scratch);
    let before = page.file(&mut editor);
    for (key, word) in [("take", "take"), ("when_talked_to", "when_talked_to")] {
        page.pick_node(&mut editor, word);
        page.press(&mut editor, Key::F2, Modifiers::NONE);
        page.pick(&mut editor, "The toll");
        assert_eq!(
            page.file(&mut editor)["script"]["nodes"][key]["name"],
            "The toll"
        );
        assert_eq!(node(&page.thing, word).name.as_deref(), Some("The toll"));
        let nothing = page.thing.scripts[0].rect.center_bottom() - egui::vec2(0.0, 40.0);
        page.click(&mut editor, nothing);
        let named = page.drawn.at("The toll");
        page.clear_at(&mut editor, named);
        assert_eq!(page.file(&mut editor), before);
    }
}

#[test]
fn what_two_triggers_hand_on_is_read_by_the_name_its_reader_gives_it() {
    let scratch = tempfile::tempdir().expect("scratch");
    let both = json!({ "talk": "player", "near": "approacher" });
    let given = script(json!({
        "talk": { "when_talked_to": {}, "to": { "next": "pick" } },
        "near": { "when_near": { "within": 4 }, "to": { "next": "pick" } },
        "pick": { "keep": { "name": "bird", "value": "gull" }, "to": { "next": "greet" } },
        "greet": {
            "notify": {
                "notice": {
                    "text": "A {bird} is no '{bird}'",
                    "as": { "narration": { "heading": "Bram" } },
                },
                "who": told("player"),
            },
            "reads": { "player": both, "bird": { "pick": "bird" } },
        },
    }));
    let game = support::game().npc("bram", 8.0, json!({ "script": given }));
    let mut editor = support::open(game, &scratch);
    let mut page = Page::of(&mut editor, "npc", "bram");
    let before = page.file(&mut editor);
    let greets =
        |page: &Page, editor: &mut Editor| page.file(editor)["script"]["nodes"]["greet"].clone();
    let name_of = |page: &Page, name: &str| {
        let mut reads = node(&page.thing, "notify").reads.iter();
        let read = reads.find(|read| read.name == name).expect("it is read");
        read.at + egui::vec2(20.0, 0.0)
    };

    let bird = name_of(&page, "bird");
    page.type_at(&mut editor, bird, "gull");
    let renamed = page.file(&mut editor);
    let player = name_of(&page, "player");
    page.type_at(&mut editor, player, "guest");
    let named = greets(&page, &mut editor);
    let reads = json!({ "guest": both, "gull": { "pick": "bird" } });
    assert_eq!(named["reads"], reads);
    assert_eq!(named["notify"]["who"], told("guest"));
    let text = &named["notify"]["notice"]["text"];
    assert_eq!(text, "A {gull} is no '{bird}'");
    assert_eq!(support::refused(&mut editor), None);
    for refused in ["creature", "two words", "and", "gull", ""] {
        let guest = name_of(&page, "guest");
        page.type_at(&mut editor, guest, refused);
        let now = greets(&page, &mut editor);
        assert_eq!(now, named, "{refused:?} names no value");
    }
    page.undo_to(&mut editor, &renamed);
    page.undo_to(&mut editor, &before);

    let near = &node(&page.thing, "when_near").pointer;
    let mut wires = page.thing.scripts[0].wires.iter();
    let wire = wires.find(|wire| wire.from == *near && wire.read_as.is_some());
    let wire = page.uncovered(wire.expect("the wire of the approacher"));
    page.click(&mut editor, wire);
    page.press(&mut editor, Key::Delete, Modifiers::NONE);
    let why = support::refused(&mut editor).expect("the game would find no player along one way");
    assert!(why.contains("nothing hands it on along near"), "{why}");
    assert_eq!(page.file(&mut editor), before);
}

#[test]
fn a_value_let_go_on_a_name_is_read_by_it_from_whatever_hands_it_on() {
    let scratch = tempfile::tempdir().expect("scratch");
    let given = script(json!({
        "talk": { "when_talked_to": {}, "to": { "next": "mend" } },
        "near": { "when_near": { "within": 4 }, "to": { "next": "mend" } },
        "mend": {
            "heal": { "amount": "full", "who": told("guest") },
            "reads": { "guest": {} },
        },
    }));
    let game = support::game().npc("bram", 8.0, json!({ "script": given }));
    let mut editor = support::open_as_is(game, &scratch);
    let mut page = Page::of(&mut editor, "npc", "bram");
    assert_eq!(page.brought("heal"), [], "it waits for one");
    let approacher = page.value_dot("when_near", "approacher");
    let guest = node(&page.thing, "heal").reads[0].at + egui::vec2(20.0, 0.0);
    page.hold(&mut editor, approacher, guest);
    page.let_go(&mut editor, guest);
    let from_both = [
        ("when_talked_to", "player", "guest"),
        ("when_near", "approacher", "guest"),
    ];
    let mut brought = page.brought("heal");
    brought.sort_by_key(|(from, ..)| from_both.iter().position(|(of, ..)| of == from));
    assert_eq!(brought, from_both);
    assert_eq!(support::refused(&mut editor), None);
}

#[test]
fn a_node_is_moved_by_its_grip_and_by_keys_and_stays_there() {
    let scratch = tempfile::tempdir().expect("scratch");
    let (mut editor, mut page) = page_of(json!([{ "wait": { "seconds": 4 } }]), &scratch);
    let before = page.file(&mut editor);
    assert_eq!(
        before["script"]["layout"],
        Value::Null,
        "opening writes none"
    );
    let stands = |page: &Page| {
        node(&page.thing, "wait").rect.min - node(&page.thing, "when_talked_to").rect.min
    };
    let at = stands(&page);
    let grip = node(&page.thing, "wait").grip.center();
    let by = egui::vec2(60.0, 90.0);
    page.drag(&mut editor, grip, grip + by, Modifiers::NONE);
    let moved = stands(&page);
    let off = (moved - at - by).abs().max_elem();
    assert!(off <= 5.0, "it stands on the grid nearest: {off} off");
    let place = |page: &Page, editor: &mut Editor| {
        page.file(editor)["script"]["layout"]["wait"]["at"].clone()
    };
    let dragged = place(&page, &mut editor);
    page.press(&mut editor, Key::ArrowRight, Modifiers::ALT);
    let by_key = place(&page, &mut editor);
    assert_eq!(by_key[0].as_i64(), dragged[0].as_i64().map(|x| x + 10));

    editor.undo();
    editor.undo();
    assert_eq!(page.file(&mut editor), before);
    page.settle(&mut editor);
    assert_eq!(stands(&page), at);
}

#[test]
fn a_node_is_found_by_its_words_and_edited_where_it_stands() {
    let scratch = tempfile::tempdir().expect("scratch");
    let steps = json!([
        { "dialogue": { "text": "Ask <ref>mo.npc.json</ref>." } },
        { "wait": { "seconds": 4 } },
    ]);
    let (mut editor, mut page) = page_of(steps, &scratch);
    let seconds = "/script/nodes/wait/wait/seconds";
    let shows = |page: &Page| {
        page.thing
            .fields
            .iter()
            .any(|field| field.pointer == seconds)
    };
    assert!(
        !shows(&page),
        "a node nobody picked says what it holds in its head"
    );
    page.pick_node(&mut editor, "dialogue");
    page.press(&mut editor, Key::F, Modifiers::COMMAND);
    page.type_text(&mut editor, "wait 4");
    page.press(&mut editor, Key::Escape, Modifiers::NONE);
    assert!(node(&page.thing, "wait").picked);
    page.type_in(&mut editor, seconds, "7");
    assert_eq!(page.file(&mut editor).pointer(seconds), Some(&json!(7)));
    page.pick_node(&mut editor, "dialogue");
    assert!(!shows(&page));
    assert_eq!(node(&page.thing, "wait").said, "wait 7 s");

    page.press(&mut editor, Key::F, Modifiers::COMMAND);
    page.type_text(&mut editor, "ask mo");
    page.press(&mut editor, Key::Escape, Modifiers::NONE);
    let says = node(&page.thing, "dialogue");
    assert!(says.picked, "found by the name of whom it mentions");
    assert_eq!(says.said, "“Ask Mo.”");
}

#[test]
fn a_script_goes_with_its_cross_and_has_the_window_while_asked() {
    let scratch = tempfile::tempdir().expect("scratch");
    let (mut editor, mut page) = toll(&scratch);
    let before = page.file(&mut editor);
    let cross = ui::glyph::Mark::Cross.text(1.0).text().to_owned();
    let heading = page.drawn.rect("Script").expect("its heading");
    let mut drawn = page.drawn.0.iter();
    let on_its_line = |(text, rect): &&(String, egui::Rect)| {
        *text == cross && (rect.center().y - heading.center().y).abs() < 8.0
    };
    let cross = drawn
        .find(on_its_line)
        .expect("the cross of the script")
        .1
        .center();
    page.click(&mut editor, cross);
    assert_eq!(page.file(&mut editor)["script"], Value::Null);
    assert!(page.thing.scripts.is_empty());
    page.undo_to(&mut editor, &before);

    let of = EditorPage::for_row("npc", &path("npc", "bram"));
    let mut page = TallPage::in_window(&mut editor, of, egui::vec2(1500.0, 3000.0));
    page.click_on(&mut editor, "Whole window");
    let whole = &page.thing.scripts[0];
    assert!(
        whole.whole && whole.rect.width() > 800.0,
        "{:?}",
        whole.rect
    );
    assert!(
        page.thing.fields.is_empty(),
        "nothing else of the page shows"
    );
    page.click_on(&mut editor, "Back to the page");
    assert!(!page.thing.fields.is_empty());
    assert_eq!(
        page.thing
            .scripts
            .iter()
            .filter(|script| script.whole)
            .count(),
        0
    );

    page.click_on(&mut editor, "Whole window");
    let ctx = egui::Context::default();
    let routines = lists::list_of_kind("routine").expect("a list");
    assert!(!lists::is_shown(&editor, &ctx), "the script has its room");
    lists::press_list(&mut editor, &ctx, routines);
    assert!(
        lists::is_shown(&editor, &ctx),
        "an entry of the main menu opens its list there too"
    );
}

/// Whatever kind of thing an input names, a step that takes one of the kind lists the input before
/// the game's own, and reads it from what hands it on once it is picked.
#[test]
fn a_step_takes_an_input_wherever_it_takes_a_thing_of_the_inputs_kind() {
    let cases = [
        (
            "command",
            "item",
            "give",
            json!({}),
            "item",
            &["shown", "what"][..],
        ),
        (
            "command",
            "npc",
            "spawn",
            json!({ "spread": 1.0 }),
            "npc",
            &["what"],
        ),
        (
            "command",
            "status_effect",
            "apply",
            json!({ "for": 1 }),
            "status",
            &["what"],
        ),
        ("routine", "sound", "sound", json!({}), "sound", &["what"]),
    ];
    let mut game = support::game().resource("ore", 10);
    for (table, takes, word, body, ..) in &cases {
        let (begins, mut thing) = if *table == "command" {
            let shown = json!({ "name": "shown", "takes": "item" });
            let what = json!({ "name": "what", "takes": takes });
            ("when_sent", json!({ "inputs": [shown, what] }))
        } else {
            (
                "when_started",
                json!({ "asks": { "what": { "takes": takes } } }),
            )
        };
        thing["script"] = script(json!({
            begins: { begins: {}, "to": { "next": word } },
            *word: { *word: body },
        }));
        game = game.row(table, word, thing);
    }
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open_as_is(game, &scratch);
    for (table, takes, word, _, field, fitting) in cases {
        let mut page = Page::of(&mut editor, table, word);
        page.pick_node(&mut editor, word);
        page.click_on(&mut editor, "Choose…");
        let open = page.picker.as_ref().expect("the list of what it takes");
        let first = open.rows.iter();
        let first = first.take_while(|row| row.group.as_deref() == Some("Inputs"));
        let first: Vec<&str> = first.map(|row| row.name.as_str()).collect();
        assert_eq!(first, fitting, "{takes}");
        page.pick(&mut editor, "what");
        let held = &page.file(&mut editor)["script"]["nodes"][word];
        assert_eq!(held[word][field], told("what"), "{takes}");
        assert!(held["reads"]["what"].is_object(), "{held}");
    }
}

/// What an effect lets whoever shows it set is a line a formula is typed on, by the name the effect
/// gives it.
#[test]
fn a_value_an_effect_takes_is_worked_out_by_the_step_that_shows_it() {
    let scratch = tempfile::tempdir().expect("scratch");
    let shows = json!({ "effect": path("effect", "slash"), "params": { "angle": 45 } });
    let shows = json!([{ "show": { "play": shows, "at": told("player") } }]);
    let does = json!({ "script": chain(json!({ "when_talked_to": {} }), shows) });
    let game =
        support::game()
            .npc("bram", 8.0, does)
            .vfx("slash")
            .edit("effect", "slash", |slash| {
                slash["params"] = json!({ "angle": 30.0, "tilt": 5.0 })
            });
    let mut editor = support::open(game, &scratch);
    let mut page = Page::of(&mut editor, "npc", "bram");
    page.pick_node(&mut editor, "show");
    for (value, typed) in [("angle", "level(player) * 10"), ("tilt", "2 * 10")] {
        let at = format!("/play/params/{value}");
        let mut lines = page.formulas.iter();
        let line = lines.find(|line| line.pointer.ends_with(&at));
        let line = line.unwrap_or_else(|| panic!("{value} is typed on a line: {:?}", page.drawn));
        let (pointer, center) = (line.pointer.clone(), line.rect.center());
        page.type_at(&mut editor, center, typed);
        assert_eq!(support::refused(&mut editor), None, "{typed}");
        let file = page.file(&mut editor);
        let held = file.pointer(&pointer);
        assert!(held.is_some_and(Value::is_object), "{typed}: {file}");
    }
}

#[test]
fn the_marks_of_a_talk_are_picked_from_the_games_by_what_they_are_called() {
    let scratch = tempfile::tempdir().expect("scratch");
    let talk = json!({ "when_talked_to": { "reach": 2.0, "marks": ["news"] } });
    let does = json!({ "script": chain(talk, json!([testkit::said("Hello.")])) });
    let mut editor = support::open(support::game().npc("bram", 8.0, does), &scratch);
    let mut page = Page::of(&mut editor, "npc", "bram");
    page.pick_node(&mut editor, "when_talked_to");
    let marks = "/script/nodes/when_talked_to/when_talked_to/marks";
    page.add_to(&mut editor, marks);
    let list = page.thing.lists.iter().find(|list| list.pointer == marks);
    let begun = list.expect("its marks").rows[1].said.clone();
    page.click_on(&mut editor, &begun);
    page.click_on(&mut editor, "Talking");
    let file = page.file(&mut editor);
    assert_eq!(file.pointer(marks), Some(&json!(["news", "talking"])));
    assert_eq!(support::refused(&mut editor), None);
}

#[test]
fn a_node_that_asks_for_a_move_says_which_bodies_play_it() {
    let scratch = tempfile::tempdir().expect("scratch");
    let lunges = chain(
        json!({ "when_used": {} }),
        json!([{ "animate": { "move": "lunge" } }]),
    );
    let picture = "icons/flame.png";
    let strike = json!({ "name": "Strike", "icon": picture, "types": ["fire"], "script": lunges });
    let game = support::game()
        .file(picture, testkit::png(32, 32))
        .row(
            "skill_types",
            "fire",
            json!({ "name": "fire", "icon": picture }),
        )
        .row("skill", "strike", strike)
        .body("elf", 1.5)
        .plays("elf", json!({ "lunge": "attack" }));
    let mut editor = support::open(game, &scratch);
    let mut page = Page::of(&mut editor, "skill", "strike");
    let animate = node(&page.thing, "animate").rect.center();
    page.click(&mut editor, animate);
    let mut drawn = page.drawn.0.iter();
    let plays = drawn.find_map(|(text, _)| text.contains("bodies play lunge").then_some(text));
    let plays = plays.unwrap_or_else(|| panic!("who plays it: {:?}", page.drawn));
    assert!(plays.starts_with("1 of "), "{plays}");
    assert!(plays.ends_with("The others play their attack."), "{plays}");
}

#[test]
fn every_node_and_row_has_an_icon_and_starts_as_its_kind_has_it() {
    engine::systems::registry();
    let known = Vocabulary::get();
    let nodes = known.step_names().chain(known.trigger_names());
    let nodes = nodes.map(|word| (schema::of_type::<ScriptNode>(), word));
    let rows = known.row_names();
    let rows = rows.map(|word| (schema::of_type::<WhileRow>(), word));
    let mut wrong = Vec::new();
    for (root, word) in nodes.chain(rows) {
        let Some(starts) = row::fresh(word) else {
            wrong.push(format!("{word} has no icon"));
            continue;
        };
        let begun = starts[word].as_object().into_iter().flatten();
        let named = row::fields_named().into_iter();
        let named = named.filter(|(of, _)| *of == word).map(|(_, field)| field);
        for field in begun.map(|(field, _)| field.clone()).chain(named) {
            if !has_field(root, root, &format!("{word}.{field}")) {
                wrong.push(format!("{word} has no {field}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Whether `shape`, or a shape it is one of or holds a list of, has the field `named`: `a.b` a
/// field of a field.
fn has_field(root: &Value, shape: &Value, named: &str) -> bool {
    let (first, rest) = named
        .split_once('.')
        .map_or((named, None), |(a, b)| (a, Some(b)));
    let shape = schema::non_null(root, shape);
    let own = schema::property(shape, first);
    if !own.is_null() {
        return rest.is_none_or(|rest| has_field(root, own, rest));
    }
    let among = schema::alternatives(shape).iter();
    let items = match schema::kind(root, shape) {
        SchemaKind::Array(items) => Some(items),
        _ => None,
    };
    among.chain(items).any(|one| has_field(root, one, named))
}

#[test]
fn a_field_of_a_node_says_what_it_comes_to_left_out_and_lists_what_can_be_typed_beside_it() {
    let scratch = tempfile::tempdir().expect("scratch");
    let given = script(json!({
        "talk": { "when_talked_to": {}, "to": { "next": "hurt" } },
        "hurt": { "damage": { "type": "none", "amount": 3, "who": told("player") }, "to": { "next": "turn" } },
        "turn": { "face": { "toward": told("player") } },
    }));
    let game = support::game().npc("bram", 8.0, json!({ "script": given }));
    let mut editor = support::open(game, &scratch);
    let mut page = Page::of(&mut editor, "npc", "bram");

    page.pick_node(&mut editor, "face");
    page.drawn.following("Who", "default");
    page.pick_node(&mut editor, "damage");
    page.drawn.following("Takes", "Health");
    let amount = "/script/nodes/hurt/damage/amount";
    let at = page.formula(amount).expect("how much it takes").center();
    page.click(&mut editor, at);
    page.press(&mut editor, Key::A, Modifiers::COMMAND);
    page.run(&mut editor, vec![egui::Event::Text("rand".to_owned())]);
    page.run(&mut editor, Vec::new());
    let field = page.formula(amount).expect("how much it takes");
    let offer = page.drawn.at("random(a: integer, b: integer): integer");
    let under = offer - field.left_bottom();
    assert!(
        (0.0..200.0).contains(&under.x) && (0.0..40.0).contains(&under.y),
        "{under:?}"
    );
}
