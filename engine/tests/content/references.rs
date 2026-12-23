use std::sync::Arc;

use engine::core::content::id::LeafKind;
use engine::core::content::{FolderReader, fields_file};
use engine::systems::registry;
use serde_json::json;

use testkit::path;

use crate::support::game;

/// What reads `game`'s files, and the text of its file at `file`.
#[test]
fn a_reference_is_placed_where_it_is_read_even_in_what_a_copy_says_of_its_own() {
    {
        let game = game().npc("wren", 10.0, json!([]));
        let file = fields_file(&path("npc", "wren"));
        let (reader, text) = read_with_text(game, &file);

        let references = registry().references(&reader, &file, &text);

        let models: Vec<&str> = references
            .iter()
            .filter(|reference| reference.kind == LeafKind::Row("model"))
            .map(|reference| reference.pointer.as_str())
            .collect();
        assert_eq!(models, ["/appearance/model"]);
    }
    {
        let game = || {
            game()
            .prop("rock", json!([]))
            .group(
                "cairn",
                json!([{ "type": "thing", "name": "top", "prop": path("prop", "rock"), "at": { "x": 0.0, "y": 0.0 } }]),
            )
            .edit_scene("start", |scene| {
                *scene = json!([{
                    "type": "group", "based_on": path("group", "cairn"), "at": { "x": 2.0, "y": 2.0 },
                    "own": { "top": { "prop": path("prop", "rock") } },
                }]);
            })
        };
        let of = |file: &str, table: &'static str| -> Vec<(String, String)> {
            let (reader, text) = read_with_text(game(), file);
            let references = registry().references(&reader, file, &text);
            references
                .into_iter()
                .filter(|reference| reference.kind == LeafKind::Row(table))
                .map(|reference| (reference.value, reference.pointer))
                .collect()
        };
        let said = |value: &str, pointer: &str| [(value.to_owned(), pointer.to_owned())];
        let scene = "start.area/scene.json";
        assert_eq!(
            of("cairn.group.json", "prop"),
            said("rock.prop", "/children/0/prop")
        );
        assert_eq!(of(scene, "group"), said("cairn.group.json", "/0/based_on"));
        assert_eq!(of(scene, "prop"), said("rock.prop", "/0/own/top/prop"));
    }
}

/// A file names what it says itself: what it takes from another file is named there, and only
/// there.
#[test]
fn a_reference_is_told_once_at_the_file_that_says_it() {
    let (wolf, dire) = (path("npc", "wolf"), path("npc", "dire_wolf"));
    let area = fields_file(&path("area", "start"));
    let default = "starter/default.area.json";
    let named = |file: &str, dire_wolf: serde_json::Value| -> Vec<(String, String)> {
        let game = game()
            .npc("wolf", 10.0, json!([]))
            .row("npc", "dire_wolf", dire_wolf)
            .edit("area", "start", |start| {
                start.as_object_mut().expect("fields").remove("weather");
            });
        let (reader, text) = read_with_text(game, file);
        registry()
            .references(&reader, file, &text)
            .into_iter()
            .map(|reference| (reference.pointer, reference.value))
            .collect()
    };
    let of = |pointer: &str, value: &str| (pointer.to_owned(), value.to_owned());

    let based = json!({ "based_on": wolf, "name": "Dire wolf" });
    assert_eq!(named(&dire, based.clone()), [of("/based_on", &wolf)]);
    assert!(named(&wolf, based.clone()).contains(&of("/appearance/model", &path("model", "wolf"))));
    let weather = of("/weather", &path("weather", "start"));
    assert!(!named(&area, based.clone()).contains(&weather));
    assert!(named(default, based).contains(&weather));

    let astray = json!({
        "based_on": "gone.npc.json", "name": "Dire wolf",
        "appearance": { "model": path("model", "wolf") },
    });
    assert_eq!(
        named(&dire, astray),
        [
            of("/based_on", "gone.npc.json"),
            of("/appearance/model", &path("model", "wolf"))
        ],
        "one based on nothing the folder holds still names what it says"
    );
}

fn read_with_text(game: testkit::Game, file: &str) -> (FolderReader, String) {
    let folder = game.folder();
    let text = String::from_utf8(folder.files[file].to_vec()).expect("a text file");
    (FolderReader::new(registry(), Arc::new(folder)), text)
}
