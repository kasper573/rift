use std::collections::BTreeMap;
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};

use bevy::math::{Vec2, Vec3};
use engine::core::content::gltf::placeholder_body;
use engine::core::content::{
    Content, ContentFolder, ErrorPlace, FileVersion, FolderEntry, FolderReader, LoadPurpose,
    LoadReport, MemoryFolder, RULES_FILE, SETTINGS_FILE, load,
};
use engine::core::ground::{GroundSize, PaintMap, TileKey};
use engine::core::vfx::Stage;
use engine::systems::actor::model::MAX_CHARACTER_TRIANGLES;
use engine::systems::area::prop::MAX_PROP_TRIANGLES;
use engine::systems::area::{self, AreaDef};
use engine::systems::load_content;
use rayon::prelude::*;
use serde_json::{Value, json};
use testkit::{
    BoxedNode, Game, Map, ROCK, TURF, body_clips, chain, glb_of, named_boxes_glb, one_of_each,
    path, png, rig, roof_glb, told, village,
};

use crate::support::game;

#[test]
fn every_rule_names_its_file_line_pointer_and_nearest_value() {
    let report = game()
        .edit_settings(|settings| settings["player"]["classes"] = json!(["heroo.class.json"]))
        .sfx("slash")
        .file("splash.sound.json", "{ \"volume\": 0.5 }")
        .file("apprentice.class.json", "{ \"name\": 3 }")
        .edit("class", "hero", |hero| {
            hero["icon"] = json!("icons/heroo.png")
        })
        .area("cove", &Map::open(8, 8), json!([]))
        .part("area", "cove", "paint/0_0_0.png", png(8, 8))
        .try_load()
        .err()
        .expect("refused");

    let json = |line: usize, column: usize, pointer: &str| ErrorPlace::Json {
        line,
        column,
        pointer: pointer.to_owned(),
    };
    assert_eq!(
        named(&report),
        [
            (
                SETTINGS_FILE,
                json(10, 7, "/player/classes/0"),
                "missing file",
                Some("\"hero.class.json\""),
            ),
            ("apprentice.class.json", json(1, 1, "/icon"), "needed", None),
            ("apprentice.class.json", json(1, 1, "/look"), "needed", None),
            (
                "apprentice.class.json",
                json(1, 11, "/name"),
                "wrong type",
                None
            ),
            (
                "cove.area/paint/0_0_0.png",
                ErrorPlace::WholeFile,
                "wrong size",
                None,
            ),
            (
                "hero.class.json",
                json(3, 11, "/icon"),
                "missing file",
                Some("\"icons/hero.png\""),
            ),
            (
                "splash.sound.json",
                ErrorPlace::WholeFile,
                "missing file",
                None
            ),
        ],
        "{report}"
    );
    let text = report.to_string();
    for at in [
        "game.settings.json:10:7  /player/classes/0",
        "cove.area/paint/0_0_0.png  whole file",
        "nearest   \"icons/hero.png\"",
    ] {
        assert!(text.contains(at), "the report says {at}:\n{text}");
    }

    let unwalkable = game()
        .edit_settings(|settings| {
            settings["start"]["x"] = json!(40.0);
            settings["start"]["y"] = json!(40.0);
        })
        .try_load()
        .err()
        .expect("refused");
    assert_eq!(
        named(&unwalkable),
        [(
            SETTINGS_FILE,
            json(3, 12, "/start"),
            "not walkable",
            Some("9.00, 7.00"),
        )],
        "{unwalkable}"
    );
}

fn named(report: &LoadReport) -> Vec<(&str, ErrorPlace, &str, Option<&str>)> {
    report
        .errors
        .iter()
        .map(|error| {
            (
                error.file.as_str(),
                error.at.clone(),
                error.problem.rule,
                error.problem.nearest.as_deref(),
            )
        })
        .collect()
}

/// What two edits brought together both state would lose what the earlier says with nobody told.
#[test]
fn a_name_stated_twice_is_refused_where_it_is_stated_again() {
    let routine = |nodes: &str| {
        let text = format!(r#"{{ "script": {{ "nodes": {{ {nodes} }} }} }}"#);
        game().file("shared.routine.json", text)
    };
    let told = |rest: &str| {
        let wait = r#""wait": { "seconds": 1 }"#;
        routine(&format!(
            r#""begins": {{ "when_run": {{}}, "to": {{ "next": "waits" }} }},
               "waits": {{ {wait}, {rest} }}"#
        ))
    };
    let scene = r#"[{ "type": "place", "name": "yard", "name": "field" }]"#;
    let cases = [
        (
            routine(r#""begins": { "when_run": {} }, "begins": { "when_run": {} }"#),
            "shared.routine.json",
            "/script/nodes/begins",
        ),
        (
            told(r#""reads": { "who": { "begins": "a" }, "who": { "begins": "b" } }"#),
            "shared.routine.json",
            "/script/nodes/waits/reads/who",
        ),
        (
            told(r#""to": { "next": "waits", "next": "begins" }"#),
            "shared.routine.json",
            "/script/nodes/waits/to/next",
        ),
        (
            game().area("cove", &Map::open(8, 8), json!([])).part(
                "area",
                "cove",
                "scene.json",
                scene,
            ),
            "cove.area/scene.json",
            "/0/name",
        ),
        (
            game().file(
                "tint.shader.wgsl",
                format!(
                    "/* {{ \"reach\": 1.0, \"reach\": 2.0 }} */\n{}",
                    Stage::EFFECT.spec().blank
                ),
            ),
            "tint.shader.wgsl",
            "/reach",
        ),
    ];
    for (game, file, at) in cases {
        refused(game, file, "stated twice", at);
    }
}

#[test]
fn an_areas_terrain_parts_are_held_to_its_size_and_depth() {
    struct Case {
        part: &'static str,
        png: Vec<u8>,
        rule: &'static str,
    }
    let cases = [
        Case {
            part: "height/0_0_0.png",
            png: grey16(513, 513),
            rule: "wrong format",
        },
        Case {
            part: "height/0_0_0.png",
            png: wide(512, 513),
            rule: "wrong size",
        },
        Case {
            part: "paint/0_0_0.png",
            png: png(512, 511),
            rule: "wrong size",
        },
        Case {
            part: "paint/0_0_0.png",
            png: png(512, 512),
            rule: "wrong format",
        },
        Case {
            part: "paint/0_0_0.png",
            png: b"not a png".to_vec(),
            rule: "unreadable image",
        },
        Case {
            part: "paint/0_1_0.png",
            png: grey8(512, 512),
            rule: "not a tile of the ground",
        },
        Case {
            part: "paint/1_0_0.png",
            png: grey8(512, 512),
            rule: "not a tile of the ground",
        },
        Case {
            part: "height/00_0_0.png",
            png: wide(513, 513),
            rule: "not a tile of the ground",
        },
        Case {
            part: "height/0_0.png",
            png: wide(513, 513),
            rule: "not a tile of the ground",
        },
    ];
    for case in cases {
        let report = game()
            .area("cove", &Map::open(8, 8), json!([]))
            .part("area", "cove", case.part, case.png)
            .try_load()
            .err()
            .expect("refused");
        let rules = rules_in(&report, &format!("cove.area/{}", case.part));
        assert!(
            rules.iter().any(|(rule, _)| *rule == case.rule),
            "{} with {}: {report}",
            case.part,
            case.rule
        );
    }

    // The heights an area's relief spans hold ground level and some height besides.
    for (lowest, highest, rule) in [
        (1.0, 16.0, "ground level outside the relief"),
        (-8.0, -1.0, "ground level outside the relief"),
        (0.0, 0.0, "ground level outside the relief"),
    ] {
        let report = game()
            .area("cove", &Map::open(8, 8), json!([]))
            .edit("area", "cove", |cove| {
                cove["relief"] = json!({ "lowest": lowest, "highest": highest });
            })
            .try_load()
            .err()
            .expect("refused");
        assert!(
            rules_in(&report, "cove.area/config.json")
                .iter()
                .any(|(found, _)| *found == rule),
            "{lowest} to {highest} m: {report}"
        );
    }

    // An area's made terrains name only terrains it lists, and bound a warmth only under an air.
    for (made, rule) in [
        (
            json!([{ "terrain": path("terrain", ROCK), "slope": [30.0, null] }]),
            "names a terrain the area doesn't list",
        ),
        (
            json!([{ "terrain": path("terrain", TURF), "warmth": [null, 0.0] }]),
            "bounds a warmth the area can't tell",
        ),
    ] {
        let report = game()
            .area("cove", &Map::open(8, 8), json!([]))
            .edit("area", "cove", |cove| {
                cove["terrains"] = json!({ "0": path("terrain", TURF) });
                cove["made"] = json!({ "rules": made });
            })
            .try_load()
            .err()
            .expect("refused");
        assert!(
            rules_in(&report, "cove.area/config.json")
                .iter()
                .any(|(found, _)| *found == rule),
            "{rule}: {report}"
        );
    }

    // A ground wider than a tile needs no files for its coarser levels: they read what the tiles
    // under them say, finer winning over a coarse file that says otherwise.
    let size = GroundSize {
        width: 300,
        height: 20,
    };
    let striped = PaintMap::from_fn(size, |column, _| (column / 100 % 2) as u8);
    let above = TileKey {
        level: 1,
        column: 0,
        row: 0,
    };
    let mut other = PaintMap::plain(size);
    for column in 0..150 {
        for row in 0..10 {
            other.put_on(above.level, column, row, 0);
        }
    }
    let finest = |game: Game, paint: &PaintMap| {
        paint
            .sources()
            .into_iter()
            .filter(|key| key.level == 0)
            .fold(game, |game, key| {
                let bytes = paint
                    .encode_tile(key)
                    .expect("it reads")
                    .expect("a tile of the paint");
                game.part(
                    "area",
                    "ridge",
                    &format!("paint/{}.png", key.name()),
                    bytes.to_vec(),
                )
            })
    };
    let ridge = || game().area("ridge", &Map::open(300, 20), json!([]));
    let paint_of = |content: &Content| {
        let ridge = content
            .by_path::<AreaDef>(&path("area", "ridge"))
            .expect("the area loads");
        area::load(content, ridge)
            .paint
            .whole(testkit::off())
            .value_at(1, 60, 5)
    };
    let alone = finest(ridge(), &striped).load();
    assert_eq!(paint_of(&alone), 1, "the finest tiles alone");
    let under_other = finest(ridge(), &striped)
        .part(
            "area",
            "ridge",
            &format!("paint/{}.png", above.name()),
            other
                .encode_tile(above)
                .expect("it reads")
                .expect("a tile of the paint")
                .to_vec(),
        )
        .load();
    assert_eq!(
        paint_of(&under_other),
        1,
        "under a coarse file that says otherwise"
    );
}

/// A 32-bit value a pixel PNG of `width` × `height` pixels, as a tile of heights is kept: 16-bit
/// grey with alpha, every value nothing.
fn wide(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, width, height);
    encoder.set_color(png::ColorType::GrayscaleAlpha);
    encoder.set_depth(png::BitDepth::Sixteen);
    let mut writer = encoder.write_header().expect("a png header");
    writer
        .write_image_data(&vec![0; (width * height * 4) as usize])
        .expect("png pixels");
    writer.finish().expect("a png");
    bytes
}

/// A 16-bit grey PNG of `width` × `height` black pixels.
fn grey16(width: u32, height: u32) -> Vec<u8> {
    grey(width, height, png::BitDepth::Sixteen)
}

/// An 8-bit grey PNG of `width` × `height` black pixels.
fn grey8(width: u32, height: u32) -> Vec<u8> {
    grey(width, height, png::BitDepth::Eight)
}

fn grey(width: u32, height: u32, depth: png::BitDepth) -> Vec<u8> {
    let bytes_per_pixel = match depth {
        png::BitDepth::Sixteen => 2,
        _ => 1,
    };
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, width, height);
    encoder.set_color(png::ColorType::Grayscale);
    encoder.set_depth(depth);
    let mut writer = encoder.write_header().expect("a png header");
    writer
        .write_image_data(&vec![0; (width * height * bytes_per_pixel) as usize])
        .expect("png pixels");
    writer.finish().expect("a png");
    bytes
}

/// A model is refused at its row when it draws over the style's budget, lacks a node its prop
/// names, a door's leaf, or lies flat where a wall is to be cut to it.
#[test]
fn a_model_over_the_style_budget_or_short_of_what_its_prop_names_is_refused_at_its_row() {
    let rock = format!("{}.glb", path("prop", "rock"));
    let report = game()
        .file(
            "hero.body.glb",
            placeholder_body(&rig(), &body_clips(), MAX_CHARACTER_TRIANGLES + 1, None),
        )
        .prop("rock", json!([]))
        .file(&rock, glb_of(MAX_PROP_TRIANGLES + 1, &[]))
        .prop_of(
            "door",
            named_boxes_glb(&[BoxedNode {
                name: "leaf",
                boxes: &[(Vec3::ZERO, Vec3::ONE)],
                color: [1.0; 4],
            }]),
            json!({
                "footprint": [],
                "opening": { "leaf": "slab" },
            }),
        )
        .prop_of(
            "hatch",
            roof_glb(Vec2::ONE, 0.1, "wood", [1.0; 4]),
            json!({ "footprint": [], "opening": {} }),
        )
        .try_load()
        .err()
        .expect("refused");
    let mut refused: Vec<(&str, String)> = report
        .errors
        .iter()
        .map(|error| (error.problem.rule, error.file.clone()))
        .collect();
    refused.sort();
    assert_eq!(
        refused,
        [
            (
                "an opening that cuts nothing",
                format!("{}.json", path("prop", "hatch")),
            ),
            ("no such node", format!("{}.json", path("prop", "door"))),
            ("out of range", "hero.body.json".to_owned()),
            ("out of range", format!("{}.json", path("prop", "rock"))),
        ]
    );
}

#[test]
fn an_action_takes_only_the_keys_and_buttons_it_reads_and_a_whole_game_leaves_none_without() {
    let cases = [
        (
            "an unknown key",
            "open_map",
            json!([{ "input": "KeyÅ" }]),
            "no key named KeyÅ",
        ),
        (
            "a wheel turning the camera",
            "turn_camera",
            json!([{ "input": "wheel_up" }]),
            "turn_camera can't read the wheel",
        ),
        (
            "a key clicked twice",
            "open_map",
            json!([{ "input": "KeyM", "times": 2 }]),
            "times 2, which only a button of the mouse that is clicked takes",
        ),
        (
            "a click on a button no click comes from",
            "use_item",
            json!([{ "input": "mouse_9" }]),
            "use_item can't read mouse_9: it takes the left, right, middle, back or forward button",
        ),
        ("nothing", "respawn", json!([]), "nothing sets off respawn"),
    ];
    for (case, action, inputs, found) in cases {
        let report = game()
            .engine_rows()
            .edit_settings(|settings| settings["controls"] = json!({ action: inputs }))
            .whole()
            .try_load()
            .err()
            .expect(case);

        let told = report.to_string();
        assert!(told.contains(found), "{case}: {told}");
        assert!(
            told.contains(&format!("/controls/{action}")),
            "{case}: {told}"
        );
    }

    let twice = json!({
        "open_map": [{ "input": "KeyM" }, { "input": "mouse_back", "shift": true }],
        "use_item": [{ "input": "mouse_forward", "times": 2 }],
        "open_skills": [{ "input": "KeyM" }],
    });
    let loaded = game()
        .engine_rows()
        .edit_settings(|settings| settings["controls"] = twice)
        .whole()
        .try_load();
    if let Err(report) = loaded {
        panic!("{report}");
    }
}

#[test]
fn a_basic_attack_that_costs_or_cools_down_is_refused() {
    let report = game()
        .sword()
        .item("ore", json!({ "category": "material" }))
        .edit("skill", "strike", |strike| {
            strike["uses_up"] = json!([{ "item": path("item", "ore"), "count": 1 }]);
            strike["cooldown"] = json!(2.0);
        })
        .try_load()
        .err()
        .expect("refused");

    assert_eq!(
        rules_in(&report, "strike.skill.json"),
        vec![
            (
                "basic attack that uses items up",
                "nothing: a basic attack is used again and again"
            ),
            (
                "basic attack with a cooldown",
                "nothing: a basic attack is used again and again"
            ),
        ]
    );
}

#[test]
fn a_game_file_that_does_not_parse_is_refused_at_its_field() {
    let unread_settings = game()
        .quest(
            "errand",
            json!({ "name": "Errand", "category": "Errands", "blurb": "Errand" }),
        )
        .edit_settings(|settings| settings["start"] = json!(path("area", "start")));
    let unread_character = game().row("test_character", "nameless", json!({ "xp": 10 }));
    for (said, game, file, rule) in [
        (
            "the settings",
            unread_settings,
            SETTINGS_FILE.to_owned(),
            "wrong type",
        ),
        (
            "a test character the rules about every character read",
            unread_character,
            path("test_character", "nameless"),
            "needed",
        ),
    ] {
        let report = game.try_load().err().expect("refused");
        let error = report
            .errors
            .iter()
            .find(|error| error.file == file)
            .unwrap_or_else(|| panic!("{said}: no error in {file}:\n{report}"));
        assert_eq!(error.problem.rule, rule, "{said}");
    }
}

#[test]
fn a_games_map_reaches_rise_from_the_closest() {
    for (reaches, refused) in [
        (json!([]), Some("no reach")),
        (json!([16.0, 0.0]), Some("out of range")),
        (json!([32.0, 16.0]), Some("out of order")),
        (json!([16.0, 32.0, 64.0]), None),
    ] {
        let loaded = game()
            .edit_settings(|settings| settings["map_reaches"] = reaches.clone())
            .try_load();
        let rules: Vec<&str> = loaded
            .as_ref()
            .err()
            .map(|report| {
                report
                    .errors
                    .iter()
                    .map(|error| error.problem.rule)
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(rules, Vec::from_iter(refused), "reaches of {reaches}");
    }
}

#[test]
fn a_days_times_begin_in_the_order_of_their_hours_each_under_its_own_name() {
    let time = |name: &str, from: f32, eases: f32| json!({ "name": name, "from": from, "eases": eases, "color": [0, 0, 0], "icon": "icons/time.png" });
    for (times, refused) in [
        (json!([]), None),
        (
            json!([
                time("Dawn", 5.0, 1.0),
                time("Day", 8.0, 1.0),
                time("Night", 21.0, 1.0)
            ]),
            None,
        ),
        (json!([time("Always", 9.0, 24.0)]), None),
        (
            json!([time("Day", 8.0, 0.0), time("Noon", 8.0, 0.0)]),
            Some("same hour"),
        ),
        (
            json!([time("Night", 21.0, 0.0), time("Day", 8.0, 0.0)]),
            Some("out of order"),
        ),
        (
            json!([time("Night", 2.0, 0.0), time("Night", 21.0, 0.0)]),
            Some("duplicate name"),
        ),
        (
            json!([time("Dawn", 5.0, 4.0), time("Day", 8.0, 0.0)]),
            Some("out of range"),
        ),
        (
            json!([
                time("Day", 8.0, 0.0),
                time("Dusk", 18.0, 4.0),
                time("Night", 21.0, 0.0)
            ]),
            Some("out of range"),
        ),
        (json!([time("Late", 24.0, 0.0)]), Some("out of range")),
    ] {
        let loaded = game()
            .asset("icons/time.png", png(1, 1))
            .edit_settings(|settings| {
                settings["daylight"] =
                    json!({ "day_length": 1200.0, "start": 10.0, "times": times.clone() });
            })
            .try_load();
        let rules: Vec<&str> = loaded
            .as_ref()
            .err()
            .map(|report| {
                report
                    .errors
                    .iter()
                    .map(|error| error.problem.rule)
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(rules, Vec::from_iter(refused), "times of {times}");
    }
}

#[test]
fn a_shield_on_a_bar_passes_through_two_bands_or_more_from_top_to_bottom() {
    let band = |at: f32| json!({ "at": at, "color": [220, 227, 234] });
    for (bands, refused) in [
        (json!([band(0.0), band(0.5), band(1.0)]), None),
        (json!([band(0.0), band(0.0)]), None),
        (json!([band(0.0)]), Some("out of range")),
        (json!([band(0.6), band(0.4)]), Some("out of range")),
        (json!([band(0.0), band(1.5)]), Some("out of range")),
    ] {
        let loaded = game()
            .edit_settings(|settings| settings["vital_bars"]["allies"]["shield"] = bands.clone())
            .try_load();
        let rules: Vec<&str> = loaded
            .as_ref()
            .err()
            .map(|report| {
                report
                    .errors
                    .iter()
                    .map(|error| error.problem.rule)
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(rules, Vec::from_iter(refused), "bands {bands}");
    }
}

#[test]
fn what_follows_the_sky_or_is_away_by_it_reads_the_sky_alone_by_times_of_day_the_game_names() {
    let night = json!({ "type": "time_share", "time": "Night" });
    let light = |when: Value| {
        json!([{
            "type": "thing", "prop": path("prop", "lamp"), "at": { "x": 2.0, "y": 2.0 },
            "light": {
                "color": [255, 200, 120], "brightness": 4.0, "radius": 3.0, "height": 2.0,
                "when": when,
            },
        }])
    };
    let sound = |when: Value| {
        json!([{
            "type": "place",
            "outlines": [testkit::box_border([-0.5, -0.5, 8.0, 8.0])],
            "sounds": [
                { "sound": "audio/owls.wav", "when": when },
                { "sound": "audio/larks.wav" },
            ],
        }])
    };
    let pack = |respawn: Value| {
        json!([{
            "type": "life",
            "who": [{ "what": path("npc", "wolf"), "when": night.clone() }],
            "count": 2,
            "outline": testkit::box_border([1.0, 1.0, 5.0, 5.0]),
            "respawn": respawn,
        }])
    };
    for (modules, refused) in [
        (light(night.clone()), None),
        (
            sound(json!({ "type": "not", "of": { "type": "during", "time": "Night" } })),
            None,
        ),
        (pack(json!(30.0)), None),
        (
            light(json!({ "type": ">=", "a": { "type": "level" }, "b": 3 })),
            Some("reads a character"),
        ),
        (light(json!(0.5)), None),
        (light(json!("night")), Some("wrong type")),
        (
            sound(json!({ "type": "during", "time": "Nite" })),
            Some("unknown time of day"),
        ),
        (pack(json!(null)), Some("needs a respawn")),
    ] {
        let loaded = game()
            .asset("icons/time.png", png(1, 1))
            .file("audio/owls.wav", testkit::wav())
            .file("audio/larks.wav", testkit::wav())
            .prop("lamp", json!([]))
            .npc("wolf", 20.0, json!({}))
            .edit_settings(|settings| {
                settings["daylight"] = json!({
                    "day_length": 1200.0,
                    "start": 10.0,
                    "times": [
                        { "name": "Day", "from": 6.0, "eases": 1.0, "color": [0, 0, 0], "icon": "icons/time.png" },
                        { "name": "Night", "from": 21.0, "eases": 1.0, "color": [0, 0, 0], "icon": "icons/time.png" },
                    ],
                });
            })
            .area("meadow", &Map::open(16, 16), modules.clone())
            .try_load();
        let rules: Vec<&str> = loaded
            .as_ref()
            .err()
            .map(|report| {
                report
                    .errors
                    .iter()
                    .map(|error| error.problem.rule)
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(rules, Vec::from_iter(refused), "modules of {modules}");
    }

    for (when, refused) in [
        (night.clone(), None),
        (
            json!({ "type": "during", "time": "Nite" }),
            Some("unknown time of day"),
        ),
    ] {
        let loaded = game()
            .asset("icons/time.png", png(1, 1))
            .vfx("flames")
            .prop_of(
                "campfire",
                testkit::glb(&[]),
                json!({
                    "footprint": [],
                    "effects": [{ "play": { "effect": path("effect", "flames") }, "when": when }],
                }),
            )
            .edit_settings(|settings| {
                settings["daylight"] = json!({
                    "day_length": 1200.0,
                    "start": 10.0,
                    "times": [
                        { "name": "Day", "from": 6.0, "eases": 1.0, "color": [0, 0, 0], "icon": "icons/time.png" },
                        { "name": "Night", "from": 21.0, "eases": 1.0, "color": [0, 0, 0], "icon": "icons/time.png" },
                    ],
                });
            })
            .try_load();
        let rules: Vec<&str> = loaded
            .as_ref()
            .err()
            .map(|report| {
                report
                    .errors
                    .iter()
                    .map(|error| error.problem.rule)
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(
            rules,
            Vec::from_iter(refused),
            "a campfire's flames when {when}"
        );
    }

    let talks = chain(
        json!({ "when_talked_to": { "reach": 2.0 } }),
        json!([testkit::said("Grr.")]),
    );
    let night_notice = json!({ "time": "Night", "notice": "Gone home." });
    let own_sign =
        json!({ "time": "Night", "notice": "Gone home.", "sign": path("prop", "board") });
    for (fields, sign, refused) in [
        (json!({ "away": [] }), false, None),
        (
            json!({ "away": [{ "time": "Night" }, { "time": "Day" }] }),
            false,
            None,
        ),
        (json!({ "away": [night_notice] }), true, None),
        (json!({ "script": talks, "away": [own_sign] }), false, None),
        (
            json!({ "away": [{ "time": "Nite" }] }),
            false,
            Some("unknown time of day"),
        ),
        (
            json!({ "away": [{ "time": "Night" }, { "time": "Night" }] }),
            false,
            Some("listed twice"),
        ),
        (
            json!({ "script": talks, "away": [night_notice] }),
            false,
            Some("no sign"),
        ),
        (json!({ "away": [own_sign] }), false, Some("no reach")),
    ] {
        let loaded = game()
            .asset("icons/time.png", png(1, 1))
            .prop("board", json!([]))
            .npc("wolf", 20.0, fields.clone())
            .edit_settings(|settings| {
                settings["daylight"] = json!({
                    "day_length": 1200.0,
                    "start": 10.0,
                    "times": [
                        { "name": "Day", "from": 6.0, "eases": 1.0, "color": [0, 0, 0], "icon": "icons/time.png" },
                        { "name": "Night", "from": 21.0, "eases": 1.0, "color": [0, 0, 0], "icon": "icons/time.png" },
                    ],
                });
                if sign {
                    settings["absence_sign"] = json!({ "prop": path("prop", "board"), "reach": 2.5 });
                }
            })
            .try_load();
        let rules: Vec<&str> = loaded
            .as_ref()
            .err()
            .map(|report| {
                report
                    .errors
                    .iter()
                    .map(|error| error.problem.rule)
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(rules, Vec::from_iter(refused), "an absence of {fields}");
    }
}

#[test]
fn a_file_that_did_not_load_is_reported_alone() {
    let dressing = json!({ "script": chain(json!({ "when_started": {} }), json!([
        { "change_look": { "look": { "body": path("body", "giant") } } },
    ])) });
    let keeping = json!({
        "name": 3,
        "script": chain(json!({ "when_talked_to": { "reach": 2.0 } }), json!([
            { "open_shop": { "shop": path("shop", "wares"), "who": told("player") } },
        ])),
    });
    let round = json!({ "who": [{ "what": path("npc", "leech") }], "count": 1 });
    let wakes = chain(
        json!({ "when_round_cleared": {} }),
        json!([{ "wake": { "life": "reward" } }]),
    );
    let cases: [(&str, Game, &str); 7] = [
        (
            "an area hearing the rounds of a life it places, the first class naming a skill",
            game()
                .row("skill", "broken", json!({ "name": "Broken", "icon": 3 }))
                .edit("class", "hero", |hero| {
                    hero["tree"] = json!([
                        {
                            "key": "broken",
                            "skill": path("skill", "broken"),
                            "at": [0.0, -0.428571],
                        },
                    ]);
                })
                .npc("leech", 10.0, json!({}))
                .area(
                    "vault",
                    &Map::open(20, 20),
                    json!([
                        {
                            "type": "life",
                            "name": "waves",
                            "waves": { "rounds": [round] },
                            "script": wakes,
                        },
                        {
                            "type": "life",
                            "name": "reward",
                            "waves": { "waits": true, "rounds": [round] },
                        },
                    ]),
                ),
            "broken.skill.json",
        ),
        (
            "a class tree naming a skill",
            game()
                .row("skill", "broken", json!({ "name": "Broken", "icon": 3 }))
                .edit("class", "hero", |hero| {
                    hero["tree"] = json!([
                        {
                            "key": "broken",
                            "skill": path("skill", "broken"),
                            "at": [0.0, -0.428571],
                        },
                    ]);
                }),
            "broken.skill.json",
        ),
        (
            "an npc naming a routine",
            game()
                .routine(
                    "broken",
                    json!({ "script": chain(json!({ "when_started": {} }), json!([
                        { "no_such_step": {} },
                    ])) }),
                )
                .npc(
                    "guard",
                    10.0,
                    json!({ "routines": [{ "routine": path("routine", "broken") }] }),
                ),
            "broken.routine.json",
        ),
        (
            "an npc dressing itself in a body whose clip is not there",
            game()
                .body("giant", 4.0)
                .plays("giant", json!({ "run": "sprint" }))
                .npc("guard", 10.0, dressing),
            "giant.body.json",
        ),
        (
            "a character starting where the settings name an area",
            game()
                .edit_settings(|settings| settings["start"]["area"] = json!("nowhere.area"))
                .row(
                    "test_character",
                    "lost",
                    json!({
                        "name": "Lost",
                        "class": path("class", "hero"),
                        "known_areas": [path("area", "start")],
                    }),
                ),
            SETTINGS_FILE,
        ),
        (
            "a slot of the interface naming an effect",
            game()
                .engine_rows()
                .whole()
                .file(&path("effect", "healed"), "{ \"layers\": 3 }"),
            "healed.effect.json",
        ),
        (
            "a shop only its keeper opens",
            game()
                .engine_rows()
                .whole()
                .mark("merchant")
                .row(
                    "shop",
                    "wares",
                    json!({ "name": "Wares", "mark": testkit::mark("merchant") }),
                )
                .file("broken.npc.json", keeping.to_string()),
            "broken.npc.json",
        ),
    ];
    for (case, game, broken) in cases {
        let report = game.try_load().err().expect("refused");

        let files: Vec<&str> = report
            .errors
            .iter()
            .map(|error| error.file.as_str())
            .collect();
        assert!(
            !files.is_empty() && files.iter().all(|file| file.starts_with(broken)),
            "{case}: only {broken} is reported\n{report}"
        );
    }
}

#[test]
fn content_that_pays_out_items_needs_mail_for_what_a_bag_has_no_room_for() {
    let paying = |mail: bool| {
        let gift = json!({ "script": chain(json!({ "when_talked_to": { "reach": 2.0 } }), json!([
            { "give": { "item": path("item", "ore"), "who": told("player") } },
        ])) });
        let taking = json!({ "script": chain(json!({ "when_talked_to": { "reach": 2.0 } }), json!([
            { "take": { "items": [{ "item": path("item", "ore") }], "who": told("player") } },
        ])) });
        let errand = json!({
            "name": "Errand", "category": "Errands", "blurb": "Errand",
            "goals": [{ "bring": { "item": path("item", "ore") } }],
            "hand_over": "Here.",
            "reward": { "items": [{ "item": path("item", "ore") }] },
        });
        game()
            .edit_settings(|settings| {
                if !mail {
                    settings["mail"] = json!(null);
                }
            })
            .item("ore", json!({ "category": "material" }))
            .npc("giver", 10.0, gift)
            .npc("taker", 10.0, taking)
            .quest("errand", errand)
            .try_load()
    };
    let refused = |report: LoadReport| -> Vec<String> {
        report
            .errors
            .into_iter()
            .filter(|error| error.problem.rule == "delivers items without mail")
            .map(|error| error.file)
            .collect()
    };

    assert_eq!(
        refused(paying(false).err().expect("refused")),
        [path("quest", "errand"), path("npc", "giver")],
        "a script that gives and a quest that rewards items, never one that only takes"
    );
    assert_eq!(
        paying(true).err().map(refused).unwrap_or_default(),
        Vec::<String>::new(),
        "with messages, what has no room is sent"
    );
}

fn kind_of(file: &str) -> String {
    let (_, of_its_type) = file.split_once('.').unwrap_or(("", file));
    of_its_type.replace(|letter: char| letter.is_ascii_digit(), "")
}

fn rules_in<'a>(report: &'a LoadReport, file: &str) -> Vec<(&'a str, &'a str)> {
    report
        .errors
        .iter()
        .filter(|error| error.file == file)
        .map(|error| (error.problem.rule, error.problem.expected.as_str()))
        .collect()
}

#[test]
fn a_vfx_is_played_filling_only_the_parameters_its_row_declares_as_they_are_declared() {
    let shine = || {
        game().vfx("shine").edit("effect", "shine", |shine| {
            shine["params"] = json!({ "tint": [255, 255, 255] });
        })
    };
    let undeclared = shine().resource("ore", 5).rarity(
        "fine",
        json!({ "lies_with": { "effect": path("effect", "shine"), "params": { "glow": 1.0 } } }),
    );
    let of_another_kind = shine()
        .asset("icons/status.png", testkit::png(1, 1))
        .status(
            "lit",
            json!({
                "name": "Lit",
                "icon": "icons/status.png",
                "description": "Lit.",
                "kind": "buff",
                "effect": { "effect": path("effect", "shine"), "params": { "tint": 0.5 } },
            }),
        );
    let by_a_script = shine().npc(
        "glinter",
        10.0,
        json!({ "script": chain(json!({ "when_started": {} }), json!([{ "show": {
            "play": { "effect": path("effect", "shine"), "params": { "tint": 0.5 } },
            "at": { "type": "creature" },
        } }])) }),
    );
    let cases = [
        (
            by_a_script,
            "glinter.npc.json",
            "wrong parameter kind",
            "/script/nodes/show/show",
        ),
        (
            undeclared,
            RULES_FILE,
            "undeclared parameter",
            "/rarities/1/lies_with/params/glow",
        ),
        (
            of_another_kind,
            "lit.status_effect.json",
            "wrong parameter kind",
            "/effect/params/tint",
        ),
    ];
    for (game, file, rule, field) in cases {
        refused(game, file, rule, field);
    }
}

/// Holds `game` to being refused by `rule` at `field` of `file`.
fn refused(game: Game, file: &str, rule: &str, field: &str) {
    let report = game.try_load().err().expect("refused");
    let found = report.errors.iter().any(|error| {
        error.file == file
            && error.problem.rule == rule
            && matches!(&error.at, ErrorPlace::Json { pointer, .. } if pointer == field)
    });
    assert!(found, "{file} {rule} at {field}\n{report}");
}

#[test]
fn an_effects_layers_draw_within_its_length_and_only_with_what_it_and_their_shaders_declare() {
    let light = json!({ "type": "light", "color": [255, 255, 255], "intensity": { "keys": [[0.0, 1.0]] }, "radius": 4.0 });
    let with = |field: &str, value: Value| {
        let mut layer = light.clone();
        layer[field] = value;
        layer
    };
    let cases = [
        (
            "layer past the end",
            "/layers/0/time",
            with("time", json!({ "delay": 0.4, "lasts": 1.0 })),
        ),
        (
            "undeclared parameter",
            "/layers/0/color",
            with("color", json!({ "color": "hue" })),
        ),
        (
            "wrong parameter kind",
            "/layers/0/color",
            with("color", json!({ "color": "wide" })),
        ),
        (
            "no socket",
            "/layers/0/place/anchor",
            with("place", json!({ "anchor": "socket" })),
        ),
        (
            "keys out of order",
            "/layers/0/intensity/keys/1/0",
            with("intensity", json!({ "keys": [[0.5, 1.0], [0.2, 0.0]] })),
        ),
    ];
    for (rule, field, layer) in cases {
        let effect = json!({ "lasts": 1.0, "params": { "wide": true }, "layers": [layer] });
        let game = game().row("effect", "glow", effect);
        refused(game, "glow.effect.json", rule, field);
    }

    let empty = game().row("effect", "still", json!({ "lasts": 2.0 }));
    if let Err(report) = empty.try_load() {
        panic!("an effect of no layers yet loads:\n{report}");
    }
}

#[test]
fn a_vfx_shader_is_held_to_its_source_its_parameters_and_the_layers_that_fill_them() {
    let blank = Stage::EFFECT.spec().blank;
    let shader =
        |params: Value| Game::new().shader_with("tint", json!({ "params": params }), blank);
    let file = "tint.shader.wgsl";
    let number = json!({ "default": 0.6, "min": 0.0, "max": 1.0 });

    refused(
        shader(json!({ "_color": { "default": [255, 255, 255] } })),
        file,
        "invalid parameter name",
        "/params/_color",
    );
    refused(
        shader(json!({ "amount": { "default": 0.6, "min": 0.0 } })),
        file,
        "range missing",
        "/params/amount/max",
    );
    let many: BTreeMap<String, Value> = (0..33)
        .map(|at| (format!("p{at}"), number.clone()))
        .collect();
    refused(shader(json!(many)), file, "out of range", "/params");
    refused(
        Game::new().shader_with("tint", json!({ "reach": "wobble" }), blank),
        file,
        "no such number",
        "/reach",
    );
    refused(
        shader(json!({ "amount": number })).row(
            "effect",
            "healed",
            json!({
                "lasts": 0.35,
                "layers": [{
                    "type": "shader",
                    "shader": path("shader", "tint"),
                    "on": { "type": "body" },
                    "blend": "add",
                    "params": { "amount": 0.5, "glow": 1.0 },
                }],
            }),
        ),
        "healed.effect.json",
        "unknown shader parameter",
        "/layers/0/params/glow",
    );

    let fields = json!({ "params": { "amount": number } });
    let broken = Game::new().shader_with(
        "tint",
        fields,
        "fn fx(i: FxIn) -> vec4<f32> {\n    return oops;\n}\n",
    );
    let written = String::from_utf8(broken.folder().files[file].to_vec()).expect("text");
    let line = 1 + written
        .lines()
        .position(|line| line.contains("oops"))
        .expect("its line");
    let report = broken.try_load().err().expect("refused");
    let error = report
        .errors
        .iter()
        .find(|error| error.file == file)
        .expect("the shader is refused");
    assert_eq!(error.problem.rule, "shader does not compile");
    assert!(
        matches!(error.at, ErrorPlace::Text { line: at, .. } if at == line),
        "at its line of the file, its comment counted: {:?}",
        error.at
    );
}

#[test]
fn a_shader_that_moves_the_prop_it_draws_says_how_far() {
    let drawn = "fn vfx(uv: vec2<f32>) -> vec4<f32> {\n    return sample(uv);\n}\n";
    let swaying = |by: &str| {
        format!(
            "{drawn}fn sway(world: vec3<f32>, uv: vec2<f32>) -> vec3<f32> {{\n    return {by};\n}}\n"
        )
    };
    let load = |reach: Option<&str>, code: &str| {
        let mut fields = json!({
            "stage": "prop",
            "params": { "spread": { "default": 0.0, "min": 0.0, "max": 1.0 } },
        });
        if let Some(reach) = reach {
            fields["reach"] = json!(reach);
        }
        Game::new().shader_with("swaying", fields, code).try_load()
    };
    let still = [
        "world",
        "world + vec3<f32>(params.spread, 0.0, 0.0) * tint().r",
    ];
    for by in still {
        if let Err(report) = load(None, &swaying(by)) {
            panic!("{by} moves nothing: {report}");
        }
    }
    let by_a_helper = format!(
        "{}fn lifted(world: vec3<f32>) -> vec3<f32> {{\n    return world + vec3<f32>(0.0, sin(weather.time), 0.0);\n}}\n",
        swaying("lifted(world)")
    );
    let moving = [
        swaying("world + vec3<f32>(sin(weather.time), 0.0, 0.0)"),
        swaying("world + vec3<f32>(sin(globals.time), 0.0, 0.0)"),
        swaying("world + vec3<f32>(wind_lean(world.xz), 0.0)"),
        by_a_helper,
    ];
    for code in &moving {
        let report = load(None, code).err().expect("a moving shader is refused");
        let error = (report.errors.iter())
            .find(|error| error.problem.rule == "shader doesn't say how far it moves")
            .unwrap_or_else(|| panic!("told that it moves untold: {report}"));
        assert!(
            matches!(error.at, ErrorPlace::Text { .. }),
            "at the function that moves it: {:?}",
            error.at
        );
        if let Err(report) = load(Some("spread"), code) {
            panic!("a shader that says how far it moves loads: {report}");
        }
    }
}

#[test]
fn a_whole_game_has_its_settings_and_something_in_every_slot_that_can_do_the_slots_job() {
    let report = Game::new()
        .remove(SETTINGS_FILE)
        .whole()
        .try_load()
        .err()
        .expect("refused");
    let error = report
        .errors
        .iter()
        .find(|error| error.file == SETTINGS_FILE)
        .unwrap_or_else(|| panic!("no error for the settings:\n{report}"));
    assert_eq!(error.problem.rule, "missing file");

    let settings = |change: fn(&mut Value)| {
        let report = game()
            .engine_rows()
            .edit_default("settings", change)
            .vfx("plain")
            .asset("small.png", png(4, 4))
            .whole()
            .try_load()
            .err()
            .expect("refused");
        report.to_string()
    };
    type Change = fn(&mut Value);
    let cases: [(Change, &str); 6] = [
        (
            |settings| {
                let slots = settings["interface"]["cursors"].as_object_mut();
                slots.expect("the cursors").remove("attack");
            },
            "interface.cursors.attack: no picture",
        ),
        (
            |settings| settings["interface"]["effects"]["skill_area"] = json!("plain.effect.json"),
            "needs a boolean named hostile",
        ),
        (
            |settings| settings["interface"]["pops"]["damage_pop"] = json!("pop.shader"),
            "needs a colour named tint",
        ),
        (
            |settings| {
                settings["interface"]["cursors"]["attack"] =
                    json!({ "picture": "small.png", "point": [40, 12] });
            },
            "the point (40, 12) lies outside a picture of 4 × 4",
        ),
        (
            |settings| settings["interface"]["marks"]["talking"] = json!("small.png"),
            "128 × 128 pixels",
        ),
        (
            |settings| {
                settings["interface"]["own_marks"] = json!({ "talking": testkit::mark("news") });
            },
            "talking is a mark of the game's already",
        ),
    ];
    for (change, told) in cases {
        let report = settings(change);
        assert!(report.contains(told), "{told}\n{report}");
    }
}

/// Another program may take a file away while the game loads, after the loader saw that it is there:
/// the load tells of it then.
#[test]
fn a_file_that_goes_while_the_game_loads_is_told_of() {
    let game = one_of_each().folder();
    let of_a_kind: BTreeMap<String, &String> = game
        .files
        .keys()
        .map(|file| (kind_of(file), file))
        .collect();
    let files: Vec<&String> = of_a_kind.into_values().collect();
    let wrong: Vec<String> = files
        .par_iter()
        .flat_map_iter(|file| (1..4).map(move |reads| (*file, reads)))
        .filter_map(|(file, reads)| {
            let folder = Arc::new(Going {
                files: game.clone(),
                going: file.clone(),
                left: AtomicUsize::new(reads),
                missed: AtomicBool::new(false),
            });
            let load = || {
                load_content(
                    folder.clone(),
                    "it did not load",
                    LoadPurpose::Check,
                    testkit::off(),
                )
            };
            let loaded = catch_unwind(AssertUnwindSafe(load));
            let came_to = match loaded {
                Ok(_) if !folder.missed.load(Relaxed) => return None,
                Ok(Ok(_)) => "loads".to_owned(),
                Ok(Err(report)) if named(&report).iter().all(|(told, ..)| told == file) => {
                    return None;
                }
                Ok(Err(report)) => report.to_string(),
                Err(_) => "panics".to_owned(),
            };
            Some(format!("{file}, gone once read {reads} times: {came_to}"))
        })
        .collect();
    assert!(wrong.is_empty(), "{}: {wrong:#?}", wrong.len());
}

/// A tile of the ground that no longer reads once its area is loaded is told as the area is written
/// over ground of another size, or with some of that tile painted: never taken for one the area keeps
/// no more, nor written with the rest of what it held gone.
#[test]
fn a_tile_that_no_longer_reads_is_told_as_its_ground_is_written() {
    let of_side = |side: u32| GroundSize {
        width: side,
        height: side,
    };
    let paint = {
        let mut paint = PaintMap::plain(of_side(64));
        paint.put_block(0, (0, 0), 8, 8, |_, _| Some(1));
        paint
    };
    let game = one_of_each().area("moor", &Map::open(64, 64), json!([]));
    let game = game.tiles("moor", area::PAINT, &paint);
    drop(paint);
    let tile = format!("{}/paint/0_0_0.png", path("area", "moor"));
    let folder = Arc::new(Going {
        files: game.folder(),
        going: tile.clone(),
        left: AtomicUsize::new(usize::MAX),
        missed: AtomicBool::new(false),
    });
    let content = load(
        game.registry(),
        folder.clone(),
        "it did not load",
        LoadPurpose::Play,
        testkit::off(),
    )
    .unwrap_or_else(|report| panic!("{report}"));
    let reader = FolderReader::new(game.registry(), folder.clone());
    let moor = content.by_path::<AreaDef>(&path("area", "moor"));
    let moor = moor.expect("the moor").get(&content);
    let resized = moor.resized(of_side(48));
    folder.left.store(0, Relaxed);
    type Paint = fn(&mut PaintMap);
    let painted = |paint: Paint| {
        let mut painted = moor.clone();
        paint(&mut painted.paint);
        painted.ground_files_changed(moor, &path("area", "moor"))
    };
    let strokes: [(&str, Paint); 2] = [
        ("a block", |paint| {
            paint.put_block(0, (0, 0), 4, 4, |_, _| Some(2))
        }),
        ("a point", |paint| paint.set(0, 0, 2)),
    ];
    for (stroke, paint) in strokes {
        match painted(paint) {
            Ok(_) => panic!("{stroke} is written over all the tile held"),
            Err(error) => assert!(error.to_string().contains(&tile), "{stroke}: {error}"),
        }
    }
    match reader.write(&path("area", "moor"), &resized) {
        Ok(written) => panic!("written, less {:?}", written.removed),
        Err(error) => assert!(error.to_string().contains(&tile), "{error}"),
    }
}

/// The files of a game, one of which is gone once it was read so often.
struct Going {
    files: MemoryFolder,
    going: String,
    left: AtomicUsize,
    /// Whether it was asked for since.
    missed: AtomicBool,
}

impl Going {
    fn is_gone(&self, file: &str) -> bool {
        file == self.going && self.left.load(Relaxed) == 0
    }
}

impl ContentFolder for Going {
    fn name(&self) -> String {
        self.files.name()
    }

    fn entries(&self, dir: &str) -> Vec<FolderEntry> {
        self.files.entries(dir)
    }

    fn read(&self, file: &str) -> io::Result<Vec<u8>> {
        if self.is_gone(file) {
            self.missed.store(true, Relaxed);
            return Err(io::ErrorKind::NotFound.into());
        }
        if file == self.going {
            self.left.fetch_sub(1, Relaxed);
        }
        self.files.read(file)
    }

    fn version(&self, file: &str) -> Option<FileVersion> {
        self.files.version(file).filter(|_| !self.is_gone(file))
    }
}

/// A row of windows no distance apart has no end. The load tells of it where the row is stated, whoever
/// lays a house of the kind: here a saved group that nothing lays.
#[test]
fn a_saved_group_with_a_house_whose_windows_have_no_end_is_told_of_and_ends_the_load() {
    let homes = json!([{
        "type": "building", "building": path("building", "hut"), "at": { "x": 0.0, "y": 0.0 },
        "storeys": [{ "rooms": [[[0, 0], [8, 0], [8, 8], [0, 8]]], "openings": [{ "at": [4, 8] }] }],
    }]);
    let report = village()
        .edit("building", "hut", |hut| {
            hut["windows"] = json!({ "prop": path("prop", "door"), "apart": 0.0, "up": 0.5 });
        })
        .group("homes", homes)
        .try_load()
        .err()
        .expect("refused");
    let told: Vec<(&str, &str)> = (report.errors.iter())
        .map(|error| (&*error.file, error.problem.rule))
        .collect();
    assert_eq!(
        told,
        [(&*path("building", "hut"), "out of range")],
        "{report}"
    );
}
