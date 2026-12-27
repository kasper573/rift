use std::collections::BTreeSet;
use std::sync::Arc;

use engine::core::content::{
    Content, ContentId, ContentScope, FolderReader, SchemaMark, with_content, write_into,
};
use engine::core::content::{ErrorPlace, FileWriter};
use engine::systems::area::prop::PropDef;
use engine::systems::item::{ItemDef, ItemId};
use engine::systems::player::snapshot::CharacterSnapshot;
use schemars::JsonSchema;
use serde_json::{Value, json};
use testkit::{Game, path};

use crate::support::game;

fn items(names: &[&str]) -> Game {
    names
        .iter()
        .fold(game(), |game, name| game.item(name, plain()))
}

fn plain() -> Value {
    json!({ "category": "material" })
}

fn known_as(game: Game, item: &str, identity: &str) -> Game {
    game.edit("item", item, |row| row["id"] = json!(identity))
}

fn reader(game: &Game) -> FolderReader {
    FolderReader::new(game.registry(), Arc::new(game.folder()))
}

#[test]
fn no_two_files_go_by_one_identity() {
    for (what, game, expected) in [
        (
            "two that state the same",
            known_as(
                known_as(items(&["blade", "sword"]), "blade", "dirk.item.json"),
                "sword",
                "dirk.item.json",
            ),
            [
                r#"blade.item.json /id identity: "dirk.item.json" is also sword.item.json, where there must be one thing with it"#,
                r#"sword.item.json /id identity: "dirk.item.json" is also blade.item.json, where there must be one thing with it"#,
            ],
        ),
        (
            "one that states where another was made",
            known_as(items(&["blade", "sword"]), "blade", "sword.item.json"),
            [
                r#"blade.item.json /id identity: "sword.item.json" is also sword.item.json, where there must be one thing with it"#,
                r#"sword.item.json  identity: "sword.item.json" is also blade.item.json, where there must be one thing with it"#,
            ],
        ),
        (
            "two made where another was",
            known_as(
                known_as(items(&["blade", "sword"]), "blade", "dirk.item.json#2"),
                "sword",
                "dirk.item.json#2",
            ),
            [
                r#"blade.item.json /id identity: "dirk.item.json#2" is also sword.item.json, where there must be one thing with it"#,
                r#"sword.item.json /id identity: "dirk.item.json#2" is also blade.item.json, where there must be one thing with it"#,
            ],
        ),
    ] {
        let edited = reader(&game).check(&[path("item", "blade")]).errors.len();
        let report = game
            .try_load()
            .err()
            .unwrap_or_else(|| panic!("{what} loads"));
        let mut found: Vec<String> = report
            .errors
            .iter()
            .map(|error| {
                let pointer = match &error.at {
                    ErrorPlace::Json { pointer, .. } => pointer.as_str(),
                    _ => "",
                };
                format!("{} {pointer} {}", error.file, error.problem)
            })
            .collect();
        found.sort();
        assert_eq!(found, expected, "{what}");
        assert_eq!(edited, 1, "{what}: a check of one of them finds it too");
    }
}

#[test]
fn a_file_that_moves_keeps_its_id_and_its_place_among_the_others() {
    let before = items(&["apple", "medal", "zinc"]).load();
    let after = items(&["apple", "medal", "zinc"])
        .rename("item", "apple", "yew")
        .load();
    let held = |content: &Content| -> Vec<(ItemId, String)> {
        content
            .table::<ItemDef>()
            .iter()
            .map(|(id, _)| (id, id.identity(content).to_owned()))
            .collect()
    };
    assert_eq!(held(&before), held(&after));
    let apple = before
        .by_path::<ItemDef>(&path("item", "apple"))
        .expect("an apple");
    assert_eq!(apple.path(&after), path("item", "yew"));
    assert_eq!(after.by_path::<ItemDef>(&path("item", "yew")), Some(apple));
    assert_eq!(after.by_path::<ItemDef>(&path("item", "apple")), None);
}

#[test]
fn a_file_states_its_identity_only_away_from_where_it_was_made_and_the_game_writes_it_back() {
    let game = items(&["apple"]).rename("item", "apple", "yew");
    let content = known_as(items(&["yew"]), "yew", &path("item", "apple")).load();
    let mut writer = FileWriter::in_memory();
    write_into(game.registry(), &content, &mut writer).expect("the game is written");
    let written: Value = serde_json::from_slice(&writer.into_files()[&path("item", "yew")])
        .expect("an item is json");
    assert_eq!(written["id"], json!(path("item", "apple")));

    let still = known_as(items(&["yew"]), "yew", &path("item", "yew")).load();
    let mut writer = FileWriter::in_memory();
    write_into(game.registry(), &still, &mut writer).expect("the game is written");
    let written: Value = serde_json::from_slice(&writer.into_files()[&path("item", "yew")])
        .expect("an item is json");
    assert_eq!(
        written.get("id"),
        None,
        "one where it was made states nothing"
    );

    let refused = |game: Game| -> Vec<String> {
        let report = game.try_load().err().expect("refused");
        report
            .errors
            .iter()
            .map(|error| format!("{} {:?}", error.file, error.at.pointer()))
            .collect()
    };
    assert_eq!(
        refused(items(&["yew"]).edit("item", "yew", |row| row["id"] = json!(5))),
        [r#"yew.item.json "/id""#]
    );
}

#[test]
fn a_reader_and_a_load_follow_an_identity_edited_in_place() {
    let before = items(&["apple", "medal"]);
    let after = known_as(items(&["apple", "medal"]), "apple", "zinc.item.json");
    let apple = path("item", "apple");
    let changed = [apple.clone()];
    let first = reader(&before);
    let reread = first.rereading(Arc::new(after.folder()), &changed);
    let anew = reader(&after);
    let listed = first.listed_again(Arc::new(after.folder()), &changed);
    let id = |reader: &FolderReader| reader.id_of::<ItemDef>(&apple).expect("the apple");
    for (how, reader) in [("reread", &reread), ("listed again", &listed)] {
        let known_as = reader.scope().identity_at(&apple);
        assert_eq!(known_as, Some("zinc.item.json"), "{how}");
        assert_eq!(known_as, anew.scope().identity_at(&apple), "{how}");
        assert_eq!(id(reader), id(&first), "{how}: its id stays its own");
    }

    let naming = |game: Game| {
        game.memory("tried", "never").item("chest", plain()).quest(
            "errand",
            json!({
                "name": "An errand",
                "category": "Errands",
                "blurb": "Bring a medal.",
                "goals": [{ "bring": { "item": path("item", "medal"), "count": 1, "takes": false } }],
                "hand_over": "Done.",
            }),
        )
    };
    let text = |content: &Content| {
        let mut writer = FileWriter::in_memory();
        write_into(after.registry(), content, &mut writer).expect("written");
        writer.into_files().remove("errand.quest.json")
    };
    let whole = naming(known_as(
        items(&["apple", "medal"]),
        "apple",
        "zinc.item.json",
    ))
    .try_load_after(&naming(items(&["apple", "medal"])))
    .unwrap_or_else(|report| panic!("{report}"));
    let alone = naming(items(&["apple", "medal"])).load();
    assert_eq!(
        text(&whole),
        text(&alone),
        "a file read before the ids moved still names what it named"
    );
}

#[test]
fn content_names_a_file_by_its_path_and_a_save_by_its_identity_and_each_by_nothing_else() {
    let content = items(&["apple"])
        .rename("item", "apple", "yew")
        .prop("crate", json!([]))
        .load();
    let named = |scope: ContentScope, name: &str| -> Option<ItemId> {
        let (read, scope) = with_content(scope, || serde_json::from_value(json!(name)));
        let read = read.expect("a name reads");
        scope.leaves()[0].problem.is_none().then_some(read)
    };
    let (made, moved) = (path("item", "apple"), path("item", "yew"));
    let yew = content.by_path::<ItemDef>(&moved);
    assert!(yew.is_some());
    assert_eq!(named(ContentScope::of(&content), &moved), yew);
    assert_eq!(named(ContentScope::of(&content), &made), None);
    assert_eq!(named(ContentScope::saves(&content), &made), yew);
    assert_eq!(named(ContentScope::saves(&content), &moved), None);

    let prop = json!(path("prop", "crate"));
    let (_, scope) = with_content(ContentScope::saves(&content), || {
        serde_json::from_value::<ContentId<PropDef>>(prop.clone())
    });
    assert!(
        scope.leaves()[0].problem.is_some(),
        "a save names no prop, so one that does names nothing"
    );
}

#[test]
fn every_type_a_saved_character_names_has_an_identity() {
    let schema = CharacterSnapshot::json_schema(
        &mut engine::core::content::load::shape_settings().into_generator(),
    )
    .to_value();
    let mut tables = BTreeSet::new();
    named_in(&schema, &mut tables);
    assert!(tables.contains("item") && tables.contains("class"));
    let registry = engine::systems::registry();
    let without: Vec<&String> = tables
        .iter()
        .filter(|table| !registry.saved(table))
        .collect();
    assert!(without.is_empty(), "{without:?}");
}

fn named_in(schema: &Value, tables: &mut BTreeSet<String>) {
    if let Some(table) = SchemaMark::Table.text_on(schema) {
        tables.insert(table.to_owned());
    }
    match schema {
        Value::Object(fields) => fields.values().for_each(|field| named_in(field, tables)),
        Value::Array(items) => items.iter().for_each(|item| named_in(item, tables)),
        _ => {}
    }
}
