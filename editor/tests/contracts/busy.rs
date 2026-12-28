use std::sync::mpsc;

use editor::app::Editor;
use editor::busy::SHOWN_AFTER;
use editor::project::{ContentEdit, FileBytes};
use editor::views::area::nodes;
use engine::systems::area::scene::scene_file;
use ui::egui::{self, Key, Modifiers};

use crate::support::{self, Frames};

#[test]
fn work_the_editor_waits_on_holds_its_input_and_says_what_it_waits_on_once_it_lasts() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(support::game(), &scratch);
    editor::rows::new_file(&mut editor, "npc", "Hog").expect("a new npc");
    support::files(&mut editor);
    let (finish, finished) = mpsc::channel::<()>();
    let (told, telling) = mpsc::channel::<()>();
    editor.run_busy(
        "Pondering",
        move |progress, _| {
            progress.doing("Thinking it over", None);
            let _ = told.send(());
            let _ = finished.recv();
        },
        |editor, ()| editor.warn("Pondered"),
    );
    let mut frames = Frames::new(egui::vec2(1280.0, 800.0));
    let frame = |frames: &mut Frames, editor: &mut Editor, events: Vec<egui::Event>| {
        let drawn = frames.run(events, |ui| editor::shell::show(editor, ui.ctx()));
        editor.poll_busy();
        drawn
    };

    let at_once = frame(&mut frames, &mut editor, Vec::new());
    let undoing = frame(
        &mut frames,
        &mut editor,
        support::key(Key::Z, Modifiers::COMMAND),
    );
    frames.pass(SHOWN_AFTER);
    // The work starts whenever a thread of its pool is free.
    telling.recv().expect("the work says what it does");
    // A dialog takes its first frame to size itself, unseen.
    frame(&mut frames, &mut editor, Vec::new());
    let lasting = frame(&mut frames, &mut editor, Vec::new());
    finish.send(()).expect("the work waits");
    editor.finish_busy();
    let done = frame(&mut frames, &mut editor, Vec::new());

    assert!(
        !at_once.any(|text| text == "Pondering"),
        "a short wait shows nothing"
    );
    assert!(!undoing.any(|text| text == "Pondering"));
    assert!(lasting.any(|text| text == "Pondering"), "{lasting:?}");
    assert!(
        lasting.any(|text| text == "Thinking it over"),
        "{lasting:?}"
    );
    assert!(!done.any(|text| text == "Pondering"));
    assert_eq!(
        editor.messages.newest().map(|told| told.text.as_str()),
        Some("Pondered")
    );
    let project = editor.project.as_ref().expect("a project");
    assert_eq!(
        project.history.applied(),
        1,
        "the keys pressed meanwhile never reached the editor"
    );
}

/// What holds the editor's input is worked on as the frames are, however busy they and the rest of
/// the computer are: at the lowest priority it would wait on all of them.
#[test]
fn work_the_editor_waits_on_never_gives_way_to_the_frames_that_draw_the_wait() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(support::game(), &scratch);
    let of_thread = || {
        // Told where the system tells it of a thread, as Linux does.
        let here = std::fs::read_to_string("/proc/thread-self/stat").ok()?;
        let (_, fields) = here.rsplit_once(')')?;
        fields.split_whitespace().nth(16).map(str::to_owned)
    };
    let (told, telling) = mpsc::channel();
    editor.run_busy(
        "Pondering",
        move |_, _| {
            let _ = told.send(of_thread());
        },
        |_, ()| {},
    );
    editor.finish_busy();

    assert_eq!(telling.recv().expect("it ran"), of_thread());
}

#[test]
fn an_edit_never_waits_and_the_load_after_it_takes_back_one_the_folder_does_not_load_with() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(support::large_game(), &scratch);
    let scene = scene_file(&support::area());

    assert!(nodes::change_scene(
        &mut editor,
        &support::area(),
        |scene| {
            scene.rename("/0", Some("Yard".to_owned()))?;
            Some("Name the yard".to_owned())
        }
    ));
    assert!(
        !editor.busy.is_busy(),
        "a scene's change applies on the frame"
    );
    assert_eq!(
        support::scene(&editor, &support::area())[0].name(),
        Some("Yard")
    );

    let before = support::settled(&mut editor).files.get(&scene);
    let mut broken = before.as_deref().expect("the scene file").to_vec();
    let at = broken
        .iter()
        .position(|byte| *byte == b'[')
        .expect("a list")
        + 1;
    broken.splice(at..at, br#"{ "type": "no such module" },"#.iter().copied());
    let mut edit = ContentEdit::new("Break the scene");
    edit.write(scene.clone(), FileBytes::from(broken));
    editor
        .try_apply(edit)
        .expect("a file too large to check on a frame applies unchecked");
    assert!(
        !editor.busy.is_busy(),
        "even one too large to check waits on nothing"
    );

    support::settled(&mut editor);
    let project = editor.project.as_mut().expect("a project");
    let refused = project.take_refused().expect("the load takes it back");
    assert_eq!(refused.label, "Break the scene");
    assert_eq!(project.files.get(&scene), before);
}
