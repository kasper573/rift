//! What was done to a game outlives the session it was done in: the steps are kept beside the user's
//! settings, and taken back from there as long as the game's files are as they left them.

use std::path::{Path, PathBuf};

use editor::app::Editor;
use editor::doc::SceneEdit;
use editor::project::ContentEdit;
use editor::rows;
use editor::views::area::nodes::{self, SceneTree};
use engine::core::content::{SETTINGS_FILE, fields_file};
use engine::systems::area::scene::scene_file;
use serde_json::{Value, json};
use testkit::path;

use crate::support::{self, bytes_under};

#[test]
fn a_session_is_taken_back_step_by_step_in_the_next_one_to_the_last_byte() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = scratch.path().join("game");
    camp().write_to(&game);
    let as_it_was = bytes_under(&game);

    let mut editor = support::start(&scratch);
    set(&mut editor, &path("npc", "orc"), |orc| {
        orc["stats"]["health"] = json!(12.0);
    });
    let made = rows::new_file(&mut editor, "npc", "Newt", None).expect("a new npc");
    support::written(&mut editor);
    rows::rename(&mut editor, &path("npc", "orc"), "ork").expect("renamed");
    support::written(&mut editor);
    assert!(change_scene(
        &mut editor,
        "Group 0 renamed to Gate",
        |scene| { scene.rename("/0", Some("Gate".to_owned())) }
    ));
    assert!(change_scene(&mut editor, "newcomer added", |scene| {
        SceneTree::new(scene)
            .append_in("/1", vec![support::thing("newcomer")])
            .expect("the group is there");
        Some(())
    }));
    delete(&mut editor, &path("npc", "goblin"));
    let said = words(&editor);
    assert_eq!(said[0], "orc · Starts with health 10 → 12");
    assert!(said[1].ends_with(" added"), "{said:?}");
    assert_eq!(
        said[2..],
        [
            "orc renamed to ork",
            "Group 0 renamed to Gate",
            "newcomer added",
            "goblin deleted",
        ]
    );
    assert!(game.join(made).exists());
    editor.close_project();
    let left = bytes_under(&game);

    let mut editor = support::start(&scratch);
    assert_eq!(words(&editor), said, "the steps are there again");
    for _ in &said {
        editor.undo();
        support::written(&mut editor);
    }
    assert_same(&bytes_under(&game), &as_it_was);
    for _ in &said {
        editor.redo();
        support::written(&mut editor);
    }
    assert_same(&bytes_under(&game), &left);
    editor.close_project();
    assert_eq!(words(&support::start(&scratch)), said);
}

/// A step is told as the page of its thing would say it: a field by what the page calls it, what
/// a value names by its name, and a list whose rows hold more than a value each as the one field
/// it is.
#[test]
fn a_step_names_the_field_it_changed_as_its_page_does_and_a_list_as_one() {
    let scratch = tempfile::tempdir().expect("scratch");
    let time = |name: &str, from: f32| json!({ "name": name, "from": from, "color": [0, 0, 0], "icon": "icons/time.png" });
    support::game()
        .rarity("fine", json!({ "name": "Fine steel" }))
        .resource("ore", 10)
        .asset("icons/time.png", testkit::png(4, 4))
        .edit_settings(|settings| {
            settings["daylight"] = json!({
                "day_length": 1200.0, "start": 12.0,
                "times": [time("Day", 6.0), time("Dusk", 18.0)],
            });
        })
        .write_to(&scratch.path().join("game"));
    let mut editor = support::start(&scratch);
    set(&mut editor, SETTINGS_FILE, |settings| {
        settings["daylight"]["start"] = json!(13.0);
    });
    set(&mut editor, SETTINGS_FILE, |settings| {
        settings["daylight"]["times"][1]["from"] = json!(19);
    });
    set(&mut editor, &path("item", "ore"), |ore| {
        ore["rarity"] = json!("fine");
    });
    set(&mut editor, SETTINGS_FILE, |settings| {
        settings["start"]["x"] = json!(2.5);
        settings["start"]["y"] = json!(3.0);
    });
    set(&mut editor, SETTINGS_FILE, |settings| {
        settings["start"]["y"] = json!(4.0);
    });
    let cursor =
        |point: [u8; 2]| json!({ "attack": { "picture": "icons/time.png", "point": point } });
    for point in [[0, 0], [1, 1], [1, 2]] {
        set(&mut editor, SETTINGS_FILE, |settings| {
            settings["interface"] = json!({ "cursors": cursor(point) });
        });
    }
    assert_eq!(
        words(&editor),
        [
            "The game · A new world starts at 12 → 13",
            "The game · Times of day",
            "ore · Rarity plain → Fine steel",
            "The game · Start start 1, 1 → start 2.5, 3",
            "The game · Start start 2.5, 3 → start 2.5, 4",
            "The game · Attack · Picture Attack → Time",
            "The game · Attack · Point",
            "The game · Attack · Point 1 → 2",
        ]
    );
}

/// A step that changed what a thing does is told by the rows it changed, each as its page says it.
#[test]
fn a_step_of_what_a_thing_does_is_told_by_the_rows_it_changed() {
    let scratch = tempfile::tempdir().expect("scratch");
    support::game()
        .npc("bram", 8.0, json!({}))
        .write_to(&scratch.path().join("game"));
    let mut editor = support::start(&scratch);
    let say = |text: &str| json!({ "say": { "text": text } });
    let wait = |seconds: u32| json!({ "wait": { "seconds": seconds } });
    let twice = |steps: Value| json!({ "repeat": { "times": 2, "do": steps } });
    let ends = |choose: Value| json!({ "choose": choose });
    for steps in [
        json!([say("Hello.")]),
        json!([say("Hello."), ends(json!([{ "label": "Bye" }]))]),
        json!([say("Hello."), ends(json!([{ "label": "So long" }]))]),
        json!([say("Hello.")]),
        json!([say("Hello."), wait(1)]),
        json!([say("Hello, you."), wait(1)]),
        json!([wait(1), say("Hello, you.")]),
        json!([wait(3), say("Hello, you.")]),
        json!([wait(3), say("Hello, you."), twice(json!([wait(5)]))]),
        json!([wait(3), say("Hello, you."), twice(json!([wait(6)]))]),
        json!([wait(3), twice(json!([wait(6), say("Hello, you.")]))]),
        json!([twice(json!([wait(6), say("Hello, you.")]))]),
    ] {
        set(&mut editor, &path("npc", "bram"), |bram| {
            bram["does"] = json!([{ "when_talked_to": { "reach": 2.0, "do": steps } }]);
        });
    }
    for topics in [
        json!({ "news": [say("None.")] }),
        json!({ "news": [say("Some.")] }),
        json!({ "rumours": [say("Some.")] }),
    ] {
        set(&mut editor, &path("npc", "bram"), |bram| {
            bram["topics"] = topics;
        });
    }
    assert_eq!(
        words(&editor),
        [
            "bram · When talked to added",
            "bram · answers added",
            "bram · › “Bye” → › “So long”",
            "bram · answers removed",
            "bram · wait 1 s added",
            "bram · “Hello.” → “Hello, you.”",
            "bram · “Hello, you.” moved",
            "bram · wait 1 s → wait 3 s",
            "bram · repeat 2 times added",
            "bram · wait 5 s → wait 6 s",
            "bram · “Hello, you.” moved",
            "bram · wait 3 s removed",
            "bram · # news added",
            "bram · “None.” → “Some.”",
            "bram · # news renamed to # rumours",
        ]
    );
}

#[test]
fn a_step_is_offered_only_while_its_files_are_as_it_left_them_and_none_before_it() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = scratch.path().join("game");
    camp().write_to(&game);
    let mut editor = support::start(&scratch);
    for name in ["goblin", "orc", "goblin", "orc", "goblin"] {
        set(&mut editor, &path("npc", name), |npc| {
            let leash = npc["leash"].as_f64().expect("a leash");
            npc["leash"] = json!(leash + 1.0);
        });
    }
    let said = words(&editor);
    editor.close_project();

    let orc = game.join(fields_file(&path("npc", "orc")));
    let changed = std::fs::read_to_string(&orc)
        .expect("the orc")
        .replace("\"orc\"", "\"Orc\"");
    std::fs::write(&orc, &changed).expect("changed by another program");

    let mut editor = support::start(&scratch);
    assert_eq!(
        words(&editor),
        said[4..],
        "only what came after the orc's last"
    );
    editor.undo();
    editor.undo();
    support::written(&mut editor);
    assert_eq!(
        std::fs::read_to_string(&orc).expect("the orc"),
        changed,
        "what the other program wrote stands"
    );
    editor.close_project();
    assert_eq!(words(&support::start(&scratch)), Vec::<String>::new());
}

#[test]
fn a_history_that_does_not_read_is_set_aside_and_stops_nothing() {
    let (scratch, history) = with_a_step();
    let whole = std::fs::read(&history).expect("the history");
    let cases: [Vec<u8>; 3] = [
        b"not a step\n".to_vec(),
        whole[..whole.len() / 2].to_vec(),
        [whole.as_slice(), b"{\"label\":\"Odd\"}\n"].concat(),
    ];

    for broken in cases {
        std::fs::write(&history, &broken).expect("written");
        let mut editor = support::start(&scratch);

        assert_eq!(words(&editor), Vec::<String>::new());
        let told = editor.messages.newest().expect("the line says so");
        let aside = told.text.split_once("it is kept in ").expect("where").1;
        assert_eq!(std::fs::read(aside).expect("it is kept"), broken);
        set(&mut editor, &path("npc", "orc"), |orc| {
            let leash = orc["leash"].as_f64().expect("a leash");
            orc["leash"] = json!(leash + 1.0);
        });
        editor.close_project();
        assert_eq!(words(&support::start(&scratch)).len(), 1);
    }
}

/// A line of the history names files, and whoever wrote it may name any: none is written or read
/// back outside the game, however it is named.
#[test]
fn a_history_that_names_a_file_outside_the_game_writes_nothing_there() {
    let outside = tempfile::tempdir().expect("a folder beside the game");
    let secret = outside.path().join("plan.md");
    let named: [&dyn Fn(&Path) -> String; 3] = [
        &|_| secret.display().to_string(),
        &|game| {
            let up = "../".repeat(game.components().count());
            format!(
                "{up}{}",
                secret.strip_prefix("/").expect("absolute").display()
            )
        },
        &|game| {
            link(outside.path(), &game.join("shared"));
            "shared/plan.md".to_owned()
        },
    ];

    for name in named {
        std::fs::write(&secret, "after").expect("written");
        let (scratch, history) = with_a_step();
        let name = name(&scratch.path().join("game"));
        let line = json!({
            "label": "A plan",
            "at": 0,
            "files": [{
                "path": name,
                "before": "YmVmb3Jl",
                "after": blake3::hash(b"after").to_hex().to_string(),
            }],
        });
        std::fs::write(&history, format!("{line}\n")).expect("written");

        let mut editor = support::start(&scratch);
        editor.undo();
        editor.close_project();

        assert_eq!(
            std::fs::read_to_string(&secret).expect("still there"),
            "after",
            "through {name}"
        );
    }
}

/// A folder of the game may be a link to one elsewhere: what is there is read as the game's, and
/// never written, by an edit or by taking one back.
#[test]
fn an_edit_never_writes_outside_the_game_through_a_link() {
    let outside = tempfile::tempdir().expect("a folder beside the game");
    let plan = outside.path().join("plan.md");
    std::fs::write(&plan, "Dig").expect("written");
    let scratch = tempfile::tempdir().expect("scratch");
    let game = scratch.path().join("game");
    camp().write_to(&game);
    link(outside.path(), &game.join("shared"));
    let mut editor = support::start(&scratch);
    support::settled(&mut editor);

    for (file, bytes) in [
        ("shared/plan.md", Some("Flee")),
        ("shared/new.md", Some("Flee")),
        ("shared/plan.md", None),
    ] {
        let mut edit = ContentEdit::new("Flee");
        match bytes {
            Some(text) => edit.write(file, text.as_bytes().into()),
            None => edit.remove(file),
        };
        assert!(editor.try_apply(edit).is_err(), "{file} is refused");
    }
    let mut edit = ContentEdit::new("A plan");
    edit.write("own/plan.md", b"Dig".as_slice().into());
    editor.try_apply(edit).expect("a folder of the game's own");
    support::written(&mut editor);
    std::fs::remove_dir_all(game.join("own")).expect("the folder goes");
    link(outside.path(), &game.join("own"));
    editor.undo();
    editor.close_project();

    let there: Vec<PathBuf> = bytes_under(outside.path()).into_keys().collect();
    assert_eq!(there, [PathBuf::from("plan.md")]);
    assert_eq!(std::fs::read_to_string(&plan).expect("still there"), "Dig");
}

#[test]
fn a_step_of_a_large_scene_is_kept_by_what_it_changed() {
    let scratch = tempfile::tempdir().expect("scratch");
    support::large_game().write_to(&scratch.path().join("game"));
    let mut editor = support::start(&scratch);
    // The first step of a scene no editor wrote keeps the file as it was.
    assert!(change_scene(&mut editor, "Group 0 renamed", |scene| {
        scene.rename("/0", Some("Renamed".to_owned()))
    }));
    support::written(&mut editor);
    let before = history_of(&scratch).metadata().expect("the history").len();
    let edits: [&SceneChange; 3] = [
        &|scene| {
            SceneTree::new(scene)
                .append_in("/1", vec![support::thing("newcomer")])
                .expect("the group is there");
            Some(())
        },
        &|scene| scene.rename("/2/children/5", Some("Changed".to_owned())),
        &|scene| {
            let pointers = ["/3/children/0".to_owned(), "/4/children/7".to_owned()];
            SceneTree::new(scene).group(&pointers, "Gathered")?;
            Some(())
        },
    ];
    for edit in edits {
        assert!(change_scene(&mut editor, "An edit", edit));
        support::written(&mut editor);
    }
    let scene = scratch
        .path()
        .join("game")
        .join(scene_file(&support::area()));
    let scene = scene.metadata().expect("the scene").len();
    let added = history_of(&scratch).metadata().expect("the history").len() - before;
    assert!(
        added * 10 < scene,
        "three steps take {added} bytes against the {scene} of the scene"
    );
}

/// A change made to a scene, when it can be made.
type SceneChange = dyn Fn(&mut SceneEdit) -> Option<()>;

/// A game of an orc and a goblin, and groups of things in its area.
fn camp() -> testkit::Game {
    support::large_game()
        .npc("orc", 10.0, json!({}))
        .npc("goblin", 10.0, json!({}))
}

/// A game something was done to and closed, and the file its history is kept in.
fn with_a_step() -> (tempfile::TempDir, PathBuf) {
    let scratch = tempfile::tempdir().expect("scratch");
    support::game()
        .npc("orc", 10.0, json!({}))
        .write_to(&scratch.path().join("game"));
    let mut editor = support::start(&scratch);
    set(&mut editor, &path("npc", "orc"), |orc| {
        orc["leash"] = json!(9.0);
    });
    editor.close_project();
    let history = history_of(&scratch);
    (scratch, history)
}

fn history_of(scratch: &tempfile::TempDir) -> PathBuf {
    let user = editor::user::UserFolder::at(scratch.path().join("user"));
    user.history_file(&scratch.path().join("game"))
}

fn set(editor: &mut Editor, npc: &str, change: impl FnOnce(&mut Value)) {
    let files = support::files(editor).clone();
    let mut edit = ContentEdit::new(format!("Change {npc}"));
    edit.update_json(&files, &fields_file(npc), |fields| {
        change(fields);
        Some(())
    })
    .expect("the npc is there");
    editor.try_apply(edit).expect("applies");
    support::written(editor);
}

fn change_scene(
    editor: &mut Editor,
    label: &str,
    change: impl FnOnce(&mut SceneEdit) -> Option<()>,
) -> bool {
    let made = nodes::change_scene(editor, &support::area(), |scene| {
        change(scene).map(|()| label.to_owned())
    });
    support::written(editor);
    made
}

fn delete(editor: &mut Editor, npc: &str) {
    support::delete(editor, vec![npc.to_owned()]);
}

/// What the undo list says, the first step first.
fn words(editor: &Editor) -> Vec<String> {
    let project = editor.project.as_ref().expect("a project");
    let steps = project.history.steps().iter();
    steps.map(|step| step.words.clone()).collect()
}

fn assert_same(
    have: &std::collections::BTreeMap<PathBuf, Vec<u8>>,
    want: &std::collections::BTreeMap<PathBuf, Vec<u8>>,
) {
    assert!(have.keys().eq(want.keys()), "the same files are there");
    for (file, bytes) in want {
        assert!(have[file] == *bytes, "{} holds the same", file.display());
    }
}

fn link(to: &Path, at: &Path) {
    std::os::unix::fs::symlink(to, at).expect("a link");
}
