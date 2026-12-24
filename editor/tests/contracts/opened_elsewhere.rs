//! What starts when a model is opened in another program, tried as somebody who shares a game to
//! run something of theirs on its reader's computer: a game's folder is content from somebody
//! else, and whatever it holds, only the user's own 3D program starts, with one model.

use std::path::{Path, PathBuf};

use editor::app::Editor;
use editor::import::{elsewhere, programs};
use editor::user::UserFolder;
use engine::core::content::files::part_file;
use engine::core::content::gltf;
use serde_json::json;
use tempfile::TempDir;
use testkit::{path, piece_file};

use crate::support;

/// The user's 3D program, which writes down what it was started with, a line an argument.
struct Sculptor {
    file: PathBuf,
    told: PathBuf,
}

impl Sculptor {
    fn on(scratch: &TempDir) -> Sculptor {
        let told = scratch.path().join("told");
        let script = format!(
            "printf '%s\\n' \"$@\" > '{0}.part' && mv '{0}.part' '{0}'",
            told.display()
        );
        let file = support::program(&scratch.path().join("sculptor"), &script);
        Sculptor { file, told }
    }

    fn given(&self) -> Vec<String> {
        support::until(|| self.told.exists());
        let said = std::fs::read_to_string(&self.told).expect("what it was given");
        std::fs::remove_file(&self.told).expect("read once");
        said.lines().map(str::to_owned).collect()
    }
}

/// Sets `program` up to be started with `arguments` in the folder `root`.
fn set_up(root: &Path, program: &Path, arguments: &[&str]) {
    let folder = root.join("programs/sculptor");
    std::fs::create_dir_all(&folder).expect("a folder");
    let setup = json!({
        "title": "Sculptor",
        "find": { "names": ["sculptor"], "places": [program] },
        "arguments": arguments,
    });
    std::fs::write(folder.join("program.json"), setup.to_string()).expect("a setup");
}

#[test]
fn a_games_folder_starts_nothing_however_it_is_set_up() {
    let scratch = tempfile::tempdir().expect("scratch");
    let sculptor = Sculptor::on(&scratch);
    let game = scratch.path().join("game");
    support::game().write_to(&game);
    for root in ["", "fixtures", "shipped_programs"] {
        set_up(&game.join(root), &sculptor.file, &["{model}"]);
    }
    let user = UserFolder::at(scratch.path().join("user"));
    let found = programs::every_found(&user).expect("read");
    assert!(found.iter().all(|program| program.file != sculptor.file));
    let nowhere = scratch.path().join("nowhere");
    let opened = programs::open(&user, Some(&nowhere), &game.join("crate.glb"));
    assert!(opened.is_err(), "a program that isn't there: {opened:?}");
    assert!(!sculptor.told.exists());
}

#[test]
fn a_models_name_and_a_setups_arguments_are_arguments_whatever_they_hold() {
    let scratch = tempfile::tempdir().expect("scratch");
    let sculptor = Sculptor::on(&scratch);
    let owned = scratch.path().join("owned");
    let run = format!("touch {}", owned.display());
    let user = scratch.path().join("user");
    let shell = format!("; {run} #");
    set_up(
        &user,
        &sculptor.file,
        &["--open", &shell, "$HOME", "{model}"],
    );
    let user = UserFolder::at(user);
    for name in [
        "crate \"; touch owned; '.prop.glb".to_owned(),
        "$(touch owned)`touch owned`.prop.glb".to_owned(),
        "--python-expr import os.prop.glb".to_owned(),
        "{script}{model}.prop.glb".to_owned(),
    ] {
        let model = scratch.path().join("a game; touch owned").join(&name);
        let opened = programs::open(&user, Some(&sculptor.file), &model);
        assert_eq!(opened, Ok("Sculptor".to_owned()));
        let model = model.to_str().expect("a path");
        assert_eq!(sculptor.given(), ["--open", &shell, "$HOME", model]);
    }
    assert!(!owned.exists() && !Path::new("owned").exists());
}

/// A program started beside the game's files must be the user's even where the search path says
/// to look in the folder the editor was started from.
#[test]
fn a_program_lying_in_the_folder_the_editor_starts_in_is_not_found() {
    const FOLDER: &str = "STARTED_IN_A_GAME";
    if let Ok(scratch) = std::env::var(FOLDER) {
        let user = UserFolder::at(Path::new(&scratch).join("user"));
        let found = programs::every_found(&user).expect("read");
        let theirs = found.iter().find(|program| !program.file.is_absolute());
        assert_eq!(theirs, None, "the game's own program would start");
        return;
    }
    let scratch = tempfile::tempdir().expect("scratch");
    let game = scratch.path().join("game");
    support::game().write_to(&game);
    std::fs::create_dir(game.join("bin")).expect("a folder");
    for file in ["sculptor", "bin/sculptor"] {
        support::program(&game.join(file), "true");
    }
    set_up(
        &scratch.path().join("user"),
        Path::new("/nowhere"),
        &["{model}"],
    );
    for search in ["", ".", ":/nowhere", "bin"] {
        let run = std::process::Command::new(std::env::current_exe().expect("this test"))
            .args([
                "--exact",
                "opened_elsewhere::a_program_lying_in_the_folder_the_editor_starts_in_is_not_found",
            ])
            .current_dir(&game)
            .env("PATH", search)
            .env(FOLDER, scratch.path())
            .output()
            .expect("runs");
        let said = String::from_utf8_lossy(&run.stdout);
        assert!(run.status.success(), "searching {search:?}: {said}");
    }
}

fn started(scratch: &TempDir, sculptor: &Sculptor) -> Editor {
    let mut editor = support::start(scratch);
    editor.finish_busy();
    editor.settings.programs.model = Some(sculptor.file.clone());
    editor
}

/// Whatever the program saves goes where the model lies, so a model that lies outside the game,
/// however the game names it, is never handed out to be written over.
#[test]
fn a_model_that_leads_out_of_the_game_is_not_opened() {
    let model = |folder: &TempDir| folder.path().join("theirs.glb");
    let crate_model = part_file(&path("prop", "crate"), ".glb");
    let theirs = testkit::boxes_glb(
        &[(bevy::math::Vec3::ZERO, bevy::math::Vec3::ONE)],
        "wood",
        [1.0; 4],
    );
    for (called, linked) in [
        ("its file is a link", true),
        ("a link to its folder", false),
    ] {
        let scratch = tempfile::tempdir().expect("scratch");
        let outside = tempfile::tempdir().expect("a folder of the user's");
        let sculptor = Sculptor::on(&scratch);
        let game = scratch.path().join("game");
        support::game()
            .prop_of(
                "crate",
                gltf::sign(&theirs).expect("a glTF binary"),
                json!({}),
            )
            .write_to(&game);
        std::fs::write(model(&outside), &theirs).expect("the user's own model");
        let opens = if linked {
            let file = game.join(&crate_model);
            std::fs::remove_file(&file).expect("replaced");
            std::os::unix::fs::symlink(model(&outside), &file).expect("a link");
            crate_model.clone()
        } else {
            std::os::unix::fs::symlink(outside.path(), game.join("shared")).expect("a link");
            "shared/theirs.glb".to_owned()
        };
        let mut editor = started(&scratch, &sculptor);
        let opened = elsewhere::opened(&mut editor, &opens);
        assert!(opened.is_err(), "{called}: {opened:?}");
        assert!(!sculptor.told.exists(), "{called}");
    }

    let scratch = tempfile::tempdir().expect("scratch");
    let sculptor = Sculptor::on(&scratch);
    std::fs::write(scratch.path().join("theirs.glb"), &theirs).expect("the user's own model");
    let climbing = "../theirs.glb";
    support::game()
        .body_of("dummy", &testkit::body_clips(), json!({}))
        .clothes("dummy", "head", &["cap"])
        .edit("body", "dummy", |body| {
            body["wardrobe"]["head"]["pieces"]["cap"]["files"] = json!([climbing]);
        })
        .remove(&piece_file("cap"))
        .write_to(&scratch.path().join("game"));
    let mut editor = started(&scratch, &sculptor);
    let opened = elsewhere::opened(&mut editor, climbing);
    assert!(opened.is_err(), "a path that climbs out: {opened:?}");
}
