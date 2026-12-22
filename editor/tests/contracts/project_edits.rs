use editor::app::Editor;
use editor::project::{ContentEdit, ProjectFiles, json_bytes};
use editor::rows;
use engine::core::content::fields_file;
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
