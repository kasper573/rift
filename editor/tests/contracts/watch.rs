use std::time::{Duration, Instant};

use editor::project::watch::{FolderChange, FolderWatcher};
use editor::project::{ContentEdit, EditViewpoint};

use crate::support;

#[test]
fn reading_a_watched_folder_is_no_change_and_writing_one_is() {
    let folder = tempfile::tempdir().expect("a folder");
    let (read, written) = (
        folder.path().join("hat.item.json"),
        folder.path().join("cap.item.json"),
    );
    std::fs::write(&read, b"{}").expect("written");
    std::fs::write(&written, b"{}").expect("written");
    let mut watcher = FolderWatcher::on(folder.path(), QUIET);

    std::fs::read(&read).expect("read");
    std::fs::read_dir(folder.path())
        .expect("listed")
        .for_each(drop);
    std::fs::write(&written, b"{ \"name\": \"Cap\" }").expect("rewritten");

    match settled(&mut watcher) {
        Some(FolderChange::Files(files)) => assert_eq!(files, ["cap.item.json"]),
        Some(FolderChange::Unknown) => panic!("the watcher lost track"),
        None => panic!("a write is a change"),
    }
}

/// What the editor writes comes back to it through the watcher as nothing new, so nothing is read
/// again and the step it is of stays the one to be undone.
#[test]
fn an_edit_the_editor_writes_is_no_change_to_take_in() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(support::game(), &scratch);
    let mut watcher = FolderWatcher::on(&scratch.path().join("game"), QUIET);
    let mut edit = ContentEdit::new("A plan");
    edit.write("plan.md", b"Dig".as_slice().into());
    let project = editor.project.as_mut().expect("a project");
    project
        .apply(edit, EditViewpoint::default())
        .expect("applies");
    support::written(&mut editor);

    let change = settled(&mut watcher).expect("a write is a change");
    let project = editor.project.as_mut().expect("a project");
    assert!(project.unknown_of(change).is_none());
    assert_eq!(
        project.outside_changes(FolderChange::Unknown),
        Vec::<String>::new()
    );
    assert_eq!(project.history.applied(), 1);
    assert!(project.undo().is_some());
}

const QUIET: Duration = Duration::from_millis(50);

/// The first change the watcher tells of, given ample time to tell one.
fn settled(watcher: &mut FolderWatcher) -> Option<FolderChange> {
    let until = Instant::now() + Duration::from_secs(5);
    while Instant::now() < until {
        if let Some(change) = watcher.poll() {
            return Some(change);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    None
}
