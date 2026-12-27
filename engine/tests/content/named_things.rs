use engine::core::content::{Content, LoadReport};
use engine::systems::item::ItemDef;
use serde_json::json;
use testkit::{Declared, Game, path};

use crate::support::game;

/// A game with a thing of each sort a text names, and a note whose flavour is `text`.
fn noted(text: &str) -> Game {
    let place = |name: &str, x: f64| {
        let outlines = [testkit::box_border([x, 0.0, 2.0, 2.0])];
        json!({ "type": "place", "name": name, "safe": true, "outlines": outlines })
    };
    let mut quay = place("Stillquay", 1.0);
    quay["shows_name"] = json!("dot");
    game()
        .npc("wren", 10.0, json!({ "name": "Wren" }))
        .item(
            "bone",
            json!({ "name": "Bone", "category": "material", "forms": { "many": "bones" } }),
        )
        .item(
            "rod",
            json!({ "name": "<ref>wren.npc.json</ref>'s Rod", "category": "material" }),
        )
        .row(
            "damage_types",
            "venom",
            json!({ "name": "Venom", "icon": "icons/bone.png" }),
        )
        .row(
            "item",
            "splinter",
            json!({ "based_on": path("item", "bone") }),
        )
        .edit("area", "start", |area| area["name"] = json!("Greywater"))
        .edit_scene("start", |scene| {
            let nodes = scene.as_array_mut().expect("nodes");
            nodes.extend([quay, place("cellar", 4.0)]);
        })
        .item("note", json!({ "category": "material", "flavour": text }))
}

fn reads(content: &Content) -> String {
    let note = content.declared::<ItemDef>("note").expect("the note");
    let flavour = note.get(content).flavour.as_ref();
    flavour.expect("its flavour").to_string()
}

#[test]
fn a_text_reads_by_the_name_of_whatever_it_refers_to() {
    let cases = [
        (
            "a file",
            "<ref>wren.npc.json</ref> wants it.",
            "Wren wants it.",
        ),
        (
            "a form the thing states of its name",
            "Three <ref>bone.item.json, many</ref> a day.",
            "Three bones a day.",
        ),
        (
            "a thing that takes its name and forms from the one it is based on",
            "<ref>splinter.item.json</ref> of <ref>splinter.item.json, many</ref>",
            "Bone of bones",
        ),
        (
            "a row of the rules",
            "<ref>rules.json/damage_types/venom</ref> on the edge.",
            "Venom on the edge.",
        ),
        (
            "a bundle",
            "Nobody in <ref>start.area</ref> knows.",
            "Nobody in Greywater knows.",
        ),
        (
            "a place in one",
            "East of <ref>start.area/Stillquay</ref>.",
            "East of Stillquay.",
        ),
        (
            "a thing whose own name refers to another",
            "It hangs beside <ref>rod.item.json</ref>.",
            "It hangs beside Wren's Rod.",
        ),
    ];
    for (case, text, read) in cases {
        let content = noted(text).try_load();
        let content = content.unwrap_or_else(|report| panic!("{case}: {report}"));
        assert_eq!(reads(&content), read, "{case}");
    }
}

#[test]
fn a_reference_to_nothing_players_read_the_name_of_is_refused_where_it_stands() {
    let refused = |text: &str| -> Option<LoadReport> { noted(text).try_load().err() };
    let cases = [
        (
            "a thing there isn't",
            "<ref>wrenn.npc.json</ref>",
            "missing file",
            "\"wren.npc.json\"",
        ),
        (
            "a row there isn't",
            "<ref>rules.json/damage_types/venim</ref>",
            "reference in a text",
            "\"rules.json/damage_types/venom\"",
        ),
        (
            "a thing of no kind there is",
            "<ref>wren.monster.json</ref>",
            "reference in a text",
            "the path of a content file",
        ),
        (
            "a thing that has no name",
            "<ref>drop.prop</ref>",
            "reference in a text",
            "a name players read",
        ),
        (
            "a kind players read no name of",
            "<ref>start.weather.json</ref>",
            "reference in a text",
            "a name players read",
        ),
        (
            "a form the thing doesn't state",
            "<ref>bone.item.json, few</ref>",
            "reference in a text",
            "many",
        ),
        (
            "a place there isn't",
            "<ref>start.area/Pearlmere</ref>",
            "reference in a text",
            "a place in it",
        ),
        (
            "a place players don't read the name of",
            "<ref>start.area/cellar</ref>",
            "reference in a text",
            "a place in it",
        ),
        (
            "one that isn't whole",
            "<ref>wren.npc.json",
            "wrong type",
            "the path of a thing",
        ),
        (
            "one that names nothing",
            "<ref></ref>",
            "wrong type",
            "the path of a thing",
        ),
    ];
    for (case, text, rule, said) in cases {
        let report = refused(text).unwrap_or_else(|| panic!("{case}: {text} loads"));
        let told = report.to_string();
        let at_the_text = (report.errors.iter())
            .any(|error| error.file == path("item", "note") && error.problem.rule == rule);
        assert!(
            at_the_text && told.contains(said) && told.contains("/flavour"),
            "{case}: {told}"
        );
    }

    let looped = noted("").edit("npc", "wren", |wren| {
        wren["name"] = json!("Keeper of <ref>rod.item.json</ref>");
    });
    let told = looped.try_load().err().expect("refused").to_string();
    assert!(
        told.contains("another thing"),
        "a name made of itself: {told}"
    );
}

#[test]
fn a_text_reads_anew_once_what_it_refers_to_is_called_otherwise() {
    let before = noted("It hangs beside <ref>rod.item.json</ref>.");
    let after = noted("It hangs beside <ref>rod.item.json</ref>.")
        .edit("npc", "wren", |wren| wren["name"] = json!("Magpie"));

    let content = after.try_load_after(&before);
    let content = content.unwrap_or_else(|report| panic!("{report}"));

    assert_eq!(reads(&content), "It hangs beside Magpie's Rod.");
}
