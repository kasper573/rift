use std::time::{Duration, Instant};

use editor::project::watch::{FolderChange, FolderWatcher};
use editor::project::{ContentEdit, EditViewpoint};

use engine::core::content::{RULES_FILE, SETTINGS_FILE, fields_file};
use serde_json::json;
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

/// Another program may write a file to the length and the time it had. What it holds by then is what the
/// game is, whether the watch tells that it was written or lost track of what was.
#[test]
fn a_file_written_again_to_the_same_length_and_time_is_taken_in() {
    let item = fields_file(&path("item", "cap"));
    let untouched = &[(false, false)][..];
    let any = &[(false, false), (true, false), (false, true), (true, true)][..];
    let files = [
        (item.as_str(), "material", "materiax", any),
        (RULES_FILE, "word", "wurd", untouched),
        (SETTINGS_FILE, "start", "stort", untouched),
    ];
    for (file, said, says, been) in files {
        for &(edited, lost) in been {
            let case = format!("{file}, edited before: {edited}, lost track of: {lost}");
            let game = support::game().item("cap", json!({ "category": "material" }));
            let scratch = tempfile::tempdir().expect("scratch");
            let mut editor = support::open(game, &scratch);
            support::judged(&mut editor);
            let mut watcher = FolderWatcher::on(&scratch.path().join("game"), QUIET);
            let there = scratch.path().join("game").join(file);
            let project = editor.project.as_mut().expect("a project");
            if edited {
                let mut spaced = project.files.get(file).expect("the file").to_vec();
                spaced.push(b'\n');
                let mut edit = ContentEdit::new("Space it");
                edit.write(file, spaced.as_slice().into());
                project
                    .apply(edit, EditViewpoint::default())
                    .expect("applies");
                let project = support::written(&mut editor);
                let change = settled(&mut watcher).expect("a write is a change");
                assert!(project.unknown_of(change).is_none(), "{case}");
            }

            let text = std::fs::read_to_string(&there).expect("the file");
            assert!(text.contains(said), "{case}");
            let written = std::fs::metadata(&there).and_then(|told| told.modified());
            std::fs::write(&there, text.replace(said, says)).expect("written again");
            let opened = std::fs::File::options().write(true).open(&there);
            let opened = opened.expect("the file");
            opened
                .set_modified(written.expect("a time"))
                .expect("set back");
            drop(opened);

            let change = settled(&mut watcher).expect("a write is a change");
            let project = editor.project.as_mut().expect("a project");
            let change = project.unknown_of(change);
            let change = change.unwrap_or_else(|| panic!("{case}: it is not the editor's"));
            let change = if lost { FolderChange::Unknown } else { change };
            assert_eq!(project.outside_changes(change), [file], "{case}");
            let report = project.report.as_ref();
            let report = report.unwrap_or_else(|| panic!("{case}: the game is what it says"));
            assert!(
                report.errors.iter().any(|error| error.file == file),
                "{case}: {report}"
            );
        }
    }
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

/// Where no copy of a clip can be kept, as where a file lies in the way of the folder they go to, the
/// editor says so once, before another program saves over any.
#[test]
fn a_clip_no_copy_can_be_kept_of_is_told_of() {
    let scratch = tempfile::tempdir().expect("scratch");
    std::fs::write(scratch.path().join("aside"), b"in the way").expect("written");
    let mut editor = support::open(support::game().sfx("hit"), &scratch);
    editor.tell_of_load();
    let told = support::told(&editor);
    assert!(told.starts_with("No copy of "), "{told:?}");
    assert!(told.contains("can't be undone"), "{told:?}");

    editor.messages = Default::default();
    support::files(&mut editor);
    editor.project.as_mut().expect("a project").reload();
    support::judged(&mut editor);
    assert_eq!(support::told(&editor), "", "told of again");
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
