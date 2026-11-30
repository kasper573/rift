use engine::systems::area::character_select;
use serde_json::{Value, json};
use testkit::{Game, Map, path};

use crate::support::game;

#[test]
fn the_character_select_scene_holds_its_places_and_overlook_alone_and_is_no_place_to_be() {
    let place = || json!({ "type": "character_place", "at": { "x": 2.0, "y": 2.0 } });
    let overlook = || {
        json!({
            "type": "overlook",
            "eye": { "x": 2.0, "y": 6.0 }, "eye_height": 2.0,
            "target": { "x": 2.0, "y": 2.0 }, "target_height": 1.0,
            "fov": 40.0,
        })
    };
    let cases: [(&str, Game, &[&str]); 6] = [
        (
            "a scene of places and an overlook",
            select(game(), json!([place(), place(), overlook()])),
            &[],
        ),
        (
            "a place in an area players play in",
            select(game(), json!([place(), overlook()])).area(
                "field",
                &Map::open(8, 8),
                json!([place()]),
            ),
            &["not the character select scene"],
        ),
        (
            "a scene with no place",
            select(game(), json!([overlook()])),
            &["no character place"],
        ),
        (
            "a scene with no overlook",
            select(game(), json!([place()])),
            &["no overlook"],
        ),
        (
            "a scene with two overlooks",
            select(game(), json!([place(), overlook(), overlook()])),
            &["second overlook"],
        ),
        (
            "a game that starts its players in the scene",
            select(game(), json!([place(), overlook()])).edit_settings(|settings| {
                settings["initial_spawn"] = json!({
                    "area": path("area", "character_select"), "x": 2.0, "y": 2.0,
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

fn select(game: Game, scene: Value) -> Game {
    game.area("character_select", &Map::open(8, 8), scene)
}
