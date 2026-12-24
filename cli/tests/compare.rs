use std::fs;
use std::path::Path;
use std::process::Command;

use serde_json::{Value, json};
use tempfile::TempDir;

const OAK: &str = "models/props/oak.prop.glb.json";
const WOLF: &str = "definitions/npc/wolf.npc.json";
const VENOM: &str = "definitions/status/venom.damage_type.json";
const VENOM_ROW: &str = "definitions/rules.json/damage_types/venom.json";

#[test]
fn a_dump_equals_itself_and_one_changed_value_is_named_where_it_stands() {
    let dump = files([
        (
            WOLF,
            json!({"level": 1.0, "drops": ["fang", "hide"], "note": null, "scale": 0.0}),
        ),
        (
            "built/areas/world/moor.area.json",
            json!([{"prop": "oak", "x": 1.5}]),
        ),
        ("built/messages.json", json!({"hello": "Hello"})),
        (OAK, json!({"shapes": {"oak": {"triangles": 12}}})),
    ]);
    let same = compare(&dump, &dump, Files::default());
    assert!(same.passed, "{}", same.printed);
    assert_eq!(same.printed, "");

    let wolf = "npc/wolf.npc.json";
    for (file, field, value, line) in [
        (
            WOLF,
            "/level",
            json!(2.0),
            format!("{wolf} /level: 1.0 → 2.0"),
        ),
        (WOLF, "/level", json!(1), format!("{wolf} /level: 1.0 → 1")),
        (
            WOLF,
            "/scale",
            json!(-0.0),
            format!("{wolf} /scale: 0.0 → -0.0"),
        ),
        (
            WOLF,
            "/note",
            json!("a/b"),
            format!("{wolf} /note: null → \"a/b\""),
        ),
        (
            WOLF,
            "/drops",
            json!([]),
            format!("{wolf} /drops: [\"fang\",\"hide\"] → []"),
        ),
        (
            WOLF,
            "/drops/1",
            json!("fur"),
            format!("{wolf} /drops/1: \"hide\" → \"fur\""),
        ),
        (
            "built/areas/world/moor.area.json",
            "/0/x",
            json!(1.25),
            "built/areas/world/moor.area.json /0/x: 1.5 → 1.25".to_owned(),
        ),
        (
            "built/messages.json",
            "/hello",
            json!("Hi"),
            "built/messages /hello: \"Hello\" → \"Hi\"".to_owned(),
        ),
        (
            OAK,
            "/shapes/oak/triangles",
            json!(14),
            "props/oak.prop.glb /shapes/oak/triangles: 12 → 14".to_owned(),
        ),
        (
            "dump.json",
            "/areas/0",
            json!("world/fen.area"),
            "dump.json /areas/0: \"world/moor.area\" → \"world/fen.area\"".to_owned(),
        ),
    ] {
        let changed = with(&dump, file, field, value);
        let found = compare(&dump, &changed, Files::default());
        assert!(!found.passed, "{line}");
        assert_eq!(found.differences(), [line.as_str()]);
    }
}

#[test]
fn what_the_name_map_renames_is_equal_under_its_new_name() {
    let old = files([
        (
            WOLF,
            json!({
                "bite": "status/venom.damage_type.json",
                "wards": {"status/venom.damage_type.json": 0.5},
                "script": "npc/wolf.script.json",
                "loot": {"items": [{"item": "fang", "chance": 0.1}], "xp": 3},
            }),
        ),
        (
            "definitions/npc/crow.npc.json",
            json!({"bite": null, "wards": {}, "script": null, "loot": {"items": [], "xp": 0}}),
        ),
        (
            "definitions/props/oak.prop.json",
            json!({"id": "props/oak.prop"}),
        ),
        (
            "definitions/props/oak.prop/scene.json",
            json!({"beside": "props/oak.prop"}),
        ),
        (VENOM, json!({"armor": false})),
        (
            "definitions/npc/wolf.script.json",
            json!({"nodes": [{"say": "Grr"}]}),
        ),
        (
            "built/owners/npc/wolf.npc.json",
            json!({"deals": "status/venom.damage_type.json"}),
        ),
        (OAK, json!({"shapes": {"oak": {"triangles": 12}}})),
    ]);
    let new = files([
        (
            "definitions/beasts/wolf.npc.json",
            json!({
                "bite": "venom",
                "wards": {"venom": 0.5},
                "behaviour": {"steps": [{"say": "Grr"}]},
                "drops": [{"item": "fang", "odds": 0.1}],
                "xp": 3,
            }),
        ),
        (
            "definitions/npc/crow.npc.json",
            json!({"bite": null, "wards": {}, "behaviour": null, "drops": [], "xp": 0}),
        ),
        (
            "definitions/props/elm.prop.json",
            json!({"id": "props/oak.prop"}),
        ),
        (
            "definitions/props/elm.prop/scene.json",
            json!({"beside": "props/elm.prop"}),
        ),
        (VENOM_ROW, json!({"armor": false})),
        (
            "built/owners/beasts/wolf.npc.json",
            json!({"deals": "venom"}),
        ),
        (
            "models/props/elm.prop.glb.json",
            json!({"shapes": {"oak": {"triangles": 12}}}),
        ),
    ]);
    let map = json!({
        "names": {
            "npc/wolf.npc.json": "beasts/wolf.npc.json",
            "npc/wolf.script.json": "beasts/wolf.npc.json#behaviour",
            "props/oak.prop": "props/elm.prop",
            "status/venom.damage_type.json": "rules.json#damage_types/venom",
        },
        "fields": {
            "npc": {
                "/script": "/behaviour",
                "/loot/items/*/chance": "/drops/*/odds",
                "/loot/items/*/item": "/drops/*/item",
                "/loot/xp": "/xp",
            },
            "script": {"/nodes": "/steps"},
        },
    });
    let mapped = |new: &Dump| {
        compare(
            &old,
            new,
            Files {
                map: Some(map.clone()),
                ..Files::default()
            },
        )
    };
    let renamed = mapped(&new);
    assert!(renamed.passed, "{}", renamed.printed);

    for (file, field, value, line) in [
        (
            VENOM_ROW,
            "/armor",
            json!(true),
            "rules.json#damage_types/venom /armor: false → true",
        ),
        (
            "definitions/beasts/wolf.npc.json",
            "/behaviour/steps/0/say",
            json!("Woof"),
            "beasts/wolf.npc.json /behaviour/steps/0/say: \"Grr\" → \"Woof\"",
        ),
        (
            "definitions/beasts/wolf.npc.json",
            "/drops/0/odds",
            json!(0.2),
            "beasts/wolf.npc.json /drops/0/odds: 0.1 → 0.2",
        ),
        (
            "definitions/beasts/wolf.npc.json",
            "/bite",
            json!("frost"),
            "beasts/wolf.npc.json /bite: \"status/venom.damage_type.json\" → \"frost\"",
        ),
    ] {
        let found = mapped(&with(&new, file, field, value));
        assert!(!found.passed, "{line}");
        assert_eq!(found.differences(), [line]);
    }
}

#[test]
fn the_maps_fields_say_nothing_of_what_is_built() {
    let map = json!({"fields": {"npc": {"/speed": "/pace"}, "built/owners": {"/speed": "/pace"}}});
    let file = "built/owners/npc/wolf.npc.json";
    let old = files([(file, json!({"speed": 1.0}))]);
    let new = files([(file, json!({"pace": 1.0}))]);
    let found = compare(
        &old,
        &new,
        Files {
            map: Some(map),
            ..Files::default()
        },
    );
    assert!(!found.passed);
    assert_eq!(
        found.differences(),
        [
            "built/owners/npc/wolf.npc.json /pace: nothing → 1.0",
            "built/owners/npc/wolf.npc.json /speed: 1.0 → nothing",
        ]
    );
}

#[test]
fn a_field_whose_form_changed_by_a_rule_is_counted_apart() {
    let old = files([(WOLF, json!({"range": {"from": 1, "to": 2}, "level": 1}))]);
    let new = files([(WOLF, json!({"range": [1, 2], "level": 1, "word": "wolf"}))]);
    let map = json!({"worked_out": [
        {"kind": "npc", "field": "/range", "rule": "a range is two numbers"},
        {"kind": "npc", "field": "/word", "rule": "the word is the file's name"},
    ]});
    let mapped = |new: &Dump| {
        compare(
            &old,
            new,
            Files {
                map: Some(map.clone()),
                ..Files::default()
            },
        )
    };
    let found = mapped(&new);
    assert!(found.passed, "{}", found.printed);
    for rule in [
        "npc /range: 1 worked out (a range is two numbers)",
        "npc /word: 1 worked out (the word is the file's name)",
    ] {
        assert!(
            found.printed.lines().any(|line| line == rule),
            "{}",
            found.printed
        );
    }

    let beside = mapped(&with(&new, WOLF, "/level", json!(2)));
    assert!(!beside.passed);
    assert_eq!(beside.differences(), ["npc/wolf.npc.json /level: 1 → 2"]);
}

#[test]
fn one_definition_moves_apart_from_its_kind_and_gains_what_the_map_says() {
    let (moor, vale) = (
        "definitions/moor.area/scene.json",
        "definitions/vale.area/scene.json",
    );
    let node = json!([{"border": [1, 2], "grows": "thick", "when": null}]);
    let old = files([(moor, node.clone()), (vale, node)]);
    let new = files([
        (
            moor,
            json!([{"outlines": [[1, 2]], "grows": "clumps", "when": [], "safe": false}]),
        ),
        (
            vale,
            json!([{"border": [1, 2], "grows": "clumps", "when": null}]),
        ),
    ]);
    let map = json!({
        "fields": {"moor.area/scene.json": {"/0/border": "/0/outlines/0"}},
        "words": {"scene": {"/*/grows": {"thick": "clumps"}}},
        "gained": {"moor.area/scene.json": {"/0/safe": false, "/0/when": []}},
    });
    let mapped = |new: &Dump| {
        compare(
            &old,
            new,
            Files {
                map: Some(map.clone()),
                ..Files::default()
            },
        )
    };
    let found = mapped(&new);
    assert!(found.passed, "{}", found.printed);
    assert_eq!(found.printed.trim(), "2 fields gained as the map says");

    let unlike = mapped(&with(&new, moor, "/0/safe", json!(true)));
    assert!(!unlike.passed);
    assert_eq!(
        unlike.differences(),
        ["moor.area/scene.json /0/safe: nothing → true"]
    );
}

#[test]
fn a_file_written_into_all_that_named_it_is_compared_in_each() {
    let scene = "definitions/moor.area/scene.json";
    let old = files([
        (
            "definitions/wolves.population.json",
            json!({"spawns": ["wolf", "bear"]}),
        ),
        (
            scene,
            json!([{"population": "wolves.population.json"}, {"population": "wolves.population.json"}]),
        ),
    ]);
    let map = json!({
        "names": {"wolves.population.json": "moor.area/scene.json#0"},
        "fields": {
            "scene": {"/*/population": "/*"},
            "population": {"/spawns": "/who"},
        },
    });
    for (second, differences) in [
        (json!(["wolf", "bear"]), vec![]),
        (
            json!(["wolf"]),
            vec!["moor.area/scene.json /1/who/1: \"bear\" → nothing"],
        ),
    ] {
        let new = files([(scene, json!([{"who": ["wolf", "bear"]}, {"who": second}]))]);
        let found = compare(
            &old,
            &new,
            Files {
                map: Some(map.clone()),
                ..Files::default()
            },
        );
        assert_eq!(found.differences(), differences, "{}", found.printed);
        assert_eq!(found.passed, differences.is_empty(), "{}", found.printed);
    }
}

#[test]
fn the_areas_stand_in_the_order_the_map_states() {
    let ordered = |areas: [&str; 2]| {
        let mut dump = files([]);
        dump[0].1 = json!({"areas": areas});
        dump
    };
    let old = ordered(["a.area", "b.area"]);
    let new = ordered(["c.area", "b.area"]);
    for (map, passes) in [
        (json!({}), false),
        (json!({"names": {"a.area": "c.area"}}), true),
        (json!({"areas": ["c.area", "b.area"]}), true),
        (
            json!({"names": {"a.area": "c.area"}, "areas": ["b.area", "c.area"]}),
            false,
        ),
    ] {
        let found = compare(
            &old,
            &new,
            Files {
                map: Some(map.clone()),
                ..Files::default()
            },
        );
        assert_eq!(found.passed, passes, "{map}: {}", found.printed);
    }
}

#[test]
fn an_allowed_difference_lets_its_exact_values_through_and_must_match() {
    let old = files([(WOLF, json!({"level": 1, "name": "Wolf"}))]);
    let entry = |field: &str, before: Value, after: Value| {
        json!([{
            "definition": "npc/wolf.npc.json",
            "field": field,
            "before": before,
            "after": after,
            "why": "wolves grew",
        }])
    };
    let level = entry("/level", json!(1), json!(2));
    for (new, allowed, passes) in [
        (json!({"level": 2, "name": "Wolf"}), level.clone(), true),
        (json!({"level": 3, "name": "Wolf"}), level.clone(), false),
        (json!({"level": 2.0, "name": "Wolf"}), level.clone(), false),
        (json!({"level": 2, "name": "Dog"}), level.clone(), false),
        (json!({"level": 1, "name": "Wolf"}), level, false),
        (
            json!({"level": 1, "name": "Wolf", "word": {"b": 1, "a": 2}}),
            entry("/word", Value::Null, json!({"a": 2, "b": 1})),
            true,
        ),
    ] {
        let found = compare(
            &old,
            &files([(WOLF, new.clone())]),
            Files {
                allowed: Some(allowed),
                ..Files::default()
            },
        );
        assert_eq!(found.passed, passes, "{new}: {}", found.printed);
    }
}

#[test]
fn a_definition_only_one_dump_has_fails() {
    let both = files([
        (WOLF, json!({"level": 1})),
        (VENOM, json!({"armor": false})),
    ]);
    let one = files([(WOLF, json!({"level": 1}))]);
    let nowhere =
        json!({"names": {"status/venom.damage_type.json": "rules.json#damage_types/venom"}});
    for (old, new, map, line) in [
        (
            &both,
            &one,
            json!({}),
            "status/venom.damage_type.json: {\"armor\":false} → nothing",
        ),
        (
            &both,
            &one,
            nowhere,
            "rules.json#damage_types/venom: {\"armor\":false} → nothing",
        ),
        (
            &one,
            &both,
            json!({}),
            "status/venom.damage_type.json: nothing → {\"armor\":false}",
        ),
    ] {
        let found = compare(
            old,
            new,
            Files {
                map: Some(map),
                ..Files::default()
            },
        );
        assert!(!found.passed, "{line}");
        assert_eq!(found.differences(), [line]);
    }
}

#[test]
fn a_long_value_is_cut_short_unless_it_is_asked_for_whole() {
    let one = files([]);
    let words = "Grr ".repeat(400);
    let both = files([(WOLF, json!({ "says": words }))]);
    let cut = compare(&one, &both, Files::default());
    let whole = Files {
        whole: true,
        ..Files::default()
    };
    let whole = compare(&one, &both, whole);

    let line = format!("npc/wolf.npc.json: nothing → {{\"says\":\"{words}\"}}");
    assert_eq!(whole.differences(), [line.as_str()]);
    let [short] = cut.differences()[..] else {
        panic!("{}", cut.printed);
    };
    assert!(short.ends_with("… (1611 bytes)"), "{short}");
    assert!(cut.noted.contains("--whole"), "{}", cut.noted);
}

#[test]
fn two_old_definitions_share_a_new_one_only_where_fields_keep_them_apart() {
    let old = files([
        ("definitions/wolf.model.json", json!({"file": "wolf.glb"})),
        (
            "definitions/wolf.skeleton.json",
            json!({"file": "wolf.glb"}),
        ),
    ]);
    let names = json!({"wolf.model.json": "wolf.body", "wolf.skeleton.json": "wolf.body"});
    for (new, fields, passes) in [
        (json!({"file": "wolf.glb"}), json!({}), false),
        (
            json!({"file": "wolf.glb"}),
            json!({"skeleton": {"/bones": "/joints"}}),
            false,
        ),
        (
            json!({"file": "wolf.glb", "bones": "wolf.glb"}),
            json!({"skeleton": {"/file": "/bones"}}),
            true,
        ),
    ] {
        let found = compare(
            &old,
            &files([("definitions/wolf.body.json", new)]),
            Files {
                map: Some(json!({"names": names, "fields": fields})),
                ..Files::default()
            },
        );
        assert_eq!(found.passed, passes, "{}", found.printed);
        assert_eq!(
            found
                .printed
                .contains("wolf.model.json and wolf.skeleton.json both went to wolf.body"),
            !passes,
            "{}",
            found.printed
        );
    }
}

#[test]
fn copies_of_a_file_that_became_one_are_equal_to_it_where_they_were_all_the_same() {
    let held = |hash: &str| json!({ "hash": hash, "size": 3 });
    let copies = |second: &str| {
        files([(
            "built/files.json",
            json!({ "elm/bark.png": held("a1"), "oak/bark.png": held(second) }),
        )])
    };
    let one = files([("built/files.json", json!({ "bark.png": held("a1") }))]);
    let names = json!({ "elm/bark.png": "bark.png", "oak/bark.png": "bark.png" });
    for (second, passes) in [("a1", true), ("b2", false)] {
        let found = compare(
            &copies(second),
            &one,
            Files {
                map: Some(json!({ "names": names })),
                ..Files::default()
            },
        );
        assert_eq!(found.passed, passes, "{second}: {}", found.printed);
    }
}

/// A condition a definition states by itself is the tree it is lowered to, which a dump tells
/// beside it: two dumps that state it in other words hold the same while those trees are the
/// same, and differ where the trees do.
#[test]
fn a_condition_stated_in_other_words_is_the_same_while_its_tree_is() {
    const HELM: &str = "definitions/items/helm.item.json";
    const TREES: &str = "built/conditions/items/helm.item.json";
    let tree = json!({"type": "at_least", "a": {"type": "level"}, "b": 3});
    let before = files([(HELM, json!({"name": "Helm", "requires": tree}))]);
    let stated = json!({"type": ">=", "a": {"type": "level"}, "b": 3.0});
    let after = files([
        (HELM, json!({"name": "Helm", "requires": stated})),
        (TREES, json!({"/requires": tree})),
    ]);

    let same = compare(&before, &after, Files::default());
    assert!(same.passed, "{}", same.printed);
    assert_eq!(same.printed, "");
    let both = compare(&after, &after, Files::default());
    assert!(both.passed, "{}", both.printed);

    let harder = with(&after, TREES, "/~1requires/b", json!(4));
    let found = compare(&before, &harder, Files::default());
    assert!(!found.passed);
    assert_eq!(
        found.differences(),
        ["items/helm.item.json /requires/b: 3 → 4"]
    );
}

/// A dump's files by their path in it.
type Dump = Vec<(String, Value)>;

fn files<const N: usize>(files: [(&str, Value); N]) -> Dump {
    let head = ("dump.json", json!({"areas": ["world/moor.area"]}));
    [head]
        .into_iter()
        .chain(files)
        .map(|(path, value)| (path.to_owned(), value))
        .collect()
}

fn with(dump: &Dump, file: &str, field: &str, value: Value) -> Dump {
    let mut changed = dump.clone();
    let (_, content) = changed
        .iter_mut()
        .find(|(path, _)| path == file)
        .expect("a file of the dump");
    *content.pointer_mut(field).expect("a field of the file") = value;
    changed
}

/// The files the compare is told to read beside the dumps.
#[derive(Default)]
struct Files {
    whole: bool,
    map: Option<Value>,
    allowed: Option<Value>,
}

struct Compared {
    passed: bool,
    /// What is said beside the report.
    noted: String,
    printed: String,
}

impl Compared {
    fn differences(&self) -> Vec<&str> {
        self.printed
            .lines()
            .filter(|line| line.contains(" → "))
            .collect()
    }
}

fn compare(before: &Dump, after: &Dump, files: Files) -> Compared {
    let folder = TempDir::new().expect("a folder for the dumps");
    let mut command = Command::new(env!("CARGO_BIN_EXE_rift"));
    command.args(["dump", "--compare"]);
    for (name, dump) in [("before", before), ("after", after)] {
        let root = folder.path().join(name);
        for part in ["definitions", "built"] {
            fs::create_dir_all(root.join(part)).expect("a folder of the dump");
        }
        for (path, value) in dump {
            write(&root.join(path), value);
        }
        command.arg(root);
    }
    for (option, value) in [("--map", files.map), ("--allowed", files.allowed)] {
        if let Some(value) = value {
            let file = folder.path().join(format!("{}.json", &option[2..]));
            write(&file, &value);
            command.arg(option).arg(file);
        }
    }
    if files.whole {
        command.arg("--whole");
    }
    let output = command.output().expect("rift runs");
    let printed = String::from_utf8(output.stdout).expect("rift prints text");
    let noted = String::from_utf8_lossy(&output.stderr).into_owned();
    let code = output.status.code();
    assert!(matches!(code, Some(0 | 1)), "{code:?}: {printed}{noted}");
    Compared {
        noted,
        passed: code == Some(0),
        printed,
    }
}

fn write(path: &Path, value: &Value) {
    fs::create_dir_all(path.parent().expect("a file in a folder")).expect("the file's folder");
    fs::write(path, value.to_string()).expect("the file is written");
}
