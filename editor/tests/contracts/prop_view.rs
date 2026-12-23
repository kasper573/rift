use editor::app::Editor;
use editor::views::prop;
use engine::core::content::gltf;
use engine::core::math::Pos;
use engine::systems::area::prop::{Footprint, PropDef};
use serde_json::json;
use testkit::{box_footprint, path};

use crate::support;

const STONE: &str = "stone";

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
fn an_outline_drawn_lands_in_the_prop_and_undoes() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = support::game().prop(STONE, json!([]));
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
}
