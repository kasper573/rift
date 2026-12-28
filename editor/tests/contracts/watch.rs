use std::time::{Duration, Instant};

use editor::project::watch::{FolderChange, FolderWatcher};
use editor::project::{ContentEdit, EditViewpoint};

use testkit::path;

use crate::support;

#[test]
fn reading_a_watched_folder_is_no_change_and_writing_one_is() {
    let folder = tempfile::tempdir().expect("a folder");
    let (read, written) = (
        folder.path().join("hat.item.json"),
        folder.path().join("cap.item.json"),
    );
    let kept_beside = folder.path().join(".git").join("index");
    std::fs::create_dir(folder.path().join(".git")).expect("made");
    std::fs::write(&read, b"{}").expect("written");
    std::fs::write(&written, b"{}").expect("written");
    let mut watcher = FolderWatcher::on(folder.path(), QUIET);

    std::fs::read(&read).expect("read");
    std::fs::read_dir(folder.path())
        .expect("listed")
        .for_each(drop);
    std::fs::write(&kept_beside, b"staged").expect("written");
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

/// Another program saves over a clip without the editor's leave, so what it held before is kept for
/// the step that takes it back, whether or not anything was done since the game was opened.
#[test]
fn what_another_program_saves_over_a_clip_is_a_step_that_undo_takes_back() {
    let clip = format!("{}.wav", path("sound", "hit"));
    for done in [0, 1] {
        let scratch = tempfile::tempdir().expect("scratch");
        let mut editor = support::open(support::game().sfx("hit"), &scratch);
        support::settled(&mut editor);
        let project = editor.project.as_mut().expect("a project");
        let before = project.files.get(&clip).expect("the clip");
        let mut louder = before.to_vec();
        if let Some(last) = louder.last_mut() {
            *last ^= 1;
        }
        for _ in 0..done {
            let mut edit = ContentEdit::new("A plan");
            edit.write("plan.md", b"Dig".as_slice().into());
            project
                .apply(edit, EditViewpoint::default())
                .expect("applies");
        }
        support::written(&mut editor);
        std::fs::write(scratch.path().join("game").join(&clip), &louder).expect("saved");

        let project = editor.project.as_mut().expect("a project");
        let taken = project.outside_changes(FolderChange::Files(vec![clip.clone()]));
        assert_eq!(taken, std::slice::from_ref(&clip));
        assert_eq!(project.files.get(&clip).as_deref(), Some(&louder[..]));
        assert_eq!(
            project.history.applied(),
            done + 1,
            "all that was done stands"
        );

        project.undo().expect("the save is undone");
        assert_eq!(project.files.get(&clip), Some(before.clone()));
        support::written(&mut editor);
        let on_disk = std::fs::read(scratch.path().join("game").join(&clip));
        assert_eq!(on_disk.expect("the clip"), before.to_vec());
    }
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
