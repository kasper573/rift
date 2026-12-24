use engine::core::content::ErrorPlace;
use engine::systems::item::rarity::RARITY_ICON_SIZE;
use serde_json::{Value, json};
use testkit::{path, png};

use crate::support::game;

#[test]
fn a_card_style_picks_looks_it_can_paint_within_what_a_card_has_room_for() {
    let lacking = "look without what it paints with";
    let cases = [
        (
            "/crest",
            lacking,
            json!({ "crest": { "type": "icon", "size": 18.0 } }),
        ),
        ("/label_line", lacking, json!({ "label_line": "seal" })),
        ("/name_icon", lacking, json!({ "name_icon": true })),
        ("/dividers", lacking, json!({ "dividers": "ornament" })),
        (
            "/border/gap",
            "out of range",
            json!({ "border": { "type": "double", "width": 3.0, "gap": 6.0 } }),
        ),
        (
            "/corners/size",
            "out of range",
            json!({ "corners": { "type": "cut", "size": 40.0 } }),
        ),
        (
            "/paper/strength",
            "out of range",
            json!({ "paper": { "type": "tinted", "strength": 1.5 } }),
        ),
        (
            "/material/gloss",
            "out of range",
            json!({ "material": { "type": "lacquer", "gloss": 2.0 } }),
        ),
    ];
    let quest = |finish: Value| {
        game()
            .quest(
                "errand",
                json!({
                    "name": "Errand",
                    "category": "Errands",
                    "blurb": "Go.",
                    "goals": [{ "task": { "task": "go", "label": "Go" } }],
                }),
            )
            .edit("quest", "errand", |quest| quest["finish"] = finish)
    };
    for (field, rule, finish) in cases {
        for (game, file, at) in [
            (
                quest(finish.clone()),
                path("quest", "errand"),
                format!("/finish{field}"),
            ),
            (
                quest(json!({ "based_on": "shared" })).card_style("shared", finish.clone()),
                path("quest", "errand"),
                format!("/finish{field}"),
            ),
        ] {
            let report = game.try_load().err().expect("refused");
            let found = report.errors.iter().any(|error| {
                error.file == file
                    && error.problem.rule == rule
                    && matches!(&error.at, ErrorPlace::Json { pointer, .. } if *pointer == at)
            });
            assert!(found, "{file} {at} {rule}\n{report}");
        }
    }

    let based = game()
        .card_style("shared", json!({ "based_on": "other" }))
        .card_style("other", json!({}))
        .try_load()
        .err()
        .expect("refused");
    assert!(
        based
            .to_string()
            .contains("a card style is based on nothing"),
        "{based}"
    );

    let ornate = json!({
        "border": { "type": "patterned", "image": "cards/weave.png", "width": 6.0 },
        "corners": { "type": "notched", "size": 4.0 },
        "crest": { "type": "banner" },
        "name_band": { "type": "ribbon", "overhang": 6.0 },
        "label_line": "strip",
        "art_margin": 6.0,
        "material": { "type": "foil", "pattern": "cards/weave.png", "strength": 0.6 },
        "paper": { "type": "watermarked", "strength": 0.2 },
        "dividers": "ornament",
        "glow": 12.0,
    });
    let pictures = || {
        game()
            .asset(
                "cards/star.png",
                png(RARITY_ICON_SIZE.0, RARITY_ICON_SIZE.1),
            )
            .asset("cards/weave.png", png(8, 8))
            .resource("ore", 5)
    };
    let (own, shared) = (
        pictures().rarity("fine", json!({ "icon": "cards/star.png", "card": ornate })),
        pictures()
            .card_style("ornate", ornate.clone())
            .rarity(
                "fine",
                json!({ "icon": "cards/star.png", "card": { "based_on": "ornate", "label": "Gilded" } }),
            ),
    );
    for game in [own, shared] {
        if let Err(report) = game.try_load() {
            panic!("the rarity brings the icon and the name its looks paint with:\n{report}");
        }
    }
}

#[test]
fn a_game_turns_its_cards_no_further_than_keeps_a_close_button_under_the_pointer() {
    let turned = |tilt: f32, eye: f32| {
        game()
            .edit_settings(|settings| {
                settings["cards"]["tilt"] = json!(tilt);
                settings["cards"]["eye"] = json!(eye);
            })
            .try_load()
    };

    assert!(turned(4.0, 1.5).is_ok());
    for (tilt, eye) in [(9.0, 1.5), (4.0, 0.4)] {
        let report = turned(tilt, eye).err().expect("refused");
        let found = report.errors.iter().any(|error| {
            error.problem.rule == "tilt too steep"
                && matches!(&error.at, ErrorPlace::Json { pointer, .. } if pointer == "/cards/tilt")
        });
        assert!(found, "{tilt} degrees seen from {eye}\n{report}");
    }
}
