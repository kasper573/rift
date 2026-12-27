use engine::systems::status::StatusEffectDef;
use std::collections::BTreeSet;
use ui::egui;

use editor::app::Editor;
use editor::project::RowSelection;
use editor::row_form;
use editor::views::area::nodes;
use editor::views::area::{inspect, view_key};
use engine::core::audio::playback::{SfxDef, SfxScalar};
use engine::core::content::ContentFile;
use engine::core::math::Rgba;
use engine::core::vfx::{ColorFill, ParamFill, ParamValue, ShaderLayer, Stage, VfxDef, VfxLayer};
use engine::systems::actor::BodyDef;
use engine::systems::actor::skeleton::{BodyRegion, PieceGroupKey};
use engine::systems::area::group::GroupDef;
use engine::systems::area::{AreaDef, AreaModule};
use engine::systems::player::test_character::TestCharacterDef;
use serde_json::{Value, json};
use testkit::{Map, path};

use crate::support::{self, Drawn, Frames, click, drag, key};

/// A test character of the hero's class, with a hero's body.
fn juno() -> Value {
    json!({
        "name": "Juno",
        "class": path("class", "hero"),
    })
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
        .filter(|(text, _)| text == "fixed")
        .map(|(_, rect)| *rect)
        .min_by(|a, b| a.top().total_cmp(&b.top()))
        .expect("the volume's shapes are drawn");
    let handle = egui::pos2(volume.right() + 90.0, volume.center().y);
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
fn an_item_added_to_a_list_of_names_is_the_next_not_listed_and_of_things_the_one_picked() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = support::game()
        .pieces("hero", "head", &["hood"])
        .pieces("hero", "torso", &["shirt"])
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
    let covered: Vec<&str> = body.wardrobe[&PieceGroupKey::new("head")]
        .covers
        .iter()
        .map(BodyRegion::as_str)
        .collect();
    assert_eq!(
        covered,
        ["head", "torso"],
        "a region the body has pieces for, though others can be made up here"
    );
    let from = &body.sways[0].from;
    assert_eq!(from.len(), joints.len(), "none once all are listed");
    let from: BTreeSet<String> = from.iter().map(ToString::to_string).collect();
    assert_eq!(from, joints, "each joint is the next not listed");

    let tester = path("test_character", "tester");
    let mut form = RowFrames::new("test_character", &tester);
    press(&mut editor, &mut form, "Known area");
    form.run(&mut editor, vec![egui::Event::Text("cave".to_owned())]);
    form.run(&mut editor, Vec::new());
    form.run(&mut editor, key(egui::Key::Enter, egui::Modifiers::NONE));
    support::settled(&mut editor);
    let reader = editor.reader().expect("a reader");
    let read = editor.read::<TestCharacterDef>(&tester);
    let known = read.expect("a project").expect("the character reads");
    let known: Vec<&str> = (known.known_areas.iter())
        .filter_map(|area| reader.path_of(*area))
        .collect();
    assert_eq!(known, [started, path("area", "cave")]);

    let reed = "reed_mace_of_the_low_marsh";
    let strewn = json!([{
        "type": "place",
        "outlines": [[{ "x": 1.0, "y": 1.0 }, { "x": 5.0, "y": 1.0 }, { "x": 5.0, "y": 5.0 }]],
        "scatter": {
            "props": [path("prop", "fern")], "per_square_meter": 1.0, "size": [0.5, 1.0],
        },
    }]);
    let game = support::game()
        .prop("fern", json!([]))
        .prop(reed, json!([]))
        .area("bank", &Map::open(8, 8), strewn);
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(game, &scratch);
    let bank = path("area", "bank");
    editor.views.area.ensure_view(&bank);
    editor.selection = RowSelection::parts("area", &bank, vec!["/0".to_owned()]);
    let mut frames = Frames::new(egui::vec2(480.0, 2400.0));
    let mut panel = |editor: &mut Editor, events: Vec<egui::Event>| {
        support::settled(editor);
        support::pictured(editor, &bank);
        frames.run(events, |ui| {
            inspect::sidebar(editor, ui, &view_key(&bank));
        })
    };
    panel(&mut editor, Vec::new());
    panel(&mut editor, Vec::new());
    let add = panel(&mut editor, Vec::new()).at("Prop");
    for events in click(add) {
        panel(&mut editor, events);
    }
    panel(&mut editor, vec![egui::Event::Text("reed".to_owned())]);
    panel(&mut editor, Vec::new());
    panel(&mut editor, key(egui::Key::Enter, egui::Modifiers::NONE));
    let scene = support::scene(&editor, &bank);
    let AreaModule::Place(place) = &nodes::modules(&scene)[0].module else {
        panic!("a place");
    };
    let project = support::settled(&mut editor);
    let reader = project.reader();
    let props = place.scatter.as_ref().expect("strewn").props.iter();
    let props: Vec<&str> = props.filter_map(|prop| reader.path_of(*prop)).collect();
    assert_eq!(props, [path("prop", "fern"), path("prop", reed)]);

    let mut narrow = Frames::new(egui::vec2(320.0, 2400.0));
    let mut within = None;
    let drawn = support::settle(&mut editor, |editor| {
        narrow.run(Vec::new(), |ui| {
            within = Some(ui.max_rect().right());
            inspect::sidebar(editor, ui, &view_key(&bank));
        })
    });
    let within = within.expect("drawn");
    let past: Vec<_> = (drawn.0.iter())
        .filter(|(_, rect)| rect.right() > within)
        .collect();
    assert!(
        past.is_empty(),
        "a long name pushes nothing out of a narrow panel: {past:?}"
    );
    assert!(drawn.any(|text| text == "0.5"), "{drawn:?}");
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
        if [AreaDef::TABLE, GroupDef::TABLE].contains(&self.table.as_str()) {
            support::pictured(editor, &self.key);
        }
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
