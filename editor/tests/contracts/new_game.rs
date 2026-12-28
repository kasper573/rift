use std::path::{Path, PathBuf};
use std::sync::Arc;

use editor::app::Editor;
use editor::busy::Progress;
use editor::lists;
use editor::templates;
use editor::user::{EditorSettings, UserFolder};
use engine::core::content::SETTINGS_FILE;
use engine::core::work::Work;
use serde_json::Value;
use walkdir::WalkDir;

use crate::support::{self, game_folder, game_name};

#[test]
fn new_game_from_a_game_copies_its_whole_folder_but_what_is_hidden() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let source = game_folder(scratch.path().join("source"));
    std::fs::write(source.join("plans.md"), "a note").expect("written");
    std::fs::create_dir_all(source.join("art")).expect("written");
    std::fs::write(source.join("art/sketch.png"), testkit::png(2, 2)).expect("written");
    std::fs::create_dir_all(source.join(".git")).expect("written");
    std::fs::write(source.join(".git/HEAD"), "ref").expect("written");
    let copy = scratch.path().join("copy");

    templates::new_game_from(&source, "Coral Bay", &copy, &Progress::default()).expect("copies");

    assert_eq!(game_name(&copy), "Coral Bay");
    assert_eq!(game_name(&source), "Test", "the source keeps its name");
    let mut settings = own_settings(&source);
    settings["name"] = "Coral Bay".into();
    assert_eq!(
        own_settings(&copy),
        settings,
        "what the settings leave to their default file stays left to it"
    );
    let mut expected = walk(&source);
    expected.retain(|path| !path.starts_with(".git/"));
    assert!(expected.contains(&"plans.md".to_owned()));
    assert!(expected.contains(&"art/sketch.png".to_owned()));
    assert_eq!(walk(&copy), expected);
    let beside: Vec<String> = std::fs::read_dir(scratch.path())
        .expect("the scratch folder")
        .map(|entry| {
            entry
                .expect("an entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    assert_eq!(
        beside,
        ["copy", "source"],
        "nothing is left beside the copy"
    );
    load(copy);
}

#[test]
fn a_new_game_loads_whole_under_its_name_with_the_starters_own_things_and_opens_on_its_meadow() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let folder = scratch.path().join("coral_bay");

    templates::new_game("Coral Bay", &folder, &Progress::default()).expect("made");

    assert_eq!(game_name(&folder), "Coral Bay");
    load(folder.clone());
    let mut editor = Editor::new(
        UserFolder::at(scratch.path().join("user")),
        EditorSettings::default(),
        Work::default(),
    );
    editor.open_folder(&folder);
    support::settled(&mut editor);
    for (list, name) in [
        ("area", "Meadow"),
        ("terrain", "Grass"),
        ("weather", "Breezy"),
        ("prop", "Oak"),
        ("prop", "Crate"),
        ("npc", "Villager"),
        ("body", "Hero"),
        ("class", "Hero"),
        ("skill", "Strike"),
        ("item", "Practice sword"),
        ("sound", "Footstep"),
    ] {
        lists::show_list(&mut editor, lists::list_of_kind(list).expect("a list"));
        let shown = lists::listed(&mut editor, "");
        assert!(
            shown.iter().any(|(_, row)| row.name == name),
            "{name}: {shown:?}"
        );
    }
}

fn load(folder: PathBuf) {
    let loaded = engine::systems::load_content(
        Arc::new(engine::core::content::FilesystemFolder(folder)),
        "cargo test failed",
        engine::core::content::LoadPurpose::Check,
        testkit::off(),
    );
    if let Err(report) = loaded {
        panic!("the game loads with this build:\n{report}");
    }
}

#[test]
fn a_folder_not_empty_or_a_source_not_there_is_refused_and_the_disk_left_alone() {
    {
        let scratch = tempfile::tempdir().expect("a scratch folder");
        let source = game_folder(scratch.path().join("source"));
        let folder = scratch.path().join("taken");
        std::fs::create_dir_all(&folder).expect("written");
        std::fs::write(folder.join("notes.txt"), "mine").expect("written");

        let refused = templates::new_game_from(&source, "Saltmarsh", &folder, &Progress::default())
            .expect_err("refused");

        assert!(refused.contains("not empty"), "{refused}");
        assert_eq!(std::fs::read_dir(&folder).expect("the folder").count(), 1);
    }
    {
        let scratch = tempfile::tempdir().expect("a scratch folder");

        let missing = templates::new_game_from(
            &scratch.path().join("missing-source"),
            "Nowhere",
            &scratch.path().join("nowhere"),
            &Progress::default(),
        )
        .expect_err("refused");

        assert!(
            missing.contains(&format!("No {SETTINGS_FILE}")),
            "{missing}"
        );
        assert!(!scratch.path().join("nowhere").exists());
    }
}

fn own_settings(folder: &Path) -> Value {
    let bytes = std::fs::read(folder.join(SETTINGS_FILE)).expect("the settings");
    serde_json::from_slice(&bytes).expect("json")
}

fn walk(folder: &Path) -> Vec<String> {
    let mut files: Vec<String> = WalkDir::new(folder)
        .into_iter()
        .map(|entry| entry.expect("an entry"))
        .filter(|entry| entry.file_type().is_file())
        .map(|entry| {
            entry
                .path()
                .strip_prefix(folder)
                .expect("under the folder")
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();
    files.sort();
    files
}
