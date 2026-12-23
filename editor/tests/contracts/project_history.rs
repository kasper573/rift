use std::sync::Arc;

use editor::project::watch::FolderChange;
use editor::project::{
    ContentEdit, EditViewpoint, FileBytes, FileChange, Project, RowSelection, json_bytes,
};
use engine::core::content::SETTINGS_FILE;
use engine::systems::probe::EditorSaved;

use crate::support::{game_folder, open_project};

#[test]
fn an_edit_is_on_disk_once_it_is_checked_and_a_change_made_there_wins_over_what_was_done_before() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let folder = game_folder(scratch.path().join("game"));
    let mut project = open_project(&folder);
    let name_on_disk = || {
        let bytes = std::fs::read(folder.join(SETTINGS_FILE)).expect("the settings");
        let settings: serde_json::Value = serde_json::from_slice(&bytes).expect("json");
        settings["name"].as_str().map(str::to_owned)
    };
    assert_eq!(project.saved(), EditorSaved::Saved);

    for name in ["One", "Two", "Three"] {
        project
            .apply(rename(&project, name), viewpoint())
            .expect("applies");
    }
    assert_eq!(project.saved(), EditorSaved::Saving);
    project.write_out().expect("written");
    assert_eq!(project.saved(), EditorSaved::Saved);
    assert_eq!(name_on_disk().as_deref(), Some("Three"));
    project.undo();
    project.write_out().expect("written");
    assert_eq!(name_on_disk().as_deref(), Some("Two"));

    let note = |project: &mut Project, text: &str| {
        let mut edit = ContentEdit::new(text);
        edit.write("plan.md", Arc::from(text.as_bytes()));
        project.apply(edit, viewpoint()).expect("applies");
    };
    note(&mut project, "Dig");
    project.write_out().expect("written");
    let mut outside = project
        .files
        .json_owned(SETTINGS_FILE)
        .expect("the settings");
    outside["name"] = "Outside".into();
    std::fs::write(folder.join(SETTINGS_FILE), &*json_bytes(&outside)).expect("writes outside");
    let taken = project.outside_changes(FolderChange::Unknown);

    assert_eq!(taken, [SETTINGS_FILE]);
    assert_eq!(project.saved(), EditorSaved::Saved);
    assert_eq!(
        project.history.steps().len(),
        1,
        "only the step after the last that wrote the settings is left to undo"
    );
    project.undo();
    assert!(project.undo().is_none());
    project.write_out().expect("written");
    assert!(!folder.join("plan.md").exists());
    assert_eq!(name_on_disk().as_deref(), Some("Outside"));

    // Changed on disk while an edit here is on its way there, the disk's is kept as well.
    project
        .apply(rename(&project, "Mine"), viewpoint())
        .expect("applies");
    outside["name"] = "Outside again".into();
    std::fs::write(folder.join(SETTINGS_FILE), &*json_bytes(&outside)).expect("writes outside");
    assert!(project.write_out().is_err(), "it is not written over");
    project.outside_changes(FolderChange::Files(Vec::new()));
    project.write_out().expect("nothing is left to write");
    assert_eq!(name_on_disk().as_deref(), Some("Outside again"));
    assert!(project.history.steps().is_empty());
}

#[test]
fn a_write_that_fails_is_told_and_made_again_once_it_can_be() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let folder = game_folder(scratch.path().join("game"));
    let mut project = open_project(&folder);
    // A file where a folder is to be keeps anything from being written in it.
    let in_the_way = folder.join("plans");
    let mut edit = ContentEdit::new("A plan");
    edit.write("plans/dig.md", Arc::from(&b"Dig"[..]));
    project.apply(edit, viewpoint()).expect("applies");
    std::fs::write(&in_the_way, "in the way").expect("written");

    let refusal = project
        .write_out()
        .expect_err("nothing can be written there");
    assert_eq!(refusal.file, "plans/dig.md");
    assert_eq!(project.saved(), EditorSaved::NotSaved);
    std::fs::remove_file(&in_the_way).expect("out of the way");
    project.write_out().expect("written");
    assert_eq!(project.saved(), EditorSaved::Saved);
    assert!(folder.join("plans/dig.md").exists());
}

#[test]
fn a_folder_made_then_filled_is_written_as_the_disk_reads_it_back_and_undo_keeps_it() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let folder = game_folder(scratch.path().join("game"));
    // Listed between the folder and what it holds.
    std::fs::write(folder.join("story.md"), "Dig").expect("written");
    std::fs::create_dir(folder.join("story")).expect("made");
    std::fs::write(folder.join("story/plan.md"), "Dig").expect("written");
    let mut project = open_project(&folder);
    for (file, label) in [
        ("story/ending.md", "New note"),
        ("props/", "New folder"),
        ("props/crate.md", "New note"),
    ] {
        let mut edit = ContentEdit::new(label);
        edit.write(file, FileBytes::from(b"".as_slice()));
        project.apply(edit, viewpoint()).expect("applies");
    }

    project.write_out().expect("written");
    let taken = project.outside_changes(FolderChange::Unknown);

    assert!(taken.is_empty(), "{taken:?}");
    assert_eq!(project.history.steps().len(), 3);
    project.undo();
    assert!(
        project.files.index().folders.contains("props"),
        "the emptied folder stays"
    );

    project.write_out().expect("written");
    let taken = project.outside_changes(FolderChange::Unknown);
    assert!(taken.is_empty(), "{taken:?}");

    // Another program fills the emptied folder before the editor does.
    std::fs::write(folder.join("props/rope.md"), "Long").expect("written");
    let mut edit = ContentEdit::new("New note");
    edit.write("props/crate.md", FileBytes::from(b"".as_slice()));
    project.apply(edit, viewpoint()).expect("applies");
    assert!(project.write_out().is_err(), "the folder is read first");
    project.outside_changes(FolderChange::Files(Vec::new()));
    project.write_out().expect("written");
    for file in ["props/rope.md", "props/crate.md"] {
        assert!(project.files.contains(file) && folder.join(file).exists());
    }
}

#[test]
fn undoing_a_merged_step_restores_every_file_it_came_to_touch() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let folder = game_folder(scratch.path().join("game"));
    let mut project = open_project(&folder);
    let settings = project.files.get(SETTINGS_FILE);
    let note = "notes/plan.md";

    let mut first = rename(&project, "Lowtide");
    first.label = "paint".to_owned();
    project
        .apply(first.merging(), viewpoint())
        .expect("applies");
    let mut second = ContentEdit::new("paint");
    second.write(note, Arc::from(&b"later"[..]));
    project
        .apply(second.merging(), viewpoint())
        .expect("applies");
    assert_eq!(
        project.history.steps().len(),
        1,
        "the edits merge into one step"
    );

    project.undo();
    assert_eq!(project.files.get(SETTINGS_FILE), settings);
    assert!(
        project.files.get(note).is_none(),
        "the note the step wrote is gone"
    );
}

fn viewpoint() -> EditViewpoint {
    EditViewpoint {
        selection: RowSelection::game(),
        camera: None,
    }
}

fn rename(project: &Project, name: &str) -> ContentEdit {
    let mut game = project
        .files
        .json_owned(SETTINGS_FILE)
        .expect("the settings");
    game["name"] = name.into();
    ContentEdit {
        label: format!("rename to {name}"),
        changes: vec![FileChange {
            file: SETTINGS_FILE.to_owned(),
            bytes: Some(json_bytes(&game)),
        }],
        scenes: Vec::new(),
        merge: false,
        amends: None,
    }
}
