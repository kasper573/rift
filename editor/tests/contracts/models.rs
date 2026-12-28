//! Models made in other programs: one dropped on the editor is a prop at once, one that comes back
//! is given back what its export lost, and one nobody knows is asked about.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

use ::gltf::json;
use ::gltf::json::extensions::scene::khr_lights_punctual::{KhrLightsPunctual, Light, Type};
use ::gltf::json::validation::Checked;
use bevy::math::Vec3;
use editor::app::Editor;
use editor::import::model::{MEANT_MARK, Model};
use editor::import::repair::{ModelPart, PartChoice};
use editor::import::returning::ReturnedModel;
use editor::import::sheet::SheetPlace;
use editor::import::{self, returning};
use editor::lists;
use editor::project::GltfCache;
use editor::project::watch::FolderChange;
use editor::tabs::EditorPage;
use editor::views::prop;
use engine::core::content::{FileHash, gltf};
use engine::core::math::Pos;
use engine::systems::area::prop::{Footprint, PropDef};
use testkit::{box_footprint, boxes_glb, png};
use ui::egui::PointerButton;

use crate::support::{self, Drawn, Window};

const LANTERN_MODEL: &str = "lantern.prop.glb";

/// Two boxes apart, the second one's own light.
fn lantern(second_is: f32) -> Vec<u8> {
    lantern_of(1.0, second_is)
}

fn lantern_of(first_is: f32, second_is: f32) -> Vec<u8> {
    let boxes = [
        (Vec3::ZERO, Vec3::splat(first_is)),
        (Vec3::new(3.0, 0.0, 0.0), Vec3::splat(second_is)),
    ];
    boxes_glb(&boxes, "glass", [1.0; 4])
}

/// `bytes` with the second of its two boxes giving off light, as the editor writes it.
fn lit(bytes: &[u8]) -> Vec<u8> {
    let mut model = Model::read(bytes).expect("a model");
    let faces = model.faces();
    let far = faces.iter().find(|face| face.corners[0].x > 1.8);
    let piece = model.piece_of(far.expect("the second box").face);
    assert!(piece.len() < faces.len(), "one piece of two");
    model.set_glowing(&piece);
    model.write()
}

fn glowing(bytes: &[u8]) -> usize {
    Model::read(bytes).expect("a model").glowing().len()
}

fn model_in(editor: &mut Editor) -> Vec<u8> {
    let files = support::files(editor);
    files.get(LANTERN_MODEL).expect("the model").to_vec()
}

/// The page of the lantern in the editor's window, and all it says.
fn page(editor: &mut Editor) -> (Window, Drawn) {
    editor.open_row("prop", "lantern.prop");
    let mut window = Window::tall();
    window.frame(editor, Vec::new());
    let drawn = window.frame(editor, Vec::new());
    (window, drawn)
}

fn says(editor: &mut Editor, text: &str) -> bool {
    page(editor).1.any(|drawn| drawn == text)
}

/// What came back as the lantern's model.
fn known(editor: &Editor) -> &ReturnedModel {
    let files = &editor.project.as_ref().expect("a project").files;
    let returned = editor.views.returned.of(files, LANTERN_MODEL);
    returned.expect("it came back")
}

/// An editor on a game with a lantern that glows, its model known to this computer.
fn with_lantern(scratch: &tempfile::TempDir) -> Editor {
    let game = support::game().prop_of("lantern", lit(&lantern(1.0)), serde_json::json!({}));
    game.write_to(&scratch.path().join("game"));
    let mut editor = support::start(scratch);
    let kept = {
        let project = support::settled(&mut editor);
        project.kept_models.clone().expect("kept models")
    };
    support::come(&editor.work, "a version kept of the lantern", || {
        kept.of(LANTERN_MODEL)
    });
    editor
}

/// Has another program write `bytes` over the lantern's model, and the editor find it so.
fn saved_elsewhere(editor: &mut Editor, scratch: &tempfile::TempDir, bytes: &[u8]) {
    support::written(editor);
    let file = scratch.path().join("game").join(LANTERN_MODEL);
    std::fs::write(file, bytes).expect("saved by another program");
    let project = editor.project.as_mut().expect("a project");
    let taken = project.outside_changes(FolderChange::Unknown);
    assert_eq!(taken, [LANTERN_MODEL]);
    returning::came_back(editor, &taken);
}

#[test]
fn a_model_brought_back_without_its_glow_gets_it_back_and_each_difference_is_a_choice() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = with_lantern(&scratch);
    let before = model_in(&mut editor);
    let lights = glowing(&before);
    assert!(lights > 0);

    saved_elsewhere(&mut editor, &scratch, &lantern(1.0));

    let repaired = model_in(&mut editor);
    assert!(gltf::is_signed(&repaired), "taken in");
    assert_eq!(glowing(&repaired), lights, "what the export lost is back");
    let returned = known(&editor);
    assert_eq!(returned.repaired.kept, BTreeSet::from([ModelPart::Glow]));

    returning::choose(
        &mut editor,
        LANTERN_MODEL,
        &ModelPart::Glow,
        PartChoice::New,
    )
    .expect("chosen");
    assert_eq!(glowing(&model_in(&mut editor)), 0, "as it came");
    editor.undo();
    assert_eq!(
        model_in(&mut editor),
        before,
        "the save and all that was made of it are one step"
    );
}

#[test]
fn an_export_the_editor_set_up_is_taken_as_it_is_meant() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = with_lantern(&scratch);
    let edited = lantern(1.5);
    let mut meant = ::gltf::binary::Glb::from_slice(&edited).expect("a glTF binary");
    let mut root = json::Root::from_slice(&meant.json).expect("its document");
    root.asset.copyright = Some(MEANT_MARK.to_owned());
    meant.json = root.to_vec().expect("written").into();

    saved_elsewhere(
        &mut editor,
        &scratch,
        &meant.to_vec().expect("a glTF binary"),
    );

    let taken = model_in(&mut editor);
    assert_eq!(glowing(&taken), 0, "nothing is put back");
    assert!(gltf::is_signed(&taken));
    let mut model = Model::read(&taken).expect("a model");
    assert!(!model.take_mark(), "the mark is gone");
    let returned = known(&editor);
    let told: Vec<&str> = (returned.repaired.changes.iter())
        .map(|change| change.says.as_str())
        .collect();
    assert!(
        told.iter().any(|says| says.starts_with("Shape")),
        "what changed is told: {told:?}"
    );
}

#[test]
fn a_model_nobody_knows_plays_as_it_is_until_it_is_taken_or_compared() {
    const TAKE: &str = "Take it as it is";
    const FITS: &str = "The outline may not fit this model any more";
    let scratch = tempfile::tempdir().expect("scratch");
    let drawn = serde_json::json!({ "footprint": box_footprint(9.0, 9.0) });
    let game = support::game().prop_of("lantern", lit(&lantern(1.0)), drawn);
    let came = lantern_of(1.5, 1.0);
    let folder = scratch.path().join("game");
    game.write_to(&folder);
    std::fs::write(folder.join(LANTERN_MODEL), &came).expect("another's model");
    let mut editor = support::start(&scratch);
    support::settled(&mut editor);
    assert_eq!(model_in(&mut editor), came, "nothing is written");
    assert!(says(&mut editor, TAKE) && says(&mut editor, FITS));

    let old = scratch.path().join("old.glb");
    std::fs::write(&old, lit(&lantern(1.0))).expect("the old file");
    returning::compare_with(&mut editor, LANTERN_MODEL, &old).expect("compared");
    let compared = model_in(&mut editor);
    assert!(gltf::is_signed(&compared) && glowing(&compared) > 0);
    assert!(!says(&mut editor, TAKE));
    assert!(says(&mut editor, FITS), "nobody said what it is to be");
    support::written(&mut editor);
    editor.undo();
    assert_eq!(model_in(&mut editor), came);
    support::written(&mut editor);
    assert!(says(&mut editor, TAKE) && says(&mut editor, FITS));

    drop(editor);
    let mut editor = support::start(&scratch);
    support::settled(&mut editor);
    assert_eq!(model_in(&mut editor), came, "nothing came back");
    assert!(says(&mut editor, TAKE), "it is asked about again");

    returning::take_as_it_is(&mut editor, LANTERN_MODEL).expect("taken");
    let taken = model_in(&mut editor);
    assert!(gltf::is_signed(&taken));
    assert_eq!(glowing(&taken), 0);
    assert!(says(&mut editor, FITS));

    let (mut window, drawn) = page(&mut editor);
    window.click_at(&mut editor, drawn.at("Drawn"), PointerButton::Primary);
    let kinds = window.frame(&mut editor, Vec::new());
    let fitted = kinds.at("Fitted to the model");
    window.click_at(&mut editor, fitted, PointerButton::Primary);
    support::settled(&mut editor);
    assert!(!says(&mut editor, FITS), "answered");
    editor.undo();
    assert!(says(&mut editor, FITS), "and the answer taken back");
}

/// A box that keeps the picture `png` inside its file and holds a red lamp, as an export writes it.
fn with_picture_and_lamp(png: &[u8]) -> Vec<u8> {
    let whole = lantern(1.0);
    let glb = ::gltf::binary::Glb::from_slice(&whole).expect("a glTF binary");
    let mut root = json::Root::from_slice(&glb.json).expect("its document");
    let mut bin = glb.bin.expect("its data").into_owned();
    while !bin.len().is_multiple_of(4) {
        bin.push(0);
    }
    let view = root.push(json::buffer::View {
        buffer: json::Index::new(0),
        byte_length: png.len().into(),
        byte_offset: Some(bin.len().into()),
        byte_stride: None,
        name: None,
        target: None,
        extensions: None,
        extras: Default::default(),
    });
    bin.extend_from_slice(png);
    root.buffers[0].byte_length = bin.len().into();
    let source = root.push(json::Image {
        buffer_view: Some(view),
        mime_type: Some(json::image::MimeType("image/png".to_owned())),
        name: Some("paint".to_owned()),
        uri: None,
        extensions: None,
        extras: Default::default(),
    });
    let index = root.push(json::Texture {
        name: None,
        sampler: None,
        source,
        extensions: None,
        extras: Default::default(),
    });
    root.materials[0].pbr_metallic_roughness.base_color_texture = Some(json::texture::Info {
        index,
        tex_coord: 0,
        extensions: None,
        extras: Default::default(),
    });
    let light = root.push(Light {
        color: [1.0, 0.0, 0.0],
        extensions: None,
        extras: Default::default(),
        intensity: 10.0,
        name: None,
        range: None,
        spot: None,
        type_: Checked::Valid(Type::Point),
    });
    let lamp = root.push(json::Node {
        translation: Some([0.0, 0.5, 0.0]),
        extensions: Some(json::extensions::scene::Node {
            khr_lights_punctual: Some(KhrLightsPunctual { light }),
            ..Default::default()
        }),
        ..Default::default()
    });
    root.scenes[0].nodes.push(lamp);
    root.extensions_used.push("KHR_lights_punctual".to_owned());
    gltf::glb(&root, bin)
}

/// `model` with its first material a glass that has a thickness and leaves out how far light
/// comes in it.
fn of_thick_glass(model: &[u8]) -> Vec<u8> {
    let mut glb = ::gltf::binary::Glb::from_slice(model).expect("a glTF binary");
    let mut document: serde_json::Value = serde_json::from_slice(&glb.json).expect("its document");
    document["materials"][0]["extensions"] =
        serde_json::json!({ "KHR_materials_volume": { "thicknessFactor": 0.02 } });
    glb.json = serde_json::to_vec(&document).expect("a document").into();
    glb.to_vec().expect("a glTF binary")
}

/// `sources` as a drop on the folder `props` brings them in.
fn dropped(editor: &mut Editor, sources: &[&Path]) -> Vec<import::Incoming> {
    let files = support::settled(editor).files.clone();
    let (incoming, failed) = import::review(&files, "props", import::gather(sources, &|_| {}));
    assert!(failed.is_empty());
    incoming
}

#[test]
fn a_mesh_without_joints_comes_in_as_a_prop_with_an_outline_its_lamp_and_shared_pictures() {
    let scratch = tempfile::tempdir().expect("scratch");
    let picked = tempfile::tempdir().expect("picked");
    let game = support::game()
        .asset("textures/planks.png", png(6, 6))
        .default_file(
            "prop",
            serde_json::json!({ "shadow": true, "stands": "ground" }),
        );
    let mut editor = support::open(game, &scratch);
    let (pictured, lone) = (picked.path().join("Hand Lantern.glb"), png(6, 6));
    let model = of_thick_glass(&with_picture_and_lamp(&lone));
    std::fs::write(&pictured, model).expect("picked");

    let incoming = dropped(&mut editor, &[&pictured]);
    assert_eq!(incoming[0].path, "props/hand_lantern.prop.glb");
    let made = import::import(&mut editor, incoming).expect("imported");
    assert_eq!(made, ["props/hand_lantern.prop.glb"]);

    let project = support::settled(&mut editor);
    let prop = project
        .read::<PropDef>("props/hand_lantern.prop")
        .expect("the prop reads");
    assert!(
        !prop.footprint.is_none(),
        "nobody walks through what just came in"
    );
    let light = prop.light.as_ref().expect("the lamp is its light");
    assert_eq!(light.color.0, [255, 0, 0]);
    let bytes = project.files.get(&made[0]).expect("the model");
    assert!(gltf::is_signed(&bytes));
    assert_eq!(
        gltf::image_uris(&bytes),
        [Some("../textures/planks.png".to_owned())],
        "a picture the game has already is the game's"
    );
    let copies = project.files.paths().filter(|path| {
        path.ends_with(".png")
            && project.files.hash_of(path).as_ref() == Some(&FileHash::of(&lone).hash)
    });
    assert_eq!(copies.count(), 1);

    assert!(prop::set_right(
        &mut editor,
        "props/hand_lantern.prop",
        editor::import::model::Fit {
            scale: 2.0,
            ..Default::default()
        }
    ));
    let project = support::settled(&mut editor);
    let step = project.history.steps().last().expect("a step");
    assert_eq!(
        step.words, "Hand lantern · Size",
        "though its outline followed"
    );
    let larger = project
        .read::<PropDef>("props/hand_lantern.prop")
        .expect("the prop reads");
    let reach = |prop: &PropDef| prop.footprint.reach().expect("an outline").0;
    assert!(
        (reach(&larger) - 2.0 * reach(&prop)).abs() < 0.01,
        "its outline follows its size"
    );
}

/// A model is content from elsewhere: whatever is wrong with it is said, and nothing of it lands.
#[test]
fn a_broken_or_huge_model_is_refused_with_a_reason() {
    let scratch = tempfile::tempdir().expect("scratch");
    let picked = tempfile::tempdir().expect("picked");
    let mut editor = support::open(support::game(), &scratch);
    let whole = lantern(1.0);
    let edited = |edit: &dyn Fn(&mut json::Root)| {
        let mut glb = ::gltf::binary::Glb::from_slice(&whole).expect("a glTF binary");
        let mut root = json::Root::from_slice(&glb.json).expect("its document");
        edit(&mut root);
        glb.json = root.to_vec().expect("written").into();
        glb.to_vec().expect("a glTF binary")
    };
    let cases: [(&str, Vec<u8>); 5] = [
        ("cut short", whole[..whole.len() / 2].to_vec()),
        ("no model at all", b"glTF, says its name".to_vec()),
        (
            "more corners than it holds",
            edited(&|root| {
                for accessor in &mut root.accessors {
                    accessor.count = (1_u64 << 40).into();
                }
            }),
        ),
        (
            "data past its end",
            edited(&|root| {
                for view in &mut root.buffer_views {
                    view.byte_offset = Some((u64::MAX - 7).into());
                }
            }),
        ),
        ("far too heavy", {
            let boxes = vec![(Vec3::ZERO, Vec3::ONE); 9000];
            boxes_glb(&boxes, "glass", [1.0; 4])
        }),
    ];
    let before: Vec<String> = support::files(&mut editor).paths().cloned().collect();
    for (what, bytes) in cases {
        let file = picked.path().join("thing.glb");
        std::fs::write(&file, bytes).expect("picked");
        let incoming = dropped(&mut editor, &[&file]);
        assert!(
            incoming[0].refused.is_some() && !incoming[0].take,
            "{what}: {:?}",
            incoming[0].refused
        );
        assert!(import::import(&mut editor, incoming).is_err(), "{what}");
    }
    let after: Vec<String> = support::files(&mut editor).paths().cloned().collect();
    assert_eq!(after, before);
}

#[test]
fn an_import_shows_what_it_made_which_can_be_a_model_file_alone_instead() {
    let scratch = tempfile::tempdir().expect("scratch");
    let picked = tempfile::tempdir().expect("picked");
    let shared = png(6, 6);
    let game = support::game()
        .asset("textures/planks.png", shared.clone())
        .default_file(
            "prop",
            serde_json::json!({ "shadow": true, "stands": "ground" }),
        );
    let mut editor = support::open(game, &scratch);
    let model = picked.path().join("Hand Lantern.glb");
    std::fs::write(&model, with_picture_and_lamp(&shared)).expect("picked");
    support::settled(&mut editor);
    let gathered = import::gather(&[&model], &|_| {});
    import::take(
        &mut editor,
        SheetPlace::Folder("props".to_owned()),
        gathered,
    );
    support::settled(&mut editor);
    assert_eq!(editor.messages.newest(), None, "its page shows it");
    let prop = "props/hand_lantern.prop";
    let corner = |x: f64, y: f64| Pos::new(x, y);
    let drawn = Footprint(vec![vec![
        corner(-0.4, -0.3),
        corner(0.5, -0.3),
        corner(0.5, 0.6),
        corner(-0.4, 0.6),
    ]]);
    assert!(prop::shape(&mut editor, prop, drawn));
    let project = support::settled(&mut editor);
    let step = project.history.steps().last().expect("a step");
    assert_eq!(step.words, "Hand lantern · Outline", "by the page's word");
    editor.undo();
    support::settled(&mut editor);

    lists::show_list(&mut editor, lists::list_of_kind("prop").expect("a list"));
    let mut window = Window::new(1600.0);
    window.click_with(&mut editor, "Hand lantern", PointerButton::Secondary);
    window.click(&mut editor, "Keep only its model");
    let project = support::settled(&mut editor);
    let alone = "props/hand_lantern.glb";
    assert!(project.files.contains(alone));
    assert!(!project.files.index().is_content(prop));
    let front = editor.tabs.in_front();
    assert!(matches!(front, Some(EditorPage::Asset { path }) if path == alone));
    editor.undo();
    let project = support::settled(&mut editor);
    assert!(project.files.index().is_content(prop), "as it came in");
}

/// A model that left the folder is held in memory no longer than until another is read, so a session that
/// brings in and takes out many holds what its folder does.
#[test]
fn a_model_that_left_the_folder_is_let_go_of() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = support::game()
        .prop_of("lantern", lantern(1.0), serde_json::json!({}))
        .prop_of("lamp", lantern(2.0), serde_json::json!({}));
    let mut editor = support::open(game, &scratch);
    let mut files = support::files(&mut editor).clone();
    let mut read = GltfCache::default();
    let gone = Arc::downgrade(&read.info(&files, LANTERN_MODEL).expect("it reads"));
    files.remove(LANTERN_MODEL);
    let stays = read.info(&files, "lamp.prop.glb").expect("it reads");
    assert!(gone.upgrade().is_none(), "the model that left is held");
    let again = read.info(&files, "lamp.prop.glb").expect("it reads");
    assert!(
        Arc::ptr_eq(&stays, &again),
        "the one that stays was read twice"
    );
}
