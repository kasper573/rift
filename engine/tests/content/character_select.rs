use engine::systems::area::character_select;
use serde_json::{Value, json};
use testkit::{CHARACTER_SELECT_AREA, Game, Map, path};

use crate::support::game;

#[test]
fn the_character_select_scene_alone_has_an_overlook_with_slots_and_is_no_place_to_be() {
    let cases: [(&str, Game, &[&str]); 5] = [
        ("an overlook with slots", select(game(), overlook(2)), &[]),
        (
            "an overlook in an area players play in",
            select(game(), overlook(1))
                .area("field", &Map::open(8, 8), json!([]))
                .edit("area", "field", |field| field["overlook"] = overlook(1)),
            &["not the character select scene"],
        ),
        (
            "an overlook with no slot",
            select(game(), overlook(0)),
            &["no character slot"],
        ),
        (
            "a scene with no overlook",
            select(game(), json!(null)),
            &["no overlook"],
        ),
        (
            "a game that starts its players in the scene",
            select(game(), overlook(1)).edit_settings(|settings| {
                settings["start"] = json!({
                    "area": path("area", CHARACTER_SELECT_AREA), "x": 2.0, "y": 2.0,
                })
            }),
            &["not a world"],
        ),
    ];
    for (case, game, rules) in cases {
        match game.try_load() {
            Ok(content) => {
                assert!(rules.is_empty(), "{case}: refused");
                assert_eq!(character_select::places(&content).len(), 2, "{case}");
                assert!(character_select::overlook(&content).is_some(), "{case}");
            }
            Err(report) => {
                let found: Vec<&str> = report.errors.iter().map(|e| e.problem.rule).collect();
                assert_eq!(found, rules, "{case}: {report}");
            }
        }
    }
}

/// A camera that looks on at so many slots.
fn overlook(slots: usize) -> Value {
    json!({
        "eye": { "x": 2.0, "y": 6.0 }, "eye_height": 2.0,
        "target": { "x": 2.0, "y": 2.0 }, "target_height": 1.0,
        "fov": 40.0,
        "slots": vec![json!({ "at": { "x": 2.0, "y": 2.0 } }); slots],
    })
}

fn select(game: Game, overlook: Value) -> Game {
    game.area(CHARACTER_SELECT_AREA, &Map::open(8, 8), json!([]))
        .edit("area", CHARACTER_SELECT_AREA, |area| {
            area["overlook"] = overlook
        })
}
