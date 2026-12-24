use engine::core::content::fields_file;
use engine::systems::actor::appearance::BodySize;
use engine::systems::actor::skeleton::PieceKey;
use engine::systems::actor::{BodyDef, Pieces};
use engine::systems::class::ClassDef;
use engine::systems::item::ItemDef;
use engine::systems::player::snapshot::CharacterSnapshot;
use serde_json::{Value, json};
use testkit::{Declared, Game, path};

use crate::support::game;

#[test]
fn a_new_character_starts_in_its_classs_look_wearing_its_starting_items() {
    let content = dressing(game())
        .edit("body", "hero", |hero| {
            hero["players_choose"] = json!([
                { "clothes": "head" },
                { "size": { "from": 0.8, "to": 1.2 } },
            ])
        })
        .edit("class", "hero", |hero| {
            hero["starting_items"] = json!([path("item", "mail"), path("item", "helm")]);
            hero["look"] = json!({ "body": path("body", "hero"), "wears": ["cap"], "size": 1.2 });
        })
        .load();
    let hero = content.declared::<ClassDef>("hero").expect("declared");
    let made = CharacterSnapshot::of_class(&content, "Wynn", hero);
    let look = made.appearance.look(&content);
    let body = content.declared::<BodyDef>("hero");
    let cap =
        content
            .built::<Pieces>()
            .of(&content, body.expect("declared"), &PieceKey::new("cap"));
    assert_eq!(
        (Some(look.body), look.pieces, look.size),
        (body, vec![cap.expect("a cap")], BodySize(1.2))
    );
    let items = ["mail", "helm"].map(|item| content.declared::<ItemDef>(item).expect("declared"));
    assert_eq!(made.equipped.iter().copied().collect::<Vec<_>>(), items);
}

#[test]
fn a_class_starts_a_character_only_in_items_it_can_be_seen_wearing() {
    let cases = [
        (
            "an item that isn't equipment",
            "hero",
            &["potion"][..],
            "not equipment",
        ),
        (
            "two items in one slot",
            "hero",
            &["mail", "vest"][..],
            "slot twice",
        ),
        (
            "an item with no look on the body",
            "hero",
            &["ring"][..],
            "no worn look",
        ),
        (
            "an item for a slot the body lacks",
            "squire",
            &["helm"][..],
            "no such slot",
        ),
        ("two tools", "hero", &["axe", "rod"][..], "slot twice"),
        (
            "a shield beside what takes both hands",
            "hero",
            &["greatsword", "shield"][..],
            "hands full",
        ),
        (
            "two items for the one main hand",
            "hero",
            &["sword", "sabre"][..],
            "hands full",
        ),
    ];
    for (case, body, items, rule) in cases {
        let items: Vec<String> = items.iter().map(|item| path("item", item)).collect();
        let report = dressing(game())
            .edit("class", "hero", |hero| {
                hero["look"] = json!({ "body": path("body", body) });
                hero["starting_items"] = json!(items);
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

/// Slots for the chest and the head on the hero's body, the chest's alone on the squire's, based on
/// it, and items: a mail and a vest for the chest and a helm for the head, each with a look on them,
/// a ring worn on the chest with no look there, a greatsword for both hands, a sword and a sabre for
/// the main hand, a shield for the off hand, two tools, and a potion.
fn dressing(game: Game) -> Game {
    let game = game
        .slots("hero", &["chest", "head"])
        .row(
            "body",
            "squire",
            json!({ "based_on": path("body", "hero"), "slots": ["chest"] }),
        )
        .clothes("hero", "torso", &["mail"])
        .clothes("hero", "head", &["helm", "cap"]);
    let worn = |slot: &str, piece: Option<&str>| {
        let look = |piece| json!({ "body": path("body", "hero"), "wears": [piece] });
        let looks: Vec<Value> = piece.map(look).into_iter().collect();
        json!({ "category": slot, "looks": looks })
    };
    let held = |stance: Option<&str>| match stance {
        Some(stance) => json!({ "category": "blade", "stance": path("stances", stance) }),
        None => json!({ "category": "blade" }),
    };
    game.worn("mail", worn("chest", Some("mail")))
        .worn("vest", worn("chest", Some("mail")))
        .worn("helm", worn("head", Some("helm")))
        .worn("ring", worn("chest", None))
        .stance("two_handed", "both_hands")
        .stance("off_handed", "off_hand")
        .equipment_category("blade")
        .item("greatsword", held(Some("two_handed")))
        .item("shield", held(Some("off_handed")))
        .item("sword", held(None))
        .item("sabre", held(None))
        .plays("hero", json!({ "dig": "attack" }))
        .row("work", "dig", json!({ "move": "dig" }))
        .tool("axe", json!({ "category": "dig" }))
        .tool("rod", json!({ "category": "dig" }))
        .item("potion", json!({ "category": "material" }))
}
