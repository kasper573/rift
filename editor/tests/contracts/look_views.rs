use editor::app::Editor;
use editor::tabs::shown_path;
use editor::views::npc;
use engine::core::content::{Content, ContentFile, FolderReader};
use engine::systems::actor::look::{self, LookChoice};
use engine::systems::actor::model_editor::{ModelEditor, choice_label};
use engine::systems::actor::preset::{LookSource, PresetLook};
use engine::systems::actor::{Appearance, ModelDef};
use engine::systems::messages;
use engine::systems::npc::NpcDef;
use serde_json::json;
use testkit::path;
use ui::egui;

use crate::support::{self, Frames};

#[test]
fn an_npcs_look_is_picked_in_its_view_from_a_preset_or_choice_by_choice() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = support::game().npc("guard", 10.0, json!([]));
    let mut editor = support::open(game, &scratch);
    let key = path("npc", "guard");
    let hero = path("model_preset", "hero");
    let mut frames = Frames::new(egui::vec2(1600.0, 1000.0));
    let mut click = |editor: &mut Editor, text: &str| {
        let drawn = frames.run(Vec::new(), |ui| npc::show(editor, ui, &key));
        for events in support::click(drawn.at(text)) {
            frames.run(events, |ui| npc::show(editor, ui, &key));
        }
        support::settled(editor);
    };

    click(&mut editor, "Use preset…");
    click(&mut editor, shown_path(&hero));
    assert_eq!(
        worn(&mut editor, &key),
        Worn::Preset(hero.clone()),
        "Use preset names the preset in the NPC's file"
    );

    click(&mut editor, "Make own");
    assert_eq!(
        worn(&mut editor, &key),
        Worn::Own(path("model", "hero")),
        "Make own copies the preset's look into the file"
    );

    let guard = body_choice(support::content(&mut editor), "guard");
    click(&mut editor, &guard);
    assert_eq!(
        worn(&mut editor, &key),
        Worn::Own(path("model", "guard")),
        "a choice picked in the model editor lands in the file"
    );
}

/// The look an NPC's file states: the preset it names, or the model of its own look.
#[derive(Debug, PartialEq)]
enum Worn {
    Preset(String),
    Own(String),
}

fn worn(editor: &mut Editor, key: &str) -> Worn {
    support::settled(editor);
    let npc = editor
        .read::<NpcDef>(key)
        .expect("the NPC is in the project")
        .expect("the NPC reads");
    let reader: std::sync::Arc<FolderReader> = editor.reader().expect("a project");
    match &npc.appearance {
        LookSource::Preset(PresetLook { preset }) => {
            Worn::Preset(reader.path_of(*preset).expect("a preset").to_owned())
        }
        LookSource::Own(look) => Worn::Own(reader.path_of(look.model).expect("a model").to_owned()),
    }
}

/// What the model editor calls the choice of the body `model`.
fn body_choice(content: &Content, model: &str) -> String {
    let model = content
        .by_path::<ModelDef>(&path(ModelDef::TABLE, model))
        .expect("the model loads");
    let look = Appearance::of(model);
    let option = ModelEditor::new(&look, None)
        .open_option(content, &look, &[])
        .expect("the body is offered");
    let choices = look::choices(content, &option, &look);
    let index = choices
        .iter()
        .position(|choice| *choice == LookChoice::Model(model))
        .expect("the model is a choice");
    choice_label(&messages::of(content).look, &option, &choices, index)
}
