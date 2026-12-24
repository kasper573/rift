use std::collections::BTreeMap;

use bevy::math::Vec3;
use engine::core::content::gltf::placeholder_body;
use engine::core::content::{Content, ErrorPlace, LoadReport, RULES_FILE, SETTINGS_FILE};
use engine::core::ground::{GroundSize, PaintMap, TileKey};
use engine::core::vfx::Stage;
use engine::systems::actor::model::MAX_CHARACTER_TRIANGLES;
use engine::systems::area::prop::MAX_PROP_TRIANGLES;
use engine::systems::area::{self, AreaDef};
use serde_json::{Value, json};
use testkit::{
    BoxedNode, Game, Map, ROCK, TURF, body_clips, glb_of, named_boxes_glb, path, png, rig,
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
                let bytes = paint.encode_tile(key).expect("a tile of the paint");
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
        area::load(content, ridge).paint.value_at(1, 60, 5)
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

/// A model is refused at its row when it draws over the style's budget, or lacks a node its prop
/// names: a door's leaf.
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
            json!({ "title": "Errand", "category": "Errands", "blurb": "Errand", "modules": [] }),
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
            light(json!({ "type": "at_least", "a": { "type": "level" }, "b": 3 })),
            Some("reads a character"),
        ),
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
            .npc("wolf", 20.0, json!([]))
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

    let notice = |sign: Value| {
        let mut notice = json!({ "text": "Gone home." });
        notice
            .as_object_mut()
            .expect("the notice")
            .extend(sign.as_object().expect("fields").clone());
        notice
    };
    let own_sign = json!({ "sign": path("prop", "board") });
    let talks = json!({ "type": "script", "script": path("script", "wolf_talk") });
    for (modules, sign, refused) in [
        (json!([{ "type": "absence" }]), false, None),
        (
            json!([{ "type": "absence", "spans": [{ "time": "Night" }, { "time": "Day" }] }]),
            false,
            None,
        ),
        (
            json!([{ "type": "absence", "spans": [{ "time": "Night", "notice": notice(json!({})) }] }]),
            true,
            None,
        ),
        (
            json!([talks, { "type": "absence", "spans": [{ "time": "Night", "notice": notice(own_sign.clone()) }] }]),
            false,
            None,
        ),
        (
            json!([{ "type": "absence", "spans": [{ "time": "Nite" }] }]),
            false,
            Some("unknown time of day"),
        ),
        (
            json!([{ "type": "absence", "spans": [{ "time": "Night" }, { "time": "Night" }] }]),
            false,
            Some("listed twice"),
        ),
        (
            json!([talks, { "type": "absence", "spans": [{ "time": "Night", "notice": notice(json!({})) }] }]),
            false,
            Some("no sign"),
        ),
        (
            json!([{ "type": "absence", "spans": [{ "time": "Night", "notice": notice(own_sign.clone()) }] }]),
            false,
            Some("no reach"),
        ),
    ] {
        let loaded = game()
            .asset("icons/time.png", png(1, 1))
            .prop("board", json!([]))
            .npc("wolf", 20.0, modules.clone())
            .script(
                "wolf_talk",
                "npc",
                json!({
                    "interacted": { "type": "on", "event": "interacted", "verb": "talk", "reach": 2.0, "next": "growl" },
                    "growl": testkit::dialogue("Grr.", json!([])),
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
        assert_eq!(rules, Vec::from_iter(refused), "an absence of {modules}");
    }
}

#[test]
fn a_file_that_did_not_load_is_reported_alone() {
    let dressing = json!({
        "started": { "type": "on", "event": "started", "next": "dress" },
        "dress": { "type": "set_appearance", "look": { "body": path("body", "giant") } },
    });
    let keeping = json!({
        "interacted": { "type": "on", "event": "interacted", "verb": "talk", "reach": 2.0, "next": "shop" },
        "shop": { "type": "open_shop", "shop": path("shop", "wares") },
    });
    let waves = json!({
        "done": { "type": "on", "event": "rounds_over", "life": "waves", "next": "reward" },
        "reward": { "type": "wake_life", "life": "reward" },
    });
    let round = json!({ "who": [{ "what": path("npc", "leech") }], "count": 1 });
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
                .npc("leech", 10.0, json!([]))
                .area(
                    "vault",
                    &Map::open(20, 20),
                    json!([
                        { "type": "script", "script": path("script", "waves") },
                        { "type": "life", "name": "waves", "waves": { "rounds": [round] } },
                        {
                            "type": "life",
                            "name": "reward",
                            "waves": { "waits": true, "rounds": [round] },
                        },
                    ]),
                )
                .script("waves", "area", waves),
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
            "an npc naming a script",
            game()
                .row(
                    "script",
                    "broken",
                    json!({ "runs_on": "npc", "nodes": { "on": { "type": "no_such_node" } } }),
                )
                .npc(
                    "guard",
                    10.0,
                    json!([{ "type": "script", "script": path("script", "broken") }]),
                ),
            "broken.script.json",
        ),
        (
            "an npc dressed by its script in a body whose clip is not there",
            game()
                .body("giant", 4.0)
                .plays("giant", json!({ "run": "sprint" }))
                .npc(
                    "guard",
                    10.0,
                    json!([{ "type": "script", "script": path("script", "dress") }]),
                )
                .script("dress", "npc", dressing),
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
                .script("keeping", "npc", keeping)
                .file("broken.npc.json", "{ \"name\": 3 }"),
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
        let gift = json!({
            "interacted": { "type": "on", "event": "interacted", "verb": "talk", "reach": 2.0, "next": "give" },
            "give": { "type": "items", "give": [{ "item": path("item", "ore") }] },
        });
        let taking = json!({
            "interacted": { "type": "on", "event": "interacted", "verb": "talk", "reach": 2.0, "next": "take" },
            "take": { "type": "items", "take": [{ "item": path("item", "ore") }] },
        });
        let errand = json!({
            "title": "Errand", "category": "Errands", "blurb": "Errand",
            "modules": [{ "type": "reward", "items": [{ "item": path("item", "ore") }] }],
        });
        let script = |name: &str| json!([{ "type": "script", "script": path("script", name) }]);
        game()
            .edit_settings(|settings| {
                if !mail {
                    settings["mail"] = json!(null);
                }
            })
            .item("ore", json!({ "category": "material" }))
            .script("gift", "npc", gift)
            .script("taking", "npc", taking)
            .npc("giver", 10.0, script("gift"))
            .npc("taker", 10.0, script("taking"))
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

#[test]
fn a_game_of_only_what_the_engine_requires_loads_as_a_whole_one() {
    let loaded = game().engine_rows().whole().try_load();

    if let Err(report) = loaded {
        panic!("{report}");
    }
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
    let by_a_script = shine()
        .npc(
            "glinter",
            10.0,
            json!([{ "type": "script", "script": path("script", "glint") }]),
        )
        .script(
            "glint",
            "npc",
            json!({
                "started": { "type": "on", "event": "started", "next": "show" },
                "show": { "type": "vfx", "effect": path("effect", "shine"), "params": { "tint": 0.5 } },
            }),
        );
    let cases = [
        (
            by_a_script,
            "glint.script.json",
            "wrong parameter kind",
            "/nodes/show",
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

    let twice = format!(
        "/*{{\"params\": {{\n  \"amount\": {{\"default\": true}},\n  \"amount\": {{\"default\": false}}\n}}}}*/\n{blank}"
    );
    let report = Game::new()
        .file(file, twice)
        .try_load()
        .err()
        .expect("refused");
    assert!(report.to_string().contains("amount"), "{report}");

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
            "needs a yes or no named hostile",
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
