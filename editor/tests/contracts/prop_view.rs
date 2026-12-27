use std::cell::RefCell;

use editor::app::Editor;
use editor::project::ContentEdit;
use editor::shown;
use editor::views::prop;
use engine::core::content::{fields_file, gltf};
use engine::core::math::Pos;
use engine::systems::area::prop::{Footprint, PropDef};
use serde_json::json;
use testkit::{box_footprint, path};
use ui::egui;

use crate::support::{self, Frames, drag};

const STONE: &str = "stone";
const SPARK: &str = "spark";

/// The model of the prop at `key`, once the project settles.
fn model_of(editor: &mut Editor, key: &str) -> Vec<u8> {
    let project = support::settled(editor);
    let model = project.read::<PropDef>(key).expect("the prop reads");
    let model = model.model.as_ref().expect("it has a model").path();
    project.files.get(&model).expect("the model").to_vec()
}

fn footprint_of(editor: &Editor, key: &str) -> Footprint {
    editor
        .read::<PropDef>(key)
        .expect("the prop is in the project")
        .expect("the prop reads")
        .footprint
        .clone()
}

#[test]
fn a_fitted_outline_follows_its_model_when_the_model_is_replaced_and_a_drawn_one_stays() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = support::game().prop(STONE, box_footprint(1.0, 1.0));
    let mut editor = support::open(game, &scratch);
    let key = path("prop", STONE);
    let wide = || testkit::box_glb(bevy::math::Vec3::new(3.0, 1.0, 1.0), "stone", [1.0; 4]);

    assert!(prop::replace_model(&mut editor, &key, wide()));
    let drawn = support::settled(&mut editor)
        .read::<PropDef>(&key)
        .expect("the prop reads")
        .footprint
        .clone();
    assert_eq!(
        serde_json::to_value(&drawn).expect("json"),
        box_footprint(1.0, 1.0),
        "an outline drawn by hand is kept"
    );
    assert!(
        gltf::is_signed(&model_of(&mut editor, &key)),
        "a model the editor took in is signed"
    );

    assert!(prop::fit_to_mesh(&mut editor, &key));
    support::settled(&mut editor);
    let (before, fitted) = (model_of(&mut editor, &key), footprint_of(&editor, &key));
    let reach = |footprint: &Footprint| footprint.reach().expect("it takes ground").0;
    assert!(reach(&fitted) > 1.5, "fitted round the model's base");

    let small = testkit::box_glb(bevy::math::Vec3::splat(1.0), "stone", [1.0; 4]);
    assert!(prop::replace_model(&mut editor, &key, small));
    support::settled(&mut editor);
    assert!(
        reach(&footprint_of(&editor, &key)) < 1.0,
        "the outline follows the model it was fitted to"
    );
    editor.undo();
    assert_eq!(
        (model_of(&mut editor, &key), footprint_of(&editor, &key)),
        (before, fitted),
        "undoing brings the old model back, and the outline fitted to it"
    );
}

#[test]
fn an_outline_drawn_and_what_is_dragged_land_in_the_prop_and_undo() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = (support::game().vfx(SPARK)).prop_of(
        STONE,
        testkit::box_glb(bevy::math::Vec3::splat(2.0), "stone", [1.0; 4]),
        json!({
            "footprint": [],
            "effects": [{ "play": { "effect": path("effect", SPARK) } }],
        }),
    );
    let mut editor = support::open(game, &scratch);
    let key = path("prop", STONE);
    let drawn = Footprint(vec![vec![
        Pos::new(-1.0, -1.0),
        Pos::new(1.0, -1.0),
        Pos::new(0.0, 1.0),
    ]]);
    assert!(prop::shape(&mut editor, &key, drawn.clone()));
    support::settled(&mut editor);
    assert_eq!(footprint_of(&editor, &key), drawn);
    assert!(
        !prop::shape(&mut editor, &key, drawn.clone()),
        "the same outline again is no step"
    );
    editor.undo();
    support::settled(&mut editor);
    assert_eq!(footprint_of(&editor, &key), Footprint::default());

    assert!(prop::shape(&mut editor, &key, drawn.clone()));
    support::settled(&mut editor);
    let mut frames = Frames::new(egui::vec2(1600.0, 1000.0));
    support::settle(&mut editor, |editor| {
        frames.run(Vec::new(), |ui| prop::show(editor, ui, &key))
    });
    let mut stands = |editor: &mut Editor, moves: &str, events: Vec<egui::Event>| {
        let told = RefCell::new(None);
        frames.run(events, |ui| {
            shown::begin(ui.ctx(), true, Vec::new());
            prop::show(editor, ui, &key);
            told.replace(shown::pass(ui.ctx()).preview);
        });
        let preview = told.take().expect("the prop is on its stage");
        let mut handles = preview.handles.into_iter();
        let handle = handles.find(|handle| handle.moves == moves);
        handle.expect("a handle of the prop").at
    };
    let by = egui::vec2(30.0, -20.0);
    for moves in ["Corner 3", "Spark"] {
        let from = support::settle(&mut editor, |editor| stands(editor, moves, Vec::new()));
        for events in drag(from, from + by) {
            stands(&mut editor, moves, events);
        }
    }
    support::settled(&mut editor);
    let dragged = footprint_of(&editor, &key);
    assert_eq!(dragged.0[0][..2], drawn.0[0][..2]);
    assert!(
        dragged.0[0][2].x > 0.1 && dragged.0[0][2].y < 0.9,
        "a corner comes along with the pointer that pressed it: {dragged:?}"
    );
    let stone = editor.read::<PropDef>(&key).expect("there").expect("reads");
    let point = stone.effects[0].at.expect("the effect plays at a point");
    assert!(
        point.height.0 > 0.0,
        "and so does the point of an effect: {point:?}"
    );
}

#[test]
fn a_prop_that_lacks_its_model_is_given_one_where_its_page_says_it_is_needed() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = support::game().prop(STONE, json!([]));
    let mut editor = support::open(game, &scratch);
    let key = path("prop", "flask");
    let mut edit = ContentEdit::new("New prop");
    edit.write(fields_file(&key), b"{}".to_vec().into());
    assert!(editor.apply(edit));
    support::files(&mut editor);
    let mut frames = Frames::new(egui::vec2(1600.0, 1000.0));
    let mut offers = |editor: &mut Editor| {
        let mut show = || frames.run(Vec::new(), |ui| prop::show(editor, ui, &key));
        show();
        show().any(|text| text == "Choose a model…")
    };
    assert!(offers(&mut editor));

    let model = testkit::box_glb(bevy::math::Vec3::splat(1.0), "flask", [1.0; 4]);
    assert!(prop::replace_model(&mut editor, &key, model));
    support::settled(&mut editor);
    assert!(gltf::is_signed(&model_of(&mut editor, &key)));
    assert!(
        !footprint_of(&editor, &key).is_none(),
        "nobody walks through it"
    );
    assert!(!offers(&mut editor));
}
