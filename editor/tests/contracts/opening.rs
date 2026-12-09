use std::path::{Component, Path, PathBuf};

use editor::app::Editor;
use editor::user::{EditorSettings, UserFolder};
use engine::core::work::Work;

use crate::support::game_folder;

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
