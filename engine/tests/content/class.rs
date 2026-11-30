use engine::core::content::fields_file;
use engine::systems::actor::preset::ModelPresetDef;
use engine::systems::class::ClassDef;
use engine::systems::item::ItemDef;
use engine::systems::player::snapshot::CharacterSnapshot;
use serde_json::{Value, json};
use testkit::{BODY, Declared, GEAR, Game, path};

use crate::support::game;

#[test]
fn a_new_character_starts_in_its_classs_preset_wearing_its_starting_items() {
    let content = dressing(game())
        .edit("class", "hero", |hero| {
            hero["starting_items"] = json!([path("item", "mail"), path("item", "helm")])
        })
        .load();
    let hero = content.declared::<ClassDef>("hero").expect("declared");
    let preset = content
        .declared::<ModelPresetDef>("hero")
        .expect("declared");
    let made = CharacterSnapshot::of_class(&content, "Wynn", hero);
    assert_eq!(made.appearance.resolve(&content), &preset.get(&content).0);
    let items = ["mail", "helm"].map(|item| content.declared::<ItemDef>(item).expect("declared"));
    assert_eq!(made.equipped.iter().copied().collect::<Vec<_>>(), items);
}

#[test]
fn a_class_starts_a_character_only_in_items_it_can_be_seen_wearing() {
    let cases = [
        (
            "an item that isn't equipment",
            &["potion"][..],
            "not equipment",
        ),
        ("two items in one slot", &["mail", "vest"][..], "slot twice"),
        (
            "an item with no look on the body",
            &["ring"][..],
            "no worn look",
        ),
    ];
    for (case, items, rule) in cases {
        let items: Vec<String> = items.iter().map(|item| path("item", item)).collect();
        let report = dressing(game())
            .edit("class", "hero", |hero| {
                hero["starting_items"] = json!(items)
            })
            .try_load()
            .err()
            .unwrap_or_else(|| panic!("{case}: refused"));
        let file = fields_file(&path("class", "hero"));
        let rules: Vec<&str> = report
            .errors
            .iter()
            .filter(|error| error.file == file)
            .map(|error| error.problem.rule)
            .collect();
        assert_eq!(rules, [rule], "{case}");
    }
}

/// Slots for the chest and the head on the hero's skeleton, and items: a mail and a vest for the
/// chest and a helm for the head, each with a look on it, a ring worn on the chest with no look
/// there, and a potion.
fn dressing(game: Game) -> Game {
    let game = game
        .slots(BODY, &["chest", "head"])
        .model_part("mail", BODY)
        .model_part("helm", BODY);
    let worn = |slot: &str, parts: Value| {
        let looks = match parts {
            Value::Null => json!([]),
            parts => json!([{ "skeleton": path("skeleton", BODY), "parts": parts }]),
        };
        json!({ "kind": {
            "type": "equipment", "category": path("equipment_category", GEAR),
            "wear": "worn", "slot": slot, "looks": looks,
        } })
    };
    game.equipment("mail", worn("chest", json!([path("model_part", "mail")])))
        .equipment("vest", worn("chest", json!([path("model_part", "mail")])))
        .equipment("helm", worn("head", json!([path("model_part", "helm")])))
        .equipment("ring", worn("chest", Value::Null))
        .item("potion", json!({ "kind": { "type": "resource" } }))
}
