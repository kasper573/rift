use engine::systems::item::ITEM_RUNNER;
use engine::systems::npc::NPC_RUNNER;
use engine::systems::quest::QUEST_RUNNER;
use engine::systems::shop::SHOP_RUNNER;
use engine::systems::status::{STATUS_EFFECT_RUNNER, StatusEffectDef};
use std::collections::BTreeSet;
use std::sync::Arc;
use ui::egui;

use editor::app::Editor;
use editor::project::{ContentEdit, RowSelection};
use editor::row_form;
use editor::views::class::TREE_PART;
use editor::views::class::inspect as class_inspect;
use editor::views::{character, spreadsheet};
use engine::core::audio::playback::{SfxDef, SfxScalar};
use engine::core::content::fields_file;
use engine::core::math::{Pos, Rgba};
use engine::core::script::ScriptDef;
use engine::core::script::VarValue;
use engine::core::units::{MeterPos, Meters};
use engine::core::vfx::{ColorFill, ParamFill, ParamValue, ShaderLayer, Stage, VfxDef, VfxLayer};
use engine::systems::actor::BodyDef;
use engine::systems::actor::skeleton::{BodyRegion, ClothesGroup};
use engine::systems::class::ClassDef;
use engine::systems::item::ItemDef;
use engine::systems::player::test_character::TestCharacterDef;
use serde_json::{Value, json};
use testkit::{Game, Map, path};

use crate::support::{self, Drawn, Frames, click, drag, key};

#[test]
fn a_test_character_shows_where_it_starts_in_an_area_of_any_size() {
    for (width, height, x, y) in [(8, 8, 1.0, 1.0), (16, 12, 8.0, 6.0), (90, 40, 85.0, 2.0)] {
        let scratch = tempfile::tempdir().expect("scratch");
        let game = Game::new()
            .area(support::AREA, &Map::open(width, height), json!([]))
            .hero(support::AREA, x, y)
            .row(
                "test_character",
                "tester",
                json!({
                    "name": "Tester",
                    "class": path("class", "hero"),
                }),
            )
            .engine_rows()
            .whole();
        let mut editor = support::open(game, &scratch);
        let tester = path("test_character", "tester");

        let drawn = Frames::new(egui::vec2(1600.0, 1000.0))
            .run(Vec::new(), |ui| character::show(&mut editor, ui, &tester));

        assert!(
            drawn.rect(&format!("{x}, {y}")).is_some(),
            "{width}×{height}: {drawn:?}"
        );
    }
}

#[test]
fn a_test_character_set_up_for_a_quest_moment_starts_beside_whom_it_is_with() {
    let (giver, taker) = (Pos::<Meters>::new(2.0, 2.0), Pos::<Meters>::new(6.0, 5.0));
    for (moment, with) in [("just offered", giver), ("ready to hand in", taker)] {
        let scratch = tempfile::tempdir().expect("scratch");
        let resident = |npc: &str, at: Pos<Meters>| json!({ "type": "life", "who": [{ "what": path("npc", npc) }], "at": { "x": at.x, "y": at.y } });
        let talks = |quest: Value| {
            json!({
                "interacted": { "type": "on", "event": "interacted", "verb": "talk", "reach": 2.0, "next": "quest" },
                "quest": quest,
            })
        };
        let letter = path("quest", "letter");
        let game = Game::new()
            .area(
                support::AREA,
                &Map::open(8, 8),
                json!([resident("giver", giver), resident("taker", taker)]),
            )
            .hero(support::AREA, 1.0, 1.0)
            .script(
                "giver_talk",
                "npc",
                talks(json!({ "type": "offer_quest", "quest": letter })),
            )
            .script(
                "taker_talk",
                "npc",
                talks(json!({ "type": "turn_in", "quest": letter })),
            )
            .npc(
                "giver",
                40.0,
                json!([{ "type": "script", "script": path("script", "giver_talk") }]),
            )
            .npc(
                "taker",
                40.0,
                json!([{ "type": "script", "script": path("script", "taker_talk") }]),
            )
            .quest(
                "letter",
                json!({
                    "title": "A Letter",
                    "category": "Errands",
                    "blurb": "A letter",
                    "modules": [
                        { "type": "task", "task": "read", "label": "Read the letter" },
                        { "type": "hand_over", "text": "I read it." },
                    ],
                }),
            )
            .row(
                "test_character",
                "tester",
                json!({
                    "name": "Tester",
                    "class": path("class", "hero"),
                }),
            )
            .engine_rows()
            .whole();
        let mut editor = support::open(game, &scratch);
        let tester = path("test_character", "tester");
        let mut frames = Frames::new(egui::vec2(1600.0, 1000.0));
        let mut draw = |editor: &mut Editor, events: Vec<egui::Event>| {
            frames.run(events, |ui| character::show(editor, ui, &tester))
        };

        let quests = draw(&mut editor, Vec::new()).at("Quests");
        for events in click(quests) {
            draw(&mut editor, events);
        }
        let set_up = draw(&mut editor, Vec::new()).at("Set up for…");
        for events in click(set_up) {
            draw(&mut editor, events);
        }
        let picked = draw(&mut editor, Vec::new()).at(moment);
        for events in click(picked) {
            draw(&mut editor, events);
        }
        draw(&mut editor, Vec::new());
        support::files(&mut editor);

        let character = editor
            .read::<TestCharacterDef>(&tester)
            .expect("a project")
            .expect("the test character reads");
        let Some(start) = character.start else {
            panic!("{moment}: the character starts at a place");
        };
        let apart = start.at.distance(with);
        let spacing = support::spacing(&editor);
        assert!(
            apart >= spacing && apart <= Meters(spacing.0 * 3.0),
            "{moment}: starts at {:?}, beside {with:?}",
            start.at
        );
    }
}

#[test]
fn a_spreadsheet_names_each_row_by_its_file_and_a_cell_is_edited_from_the_keyboard_alone() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = with_rogue(support::game()).row("test_character", "juno", juno());
    let mut editor = support::open(game, &scratch);
    let juno = path("test_character", "juno");
    let mut frames = Frames::new(egui::vec2(1200.0, 900.0));
    let mut press = |editor: &mut Editor, events: Vec<egui::Event>| {
        frames.run(events, |ui| spreadsheet::show(editor, ui, "test_character"))
    };
    let enter = || key(egui::Key::Enter, egui::Modifiers::NONE);
    let typed = |text: &str| vec![egui::Event::Text(text.to_owned())];
    let drawn = press(&mut editor, Vec::new());
    assert!(
        drawn.rect("juno").is_some(),
        "each row is named by its file: {drawn:?}"
    );

    let tab = || key(egui::Key::Tab, egui::Modifiers::NONE);
    editor
        .views
        .spreadsheet
        .view_or_default("test_character")
        .selected = Some((juno.clone(), "name".to_owned()));
    for events in [
        enter(),
        key(egui::Key::A, egui::Modifiers::COMMAND),
        vec![egui::Event::ModifiersChanged(egui::Modifiers::NONE)],
        typed("Tess"),
        enter(),
        tab(),
        typed("rog"),
        key(egui::Key::Escape, egui::Modifiers::NONE),
        enter(),
        typed("rogue"),
        enter(),
        tab(),
        key(egui::Key::A, egui::Modifiers::COMMAND),
        vec![egui::Event::ModifiersChanged(egui::Modifiers::NONE)],
        typed("12"),
        tab(),
    ] {
        press(&mut editor, events);
        press(&mut editor, Vec::new());
    }

    let drawn = press(&mut editor, Vec::new());
    assert!(
        drawn.rect("Tess").is_some() && drawn.rect("juno").is_some(),
        "{drawn:?}"
    );
    let character = editor
        .read::<TestCharacterDef>(&juno)
        .expect("a project")
        .expect("the test character reads");
    let reader = editor.reader().expect("a project");
    assert_eq!(character.name, "Tess");
    assert_eq!(
        character.class.and_then(|class| reader.path_of(class)),
        Some(path("class", "rogue").as_str())
    );
    assert_eq!(character.xp, 12);
}

/// A test character of the hero's class, with a hero's body.
fn juno() -> Value {
    json!({
        "name": "Juno",
        "class": path("class", "hero"),
    })
}

/// A second class beside the hero's, starting with a hero's body.
fn with_rogue(game: testkit::Game) -> testkit::Game {
    game.row(
        "class",
        "rogue",
        json!({
            "name": "Rogue",
            "icon": "icons/hero.png",
            "look": { "body": path("body", "hero") },
            "xp": [0],
            "skill_points": [1],
        }),
    )
}

#[test]
fn a_sounds_volume_slides_only_as_far_as_the_editor_lets_it_in_one_undo_step() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(support::game().sfx("chime"), &scratch);
    let chime = path("sound", "chime");
    let mut frames = Frames::new(egui::vec2(900.0, 700.0));
    let mut show = |editor: &mut Editor, events: Vec<egui::Event>| {
        frames.run(events, |ui| row_form::show_row(editor, ui, "sound", &chime))
    };
    let drawn = show(&mut editor, Vec::new());
    let volume = drawn
        .0
        .iter()
        .filter(|(text, _)| text == "at random")
        .map(|(_, rect)| *rect)
        .min_by(|a, b| a.top().total_cmp(&b.top()))
        .expect("the volume's shapes are drawn");
    let handle = egui::pos2(volume.right() + 60.0, volume.center().y);
    let button = |pressed| egui::Event::PointerButton {
        pos: handle,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let far = egui::pos2(handle.x + 2000.0, handle.y);

    for events in [
        vec![egui::Event::PointerMoved(handle)],
        vec![button(true)],
        vec![egui::Event::PointerMoved(handle + egui::vec2(40.0, 0.0))],
        vec![egui::Event::PointerMoved(far)],
        vec![egui::Event::PointerButton {
            pos: far,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }],
    ] {
        show(&mut editor, events);
    }

    let volume = |editor: &mut Editor| {
        editor
            .read::<SfxDef>(&path("sound", "chime"))
            .expect("a project")
            .expect("the sound reads")
            .volume
    };
    assert_eq!(volume(&mut editor), SfxScalar::Fixed(2.0));
    editor.undo();
    assert_eq!(volume(&mut editor), SfxScalar::Fixed(1.0));
}

#[test]
fn pasting_into_the_spreadsheet_writes_each_cell_its_column_reads_and_skips_the_rest() {
    let text = "12\nplenty".to_owned();
    let shortcut = egui::Event::Key {
        key: egui::Key::V,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::COMMAND,
    };
    let scratch = tempfile::tempdir().expect("scratch");
    let game = ["bribed", "taunted", "fled", "warned"]
        .into_iter()
        .fold(support::game(), |game, name| {
            game.row("test_character", name, juno())
        });
    let mut editor = support::open(game, &scratch);
    let mut frames = Frames::new(egui::vec2(1200.0, 900.0));
    frames.run(Vec::new(), |ui| {
        spreadsheet::show(&mut editor, ui, "test_character")
    });
    let xp = |editor: &mut Editor, character: &str| {
        editor
            .read::<TestCharacterDef>(character)
            .expect("a project")
            .expect("the test character reads")
            .xp
    };
    for (paste, pasted, below) in [
        (vec![egui::Event::Paste(text.clone())], "bribed", "fled"),
        (
            vec![shortcut, egui::Event::Text(text.clone())],
            "taunted",
            "warned",
        ),
    ] {
        let (pasted, below) = (
            path("test_character", pasted),
            path("test_character", below),
        );
        editor
            .views
            .spreadsheet
            .view_or_default("test_character")
            .selected = Some((pasted.clone(), "xp".to_owned()));

        frames.run(paste, |ui| {
            spreadsheet::show(&mut editor, ui, "test_character")
        });

        assert_eq!(xp(&mut editor, &pasted), 12);
        assert_eq!(xp(&mut editor, &below), 0);
    }
}

#[test]
fn a_cells_picker_makes_a_new_file_beside_the_row_and_names_it_in_the_cell() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = support::game().row("test_character", "juno", juno());
    let mut editor = support::open(game, &scratch);
    let juno = path("test_character", "juno");
    let mut frames = Frames::new(egui::vec2(1400.0, 900.0));
    let mut sheet = |editor: &mut Editor, events: Vec<egui::Event>| {
        frames.run(events, |ui| spreadsheet::show(editor, ui, "test_character"))
    };
    sheet(&mut editor, Vec::new());
    editor
        .views
        .spreadsheet
        .view_or_default("test_character")
        .selected = Some((juno.clone(), "class".to_owned()));
    sheet(&mut editor, key(egui::Key::Enter, egui::Modifiers::NONE));
    sheet(&mut editor, Vec::new());
    let drawn = sheet(&mut editor, Vec::new());
    let new = drawn.at("New class…");
    for events in click(new) {
        sheet(&mut editor, events);
    }

    let character = editor
        .read::<TestCharacterDef>(&juno)
        .expect("a project")
        .expect("the test character reads");
    let reader = editor.reader().expect("a project");
    assert_eq!(
        character.class.and_then(|class| reader.path_of(class)),
        Some(path("class", "class").as_str())
    );
}

#[test]
fn a_script_module_added_to_a_row_runs_a_script_of_its_kind_made_for_it_when_none_is_there() {
    let skill_script = || json!({ "used": { "type": "on", "event": "used" } });
    let asking_a_value = json!({
        "runs_on": "item",
        "variables": { "strength": { "type": "number" } },
        "nodes": {},
    });
    for (skill_scripts, item_scripts, named) in [
        (vec![], vec![], path("script", "potion")),
        (vec!["strike_used"], vec![], path("script", "potion")),
        (
            vec!["strike_used"],
            vec!["potion_used"],
            path("script", "potion_used"),
        ),
        (
            vec!["strike_used"],
            vec!["a_brew", "potion_used"],
            path("script", "potion_used"),
        ),
        (
            vec!["strike_used"],
            vec!["a_brew"],
            path("script", "a_brew"),
        ),
    ] {
        let scratch = tempfile::tempdir().expect("scratch");
        let mut game = support::game().item("potion", json!({ "category": "material" }));
        for name in &skill_scripts {
            game = game.script(name, "skill", skill_script());
        }
        for name in &item_scripts {
            game = match *name {
                "a_brew" => game.row("script", name, asking_a_value.clone()),
                _ => game.script(name, "item", json!({})),
            };
        }
        let mut editor = support::open(game, &scratch);
        let potion = path("item", "potion");
        let mut form = RowFrames::new("item", &potion);
        form.run(&mut editor, Vec::new());
        let add = form.run(&mut editor, Vec::new()).at("Add");
        for events in click(add) {
            form.run(&mut editor, events);
        }
        let script = form.run(&mut editor, Vec::new()).choice("Script");
        for events in click(script) {
            form.run(&mut editor, events);
        }
        form.run(&mut editor, Vec::new());

        let item = editor
            .read::<ItemDef>(&potion)
            .expect("a project")
            .expect("the item reads");
        let reader = editor.reader().expect("a project");
        let scripts: Vec<&str> = item
            .scripts
            .iter()
            .filter_map(|module| reader.path_of(module.script))
            .collect();
        assert_eq!(
            scripts,
            [named.as_str()],
            "{skill_scripts:?} {item_scripts:?}"
        );
        let made = editor
            .read::<ScriptDef>(&named)
            .expect("a project")
            .expect("the script reads");
        assert_eq!(made.runs_on, ITEM_RUNNER);
        let module = item.scripts.first();
        let asked: Vec<&String> = made
            .variables
            .iter()
            .filter(|(_, variable)| variable.default.is_none())
            .map(|(name, _)| name)
            .collect();
        assert!(
            module.is_some_and(|module| asked.iter().all(|name| module.values.contains_key(*name))),
            "{named} starts with every value it asks for"
        );
    }

    let scratch = tempfile::tempdir().expect("scratch");
    let game = support::game()
        .file("icons/cap.png", testkit::png(32, 32))
        .file("art/cap_card.png", testkit::png(256, 180))
        .prop("drop", json!([]))
        .npc("orc", 10.0, json!([]));
    let mut editor = support::open(game, &scratch);
    for (table, kind) in [
        ("npc", NPC_RUNNER),
        ("item", ITEM_RUNNER),
        ("status_effect", STATUS_EFFECT_RUNNER),
        ("quest", QUEST_RUNNER),
        ("shop", SHOP_RUNNER),
    ] {
        let row = editor::rows::new_file(&mut editor, table, "Fresh", None)
            .unwrap_or_else(|why| panic!("a fresh {table}: {why}"));
        support::files(&mut editor);

        let made = editor::rows::new_script_module(&mut editor, table, &row)
            .unwrap_or_else(|why| panic!("a fresh {table} takes a script: {why}"));
        support::files(&mut editor);

        let taken_back = editor
            .project
            .as_mut()
            .and_then(|project| project.take_refused());
        assert!(
            taken_back.is_none(),
            "a fresh {table} holds with its script: {:?}",
            taken_back.map(|taken| taken.refusal.sentence())
        );
        let script = editor
            .read::<ScriptDef>(&made)
            .expect("a project")
            .expect("the script reads");
        assert_eq!(script.runs_on, kind, "the script made for a fresh {table}");
    }
}

#[test]
fn a_whole_number_field_refuses_what_its_type_cannot_hold() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = support::game().row("test_character", "juno", juno());
    let game = game.edit("test_character", "juno", |juno| juno["xp"] = json!(100));
    let mut editor = support::open(game, &scratch);
    let juno = path("test_character", "juno");
    let mut form = RowFrames::new("test_character", &juno);
    form.run(&mut editor, Vec::new());
    let xp = form.run(&mut editor, Vec::new()).at("100");

    let drawn = form.type_into(&mut editor, xp, "5.5");

    let held = editor
        .read::<TestCharacterDef>(&juno)
        .expect("a project")
        .expect("the test character reads");
    assert_eq!(held.xp, 100, "a whole number field never rounds a fraction");
    assert!(
        drawn.any(|text| text.contains("a whole number")),
        "it refuses it: {drawn:?}"
    );
}

#[test]
fn a_layers_shader_parameter_lands_in_its_file_as_it_was_typed() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = support::game()
        .shader_with(
            "shake",
            json!({ "params": { "amplitude": { "default": 0.04, "min": 0.0, "max": 0.5 } } }),
            Stage::EFFECT.spec().blank,
        )
        .row(
            "effect",
            "jolt",
            json!({
                "lasts": 0.2,
                "layers": [{
                    "type": "shader",
                    "shader": path("shader", "shake"),
                    "on": { "type": "body" },
                    "blend": "add",
                }],
            }),
        );
    let mut editor = support::open(game, &scratch);
    let jolt = path("effect", "jolt");
    let mut form = RowFrames::new("effect", &jolt);
    form.run(&mut editor, Vec::new());
    let layer = form.run(&mut editor, Vec::new()).at("Shake");
    for events in click(layer) {
        form.run(&mut editor, events);
    }
    let amplitude = form.run(&mut editor, Vec::new()).at("0.04");

    form.type_into(&mut editor, amplitude, "0.05");

    let vfx = editor
        .read::<VfxDef>(&jolt)
        .expect("a project")
        .expect("the effect reads");
    let Some(VfxLayer::Shader(ShaderLayer { params, .. })) = vfx.layers.first() else {
        panic!("a shader layer");
    };
    assert_eq!(params.get("amplitude"), Some(&ParamFill::Number(0.05)));
}

#[test]
fn a_layer_is_timed_by_its_bar_and_its_colour_given_to_whoever_plays_the_effect() {
    let scratch = tempfile::tempdir().expect("scratch");
    let light = json!({
        "type": "light",
        "color": [250, 200, 90],
        "intensity": { "keys": [[0.0, 4.0], [1.0, 0.0]] },
        "radius": 3.0,
        "time": { "lasts": 0.5 },
    });
    let game = support::game().row(
        "effect",
        "spark",
        json!({ "lasts": 2.0, "layers": [light, { "type": "shake", "strength": 0.1, "reach": 4.0 }] }),
    );
    let mut editor = support::open(game, &scratch);
    let spark = path("effect", "spark");
    let mut form = RowFrames::new("effect", &spark);
    let read = |editor: &mut Editor| {
        let vfx = editor.read::<VfxDef>(&spark).expect("a project");
        vfx.expect("the effect reads")
    };
    let before = read(&mut editor);
    form.run(&mut editor, Vec::new());
    let bar = form.run(&mut editor, Vec::new()).at("0.5 s");

    for events in drag(bar, bar + egui::vec2(120.0, 0.0)) {
        form.run(&mut editor, events);
    }

    let timed = read(&mut editor);
    let run = timed.run(&timed.layers[0]);
    assert!(run.delay.0 > 0.0, "it begins later: {run:?}");
    assert_eq!(run.duration.0, 0.5, "and lasts as long");
    assert_eq!(timed.layers[1], before.layers[1], "the other left alone");

    let shared = form.run(&mut editor, Vec::new()).at("in 1 layer");
    for events in click(shared) {
        form.run(&mut editor, events);
    }
    let choose = form
        .run(&mut editor, Vec::new())
        .at("Let whoever plays this choose it");
    for events in click(choose) {
        form.run(&mut editor, events);
    }

    let chosen = read(&mut editor);
    let (name, otherwise) = chosen.params.iter().next().expect("something to choose");
    assert_eq!(
        *otherwise,
        ParamValue::Color(Rgba::from([250, 200, 90, 255]))
    );
    let VfxLayer::Light(light) = &chosen.layers[0] else {
        panic!("a light");
    };
    assert_eq!(light.color.color, ColorFill::Param(name.to_owned()));

    editor.undo();
    assert!(read(&mut editor) == timed, "one step back");
    editor.undo();
    assert!(read(&mut editor) == before, "two steps back");
}

#[test]
fn what_an_effect_lets_others_set_is_set_on_its_player_as_the_kind_the_effect_says() {
    let scratch = tempfile::tempdir().expect("scratch");
    let effect = path("effect", "halo");
    let played = json!({ "effect": effect, "params": { "tint": [120, 220, 170] } });
    let game = support::game()
        .row(
            "effect",
            "halo",
            json!({
                "lasts": 1.0,
                "params": { "tint": [255, 255, 255], "glow": 1.5 },
                "layers": [],
            }),
        )
        .asset("icons/halo.png", testkit::png(16, 16))
        .status(
            "blessed",
            json!({ "name": "Blessed", "icon": "icons/halo.png", "kind": "buff", "start_effect": played }),
        );
    let mut editor = support::open(game, &scratch);
    let blessed = path("status_effect", "blessed");
    let mut form = RowFrames::new("status_effect", &blessed);
    form.run(&mut editor, Vec::new());
    let drawn = form.run(&mut editor, Vec::new());
    assert!(
        !drawn.any(|text| text == "A colour" || text == "Begin again"),
        "each stands as its kind: {drawn:?}"
    );

    form.type_into(&mut editor, drawn.at("#78dcaa"), "#102030");

    let set = |name: &str| {
        let status = editor.read::<StatusEffectDef>(&blessed).expect("a project");
        let status = status.expect("the status reads");
        let play = status.start_effect.as_ref().expect("an effect");
        play.params.get(name).copied()
    };
    let typed = Rgba::from([16, 32, 48, 255]);
    assert_eq!(set("tint"), Some(ParamValue::Color(typed)));
    assert_eq!(set("glow"), None, "the other as the effect has it");
}

#[test]
fn a_script_module_pointed_at_a_script_asking_for_values_starts_them_filled_in() {
    let walled_corner = Map::of(&[
        "##......", "#.......", "........", "........", "........", "........", "........",
        "........",
    ]);
    let scratch = tempfile::tempdir().expect("scratch");
    let asking = json!({
        "runs_on": "item",
        "variables": { "to": { "type": "place" } },
        "nodes": {
            "used": { "type": "on", "event": "used", "next": "warp" },
            "warp": { "type": "warp", "to": { "var": "to" } },
        },
    });
    let game = Game::new()
        .area(support::AREA, &walled_corner, json!([]))
        .hero(support::AREA, 4.0, 4.0)
        .engine_rows()
        .whole()
        .script(
            "potion_used",
            "item",
            json!({ "used": { "type": "on", "event": "used" } }),
        )
        .row("script", "brew", asking)
        .item(
            "potion",
            json!({
                "category": "material",
                "scripts": [{ "script": path("script", "potion_used") }],
            }),
        );
    let mut editor = support::open(game, &scratch);
    let potion = path("item", "potion");
    let mut form = RowFrames::new("item", &potion);
    form.run(&mut editor, Vec::new());
    let card = form.run(&mut editor, Vec::new()).at("Script");
    for events in click(card) {
        form.run(&mut editor, events);
    }
    let chip = form.run(&mut editor, Vec::new()).at("Potion used");
    for events in click(chip) {
        form.run(&mut editor, events);
    }
    let brew = form.run(&mut editor, Vec::new()).at("Brew");

    for events in click(brew) {
        form.run(&mut editor, events);
    }
    form.run(&mut editor, Vec::new());
    support::files(&mut editor);

    let item = editor
        .read::<ItemDef>(&potion)
        .expect("a project")
        .expect("the item reads");
    let reader = editor.reader().expect("a project");
    let modules: Vec<(&str, Vec<&String>)> = item
        .scripts
        .iter()
        .filter_map(|module| {
            Some((
                reader.path_of(module.script)?,
                module.values.keys().collect(),
            ))
        })
        .collect();
    assert_eq!(
        modules,
        [(path("script", "brew").as_str(), vec![&"to".to_owned()])]
    );
}

#[test]
fn a_place_moved_to_another_area_lands_on_walkable_ground_there() {
    let scratch = tempfile::tempdir().expect("scratch");
    let walled_middle = Map::of(&[
        "........", "........", "........", "........", "....#...", "........", "........",
        "........",
    ]);
    let warp = json!({
        "runs_on": "item",
        "variables": { "to": { "type": "place" } },
        "nodes": {
            "used": { "type": "on", "event": "used", "next": "warp" },
            "warp": { "type": "warp", "to": { "var": "to" } },
        },
    });
    let game = support::game()
        .area("hall", &walled_middle, json!([]))
        .row("script", "warp", warp)
        .item(
            "stone",
            json!({
                "category": "material",
                "scripts": [
                    {
                        "script": path("script", "warp"),
                        "values": { "to": { "area": support::area(), "x": 4.0, "y": 4.0 } },
                    },
                ],
            }),
        );
    let mut editor = support::open(game, &scratch);
    let stone = path("item", "stone");
    let mut form = RowFrames::new("item", &stone);
    form.run(&mut editor, Vec::new());
    let card = form.run(&mut editor, Vec::new()).at("Script");
    for events in click(card) {
        form.run(&mut editor, events);
    }
    let chip = form.run(&mut editor, Vec::new()).at(support::AREA);
    for events in click(chip) {
        form.run(&mut editor, events);
    }
    let hall = form.run(&mut editor, Vec::new()).at("hall");

    for events in click(hall) {
        form.run(&mut editor, events);
    }
    form.run(&mut editor, Vec::new());
    support::files(&mut editor);

    let refused = editor
        .project
        .as_mut()
        .and_then(|project| project.take_refused());
    assert!(
        refused.is_none(),
        "{:?}",
        refused.map(|taken| taken.refusal.sentence())
    );
    let item = editor
        .read::<ItemDef>(&stone)
        .expect("a project")
        .expect("the item reads");
    let reader = editor.reader().expect("a project");
    let place = item
        .scripts
        .iter()
        .find_map(|module| match module.values.get("to") {
            Some(VarValue::Place(place)) => Some(place),
            _ => None,
        });
    assert!(
        place
            .map(|place| place
                .downcast_ref::<engine::systems::area::Place>()
                .expect("a place"))
            .is_some_and(
                |place| reader.path_of(place.area) == Some(path("area", "hall").as_str())
                    && (place.at.x, place.at.y) != (4.0, 4.0)
            ),
        "the place moved into the hall, off its wall"
    );
}

#[test]
fn the_keys_walk_a_picker_list_past_what_it_shows_and_pick_what_they_reach() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut game = support::game();
    for index in 0..30 {
        game = game.vfx(&format!("aglow_{index:02}"));
    }
    let blast = path("effect", "blast");
    let game = game.row(
        "effect",
        "blast",
        json!({ "lasts": 1.0, "on_actors_inside": path("effect", "aglow_00") }),
    );
    let mut editor = support::open(game, &scratch);
    let mut form = RowFrames::new("effect", &blast);
    form.run(&mut editor, Vec::new());
    let chip = form.run(&mut editor, Vec::new()).at("Aglow 00");
    for events in click(chip) {
        form.run(&mut editor, events);
    }

    let mut drawn = Drawn::default();
    for events in std::iter::repeat_n(key(egui::Key::ArrowDown, egui::Modifiers::NONE), 20)
        .chain(std::iter::repeat_n(Vec::new(), 10))
    {
        drawn = form.run(&mut editor, events);
    }
    form.run(&mut editor, key(egui::Key::Enter, egui::Modifiers::NONE));

    assert!(drawn.rect("Aglow 20").is_some(), "{drawn:?}");
    let read = editor.read::<VfxDef>(&blast).expect("a project");
    let inside = read.expect("the effect reads").on_actors_inside;
    let reader = editor.reader().expect("a project");
    assert_eq!(
        inside.and_then(|inside| reader.path_of(inside)),
        Some(path("effect", "aglow_20").as_str())
    );
}

#[test]
fn an_item_added_to_a_list_of_names_or_files_is_the_next_one_not_listed() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = support::game()
        .clothes("hero", "head", &["hood"])
        .clothes("hero", "torso", &["shirt"])
        .edit("body", "hero", |hero| {
            let sway = json!({ "from": ["body"], "amplitude": 0.1, "hz": 1.0, "lag": 0.1 });
            hero["sways"] = json!([sway]);
        });
    let started = path("area", support::AREA);
    let game = game
        .area("cave", &Map::open(8, 8), json!([]))
        .row(
            "test_character",
            "tester",
            json!({ "name": "Tester", "class": path("class", "hero"), "known_areas": [started.clone()] }),
        );
    let mut editor = support::open(game, &scratch);
    let press = |editor: &mut Editor, form: &mut RowFrames, text: &str| {
        form.run(editor, Vec::new());
        let at = form.run(editor, Vec::new()).at(text);
        for events in click(at) {
            form.run(editor, events);
        }
        support::settled(editor);
    };
    let hero = path("body", "hero");
    let mut form = RowFrames::new("body", &hero);
    press(&mut editor, &mut form, "Cover");
    press(&mut editor, &mut form, "Sway 1");
    let joints: BTreeSet<String> = (testkit::rig().nodes.into_iter())
        .map(|node| node.name)
        .collect();
    for _ in &joints {
        press(&mut editor, &mut form, "From");
    }
    let body = editor.read::<BodyDef>(&hero).expect("a project");
    let body = body.expect("the body reads");
    let covered: Vec<&str> = body.wardrobe[&ClothesGroup::new("head")]
        .covers
        .iter()
        .map(BodyRegion::as_str)
        .collect();
    assert_eq!(
        covered,
        ["head", "torso"],
        "a region the body has clothes for, though others can be made up here"
    );
    let from = &body.sways[0].from;
    assert_eq!(from.len(), joints.len(), "none once all are listed");
    let from: BTreeSet<String> = from.iter().map(ToString::to_string).collect();
    assert_eq!(from, joints, "each joint is the next not listed");

    let tester = path("test_character", "tester");
    let mut form = RowFrames::new("test_character", &tester);
    press(&mut editor, &mut form, "Known area");
    let reader = editor.reader().expect("a reader");
    let read = editor.read::<TestCharacterDef>(&tester);
    let known = read.expect("a project").expect("the character reads");
    let known: Vec<&str> = (known.known_areas.iter())
        .filter_map(|area| reader.path_of(*area))
        .collect();
    assert_eq!(
        known,
        [started, path("area", "cave")],
        "an area added is the nearest not listed yet"
    );
}

/// The form of one row drawn frame after frame, as the editor draws it.
struct RowFrames {
    frames: Frames,
    table: String,
    key: String,
}

impl RowFrames {
    fn new(table: &str, key: &str) -> RowFrames {
        RowFrames {
            frames: Frames::new(egui::vec2(900.0, 2000.0)),
            table: table.to_owned(),
            key: key.to_owned(),
        }
    }

    fn run(&mut self, editor: &mut Editor, events: Vec<egui::Event>) -> Drawn {
        self.frames.run(events, |ui| {
            row_form::show_row(editor, ui, &self.table, &self.key)
        })
    }

    /// Clicks at `at`, types `text` over what is there and presses Enter, giving what the form
    /// draws once that settles.
    fn type_into(&mut self, editor: &mut Editor, at: egui::Pos2, text: &str) -> Drawn {
        for events in click(at).into_iter().chain([
            key(egui::Key::A, egui::Modifiers::COMMAND),
            vec![egui::Event::Text(text.to_owned())],
            key(egui::Key::Enter, egui::Modifiers::NONE),
            Vec::new(),
        ]) {
            self.run(editor, events);
        }
        self.run(editor, Vec::new())
    }
}

#[test]
fn a_skill_requirement_added_to_a_tree_node_starts_at_a_node_it_may_require() {
    let scratch = tempfile::tempdir().expect("scratch");
    let passive = |name: &str| json!({ "name": name, "icon": "icons/cap.png", "points": [1] });
    let game = support::game()
        .file("icons/cap.png", testkit::png(16, 16))
        .row("skill", "guard", passive("Guard"))
        .row("skill", "brace", passive("Brace"))
        .row(
            "class",
            "hero",
            json!({
                "name": "Hero",
                "icon": "icons/hero.png",
                "look": { "body": path("body", "hero") },
                "xp": [0],
                "skill_points": [1],
                "tree": [
                    { "key": "guard", "skill": path("skill", "guard"), "at": [0.0, -0.428571] },
                    { "key": "brace", "skill": path("skill", "brace"), "at": [0.0, 0.285714] },
                ],
            }),
        );
    let mut editor = support::open(game, &scratch);
    let class = path("class", "hero");
    let selection = RowSelection::parts("class", &class, vec![format!("{TREE_PART}brace")]);
    let mut frames = Frames::new(egui::vec2(1600.0, 1000.0));
    let mut inspect = |editor: &mut Editor, events: Vec<egui::Event>| {
        frames.run(events, |ui| class_inspect::show(editor, ui, &selection))
    };
    inspect(&mut editor, Vec::new());
    let add = inspect(&mut editor, Vec::new()).at("+ add requirement");
    for events in click(add) {
        inspect(&mut editor, events);
    }
    let skill = inspect(&mut editor, Vec::new()).at("Skill");
    for events in click(skill) {
        inspect(&mut editor, events);
    }
    support::files(&mut editor);

    let refused = editor
        .project
        .as_mut()
        .and_then(|project| project.take_refused());
    assert!(
        refused.is_none(),
        "{:?}",
        refused.map(|taken| taken.refusal.sentence())
    );
    let hero = editor
        .read::<ClassDef>(&class)
        .expect("a project")
        .expect("the class reads");
    let reader = editor.reader().expect("a project");
    let brace = hero.tree.node("brace").expect("the node");
    let first: Vec<Option<&str>> = brace
        .after
        .iter()
        .map(|first| reader.path_of(first.skill))
        .collect();
    assert_eq!(first, [Some(path("skill", "guard").as_str())]);
}

#[test]
fn a_sheet_shows_each_row_as_its_file_holds_it_after_any_edit() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = support::game().row("test_character", "bribed", juno()).row(
        "test_character",
        "fled",
        juno(),
    );
    let mut editor = support::open(game, &scratch);
    let shown = |editor: &mut Editor| -> Vec<(String, Option<String>)> {
        let (rows, columns, _, _) = spreadsheet::shown_rows(editor, "test_character");
        let xp = columns
            .iter()
            .find(|column| column.title == "xp")
            .expect("a column of the experience");
        rows.iter()
            .map(|row| (row.key.clone(), xp.text(row)))
            .collect()
    };
    let before = shown(&mut editor);
    let [bribed, fled, warned] =
        ["bribed", "fled", "warned"].map(|name| path("test_character", name));
    let row = |rows: &[(String, Option<String>)], key: &str| {
        rows.iter()
            .find(|(row, _)| row == key)
            .cloned()
            .expect("a row")
    };

    let edit = ContentEdit::new("Give it experience");
    assert!(
        editor.change(edit, &fled, |character: &mut TestCharacterDef| {
            character.xp = 12;
            Ok(())
        })
    );
    let after = shown(&mut editor);
    assert_ne!(row(&after, &fled), row(&before, &fled), "the edited row");
    assert_eq!(
        row(&after, &bribed),
        row(&before, &bribed),
        "a row left alone"
    );

    let mut edit = ContentEdit::new("Add a test character");
    edit.write(
        fields_file(&warned),
        Arc::from(serde_json::to_vec_pretty(&juno()).expect("json")),
    );
    assert!(editor.apply(edit));
    let added = shown(&mut editor);
    assert!(added.iter().any(|(key, _)| *key == warned));
    assert_eq!(
        row(&added, &fled),
        row(&after, &fled),
        "a row kept as edited"
    );

    editor.undo();
    editor.undo();
    assert_eq!(shown(&mut editor), before, "both edits undone");
}
