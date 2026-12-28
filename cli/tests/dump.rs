use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::process::Command;

use bevy::math::Vec3;
use editor::import::model::Model;
use engine::core::content::files::with_fields;
use engine::core::content::{FileHash, FileShape, RULES_FILE, fields_file, shape_of};
use engine::core::units::Seconds;
use serde_json::{Value, json};
use testkit::{
    APEX, CLIP, Game, Map, body_clips, chain, path, plain_png, rig, script, skin_glb, strewn_over,
};
use walkdir::WalkDir;

#[test]
fn two_dumps_of_one_game_are_equal_to_the_byte() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let folder = scratch.path().join("game");
    game().write_to(&folder);

    let once = dump(&folder, &scratch.path().join("once"));
    let again = dump(&folder, &scratch.path().join("again"));

    assert!(once.contains_key(&definition("npc", "brute")));
    assert_eq!(differing(&once, &again), names([]));
}

#[test]
fn a_change_to_a_game_shows_in_its_place_alone() {
    let before = dump_of(&game());
    let cases = [
        (
            "a changed number",
            game().edit("npc", "brute", |brute| brute["leash"] = json!(7.5)),
            names([definition("npc", "brute")]),
        ),
        (
            "a removed file",
            game().remove(&path("routine", "doubt")),
            names([definition("routine", "doubt"), "dump.json".to_owned()]),
        ),
        (
            "two rows of a list swapped",
            game().edit("routine", "doubt", |doubt| {
                let rows = &mut doubt["script"]["nodes"]["if"]["if"]["holds"]["of"];
                rows.as_array_mut().expect("a list").swap(0, 1);
            }),
            names([definition("routine", "doubt")]),
        ),
        (
            "a changed colour of a picture",
            game().asset(SPARE, plain_png(4, 4, [1, 2, 4, 255])),
            names([FILES.to_owned()]),
        ),
        (
            "a renamed picture",
            game()
                .remove(SPARE)
                .asset("icons/spare_too.png", plain_png(4, 4, [1, 2, 3, 255])),
            names([FILES.to_owned()]),
        ),
    ];
    for (change, changed, places) in cases {
        let after = dump_of(&changed);
        assert_eq!(defined_otherwise(&before, &after), places, "{change}");
        for file in &places {
            let (Some(before), Some(after)) = (before.get(file), after.get(file)) else {
                continue;
            };
            let lines = before
                .lines()
                .zip(after.lines())
                .filter(|(before, after)| before != after)
                .count();
            assert_eq!(before.lines().count(), after.lines().count(), "{change}");
            assert!(
                (1..=2).contains(&lines),
                "{change}: {lines} lines of {file}"
            );
        }
    }
}

#[test]
fn every_file_of_a_game_that_is_no_definition_is_told_by_its_bytes() {
    let held = game()
        .prop("crate", json!([]))
        .file("tools/export.json", "{}")
        .file("notes/.draft.png", "hidden")
        .file(".cache/kept.png", "hidden");
    let dumped = dump_of(&held);
    let told: BTreeMap<String, Value> = serde_json::from_str(&dumped[FILES]).expect("json");

    assert_eq!(told["tools/export.json"], json!(FileHash::of(b"{}")));
    assert!(told.contains_key(SPARE));
    let model = format!("{}.glb", path("prop", "crate"));
    assert!(told.contains_key(&model));
    for file in told.keys() {
        assert!(!file.contains("/.") && !file.starts_with('.'), "{file}");
        assert!(
            !dumped.contains_key(&format!("definitions/{file}")),
            "{file} is a definition"
        );
    }
}

/// A shader's file holds its fields and its code: each change shows where it is told, and there
/// alone.
#[test]
fn a_shaders_code_is_told_apart_from_its_fields() {
    let lit = |strength: f64, code: &str| {
        let fields =
            json!({ "params": { "strength": { "default": strength, "min": 0.0, "max": 1.0 } } });
        dump_of(&game().shader_with("lit", fields, code))
    };
    let (red, blue) = (
        "fn fx(i: FxIn) -> vec4<f32> { return vec4<f32>(1.0, 0.0, 0.0, 1.0); }",
        "fn fx(i: FxIn) -> vec4<f32> { return vec4<f32>(0.0, 0.0, 1.0, 1.0); }",
    );
    let before = lit(0.5, red);

    assert_eq!(
        defined_otherwise(&before, &lit(0.5, blue)),
        names([FILES.to_owned()])
    );
    assert_eq!(
        defined_otherwise(&before, &lit(0.75, red)),
        names([format!("definitions/{}.json", path("shader", "lit"))])
    );
}

#[test]
fn a_definition_says_all_its_file_leaves_out_in_one_form() {
    let dumped = dump_of(&game());

    assert_eq!(
        dumped[&row("damage_types", "venom")],
        "{\n  \"armor\": false,\n  \"forms\": {},\n  \"icon\": \"icons/hero.png\",\n  \"name\": \"Venom\"\n}\n"
    );
    let moved = dump_of(&game().rename("damage_types", "venom", "poison"));
    assert_eq!(
        moved[&row("damage_types", "poison")],
        "{\n  \"armor\": false,\n  \"forms\": {},\n  \"icon\": \"icons/hero.png\",\n  \"id\": \"venom\",\n  \"name\": \"Venom\"\n}\n",
        "and what a moved one is known by"
    );
    let leap: Value = serde_json::from_str(&dumped[&definition("routine", "leap")]).expect("json");
    assert_eq!(
        leap,
        json!({
            "asks": {},
            "while_active": [],
            "script": {
                "nodes": {
                    "when_run": {
                        "name": null,
                        "when_run": {},
                        "reads": {},
                        "to": { "next": "move" },
                    },
                    "move": { "name": null, "reads": {}, "to": {}, "move": {
                        "to": { "type": "aim" },
                        "by": { "air": { "seconds": 0.55, "arc": 2.4 } },
                        "up": 0.0,
                        "down": null,
                        "face": null,
                        "trail": null,
                        "wait": true,
                        "who": null,
                    } },
                },
                "layout": {},
            },
        })
    );
}

/// A condition a definition states by itself is told beside it as the tree it is lowered to,
/// which says what it asks whatever words state it; the definition keeps the words.
#[test]
fn a_condition_a_definition_states_is_told_as_its_tree() {
    let asking = |requires: Value| {
        let game = game().edit("item", "sword", |sword| sword["requires"] = requires);
        let dumped = dump_of(&game);
        let stated: Value =
            serde_json::from_str(&dumped[&definition("item", "sword")]).expect("json");
        let trees: Value =
            serde_json::from_str(&dumped[&built("conditions", &path("item", "sword"))])
                .expect("json");
        (stated["requires"].clone(), trees)
    };
    let seasoned = json!({ "type": ">=", "a": { "type": "level" }, "b": 2.0 });
    let (stated, trees) = asking(seasoned.clone());
    let (_, other_words) = asking(json!({ "type": "not", "of": {
        "type": "<", "a": { "type": "level" }, "b": 2,
    } }));

    let tree = json!({ "/requires": {
        "type": "at_least",
        "a": { "type": "level" },
        "b": 2.0,
    } });
    assert_eq!((stated, &trees), (seasoned, &tree));
    assert_ne!(other_words, trees, "another condition is another tree");
    assert!(
        !dump_of(&game()).contains_key(&built("conditions", &path("item", "sword"))),
        "a definition that states none has none told"
    );
}

#[test]
fn a_game_saying_all_its_files_leave_out_is_the_same_game() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let folder = scratch.path().join("game");
    game().write_to(&folder);
    let left_out = dump(&folder, &scratch.path().join("left_out"));

    for (file, text) in &left_out {
        let Some(path) = file.strip_prefix("definitions/") else {
            continue;
        };
        if path.starts_with(RULES_FILE) {
            continue;
        }
        let thing = path.trim_end_matches(".json");
        let file = match shape_of(thing) {
            None | Some(FileShape::Json) => path.to_owned(),
            Some(_) => fields_file(thing),
        };
        let held = fs::read_to_string(folder.join(&file)).unwrap_or_default();
        let saying =
            with_fields(&file, &held, text.as_bytes()).expect("a definition says something");
        fs::write(folder.join(file), saying).expect("a file of the game");
    }
    let said = dump(&folder, &scratch.path().join("said"));

    assert_eq!(defined_otherwise(&left_out, &said), names([]));
}

/// Where a value is said is no part of what the game holds, so it is told apart from it.
#[test]
fn a_value_moved_to_what_every_file_of_the_type_starts_from_is_the_same_game() {
    let own = game();
    let moved = game().edit("npc", "brute", |brute| {
        brute.as_object_mut().expect("fields").remove("leash");
    });
    let (before, after) = (dump_of(&own), dump_of(&moved));

    assert_eq!(defined_otherwise(&before, &after), names([]));
    let said = |dump: &Dump| {
        let brute = &dump[&format!("stated/{}", path("npc", "brute"))];
        let brute: BTreeMap<String, String> = serde_json::from_str(brute).expect("json");
        [brute["/leash"].clone(), brute["/name"].clone()]
    };
    assert_eq!(said(&before), ["own", "own"]);
    assert_eq!(said(&after), ["default", "own"]);
    assert!(
        !before.keys().any(|file| file.contains("starter/default.")),
        "a file others start from is no definition"
    );
}

#[test]
fn a_change_to_content_is_found_in_what_is_built_of_it_alone() {
    let hero = path("body", "hero");
    let strike = path("skill", "strike");
    let yard = Yard::default();
    let cases = [
        (
            "a moved prop",
            Yard {
                crate_at: 4.25,
                ..yard
            },
            names([built("areas", &path("area", "start"))]),
        ),
        (
            "a scatter's seed",
            Yard { seed: 8, ..yard },
            names([built("areas", &path("area", "start"))]),
        ),
        (
            "a step's value",
            Yard { arc: 3.75, ..yard },
            names([built("owners", &strike)]),
        ),
        (
            "a renamed clip of a stance",
            Yard {
                lunge: "stab",
                ..yard
            },
            names([built("bodies", &hero), FILES.to_owned()]),
        ),
    ];
    let before = dump_of(&yard.game());
    for (change, changed, places) in cases {
        let after = dump_of(&changed.game());
        let found: BTreeSet<String> = differing(&before, &after)
            .into_iter()
            .filter(|file| file.starts_with("built/"))
            .collect();
        assert_eq!(found, places, "{change}");
    }
}

/// A designer proves by it that a model took its new shape and kept its old glow.
#[test]
fn what_changed_in_a_model_is_told_by_the_names_in_it() {
    let model = |tall: f32, lit: bool| {
        let boxes = [
            (Vec3::ZERO, Vec3::ONE),
            (Vec3::X * 2.0, Vec3::new(1.0, tall, 1.0)),
        ];
        let glb = testkit::boxes_glb(&boxes, "glass", [1.0; 4]);
        let mut model = Model::read(&glb).expect("a model");
        let first = model.faces().into_iter().take(if lit { 12 } else { 0 });
        let first = first.map(|face| face.face).collect();
        model.set_glowing(&first);
        model.write()
    };
    let with = |lantern: Vec<u8>, attack: f32| {
        let mut clips = body_clips();
        for (_, lasts) in clips.iter_mut().filter(|(name, _)| *name == "attack") {
            *lasts = Seconds(attack);
        }
        game()
            .prop_of("lantern", lantern, json!({}))
            .body_of("ogre", &clips, json!({}))
            .asset(BLOWN_UP, blown_up_rig(0.05))
    };
    let lantern = format!("{}.glb", path("prop", "lantern"));
    let ogre = format!("{}.glb", path("body", "ogre"));
    let before = with(model(1.0, true), 1.0);
    for (change, after, tells, hides) in [
        (
            "a new shape with the old glow",
            with(model(2.0, true), 1.0),
            vec![
                format!("{lantern} /shapes/1/high/1: 1.0 → 2.0"),
                format!("{lantern} /shapes/1/corners: "),
            ],
            vec!["/glow", "/materials", "/normals", ".body.glb"],
        ),
        (
            "a lost glow",
            with(model(1.0, false), 1.0),
            vec![format!(
                "{lantern} /shapes/1/glow: {{\"high\":[0.5,1.0,0.5],\"low\":[-0.5,0.0,-0.5],\"triangles\":12}} → null"
            )],
            vec!["/corners", ".body.glb"],
        ),
        (
            "a shorter clip",
            with(model(1.0, true), 0.75),
            vec![format!("{ogre} /clips/attack/lasts: 1.0 → 0.75")],
            vec!["lantern", "/points", "/clips/walk"],
        ),
        (
            "a point moved by four centimetres on a rig laid out in units of its own",
            with(model(1.0, true), 1.0).asset(BLOWN_UP, blown_up_rig(0.09)),
            vec![format!("{BLOWN_UP} /points/finger.r/at/0: -0.05 → -0.09")],
            vec!["lantern", ".body.glb", "/shapes", "hand.r"],
        ),
    ] {
        let told = compared(&before, &after);
        let models = told.lines().filter(|line| line.contains(".glb /"));
        let models: Vec<&str> = models.collect();
        for line in tells {
            assert!(
                models.iter().any(|told| told.starts_with(&line)),
                "{change} says {line}: {models:#?}"
            );
        }
        for hidden in hides {
            let mut lines = models.iter().filter(|line| !line.starts_with("built/"));
            assert!(
                !lines.any(|line| line.contains(hidden)),
                "{change} says nothing of {hidden}: {models:#?}"
            );
        }
    }
}

#[test]
fn a_row_that_moved_is_told_where_the_order_of_its_table_means_something() {
    let listing = |rarities: [&str; 2], kinds: [&str; 2]| {
        let game =
            (rarities.into_iter()).fold(game(), |game, rarity| game.rarity(rarity, json!({})));
        kinds.into_iter().fold(game, |game, kind| {
            game.row(
                "skill_types",
                kind,
                json!({ "name": kind, "icon": "icons/hero.png" }),
            )
        })
    };
    let before = listing(["rare", "epic"], ["fire", "frost"]);
    let after = listing(["epic", "rare"], ["frost", "fire"]);

    let told = compared(&before, &after);

    let of_the_rules = |line: &&str| line.starts_with("rules.json");
    let lines: Vec<&str> = told.lines().filter(of_the_rules).collect();
    assert_eq!(
        lines,
        [
            "rules.json /rarities/1: \"rare\" → \"epic\"",
            "rules.json /rarities/2: \"epic\" → \"rare\"",
        ],
        "{told}"
    );
}

/// A rig whose units are a hundred metres long, with its right finger `out` metres off the hand.
fn blown_up_rig(out: f32) -> Vec<u8> {
    const UNIT: f32 = 100.0;
    let mut rig = rig();
    for node in &mut rig.nodes {
        node.rest.translation /= UNIT;
        if node.name == "finger.r" {
            node.rest.translation.x = -out / UNIT;
        }
        if node.parent.is_none() {
            node.rest.scale = Vec3::splat(UNIT);
        }
    }
    skin_glb(&rig, &[])
}

/// What a comparison of the dumps of two games prints.
fn compared(before: &Game, after: &Game) -> String {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let folders = [("before", before), ("after", after)].map(|(name, game)| {
        let folder = scratch.path().join(format!("{name}_game"));
        game.write_to(&folder);
        let out = scratch.path().join(name);
        dump(&folder, &out);
        out
    });
    let compared = Command::new(env!("CARGO_BIN_EXE_rift"))
        .args(["dump", "--compare", "--whole"])
        .args(folders)
        .output()
        .expect("rift starts");
    String::from_utf8(compared.stdout).expect("rift prints text")
}

#[test]
fn what_is_built_says_where_things_stand_and_what_plays_by_name() {
    let dump = dump_of(&Yard::default().game());
    for (file, said) in [
        (
            built("areas", &path("area", "start")),
            vec![path("prop", "crate"), path("prop", "tuft")],
        ),
        (
            built("owners", &path("skill", "strike")),
            vec!["\"arc\": 2.4,".to_owned(), "\"seconds\": 0.55,".to_owned()],
        ),
        (
            built("bodies", &path("body", "hero")),
            vec![path("stances", "blade"), "\"lunge\"".to_owned()],
        ),
    ] {
        for said in said {
            assert!(dump[&file].contains(&said), "{file} says {said}");
        }
    }
    assert!(
        !dump.contains_key(&built("owners", &path("routine", "leap"))),
        "a routine told as its owner's is not told apart from it"
    );
}

#[test]
fn a_thing_put_ahead_of_all_others_of_its_area_is_all_that_is_told_of_it() {
    let yard = Yard::default().game();
    let ahead = Yard::default().game().edit_scene("start", |scene| {
        let pebble = json!({
            "type": "thing", "prop": path("prop", "pebble"), "at": { "x": 6.0, "y": 6.0 },
        });
        scene.as_array_mut().expect("a list").insert(0, pebble);
    });
    let pebble = |game: Game| game.prop("pebble", json!([]));

    let told = compared(&pebble(yard), &pebble(ahead));

    let built: Vec<&str> = (told.lines())
        .filter(|line| line.starts_with("built/areas/"))
        .collect();
    assert!(built.iter().any(|line| line.contains("pebble")), "{told}");
    for line in built {
        // Where a thing is written is a place in the scene, which does move.
        assert!(line.contains("pebble") || line.contains("/node:"), "{line}");
    }
}

#[test]
fn ground_taken_on_one_lattice_is_never_taken_for_that_of_another() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    for (ground, across, coarse, fine) in [
        ("a strip of 64 tiles", 4096, ("sampled", 4), ("every", 64)),
        ("one tile", 8, ("every", 1), ("every", 1)),
    ] {
        let folder = scratch.path().join(format!("{across}"));
        game()
            .edit("area", "start", |area| {
                area["size"]["width"] = json!(across)
            })
            .write_to(&folder.join("game"));
        for (side, (taken, count)) in [("4", coarse), ("8", fine)] {
            let dump = dump_with(
                &["--ground-lattice", side],
                &folder.join("game"),
                &folder.join(side),
            );
            let area = path("area", "start");
            let tiles = &dump[&format!("built/areas/{area}/tiles/0.json")];
            assert_eq!(
                tiles.matches("\"column\"").count(),
                count,
                "{ground}, {side}"
            );
            let laid = &dump[&built("areas", &area)];
            assert!(
                laid.contains(&format!("\"tiles\": \"{taken}\"")),
                "{ground}, {side}"
            );
        }
        for (before, after, equal) in [("4", "8", false), ("8", "8", true)] {
            let compared = Command::new(env!("CARGO_BIN_EXE_rift"))
                .args(["dump", "--compare"])
                .args([folder.join(before), folder.join(after)])
                .output()
                .expect("rift starts");
            let told = String::from_utf8_lossy(&compared.stdout);
            assert_eq!(compared.status.success(), equal, "{ground}: {told}");
            assert_eq!(told.contains("/lattice"), !equal, "{ground}: {told}");
        }
    }
}

#[test]
fn the_ground_beside_what_stands_is_told_where_it_is_asked_for() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let folder = scratch.path().join("game");
    let at = json!({ "x": 2000.0, "y": 3.0 });
    game()
        .prop("crate", json!([]))
        .edit("area", "start", |area| area["size"]["width"] = json!(4096))
        .edit_scene("start", |scene| {
            *scene = json!([{ "type": "thing", "prop": path("prop", "crate"), "at": at }]);
        })
        .write_to(&folder);
    let area = path("area", "start");
    for (options, taken, count) in [
        (&["--ground-lattice", "4"][..], "sampled", 5),
        (&["--ground-lattice", "4", "--every-laid-tile"], "laid", 6),
    ] {
        let dump = dump_with(options, &folder, &scratch.path().join(taken));
        let tiles = &dump[&format!("built/areas/{area}/tiles/0.json")];
        assert_eq!(tiles.matches("\"column\"").count(), count, "{taken}");
        let said = format!("\"tiles\": \"{taken}\"");
        assert!(dump[&built("areas", &area)].contains(&said), "{taken}");
    }
}

#[test]
fn what_an_owner_does_is_told_alike_whichever_routines_hold_its_steps() {
    let helper = json!({ "script": chain(
        json!({ "when_run": {} }),
        json!([{ "wait": { "seconds": 1 } }]),
    ) });
    let two_skills = |strikes: &str, lunges: &str| {
        let mut lunge = json!(null);
        game()
            .edit("skill", "strike", |strike| {
                strike["script"] = running(strikes);
                lunge = strike.clone();
                lunge["script"] = running(lunges);
            })
            .row("skill", "lunge", lunge)
    };
    let shared = two_skills("helps", "helps").routine("helps", helper.clone());
    let apart = two_skills("helps_one", "helps_other")
        .routine("helps_one", helper.clone())
        .routine("helps_other", helper);

    let found = differing(&dump_of(&shared), &dump_of(&apart));

    let built: Vec<&String> = found
        .iter()
        .filter(|file| file.starts_with("built/"))
        .collect();
    assert_eq!(built, Vec::<&String>::new());
}

/// A game with something for every kind of thing the engine builds, and what a test changes of it.
#[derive(Clone, Copy)]
struct Yard {
    crate_at: f64,
    seed: u64,
    arc: f64,
    /// The clip the hero's body plays for its lunge with a blade.
    lunge: &'static str,
}

impl Default for Yard {
    fn default() -> Yard {
        Yard {
            crate_at: 3.0,
            seed: 7,
            arc: 2.4,
            lunge: "lunge",
        }
    }
}

impl Yard {
    fn game(self) -> Game {
        let mut clips = body_clips();
        clips.push((self.lunge, CLIP.seconds()));
        let lands = json!({ "hit": APEX.0 });
        let scene = json!([
            { "type": "thing", "prop": path("prop", "crate"), "at": { "x": self.crate_at, "y": 3.0 } },
            strewn_over(
                json!({ "props": [path("prop", "tuft")], "per_square_meter": 0.5 }),
                [-0.5, -0.5, 8.0, 8.0],
                self.seed,
            ),
        ]);
        Game::new()
            .stance("blade", "main_hand")
            .body_of(
                "hero",
                &clips,
                json!({
                    "stances": { (path("stances", "blade")): { "lunge": self.lunge } },
                    "marks": { "attack": lands, (self.lunge): lands },
                }),
            )
            .prop("crate", json!([]))
            .prop("tuft", json!([]))
            .area("start", &Map::open(8, 8), scene)
            .hero("start", 1.0, 1.0)
            .engine_rows()
            .whole()
            .sword()
            .edit("skill", "strike", |strike| {
                strike["script"] = running("leap");
            })
            .routine("leap", leap(self.arc))
    }
}

/// What a skill that leaps where it is aimed, `arc` metres high, runs.
fn leap(arc: f64) -> Value {
    let leaps = json!({ "move": {
        "to": { "type": "aim" },
        "by": { "air": { "seconds": 0.55, "arc": arc } },
    } });
    json!({ "script": chain(json!({ "when_run": {} }), json!([leaps])) })
}

/// The script of a skill that runs the part of the routine named `routine` when used.
fn running(routine: &str) -> Value {
    let run = json!({ "routine": path("routine", routine), "part": "when_run" });
    chain(json!({ "when_used": {} }), json!([{ "run": run }]))
}

/// Where the dump of a game keeps what is built of the content at `path`.
fn built(product: &str, path: &str) -> String {
    format!("built/{product}/{}.json", path.trim_end_matches(".json"))
}

/// A whole game of a field with a thing or two to know about in it.
fn game() -> Game {
    Game::new()
        .area("start", &Map::open(8, 8), json!([]))
        .hero("start", 1.0, 1.0)
        .engine_rows()
        .whole()
        .sword()
        .asset(SPARE, plain_png(4, 4, [1, 2, 3, 255]))
        .npc("brute", 30.0, json!({}))
        .row(
            "damage_types",
            "venom",
            json!({ "name": "Venom", "icon": "icons/hero.png" }),
        )
        .routine("leap", leap(2.4))
        .routine(
            "doubt",
            json!({ "script": script(json!({
                "when_run": { "when_run": {}, "to": { "next": "if" } },
                "if": {
                    "if": { "holds": { "type": "or", "of": [true, false] } },
                    "to": { "yes": "wait" },
                },
                "wait": { "wait": { "seconds": 1 } },
            })) }),
        )
}

/// A model of the game that none of its content shows.
const BLOWN_UP: &str = "spare/rig.glb";

/// A picture of the game that none of its content shows.
const SPARE: &str = "icons/spare.png";

/// Where a dump tells the bytes of the files that are no definitions.
const FILES: &str = "built/files.json";

/// Where the dump of a game keeps the definition of its file of type `table` named `name`.
fn definition(table: &str, name: &str) -> String {
    format!("definitions/{}", path(table, name))
}

/// Where the dump of a game keeps the row `word` of the table `table` of its rules.
fn row(table: &str, word: &str) -> String {
    format!("definitions/rules.json/{table}/{word}.json")
}

fn names<const N: usize>(files: [String; N]) -> BTreeSet<String> {
    BTreeSet::from(files)
}

/// The files `before` and `after` hold otherwise, or only one of them holds.
fn differing(before: &Dump, after: &Dump) -> BTreeSet<String> {
    before
        .keys()
        .chain(after.keys())
        .filter(|file| before.get(*file) != after.get(*file))
        .cloned()
        .collect()
}

/// The files [`differing`] tells but for what the engine builds, which follows what it is built of:
/// the definitions, and the bytes of every other file. Which file says a value is left out too.
fn defined_otherwise(before: &Dump, after: &Dump) -> BTreeSet<String> {
    differing(before, after)
        .into_iter()
        .filter(|file| !file.starts_with("stated/"))
        .filter(|file| !file.starts_with("built/") || file == FILES)
        .collect()
}

/// Every file of a dump by its path in it.
type Dump = BTreeMap<String, String>;

fn dump_of(game: &Game) -> Dump {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let folder = scratch.path().join("game");
    game.write_to(&folder);
    dump(&folder, &scratch.path().join("dump"))
}

fn dump(game: &Path, out: &Path) -> Dump {
    dump_with(&[], game, out)
}

fn dump_with(options: &[&str], game: &Path, out: &Path) -> Dump {
    let ran = Command::new(env!("CARGO_BIN_EXE_rift"))
        .arg("dump")
        .args(options)
        .args([game, out])
        .output()
        .expect("rift starts");
    assert!(
        ran.status.success(),
        "{}",
        String::from_utf8_lossy(&ran.stderr)
    );
    WalkDir::new(out)
        .into_iter()
        .map(|entry| entry.expect("an entry of the dump"))
        .filter(|entry| entry.file_type().is_file())
        .map(|entry| {
            let file = entry.path().strip_prefix(out).expect("under the dump");
            (
                file.to_string_lossy().replace('\\', "/"),
                fs::read_to_string(entry.path()).expect("a dump is text"),
            )
        })
        .collect()
}
