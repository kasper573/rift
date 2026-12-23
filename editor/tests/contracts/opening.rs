use std::path::{Component, Path, PathBuf};

use editor::app::Editor;
use editor::user::{EditorSettings, TextSize, UserFolder};
use engine::core::work::Work;

use crate::support::{self, game_folder};

/// A game opens from wherever its folder lies, whatever the folder is called, by any path to it:
/// a folder whose own name is hidden, as a temporary folder's often is, holds a game like any
/// other, and the editor knows it by its absolute path.
#[test]
fn a_game_opens_by_any_path_to_its_folder_whatever_the_folder_is_called() {
    for name in ["game", ".game"] {
        let scratch = tempfile::tempdir().expect("a scratch folder");
        let folder = game_folder(scratch.path().join(name));
        let mut editor = Editor::new(
            UserFolder::at(scratch.path().join("user")),
            EditorSettings::default(),
            Work::default(),
        );

        editor.open_folder(&relative_from_here(&folder));
        editor.finish_busy();

        let project = editor.project.as_ref().expect("the game opens");
        assert!(
            project.report.is_none(),
            "{name} did not load: {:?} errors",
            project.report.as_ref().map(|report| report.errors.len())
        );
        assert!(
            project.root.is_absolute(),
            "{} is relative",
            project.root.display()
        );
        assert_eq!(
            std::fs::canonicalize(&project.root).expect("the root exists"),
            std::fs::canonicalize(&folder).expect("the folder exists")
        );
    }
}

/// Settings no editor can read are kept beside, and the editor starts as if it had none.
#[test]
fn settings_that_do_not_read_are_set_aside_and_the_game_opens_all_the_same() {
    let scratch = tempfile::tempdir().expect("scratch");
    game_folder(scratch.path().join("game"));
    let settings = scratch.path().join("user/settings.json");
    std::fs::create_dir_all(settings.parent().expect("a folder")).expect("a folder");
    let broken = r#"{ "text_size": 1.4, "games": { "/a/game": {} } }"#;
    std::fs::write(&settings, broken).expect("written");

    let editor = support::start(&scratch);

    assert!(editor.project.is_some(), "the game opens");
    assert_eq!(editor.settings.text_size, TextSize::default());
    let told = editor.messages.newest().expect("the line says so");
    let aside = told.text.split_once("they are kept in ").expect("where").1;
    assert_eq!(std::fs::read_to_string(aside).expect("kept"), broken);
    drop(editor);
    let again = support::start(&scratch);
    assert!(again.messages.newest().is_none(), "the next start reads");
    assert_eq!(again.settings.recent(), [scratch.path().join("game")]);
}

fn relative_from_here(path: &Path) -> PathBuf {
    let here = std::env::current_dir().expect("a working directory");
    let up = here
        .components()
        .filter(|component| matches!(component, Component::Normal(_)))
        .map(|_| Component::ParentDir);
    let down = path
        .components()
        .filter(|component| matches!(component, Component::Normal(_)));
    up.chain(down).collect()
}
