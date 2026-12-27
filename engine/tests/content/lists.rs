use std::sync::Arc;

use engine::core::content::{
    Content, ContentScope, FolderReader, LoadPurpose, MadeBefore, fields_file, load_making,
    version, with_content,
};
use engine::systems::memory::{MemoryDef, MemoryId, MemoryListDef};
use engine::systems::npc::NpcDef;
use serde_json::{Value, json};
use testkit::{Game, chain, path, told};

use crate::support::game;

/// A game that keeps a memory of the miller and one of the mill apart, and a guard who sets
/// both.
fn two_lists() -> Game {
    let miller = json!([{ "word": "bribed", "name": "Bribed the miller" }]);
    let mill = json!([{ "word": "visits", "name": "Visits to the mill", "holds": "integer" }]);
    let steps = json!([
        { "remember": { "memory": "bribed", "who": told("player") } },
        { "remember": { "memory": "visits", "value": 0, "who": told("player") } },
    ]);
    game()
        .row("memory_list", "miller", kept("The miller", miller))
        .row("memory_list", "mill", kept("The mill", mill))
        .npc(
            "guard",
            10.0,
            json!({ "script": chain(json!({ "when_talked_to": { "reach": 2.0 } }), steps) }),
        )
}

fn kept(name: &str, memories: Value) -> Value {
    json!({ "name": name, "memories": memories })
}

fn list(name: &str) -> String {
    path("memory_list", name)
}

/// What every file that names a memory, and every save, knows of it: which it is, never where it is
/// kept.
#[test]
fn a_memory_is_the_same_whichever_list_keeps_it() {
    let bribed = json!({ "word": "bribed", "name": "Bribed the miller", "id": "old/bribe" });
    let visits = json!({ "word": "visits", "name": "Visits to the mill", "holds": "integer" });
    let together = two_lists()
        .row("memory_list", "miller", kept("The miller", json!([])))
        .row(
            "memory_list",
            "mill",
            kept("The mill", json!([visits, bribed.clone()])),
        );
    let apart = two_lists().row("memory_list", "miller", kept("The miller", json!([bribed])));

    let [apart, together] = [apart.load(), together.load()];
    for content in [&apart, &together] {
        assert_eq!(content.ids::<MemoryDef>().count(), 2);
        let bribed = content.by_path::<MemoryDef>("bribed").expect("by its word");
        assert_eq!(bribed.get(content).name, "Bribed the miller");
        assert_eq!(saved(content, bribed), json!("old/bribe"));
    }
    let words = |content: &Content| -> Vec<String> {
        let ids = content.ids::<MemoryDef>();
        ids.map(|id| id.path(content).to_owned()).collect()
    };
    assert_eq!(words(&apart), words(&together), "in one order too");
}

/// `memory` as a save names it.
fn saved(content: &Content, memory: MemoryId) -> Value {
    let scope = ContentScope::saves(content);
    let (named, _) = with_content(scope, || serde_json::to_value(memory));
    named.expect("a memory writes")
}

#[test]
fn a_list_is_refused_where_what_its_rows_go_by_is_not_theirs_alone() {
    let row = |word: &str| json!({ "word": word, "name": "Again" });
    let known_as = |word: &str| json!({ "word": word, "name": "Again", "id": "bribed" });
    for (case, rows, at, rule) in [
        (
            "the word of a memory of another list",
            json!([row("bribed")]),
            "/memories/0/word",
            "word twice",
        ),
        (
            "one word twice in the list",
            json!([row("visits"), row("visits")]),
            "/memories/1/word",
            "word twice",
        ),
        (
            "what saves know a memory of another list by",
            json!([known_as("visits")]),
            "/memories/0/id",
            "identity",
        ),
        (
            "no word a file could name",
            json!([row("visits"), row("Not a word")]),
            "/memories/1/word",
            "not a word",
        ),
        (
            "a field no memory has",
            json!([{ "word": "visits", "name": "Visits", "colour": "red" }]),
            "/memories/0/colour",
            "unknown field",
        ),
    ] {
        let game = two_lists().row("memory_list", "the_mill", kept("The mill", rows));
        let game = game.row("memory_list", "mill", kept("Nothing", json!([])));
        let Err(report) = game.try_load() else {
            panic!("{case}: loads");
        };
        let found = report.errors.iter().any(|error| {
            error.file == fields_file(&list("the_mill"))
                && error.at.pointer() == at
                && error.problem.rule == rule
        });
        assert!(found, "{case}: wanted {rule} at {at}\n{report}");
    }
}

#[test]
fn memories_are_kept_in_lists_alone() {
    let memory = json!({ "word": "bribed", "name": "Bribed" });
    let rules = json!({ "memories": [memory.clone()] }).to_string();
    for (case, file, text) in [
        ("in the rules", "rules.json", rules),
        (
            "in a file of its own",
            "bribed.memories.json",
            memory.to_string(),
        ),
    ] {
        let game = game().asset(file, text.into_bytes());
        let Err(report) = game.try_load() else {
            panic!("{case}: loads");
        };
        let told = report.errors.iter().any(|error| error.file == file);
        assert!(told, "{case}: {report}");
    }
}

/// A list still being made is no reason not to work on the game: what lacks a value waits to be
/// filled in, and what names it stands meanwhile without it.
#[test]
fn a_game_is_worked_on_around_a_list_that_lacks_something() {
    let nameless = json!([{ "word": "bribed" }, { "word": "seen", "name": "Seen" }]);
    let game = two_lists().row("memory_list", "miller", kept("The miller", nameless));
    let made = load_making(
        game.registry(),
        Arc::new(game.folder()),
        version::build(),
        "the game did not load",
        LoadPurpose::Check,
        MadeBefore::default(),
        |_| None,
    )
    .unwrap_or_else(|report| panic!("{report}"));
    let gaps: Vec<(&str, &str)> = made
        .gaps()
        .iter()
        .map(|gap| (gap.file.as_str(), gap.at.pointer()))
        .collect();
    assert_eq!(gaps, [(list("miller").as_str(), "/memories/0/name")]);
    assert!(
        made.by_path::<MemoryDef>("visits").is_some(),
        "the other list is whole"
    );
    assert!(made.by_path::<NpcDef>(&path("npc", "guard")).is_some());
}

/// The editor's way into the files: a list reads and writes whole, and a memory reads by its word
/// from whichever list has it.
#[test]
fn a_list_is_read_and_written_with_its_rows() {
    let game = two_lists();
    let reader = FolderReader::new(game.registry(), Arc::new(game.folder()));
    let mill = reader.read::<MemoryListDef>(&list("mill")).expect("reads");
    let visits = reader.read::<MemoryDef>("visits").expect("by its word");
    assert_eq!(mill.memories.len(), 1);
    assert_eq!(visits.name, mill.memories[0].name);
    let written = reader.to_json(&mill).expect("writes");
    let expected = json!([{ "word": "visits", "name": "Visits to the mill", "holds": "integer" }]);
    assert_eq!(written, kept("The mill", expected));
}
