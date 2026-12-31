//! A model file another program saved, whatever it is the model of: a prop's, a body's, a wardrobe
//! piece's, or one that only holds clips. What is made of it goes by the file and by the version
//! kept of it, never by the kind.

use std::path::Path;

use bevy::math::{Quat, Vec3};
use editor::app::Editor;
use editor::import::model::{MEANT_MARK, Model};
use editor::import::repair::{ModelPart, PartChoice};
use editor::import::{elsewhere, returning};
use editor::project::watch::FolderChange;
use editor::shown::ShownModelState;
use engine::core::content::files::part_file;
use engine::core::content::gltf::{self, NodeTree};
use engine::core::units::{Millis, Seconds};
use serde_json::json;
use tempfile::TempDir;
use testkit::{Game, path, piece_file};
use ui::egui::{self, PointerButton};
use ui::glyph::phosphor;

use crate::support::{self, Window};

const BODY: &str = "dummy";
const JABS: &str = "moves/jabs.glb";

/// A model file of a game, as finished, and as an export by hand writes it unasked.
struct Kind {
    called: &'static str,
    /// The thing on whose page it is told of.
    page: (&'static str, String),
    file: String,
    finished: Vec<u8>,
    exported: Vec<u8>,
    /// What the export loses.
    lost: ModelPart,
}

fn kinds() -> Vec<Kind> {
    let turned = turned_rig();
    let rig = testkit::rig();
    let clips = testkit::body_clips();
    let jabs = [("jab", Seconds(0.4)), ("cross", Seconds(0.6))];
    let skin = |rig: &NodeTree, clips: &[(&str, Seconds)]| testkit::skin_glb(rig, clips);
    let body = path("body", BODY);
    let finished = |bytes: Vec<u8>| gltf::sign(&bytes).expect("a glTF binary");
    vec![
        Kind {
            called: "a prop",
            page: ("prop", path("prop", "lantern")),
            file: part_file(&path("prop", "lantern"), ".glb"),
            finished: lit(&lantern()),
            exported: lantern(),
            lost: ModelPart::Glow,
        },
        Kind {
            called: "a body",
            page: ("body", body.clone()),
            file: part_file(&body, ".glb"),
            finished: lit(&skin(&rig, &clips)),
            exported: skin(&rig, &clips),
            lost: ModelPart::Glow,
        },
        Kind {
            called: "a wardrobe piece",
            page: ("body", body.clone()),
            file: piece_file("cap"),
            finished: lit(&skin(&rig, &[])),
            exported: skin(&rig, &[]),
            lost: ModelPart::Glow,
        },
        Kind {
            called: "a file of clips",
            page: ("body", body),
            file: JABS.to_owned(),
            finished: finished(testkit::library_glb(&rig, &jabs)),
            exported: testkit::library_glb(&turned, &jabs),
            lost: ModelPart::Rests,
        },
    ]
}

/// The rig a declared body has, a hand of it left turned as the last frame of a clip had it.
fn turned_rig() -> NodeTree {
    let mut rig = testkit::rig();
    let hand = rig.nodes.iter_mut().find(|node| node.name == "hand.r");
    hand.expect("a hand").rest.rotation = Quat::from_rotation_z(0.8);
    rig
}

fn lantern() -> Vec<u8> {
    testkit::boxes_glb(&[(Vec3::ZERO, Vec3::ONE)], "glass", [1.0; 4])
}

fn lit(bytes: &[u8]) -> Vec<u8> {
    let mut model = Model::read(bytes).expect("a model");
    let every = model.faces().iter().map(|face| face.face).collect();
    model.set_glowing(&every);
    model.write()
}

/// `bytes` as an export the editor set up writes it.
fn meant(bytes: &[u8]) -> Vec<u8> {
    let mut glb = ::gltf::binary::Glb::from_slice(bytes).expect("a glTF binary");
    let mut root = ::gltf::json::Root::from_slice(&glb.json).expect("its document");
    root.asset.copyright = Some(MEANT_MARK.to_owned());
    root.asset.generator = Some("another program".to_owned());
    glb.json = root.to_vec().expect("written").into();
    glb.to_vec().expect("a glTF binary")
}

/// `bytes` as another program puts them together: every mesh is given a name, and joints that hang
/// from nothing hang from a node of its own.
fn put_together_anew(bytes: &[u8]) -> Vec<u8> {
    let mut glb = ::gltf::binary::Glb::from_slice(bytes).expect("a glTF binary");
    let mut root = ::gltf::json::Root::from_slice(&glb.json).expect("its document");
    for (index, mesh) in root.meshes.iter_mut().enumerate() {
        let unnamed = mesh.name.as_ref().is_none_or(String::is_empty);
        if unnamed {
            mesh.name = Some(format!("Mesh_{index}"));
        }
    }
    let stood = std::mem::take(&mut root.scenes[0].nodes);
    let above = root.push(::gltf::json::Node {
        name: Some("Armature".to_owned()),
        children: Some(stood),
        ..Default::default()
    });
    root.scenes[0].nodes = vec![above];
    glb.json = root.to_vec().expect("written").into();
    glb.to_vec().expect("a glTF binary")
}

/// A game that has a model of every kind, each finished.
fn game() -> Game {
    let own: serde_json::Map<String, serde_json::Value> = (testkit::rig().nodes.iter())
        .map(|node| (node.name.clone(), json!(node.name)))
        .collect();
    let game = support::game()
        .prop_of("lantern", lit(&lantern()), json!({}))
        .body_of(
            BODY,
            &testkit::body_clips(),
            json!({ "retarget": [{ "clips": [JABS], "joints": own }] }),
        )
        .pieces(BODY, "head", &["cap"]);
    let [_, body, piece, clips] = kinds().try_into().unwrap_or_else(|_| panic!("four kinds"));
    game.part("body", BODY, ".glb", body.finished)
        .asset(&piece.file, piece.finished)
        .asset(&clips.file, clips.finished)
}

fn started(scratch: &TempDir) -> Editor {
    let mut editor = support::start(scratch);
    support::settled(&mut editor);
    editor
}

/// An editor on a game with every kind of model, a version kept of each.
fn with_kept(scratch: &TempDir) -> Editor {
    game().write_to(&scratch.path().join("game"));
    let mut editor = started(scratch);
    let kept = kept(&mut editor);
    for kind in kinds() {
        support::come(&editor.work, kind.called, || kept.of(&kind.file));
    }
    editor
}

fn kept(editor: &mut Editor) -> editor::project::kept::KeptModels {
    let project = support::settled(editor);
    project.kept_models.clone().expect("kept models")
}

fn standing(editor: &mut Editor, file: &str) -> Vec<u8> {
    support::files(editor)
        .get(file)
        .expect("the model")
        .to_vec()
}

/// Has another program write `bytes` over the model `file`, and the editor find it so.
fn saved_elsewhere(editor: &mut Editor, scratch: &TempDir, file: &str, bytes: &[u8]) {
    let taken = found_saved(editor, scratch, file, bytes);
    returning::came_back(editor, &taken);
}

/// Has another program write `bytes` over the model `file`: what the editor finds changed, not yet
/// compared with what it was.
fn found_saved(editor: &mut Editor, scratch: &TempDir, file: &str, bytes: &[u8]) -> Vec<String> {
    support::written(editor);
    std::fs::write(on_disk(scratch, file), bytes).expect("saved by another program");
    let project = editor.project.as_mut().expect("a project");
    let taken = project.outside_changes(FolderChange::Unknown);
    assert_eq!(taken, [file]);
    taken
}

fn on_disk(scratch: &TempDir, file: &str) -> std::path::PathBuf {
    scratch.path().join("game").join(file)
}

fn told(editor: &Editor, file: &str) -> Vec<String> {
    let files = &editor.project.as_ref().expect("a project").files;
    let returned = editor.views.returned.of(files, file);
    let changes = returned.map(|returned| returned.repaired.changes.as_slice());
    let changes = changes.unwrap_or_default().iter();
    changes.map(|change| change.says.clone()).collect()
}

/// Every text on the page of `kind`'s thing.
fn page(editor: &mut Editor, kind: &Kind) -> support::Drawn {
    let (table, key) = &kind.page;
    editor.open_row(table, key);
    Window::tall().frame(editor, Vec::new())
}

#[test]
fn a_file_a_colleague_finished_is_taken_as_it_is_and_kept() {
    for kind in kinds() {
        let scratch = tempfile::tempdir().expect("scratch");
        let mut editor = with_kept(&scratch);
        let theirs = gltf::sign(&kind.exported).expect("a glTF binary");
        saved_elsewhere(&mut editor, &scratch, &kind.file, &theirs);
        assert_eq!(standing(&mut editor, &kind.file), theirs, "{}", kind.called);
        assert!(told(&editor, &kind.file).is_empty(), "{}", kind.called);
        let kept = kept(&mut editor);
        // Kept with what is written next.
        let mut edit = editor::project::ContentEdit::new("A plan");
        edit.write("plan.md", b"Dig".as_slice().into());
        editor.try_apply(edit).expect("applies");
        support::written(&mut editor);
        drop(editor);
        let mut again = started(&scratch);
        support::settled(&mut again);
        support::come(&again.work, kind.called, || {
            kept.of(&kind.file).filter(|kept| *kept == theirs)
        });

        support::written(&mut again);
        saved_elsewhere(&mut again, &scratch, &kind.file, &kind.finished);
        assert_eq!(standing(&mut again, &kind.file), kind.finished);
    }
}

#[test]
fn an_export_by_hand_is_repaired_from_the_version_kept_and_is_one_step() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = with_kept(&scratch);
    for kind in kinds() {
        let exported = put_together_anew(&kind.exported);
        let taken = found_saved(&mut editor, &scratch, &kind.file, &exported);
        let drawn = page(&mut editor, &kind);
        assert!(
            !drawn.any(|text| text == "Choose the old file…"),
            "{}: nothing is asked while it is still to be compared: {drawn:?}",
            kind.called
        );
        returning::came_back(&mut editor, &taken);

        let told = told(&editor, &kind.file);
        let anew = |says: &String| says.starts_with("Shape") || says.starts_with("Joint");
        assert!(!told.iter().any(anew), "{}: {told:?}", kind.called);
        let taken = standing(&mut editor, &kind.file);
        assert!(gltf::is_signed(&taken), "{}", kind.called);
        assert_eq!(rests(&taken), rests(&kind.finished), "{}", kind.called);
        assert_eq!(glow(&taken), glow(&kind.finished), "{}", kind.called);
        let project = editor.project.as_ref().expect("a project");
        let returned = editor.views.returned.of(&project.files, &kind.file);
        let choice = returned.expect("known").repaired.choice(&kind.lost);
        assert_eq!(choice, PartChoice::AsItWas, "{}", kind.called);
        let drawn = page(&mut editor, &kind);
        assert!(
            drawn.any(|text| text == "What changed"),
            "{}: its page lists what changed: {drawn:?}",
            kind.called
        );

        returning::choose(&mut editor, &kind.file, &kind.lost, PartChoice::New).expect("chosen");
        let new = standing(&mut editor, &kind.file);
        assert_eq!(rests(&new), rests(&kind.exported), "{}", kind.called);
        assert_eq!(glow(&new), glow(&kind.exported), "{}", kind.called);
        editor.undo();
        let back = standing(&mut editor, &kind.file);
        assert!(back == kind.finished, "{} is as it was", kind.called);
    }
}

#[test]
fn a_list_put_away_opens_in_sight_from_the_menu_however_far_down_its_page_is() {
    let kinds = kinds();
    let kind = &kinds[1];
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = with_kept(&scratch);
    let exported = put_together_anew(&kind.exported);
    saved_elsewhere(&mut editor, &scratch, &kind.file, &exported);
    editor.open_row(kind.page.0, &kind.page.1);
    let mut window = Window::low();
    let cards = window.told(&mut editor).model_cards;
    let list = cards.iter().find(|card| card.model == kind.file);
    let list = list.expect("the list of what changed");
    let away = list.buttons.first().expect("a way to put it away").center();
    let within = list.rect.center();
    let ShownModelState::Changed(changes) = &list.state else {
        panic!("what changed is listed");
    };
    let change = changes.first().expect("a change").says.clone();
    window.click_at(&mut editor, away, PointerButton::Primary);
    let head = "Texture";
    let drawn = window.frame(&mut editor, Vec::new());
    assert!(drawn.seen(head).is_some(), "{drawn:?}");
    let down = egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -600.0),
        modifiers: egui::Modifiers::NONE,
        phase: egui::TouchPhase::Move,
    };
    for _ in 0..4 {
        window.frame(
            &mut editor,
            vec![egui::Event::PointerMoved(within), down.clone()],
        );
    }

    let drawn = window.frame(&mut editor, Vec::new());
    assert!(drawn.seen(head).is_none(), "the head is out of sight");
    let marks = drawn
        .0
        .iter()
        .filter(|(text, _)| text == phosphor::DOTS_THREE);
    let menu = marks.map(|(_, rect)| rect.center());
    let menu = menu.min_by(|one, other| one.y.total_cmp(&other.y));
    let menu = menu.expect("the page's menu");
    window.click_at(&mut editor, menu, PointerButton::Primary);
    window.click(&mut editor, "What changed");

    let drawn = window.frame(&mut editor, Vec::new());
    assert!(drawn.seen(&change).is_some(), "{change}: {drawn:?}");
}

#[test]
fn an_export_the_editor_set_up_is_trusted_whole() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = with_kept(&scratch);
    for kind in kinds() {
        saved_elsewhere(&mut editor, &scratch, &kind.file, &meant(&kind.exported));

        let taken = standing(&mut editor, &kind.file);
        assert!(gltf::is_signed(&taken), "{}", kind.called);
        assert_eq!(rests(&taken), rests(&kind.exported), "{}", kind.called);
        assert_eq!(glow(&taken), glow(&kind.exported), "{}", kind.called);
        let mut model = Model::read(&taken).expect("a model");
        assert!(!model.take_mark(), "{}: the mark is gone", kind.called);
        assert!(!told(&editor, &kind.file).is_empty(), "{}", kind.called);
    }
    let lantern = kinds().remove(0);
    let larger = testkit::boxes_glb(&[(Vec3::ZERO, Vec3::splat(1.5))], "glass", [1.0; 4]);
    saved_elsewhere(&mut editor, &scratch, &lantern.file, &meant(&larger));
    let told = told(&editor, &lantern.file);
    assert!(
        told.iter().any(|says| says.starts_with("Shape")),
        "what changed is told: {told:?}"
    );
}

#[test]
fn a_file_no_version_is_kept_of_plays_as_it_is_and_its_page_asks() {
    for kind in kinds() {
        let scratch = tempfile::tempdir().expect("scratch");
        game().write_to(&scratch.path().join("game"));
        std::fs::write(on_disk(&scratch, &kind.file), &kind.exported).expect("another's");
        let mut editor = started(&scratch);
        assert!(
            editor
                .project
                .as_ref()
                .is_some_and(|project| project.loads())
        );
        let stands = standing(&mut editor, &kind.file);
        assert!(
            stands == kind.exported,
            "{}: nothing is written",
            kind.called
        );

        let drawn = page(&mut editor, &kind);
        for choice in ["Choose the old file…", "Take it as it is"] {
            assert!(
                drawn.any(|text| text == choice),
                "{}: {drawn:?}",
                kind.called
            );
        }
        let warned_of = editor::findings::warnings(&mut editor);
        assert!(
            warned_of.iter().any(|found| found.thing == kind.page.1),
            "{} is to be looked at",
            kind.called
        );

        let old = scratch.path().join("old.glb");
        std::fs::write(&old, &kind.finished).expect("the old file");
        returning::compare_with(&mut editor, &kind.file, &old).expect("compared");
        let compared = standing(&mut editor, &kind.file);
        assert_eq!(rests(&compared), rests(&kind.finished), "{}", kind.called);
        assert_eq!(glow(&compared), glow(&kind.finished), "{}", kind.called);
        editor.undo();

        returning::take_as_it_is(&mut editor, &kind.file).expect("taken");
        let taken = standing(&mut editor, &kind.file);
        assert!(gltf::is_signed(&taken), "{}", kind.called);
        assert_eq!(rests(&taken), rests(&kind.exported), "{}", kind.called);
        let drawn = page(&mut editor, &kind);
        assert!(
            !drawn.any(|text| text == "Take it as it is"),
            "{}",
            kind.called
        );
    }
}

/// A clip an animator made shorter is theirs to keep so, or to have as long as it was, and it is
/// told either way.
#[test]
fn a_clip_that_came_back_shorter_is_taken_or_stretched_to_what_it_was() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = with_kept(&scratch);
    let shorter = [("jab", Seconds(0.3)), ("cross", Seconds(0.6))];
    let shorter = testkit::library_glb(&testkit::rig(), &shorter);
    saved_elsewhere(&mut editor, &scratch, JABS, &shorter);
    assert_eq!(told(&editor, JABS), ["jab is 100 ms shorter than before"]);

    let clip = ModelPart::Clip("jab".to_owned());
    for (choice, long) in [
        (PartChoice::NewAtItsOldLength, 400.0),
        (PartChoice::New, 300.0),
        (PartChoice::AsItWas, 400.0),
    ] {
        returning::choose(&mut editor, JABS, &clip, choice).expect("chosen");
        let model = Model::read(&standing(&mut editor, JABS)).expect("a model");
        let runs = model.clip_length("jab").expect("the clip").millis();
        assert_eq!(Millis(runs.0.round()), Millis(long), "{choice:?}");
    }
    assert!(page(&mut editor, &kinds()[3]).any(|text| text == "Keep as it was"));
}

/// What a body names must be in its files: a save that lost some of it is told by name, and the
/// game stays as it last loaded until it is solved.
#[test]
fn a_save_the_body_cannot_play_by_is_a_problem_by_name_that_the_last_good_file_solves() {
    let all = testkit::body_clips();
    let without = all.iter().filter(|(name, _)| *name != "attack").copied();
    let without: Vec<_> = without.collect();
    let mut short = all.clone();
    for (name, length) in &mut short {
        if *name == "attack" {
            *length = Seconds(0.05);
        }
    }
    let mut renamed = testkit::rig();
    for node in &mut renamed.nodes {
        if node.name == "hand.r" {
            node.name = "paw.r".to_owned();
        }
    }
    let rig = testkit::rig();
    let file = part_file(&path("body", BODY), ".glb");
    for (called, bytes, names, tells) in [
        (
            "a clip it plays is gone",
            testkit::skin_glb(&rig, &without),
            "attack",
            vec!["Clip: attack is gone"],
        ),
        (
            "a mark lies after the clip's end",
            testkit::skin_glb(&rig, &short),
            "attack",
            Vec::new(),
        ),
        (
            "a joint it holds things by is renamed",
            testkit::skin_glb(&renamed, &all),
            "hand.r",
            vec!["Joint: paw.r is new", "Joint: hand.r is gone"],
        ),
    ] {
        let scratch = tempfile::tempdir().expect("scratch");
        let mut editor = with_kept(&scratch);
        let good = standing(&mut editor, &file);
        saved_elsewhere(&mut editor, &scratch, &file, &meant(&bytes));

        editor.finish_busy();
        let project = editor.project.as_mut().expect("a project");
        project.settle();
        assert!(project.content.is_some(), "{called}: the game stays");
        let report = project.report.clone().expect("a problem");
        assert!(report.to_string().contains(names), "{called}: {report}");
        for says in tells {
            let told = told(&editor, &file);
            assert!(told.iter().any(|told| told == says), "{called}: {told:?}");
        }
        returning::put_back(&mut editor, &file).expect("put back");
        assert!(standing(&mut editor, &file) == good, "{called}");
        support::settled(&mut editor);
    }
}

#[test]
fn a_file_that_is_no_model_is_refused_on_its_page_and_the_last_good_one_can_be_put_back() {
    for kind in kinds() {
        let scratch = tempfile::tempdir().expect("scratch");
        let mut editor = with_kept(&scratch);
        support::written(&mut editor);
        std::fs::write(on_disk(&scratch, &kind.file), b"glTF, or so it says").expect("saved");
        let project = editor.project.as_mut().expect("a project");
        let taken = project.outside_changes(FolderChange::Unknown);
        returning::came_back(&mut editor, &taken);

        let drawn = page(&mut editor, &kind);
        assert!(
            drawn.any(|text| text == "This model can't be taken in")
                && drawn.any(|text| text.contains("it isn't a whole glTF binary")),
            "{}: {drawn:?}",
            kind.called
        );
        returning::put_back(&mut editor, &kind.file).expect("put back");
        assert!(
            standing(&mut editor, &kind.file) == kind.finished,
            "{}",
            kind.called
        );
        support::settled(&mut editor);
    }
}

/// The versions kept are of what the game uses: made when it is opened, let go of once the model
/// left and nothing brings it back, and all of them at a press.
#[test]
fn a_version_is_kept_of_each_model_until_it_left_the_game_for_good() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = with_kept(&scratch);
    let kept = kept(&mut editor);
    let lantern = &kinds()[0];
    assert_eq!(kept.of(&lantern.file).as_ref(), Some(&lantern.finished));

    support::delete(&mut editor, vec![lantern.page.1.clone()]);
    support::written(&mut editor);
    drop(editor);
    let mut editor = started(&scratch);
    support::come(&editor.work, "a version kept of the cap", || {
        kept.of(&piece_file("cap"))
    });
    editor.finish_busy();
    assert!(kept.of(&lantern.file).is_some(), "a step can bring it back");
    drop(editor);

    forget_steps(&scratch);
    let editor = started(&scratch);
    support::come(&editor.work, "the lantern forgotten", || {
        kept.of(&lantern.file).is_none().then_some(())
    });
    assert!(kept.of(&piece_file("cap")).is_some());

    editor.user.forget_models().expect("cleared");
    assert!(kept.of(&piece_file("cap")).is_none());
}

/// What the user's folder holds is the editor's own, but any program of the user can write there: a
/// version that is no model any more repairs nothing and breaks nothing.
#[test]
fn a_kept_version_swapped_for_something_else_never_reaches_the_game() {
    for kind in kinds() {
        let scratch = tempfile::tempdir().expect("scratch");
        let mut editor = with_kept(&scratch);
        let swapped = kept_file(&scratch, &kind.file);
        std::fs::write(&swapped, b"not a model").expect("swapped");
        saved_elsewhere(&mut editor, &scratch, &kind.file, &kind.exported);
        let stands = standing(&mut editor, &kind.file);
        assert!(
            stands == kind.exported,
            "{}: it plays as it came",
            kind.called
        );
        assert!(
            returning::put_back(&mut editor, &kind.file).is_err(),
            "{}",
            kind.called
        );
        assert!(standing(&mut editor, &kind.file) == kind.exported);
        support::settled(&mut editor);
    }
}

/// Another program opens joints only where a shape hangs on them, so a file of clips goes out with
/// one, and what comes back is the clips alone.
#[cfg(unix)]
#[test]
fn a_file_of_clips_goes_out_with_a_shape_and_comes_back_without_it() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = with_kept(&scratch);
    let out = scratch.path().join("opened");
    let program = support::program(
        &scratch.path().join("sculptor"),
        &format!(
            "printf '%s' \"$1\" > '{0}.part' && mv '{0}.part' '{0}'",
            out.display()
        ),
    );
    editor.settings.programs.model = Some(program);
    assert_eq!(
        support::opened_elsewhere(&mut editor, JABS),
        Ok("sculptor".to_owned())
    );
    let lent = support::brought(|| std::fs::read_to_string(&out).ok());
    let lent = Path::new(&lent);
    assert!(!lent.starts_with(scratch.path().join("game")), "{lent:?}");
    let bytes = std::fs::read(lent).expect("the copy");
    assert!(gltf::inspect(&bytes).expect("a model").skinned);
    assert!(
        standing(&mut editor, JABS) == kinds()[3].finished,
        "the game's is as it was"
    );

    let mut edited = Model::read(&bytes).expect("a model");
    edited.stretch_clip("jab", Seconds(0.5));
    let edited = put_together_anew(&edited.write());
    std::fs::write(lent, meant(&edited)).expect("saved there");
    let came_back = support::brought(|| {
        elsewhere::take_lent(&mut editor);
        Some(told(&editor, JABS)).filter(|told| !told.is_empty())
    });
    assert_eq!(came_back, ["jab is 100 ms longer than before"]);
    let taken = gltf::inspect(&standing(&mut editor, JABS)).expect("a model");
    assert!(
        taken.tree.named("Armature").is_none(),
        "nor what it hung from"
    );
    assert!(!taken.skinned && taken.triangles == 0);
    editor.undo();
    assert!(standing(&mut editor, JABS) == kinds()[3].finished);
}

fn rests(bytes: &[u8]) -> Option<NodeTree> {
    let inspected = gltf::inspect(bytes).expect("a model");
    let mut tree = inspected.tree;
    tree.nodes.retain(|node| !node.mesh);
    (tree.nodes.len() > 1).then_some(tree)
}

fn glow(bytes: &[u8]) -> usize {
    Model::read(bytes).expect("a model").glowing().len()
}

fn kept_file(scratch: &TempDir, file: &str) -> std::path::PathBuf {
    let found = support::bytes_under(&scratch.path().join("user"));
    let found = found.into_keys().find(|at| at.ends_with(file));
    scratch
        .path()
        .join("user")
        .join(found.expect("a kept copy"))
}

/// Forgets what was done to the game, as a user folder without its history has it.
fn forget_steps(scratch: &TempDir) {
    let user = scratch.path().join("user");
    for file in support::bytes_under(&user).into_keys() {
        if !file.extension().is_some_and(|ext| ext == "glb") {
            std::fs::remove_file(user.join(file)).expect("removed");
        }
    }
}
