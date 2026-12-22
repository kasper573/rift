use std::sync::Arc;

use editor::app::Editor;
use editor::modal::ModalDialog;
use editor::project::{ContentEdit, ProjectFiles, json_bytes};
use editor::rows;
use editor::views::area::problems;
use engine::core::content::{LoadPurpose, fields_file};
use engine::systems;
use engine::systems::area::AreaDef;
use engine::systems::npc::NpcDef;
use engine::systems::stat::StatKind;
use serde_json::{Value, json};
use testkit::path;

use crate::support;

const FILE: &str = "world/hub.world.json";

fn files_with(json: Value) -> ProjectFiles {
    let mut files = ProjectFiles::default();
    files.insert(FILE.to_owned(), json_bytes(&json));
    files
}

fn pending(edit: &ContentEdit, file: &str) -> Value {
    let change = edit
        .changes
        .iter()
        .find(|change| change.file == file)
        .expect("a pending change for the file");
    serde_json::from_slice(change.bytes.as_ref().expect("written, not removed")).expect("json")
}

#[test]
fn edits_to_one_file_each_land_on_the_last_and_one_finding_no_place_writes_nothing() {
    {
        let files =
            files_with(json!({ "doors": [{ "x": 1.0, "y": 2.0 }, { "x": 3.0, "y": 4.0 }] }));
        let mut edit = ContentEdit::new("move two doors");
        for index in 0..2 {
            let pointer = format!("/doors/{index}");
            edit.update_json(&files, FILE, |json| {
                let place = json.pointer_mut(&pointer)?;
                place["x"] = json!(place["x"].as_f64()? + 10.0);
                Some(())
            })
            .expect("the door is there");
        }
        let written = pending(&edit, FILE);
        assert_eq!(written["doors"][0]["x"], json!(11.0));
        assert_eq!(written["doors"][1]["x"], json!(13.0));
    }
    {
        let files = files_with(json!({ "doors": [] }));
        let mut edit = ContentEdit::new("move a door that is gone");
        let applied = edit.update_json(&files, FILE, |json| {
            json.pointer_mut("/doors/0")?;
            Some(())
        });
        assert!(applied.is_none());
        assert!(edit.changes.is_empty());

        let mut edit = ContentEdit::new("remove, then edit");
        edit.remove(FILE);
        assert!(edit.update_json(&files, FILE, |_| Some(())).is_none());
    }
}

/// A game holding an orc in its area, a chief based on the orc, and what the area's scene says.
fn camp() -> testkit::Game {
    support::game()
        .npc("orc", 10.0, json!([]))
        .row(
            "npc",
            "chief",
            json!({ "based_on": path("npc", "orc"), "name": "Chief" }),
        )
        .edit_scene("area", support::AREA, |scene| {
            *scene = json!([
                { "type": "resident", "npc": path("npc", "orc"), "at": { "x": 4.0, "y": 4.0 } },
                { "type": "resident", "npc": path("npc", "chief"), "at": { "x": 5.0, "y": 4.0 } },
            ]);
        })
}

fn fields(editor: &mut Editor, path: &str) -> Value {
    let fields = support::files(editor).json(&fields_file(path));
    (*fields.unwrap_or_else(|| panic!("{path} is there"))).clone()
}

fn change(editor: &mut Editor, path: &str, change: impl FnOnce(&mut Value)) -> Result<(), String> {
    let files = support::files(editor).clone();
    let mut edit = ContentEdit::new(format!("Change {path}"));
    edit.update_json(&files, &fields_file(path), |fields| {
        change(fields);
        Some(())
    })
    .expect("the file is there");
    editor.try_apply(edit)
}

fn problems(editor: &Editor) -> Vec<String> {
    problems::all(editor)
        .into_iter()
        .map(|problem| problem.text)
        .collect()
}

/// An area holds a creature that loses its look: the edit stays and is listed, the area stands as
/// it did, and all of the game but playing it goes on.
#[test]
fn a_thing_that_loses_what_only_it_can_say_is_listed_and_leaves_the_rest_open_to_work_on() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(camp(), &scratch);
    let orc = path("npc", "orc");
    let look = fields(&mut editor, &orc)["appearance"].clone();
    let area = support::area();
    let standing = |editor: &mut Editor| {
        let read = editor.read::<AreaDef>(&area).expect("a project");
        assert_eq!(read.expect("the area reads").scene.len(), 2);
        let playable = systems::load_content(
            Arc::new(support::files(editor).clone()),
            "it can't be played",
            LoadPurpose::Play,
        );
        playable.map(|_| ()).map_err(|report| {
            let errors = report.errors.iter();
            errors.map(|error| error.file.clone()).collect::<Vec<_>>()
        })
    };
    let lost = |editor: &mut Editor| {
        change(editor, &orc, |orc| {
            orc.as_object_mut().expect("fields").remove("appearance");
        })
        .expect("written")
    };

    lost(&mut editor);
    let project = editor.project.as_mut().expect("a project");
    project.settle();
    assert!(project.take_refused().is_none() && project.loads());
    let listed = problems(&editor);
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert!(listed[0].contains("orc has no appearance"), "{listed:?}");
    assert_eq!(standing(&mut editor), Err(vec![orc.clone()]));

    change(&mut editor, &area, |area| area["max_slope"] = json!(30.0)).expect("written");
    support::settled(&mut editor);
    let refused = change(&mut editor, &orc, |orc| orc["leash"] = json!("far")).expect_err("wrong");
    assert!(refused.contains("wrong type"), "{refused}");
    let project = editor.project.as_mut().expect("a project");
    assert!(project.save().is_ok());
    drop(editor);

    let mut editor = support::reopen(&scratch);
    assert_eq!(problems(&editor).len(), 1, "opened anew it is as it was");
    assert_eq!(standing(&mut editor), Err(vec![orc.clone()]));
    change(&mut editor, &orc, |orc| orc["appearance"] = look).expect("written");
    support::settled(&mut editor);
    assert_eq!(problems(&editor), Vec::<String>::new());
    assert_eq!(standing(&mut editor), Ok(()));
}

/// What a thing takes from its base follows the base through a rename, and becomes its own once
/// the base goes.
#[test]
fn a_base_renamed_is_followed_and_a_base_deleted_leaves_what_it_said() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(camp(), &scratch);
    let (orc, chief) = (path("npc", "orc"), path("npc", "chief"));
    let laid = |editor: &mut Editor| {
        let chief = editor.read::<NpcDef>(&chief).expect("a project");
        let chief = chief.expect("the chief reads");
        (chief.name.clone(), chief.stats.get(StatKind::Health))
    };
    let was = laid(&mut editor);

    rows::rename(&mut editor, &orc, "ork").expect("renamed");
    support::settled(&mut editor);
    assert_eq!(
        fields(&mut editor, &chief),
        json!({ "based_on": path("npc", "ork"), "name": "Chief" })
    );
    assert_eq!(laid(&mut editor), was);

    rows::delete_dialog(&mut editor, vec![path("npc", "ork")]);
    editor.finish_busy();
    let Some(ModalDialog::Delete(dialog)) = editor.dialogs.pop() else {
        panic!("the dialog asks what becomes of the orc in the area");
    };
    support::delete(&mut editor, dialog).expect("deleted");
    support::settled(&mut editor);
    let alone = fields(&mut editor, &chief);
    assert_eq!(alone.get("based_on"), None, "{alone}");
    assert_eq!(laid(&mut editor), was);
}

#[test]
fn a_file_goes_by_where_it_was_made_as_it_moves_and_one_made_or_copied_there_goes_by_its_own() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = support::game()
        .item("sword", json!({ "kind": { "type": "resource" } }))
        .model("orc", 1.8, json!([]))
        .prop("plank", json!({ "type": "none" }));
    let mut editor = support::open(game, &scratch);
    let item = |name: &str| path("item", name);
    let stated = |editor: &mut Editor, path: &str| -> Option<String> {
        let fields = support::files(editor)
            .json(&fields_file(path))
            .unwrap_or_else(|| panic!("{path} is there"));
        fields
            .get("id")
            .map(|id| id.as_str().expect("words").to_owned())
    };
    let rename = |editor: &mut Editor, from: &str, to: &str| {
        rows::rename(editor, from, to).expect("renamed");
        support::settled(editor);
    };
    let make = |editor: &mut Editor, name: &str| {
        let made = rows::new_file(editor, "", "item").expect("made");
        rename(editor, &made, name);
    };
    assert_eq!(stated(&mut editor, &item("sword")), None);

    rename(&mut editor, &item("sword"), "blade");
    assert_eq!(stated(&mut editor, &item("blade")), Some(item("sword")));
    editor.undo();
    assert_eq!(stated(&mut editor, &item("sword")), None);
    editor.redo();
    rename(&mut editor, &item("blade"), "dirk");
    assert_eq!(stated(&mut editor, &item("dirk")), Some(item("sword")));
    rename(&mut editor, &item("dirk"), "sword");
    assert_eq!(
        stated(&mut editor, &item("sword")),
        None,
        "back where it was made"
    );

    rename(&mut editor, &item("sword"), "blade");
    make(&mut editor, "sword");
    let second = format!("{}#2", item("sword"));
    assert_eq!(stated(&mut editor, &item("sword")), Some(second.clone()));
    let copy = rows::duplicate(&mut editor, &item("blade")).expect("copied");
    assert_eq!(
        stated(&mut editor, &copy),
        None,
        "a copy is a thing of its own"
    );
    assert_eq!(stated(&mut editor, &item("blade")), Some(item("sword")));
    rename(&mut editor, &item("sword"), "club");
    assert_eq!(stated(&mut editor, &item("club")), Some(second));
    make(&mut editor, "sword");
    assert_eq!(
        stated(&mut editor, &item("sword")),
        Some(format!("{}#3", item("sword")))
    );
    rename(&mut editor, &path("model", "orc"), "ogre");
    rename(&mut editor, &path("prop", "plank"), "board");
    assert_eq!(
        stated(&mut editor, &path("model", "ogre")),
        Some(path("model", "orc"))
    );
    assert_eq!(
        stated(&mut editor, &path("prop", "board")),
        None,
        "saves name no prop"
    );
    assert!(support::settled(&mut editor).loads());
}
