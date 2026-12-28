use std::collections::BTreeMap;
use std::sync::Arc;

use engine::core::content::{
    FieldsFile, FolderReader, Layer, LoadReport, MemoryFolder, SchemaMark, content_path,
    fields_file,
};
use engine::systems::item::ItemDef;
use engine::systems::npc::NpcDef;
use engine::systems::registry;
use engine::systems::stat::StatKind;
use serde_json::{Map, Value, json};
use testkit::{GEAR, Game, chain, path};

use crate::support::game;

/// A wolf, and whatever `follower` says of a dire wolf based on it, over a default npc that leashes
/// at 8 m.
fn wolves(follower: Value) -> Game {
    let mut dire = json!({ "based_on": path("npc", "wolf") });
    for (field, value) in follower.as_object().expect("fields") {
        dire[field] = value.clone();
    }
    game()
        .sword()
        .equipment("club", json!({ "stance": path("stances", "sword") }))
        .body("wolf", 1.0)
        .row(
            "npc",
            "wolf",
            json!({
                "name": "Wolf",
                "look": { "body": path("body", "wolf") },
                "stats": { "damage": 4.0, "armor": 7.0 },
                "held": [path("item", "sword")],
                "climbs": true,
                "script": chain(json!({ "when_started": {} }), json!([
                    { "set_attitude": { "attitude": "hostile" } },
                ])),
            }),
        )
        .row("npc", "dire_wolf", dire)
}

fn dire_wolf(follower: Value) -> NpcDef {
    let content = wolves(follower).load();
    let id = content
        .by_path::<NpcDef>(&path("npc", "dire_wolf"))
        .expect("the dire wolf");
    id.get(&content).clone()
}

#[test]
fn a_thing_starts_from_its_types_default_then_its_base_and_says_only_what_differs() {
    let dire = dire_wolf(json!({ "name": "Dire wolf", "stats": { "damage": 9.0 } }));
    assert_eq!(dire.name, "Dire wolf");
    assert!(dire.script.is_some(), "from the wolf");
    assert!(dire.climbs, "from the wolf");
    assert_eq!(dire.held.len(), 1, "from the wolf");
    assert_eq!(dire.leash.0, 8.0, "from the default npc");
    assert_eq!(
        [StatKind::Damage, StatKind::Armor, StatKind::MovementSpeed]
            .map(|stat| dire.stats.get(stat)),
        [9.0, 7.0, 4.0],
        "a group is laid key by key: its own, the wolf's and the default npc's"
    );

    let armed = dire_wolf(json!({ "held": [path("item", "club")] }));
    assert_eq!(armed.held.len(), 1, "a list is laid whole");

    let calm = chain(json!({ "when_attacked": {} }), json!([]));
    let calm = dire_wolf(json!({ "script": calm }));
    let script = calm.script.expect("its own script");
    assert_eq!(script.nodes.len(), 1, "a script is laid whole");

    let bare = dire_wolf(json!({
        "held": null, "climbs": null, "stats": { "armor": null, "gathering_speed": null },
    }));
    assert!(bare.held.is_empty() && !bare.climbs);
    assert_eq!(
        [StatKind::Armor, StatKind::GatheringSpeed, StatKind::Damage]
            .map(|stat| bare.stats.get(stat)),
        [0.0, 0.0, 4.0],
        "null takes away what any file under it says, and nothing beside it"
    );
    let unarmed = dire_wolf(json!({ "held": [], "climbs": false, "skills": null }));
    assert!(unarmed.held.is_empty() && !unarmed.climbs);
}

#[test]
fn a_default_file_is_no_thing_of_the_game() {
    let game = wolves(json!({})).edit_default("item", |item| {
        item["stack"] = json!(7);
    });
    let default = "starter/default.item.json";
    let content = game.load();
    assert!(content.by_path::<ItemDef>(default).is_none());
    assert_eq!(
        content
            .ids::<ItemDef>()
            .map(|item| item.path(&content).to_owned())
            .collect::<Vec<_>>(),
        [path("item", "club"), path("item", "sword")]
    );
    for named in [
        wolves(json!({ "held": [default] })),
        wolves(json!({ "based_on": "starter/default.npc.json" })),
    ] {
        let report = refused(named);
        assert_eq!(rules(&report), ["missing file"], "{report}");
    }
}

#[test]
fn a_base_is_another_thing_of_the_type_that_stands_alone() {
    let wolf = path("npc", "wolf");
    let dire = path("npc", "dire_wolf");
    let based = |on: &str, wolf_on: Option<&str>| {
        let game = wolves(json!({ "based_on": on }));
        match wolf_on {
            Some(on) => game.edit("npc", "wolf", |wolf| wolf["based_on"] = json!(on)),
            None => game,
        }
    };
    let cases = [
        ("itself", based(&dire, None), vec![(&dire, "based on")]),
        (
            "two on each other",
            based(&wolf, Some(&dire)),
            vec![(&dire, "based on"), (&wolf, "based on")],
        ),
        (
            "one that has a base",
            based(&wolf, Some("cub.npc.json")).npc("cub", 5.0, json!({})),
            vec![(&dire, "based on")],
        ),
        (
            "a thing of another type",
            based(&path("body", "wolf"), None),
            vec![(&dire, "missing file")],
        ),
        (
            "nothing the folder holds",
            based("wlof.npc.json", None),
            vec![(&dire, "missing file")],
        ),
    ];
    for (what, game, expected) in cases {
        let report = refused(game);
        let found: Vec<(&String, &str)> = report
            .errors
            .iter()
            .map(|error| (&error.file, error.problem.rule))
            .collect();
        assert_eq!(found, expected, "{what}: {report}");
        assert!(
            report
                .errors
                .iter()
                .all(|error| error.at.pointer() == "/based_on"),
            "{what}: {report}"
        );
    }
    let report = refused(based("wlof.npc.json", None));
    assert_eq!(
        report.errors[0].problem.nearest.as_deref(),
        Some("\"wolf.npc.json\"")
    );

    let unbased = refused(game().row(
        "memories",
        "met",
        json!({ "name": "Met", "based_on": "seen" }),
    ));
    assert_eq!(rules(&unbased), ["unknown field"], "{unbased}");
}

#[test]
fn every_object_a_file_can_lay_says_whether_it_is_laid_key_by_key_or_whole() {
    assert_eq!(registry().lays_unsaid(), Vec::<String>::new());
}

/// A field misspelled over another file would take that file's value and never be told.
#[test]
fn a_type_laid_over_another_file_refuses_a_field_it_has_not() {
    let laid = registry().shapes().tables.iter();
    let refuses = |table: &str| {
        let report = refused(game().row(table, "odd", json!({ "no_such_field": 1 })));
        rules(&report).contains(&"unknown field")
    };
    let taking: Vec<&str> = laid
        .filter(|shape| shape.based || shape.default.is_some())
        .map(|shape| shape.table.as_str())
        .filter(|table| !refuses(table))
        .collect();
    assert_eq!(taking, Vec::<&str>::new());

    let report = refused(wolves(json!({ "lesh": 3.0 })));
    assert_eq!(rules(&report), ["unknown field"], "{report}");
}

/// Whatever two things of a type say, basing one on the other or making it stand alone changes how
/// its file says what it is, and never what it is.
#[test]
fn a_thing_based_on_another_or_made_to_stand_alone_stays_what_it_was() {
    let based: Vec<_> = registry()
        .shapes()
        .tables
        .iter()
        .filter(|shape| shape.based)
        .collect();
    assert_eq!(based.len(), 23);
    for shape in based {
        let table = shape.table.as_str();
        let kept = registry().shape_of(table).expect("a type of the game");
        let [one, other] = ["one", "other"].map(|name| content_path("", name, table, kept));
        let names = names_of_its_own(&shape.own_shape());
        for turn in 0..3 {
            let mut files = BTreeMap::from([
                (fields_file(&one), said_of(table, &names, turn)),
                (fields_file(&other), said_of(table, &names, turn + 4)),
            ]);
            if let Some(default) = &shape.default {
                files.insert(default.clone(), default_of(table, &names));
            }
            let was = reader(&files).laid(&one).expect("laid").fields;
            let restated = [
                ("based on another", reader(&files).based_on(&one, &other)),
                ("standing alone", reader(&files).alone(&one)),
            ];
            for (what, bytes) in restated {
                let Some(bytes) = bytes else {
                    assert_eq!(what, "based on another", "{table}");
                    assert_eq!(
                        table, "command",
                        "only a command is held to its base's roles"
                    );
                    continue;
                };
                let mut after = files.clone();
                let written = serde_json::from_slice(&bytes).expect("json");
                after.insert(fields_file(&one), written);
                assert_eq!(
                    reader(&after).laid(&one).expect("laid").fields,
                    was,
                    "a {table} {what}: {after:#?}"
                );
                let alone = reader(&after).alone(&one).expect("a file");
                let alone: Map<String, Value> = serde_json::from_slice(&alone).expect("json");
                assert!(!alone.contains_key("based_on"));
                after.insert(fields_file(&one), Value::Object(alone));
                assert_eq!(
                    reader(&after).laid(&one).expect("laid").fields,
                    was,
                    "a {table} {what}, then alone: {after:#?}"
                );
            }
        }
    }
}

/// The fields of the type `shape` describes, but those that say how a base is taken: they go with it.
fn names_of_its_own(shape: &Value) -> Vec<String> {
    let properties = shape.pointer("/properties").and_then(Value::as_object);
    properties
        .expect("a type of fields")
        .iter()
        .filter(|(_, field)| !SchemaMark::OfBase.is_on(field))
        .map(|(name, _)| name.clone())
        .collect()
}

/// Fields of the type `table` as `turn` picks them: each of `names` said one way or another, taken
/// away or left out, but those a thing can't be without.
fn said_of(table: &str, names: &[String], turn: usize) -> Value {
    let lays = registry().lays(table).expect("a type of the game");
    let needed = [lays.essentials(), lays.stated_by_default()].concat();
    let groups = lays.groups();
    let mut said = json!({});
    for (at, name) in names.iter().enumerate() {
        let pointer = format!("/{name}");
        let word = json!(format!("said {}", (at + turn) % 2));
        let asked = needed.contains(&pointer);
        match (at * (turn + 1) + turn) % 4 {
            0 if !asked => {}
            1 if !asked => put(&mut said, &pointer, Value::Null),
            _ if groups.contains(&pointer) => {
                put(&mut said, &pointer, json!({}));
                let inside = format!("{pointer}/");
                for within in needed.iter().filter(|within| within.starts_with(&inside)) {
                    if !groups.contains(within) {
                        put(&mut said, within, word.clone());
                    }
                }
            }
            _ => put(&mut said, &pointer, word),
        }
    }
    said
}

/// The default file of the type `table`: all it must state, and every third of the rest of `names`.
fn default_of(table: &str, names: &[String]) -> Value {
    let lays = registry().lays(table).expect("a type of the game");
    let (essentials, groups) = (lays.essentials(), lays.groups());
    let mut said = json!({});
    let rest = names.iter().step_by(3).map(|name| format!("/{name}"));
    for pointer in lays.stated_by_default().into_iter().chain(rest) {
        if !essentials.contains(&pointer) && !groups.contains(&pointer) {
            put(&mut said, &pointer, json!("said by default"));
        }
    }
    said
}

fn put(fields: &mut Value, pointer: &str, value: Value) {
    let mut at = fields;
    for step in pointer.split('/').skip(1) {
        if !at.is_object() {
            *at = json!({});
        }
        at = &mut at[step];
    }
    *at = value;
}

fn reader(files: &BTreeMap<String, Value>) -> FolderReader {
    let folder = MemoryFolder {
        name: "two things".to_owned(),
        files: files
            .iter()
            .map(|(file, fields)| (file.clone(), Arc::from(fields.to_string().into_bytes())))
            .collect(),
    };
    FolderReader::new(registry(), Arc::new(folder))
}

/// The file of a thing says what the thing itself says: reading it and writing it back, changed or
/// not, leaves to its base and its type's default what they say.
#[test]
fn a_thing_is_written_back_as_what_it_says_itself_and_what_was_changed() {
    let dire = path("npc", "dire_wolf");
    let written = |follower: Value, change: &dyn Fn(&mut NpcDef)| -> Value {
        let game = wolves(follower);
        let reader = FolderReader::new(game.registry(), Arc::new(game.folder()));
        let mut row = reader.read::<NpcDef>(&dire).expect("reads");
        change(Arc::make_mut(&mut row));
        let files = reader.write(&dire, &*row).expect("writes").files;
        serde_json::from_slice(&files[&dire]).expect("json")
    };
    let wolf = path("npc", "wolf");
    let said = json!({
        "based_on": wolf, "name": "Dire wolf", "stats": { "damage": 4.0, "armor": null },
    });
    assert_eq!(
        written(said.clone(), &|_| {}),
        said,
        "it goes on saying what its base says alike"
    );
    assert_eq!(
        written(said.clone(), &|dire| {
            dire.leash.0 = 12.0;
            dire.climbs = false;
            dire.held.clear();
        }),
        json!({
            "based_on": wolf, "name": "Dire wolf", "stats": { "damage": 4.0, "armor": null },
            "held": [], "leash": 12.0, "climbs": null,
        }),
        "a value back at its type's own neutral one is said over a base that says another"
    );

    let club = path("item", "club");
    let sfx = path("sound", "item");
    let game = wolves(json!({}))
        .row(
            "sounds",
            "clang",
            json!({ "pick_up": sfx, "trade": sfx, "drop": sfx }),
        )
        .edit("categories", GEAR, |gear| gear["sounds"] = json!("clang"))
        .edit("item", "club", |club| {
            club.as_object_mut().expect("fields").remove("sounds");
        });
    let reader = FolderReader::new(game.registry(), Arc::new(game.folder()));
    let mut laid = reader.laid_json(&club).expect("the club");
    assert!(laid.get("sounds").is_none(), "it sounds as its category");
    let under = reader.laid(&club).expect("the club").under;
    assert!(
        under.get("sounds").is_none(),
        "what its type's default says for things of another sort doesn't lie under it"
    );
    laid["sounds"] = json!("quiet");
    let Some(FieldsFile::Holds(stated)) = reader.stating(&club, &laid) else {
        panic!("the club is written");
    };
    let stated: Value = serde_json::from_slice(&stated).expect("json");
    assert_eq!(
        stated["sounds"], "quiet",
        "what its type's default says for things of another sort is said where it is picked"
    );
}

fn refused(game: Game) -> LoadReport {
    game.try_load().err().expect("refused")
}

fn rules(report: &LoadReport) -> Vec<&'static str> {
    report
        .errors
        .iter()
        .map(|error| error.problem.rule)
        .collect()
}

/// Which file says a value, for whoever shows a thing's values.
#[test]
fn a_things_values_each_tell_which_file_says_them() {
    let game = wolves(json!({ "name": "Dire wolf", "climbs": null }));
    let reader = FolderReader::new(game.registry(), Arc::new(game.folder()));
    let dire = reader.laid(&path("npc", "dire_wolf")).expect("laid");
    assert_eq!(dire.header.based_on, Some(path("npc", "wolf")));
    assert_eq!(
        ["/name", "/stats/damage", "/stats/health", "/leash"].map(|at| dire.from.of(at)),
        [Layer::Own, Layer::Base, Layer::Default, Layer::Default]
    );
    assert_eq!(dire.from.taken_off("/climbs"), Some(Layer::Own));
    let uses = reader.default_uses("npc", &["/leash".to_owned(), "/held".to_owned()]);
    assert_eq!(
        uses.iter()
            .map(|uses| (uses.taken, uses.own))
            .collect::<Vec<_>>(),
        [(2, 0), (0, 2)]
    );
}
