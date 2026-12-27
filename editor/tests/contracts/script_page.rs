//! The script of a thing on its page: what it says of each node from each trigger on.

use editor::does::row;
use editor::schema::{self, SchemaKind};
use editor::shown::ShownScriptNode;
use engine::core::script::{ScriptNode, Vocabulary, WhileRow};
use serde_json::{Value, json};
use testkit::{chain, dialogue, leads, path, script, told};

use crate::page::{Page, node};
use crate::support;

/// A node as its page tells it: its number, what it does, what it reads, and what each way on is
/// called and leads to.
type ReadNode = (usize, String, Vec<String>, Vec<(String, Option<usize>)>);

#[test]
fn a_script_is_read_from_top_to_bottom_from_each_trigger_and_nothing_of_it_is_changed() {
    let scratch = tempfile::tempdir().expect("scratch");
    let coins = json!([{ "item": path("item", "coin"), "count": 5 }]);
    let pays = json!({ "take": { "items": coins, "who": told("player") } });
    let asks = dialogue(
        "Buy a round?",
        json!([{ "label": "Here you go.", "to": "pays" }, { "label": "Never.", "to": "sulks" }]),
    );
    let mut sulks = json!({ "wait": { "seconds": 4 } });
    sulks["name"] = json!("Sulks a while");
    let talks = json!({ "script": script(json!({
        "sulks": sulks,
        "struck": { "when_attacked": {}, "to": { "next": "sulks" } },
        "talk": { "when_talked_to": { "reach": 2.0 }, "to": { "next": "asks" } },
        "asks": asks,
        "pays": leads(pays, json!({ "next": "thanks", "if_unable": "sulks" })),
        "thanks": { "dialogue": { "text": "Cheers, <ref>mute.npc.json</ref>!" } },
    })) });
    let game = support::game()
        .resource("coin", 20)
        .npc("bram", 8.0, talks)
        .npc("mute", 8.0, json!({ "name": "Mo" }));
    let mut editor = support::open(game, &scratch);
    let mut page = Page::of(&mut editor, "npc", "bram");
    let before = page.file(&mut editor);

    let read = |page: &Page| -> Vec<ReadNode> {
        let nodes = page.thing.scripts.iter().flat_map(|script| &script.nodes);
        let told = |node: &ShownScriptNode| {
            let ways = node.ways.iter().map(|way| (way.said.clone(), way.to));
            let said = node.said.clone();
            (node.number, said, node.reads.clone(), ways.collect())
        };
        nodes.map(told).collect()
    };
    let way = |said: &str, to: Option<usize>| (said.to_owned(), to);
    let reads = |value: &str| vec![value.to_owned()];
    assert_eq!(
        read(&page),
        [
            (
                1,
                "When attacked".to_owned(),
                Vec::new(),
                vec![way("", Some(2))]
            ),
            (2, "wait 4 s".to_owned(), Vec::new(), vec![way("", None)]),
            (
                3,
                "When talked to".to_owned(),
                Vec::new(),
                vec![way("", Some(4))]
            ),
            (
                4,
                "the narrator: “Buy a round?”".to_owned(),
                Vec::new(),
                vec![way("“Here you go.”", Some(5)), way("“Never.”", Some(2))]
            ),
            (
                5,
                "take 5 coin from player".to_owned(),
                reads("player from 3"),
                vec![way("next", Some(6)), way("if unable", Some(2))]
            ),
            (
                6,
                "“Cheers, Mo!”".to_owned(),
                Vec::new(),
                vec![way("", None)]
            ),
        ]
    );
    let named = node(&page.thing, "wait").name.as_deref();
    assert_eq!(named, Some("Sulks a while"));

    let wait = node(&page.thing, "wait").rect.center();
    page.click(&mut editor, wait);
    assert!(node(&page.thing, "wait").open, "it opens when pressed");
    let seconds = |page: &Page| {
        let mut lines = page.formulas.iter();
        lines
            .find(|line| line.pointer.ends_with("/wait/seconds"))
            .cloned()
    };
    let line = seconds(&page).expect("what it says shows");
    page.type_at(&mut editor, line.rect.center(), "9");
    assert_eq!(seconds(&page).map(|line| line.text).as_deref(), Some("4"));
    assert_eq!(page.file(&mut editor), before, "it is there to be read");

    let mute = Page::of(&mut editor, "npc", "mute");
    assert!(mute.drawn.rect("Script").is_none(), "{:?}", mute.drawn);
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
