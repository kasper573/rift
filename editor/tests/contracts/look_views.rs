use editor::app::Editor;
use editor::views::npc;
use engine::core::content::{Content, ContentFile, FolderReader};
use engine::systems::actor::look::{self, LookChoice};
use engine::systems::actor::model_editor::{ModelEditor, choice_label};
use engine::systems::actor::{Appearance, BodyDef};
use engine::systems::messages;
use engine::systems::npc::NpcDef;
use serde_json::json;
use testkit::path;
use ui::egui;

use crate::support::{self, Frames};

#[test]
fn an_npcs_look_is_a_shared_one_or_its_own_choice_by_choice() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = support::game()
        .npc("guard", 10.0, json!({}))
        .row(
            "looks",
            "townsfolk",
            json!({ "name": "Townsfolk", "look": { "body": path("body", "hero") } }),
        )
        .clothes("guard", "head", &["cap", "hood"])
        .edit("body", "guard", |body| {
            body["players_choose"] = json!([{ "clothes": "head" }]);
        });
    let mut editor = support::open(game, &scratch);
    let key = path("npc", "guard");
    let mut frames = Frames::new(egui::vec2(1600.0, 1400.0));
    let mut draw = |editor: &mut Editor, events: Vec<egui::Event>| {
        frames.run(events, |ui| npc::show(editor, ui, &key))
    };
    let mut click = |editor: &mut Editor, text: &str| {
        draw(editor, Vec::new());
        let drawn = draw(editor, Vec::new());
        for events in support::click(drawn.at(text)) {
            draw(editor, events);
        }
        support::settled(editor);
    };

    let hood = piece_choice(support::content(&mut editor), "guard", "hood");
    click(&mut editor, &hood);
    assert_eq!(
        look_of(&mut editor, &key),
        Looked {
            wears: vec!["hood".to_owned()],
            ..Looked::own("guard")
        },
        "a choice picked in the model editor lands in the file"
    );

    click(&mut editor, "its own");
    click(&mut editor, "Townsfolk");
    assert_eq!(
        look_of(&mut editor, &key),
        Looked {
            based_on: Some("townsfolk".to_owned()),
            body: None,
            wears: Vec::new(),
        },
        "a look shared by several is named by its word, and nothing of it is copied"
    );

    click(&mut editor, "Townsfolk");
    click(&mut editor, "its own");
    assert_eq!(
        look_of(&mut editor, &key),
        Looked::own("hero"),
        "a look made its own says what the shared one said"
    );

    click(&mut editor, "Make this a shared look…");
    let shared = look_of(&mut editor, &key).based_on.expect("a shared look");
    assert_ne!(shared, "townsfolk", "a new row of the looks");
    support::content(&mut editor);
}

/// What the look an NPC's file states says, by paths and names.
#[derive(Debug, PartialEq)]
struct Looked {
    based_on: Option<String>,
    body: Option<String>,
    wears: Vec<String>,
}

impl Looked {
    fn own(body: &str) -> Looked {
        Looked {
            based_on: None,
            body: Some(path("body", body)),
            wears: Vec::new(),
        }
    }
}

fn look_of(editor: &mut Editor, key: &str) -> Looked {
    support::settled(editor);
    let npc = editor
        .read::<NpcDef>(key)
        .expect("the NPC is in the project")
        .expect("the NPC reads");
    let reader: std::sync::Arc<FolderReader> = editor.reader().expect("a project");
    let look = &npc.look;
    Looked {
        based_on: look
            .based_on
            .and_then(|id| reader.path_of(id))
            .map(str::to_owned),
        body: look
            .body
            .and_then(|id| reader.path_of(id))
            .map(str::to_owned),
        wears: look
            .wears
            .iter()
            .flatten()
            .map(ToString::to_string)
            .collect(),
    }
}

/// What the model editor calls the choice of the piece `piece` of the body `body`.
fn piece_choice(content: &Content, body: &str, piece: &str) -> String {
    let body = content
        .by_path::<BodyDef>(&path(BodyDef::TABLE, body))
        .expect("the body loads");
    let look = Appearance::of(body);
    let option = ModelEditor::new(&look, None)
        .open_option(content, &look, &[])
        .expect("the clothes are offered");
    let choices = look::choices(content, &option, &look);
    let index = choices
        .iter()
        .position(|choice| match choice {
            LookChoice::Piece(id) => content
                .built::<engine::systems::actor::Pieces>()
                .name(*id)
                .contains(piece),
            _ => false,
        })
        .expect("the piece is a choice");
    choice_label(&messages::of(content).look, &option, &choices, index)
}
