use engine::core::content::{ErrorPlace, RULES_FILE};
use engine::systems::item::rarity::RARITY_ICON_SIZE;
use serde_json::json;
use testkit::png;

use crate::support::game;

#[test]
fn a_rarity_holds_an_icon_the_size_it_is_drawn_and_marks_the_minimap_with_it() {
    let (width, height) = RARITY_ICON_SIZE;
    let cases = [
        (
            "icon",
            "wrong size",
            json!({ "icon": "rarities/large.png" }),
        ),
        (
            "on_minimap",
            "mark without an icon",
            json!({ "on_minimap": true }),
        ),
    ];
    for (field, rule, fields) in cases {
        let report = game()
            .asset("rarities/large.png", png(width * 2, height * 2))
            .resource("ore", 5)
            .rarity("fine", fields)
            .try_load()
            .err()
            .expect("refused");
        let place = format!("/rarities/1/{field}");
        let found = report.errors.iter().any(|error| {
            error.file == RULES_FILE
                && error.problem.rule == rule
                && matches!(&error.at, ErrorPlace::Json { pointer, .. } if *pointer == place)
        });
        assert!(found, "{field} {rule}\n{report}");
    }

    game()
        .asset("rarities/gem.png", png(width, height))
        .resource("ore", 5)
        .rarity("fine", json!({ "icon": "rarities/gem.png" }))
        .load();
}
