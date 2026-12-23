use editor::play::PlayedGame;
use editor::project::{ContentEdit, EditViewpoint, Project};

use crate::support;

/// A play lacks the edits that brought the files from how it started on them to how they are:
/// those taken back since count like those made, and an edit that leaves the files as they were
/// played counts no more.
#[test]
fn the_edits_a_play_lacks_are_told_by_its_files() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(support::game(), &scratch);
    let project = editor.project.as_mut().expect("a project");
    note(project, "plan.md", "The first plan");
    let content = project.content.clone().expect("the game loads");
    let played = PlayedGame::of(&content, project.files.clone(), &project.history);
    let lacks = |project: &Project| played.lacks(&project.files, &project.history);

    assert_eq!(lacks(project), 0);
    note(project, "plan.md", "Another plan");
    note(project, "todo.md", "Dig");
    assert_eq!(lacks(project), 2);
    project.undo();
    project.undo();
    assert_eq!(lacks(project), 0, "taken back, the files are those played");
    project.undo();
    assert_eq!(lacks(project), 1, "an edit the play has was taken back");
    note(project, "todo.md", "Dig deeper");
    assert_eq!(
        lacks(project),
        2,
        "one made, and one taken back that the history lets go of"
    );
}

fn note(project: &mut Project, file: &str, text: &str) {
    let mut edit = ContentEdit::new(format!("{file}: {text}"));
    edit.write(file, text.as_bytes().into());
    project
        .apply(edit, EditViewpoint::default())
        .expect("applies");
    project.settle();
}
