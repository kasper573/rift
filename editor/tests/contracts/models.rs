//! Models made in other programs: one dropped on the editor is a prop at once, one that comes back
//! is given back what its export lost, and one nobody knows is asked about.

use std::collections::BTreeSet;
use std::path::Path;

use ::gltf::json;
use ::gltf::json::extensions::scene::khr_lights_punctual::{KhrLightsPunctual, Light, Type};
use ::gltf::json::validation::Checked;
use bevy::math::Vec3;
use editor::app::Editor;
use editor::import::model::{MEANT_MARK, Model};
use editor::import::repair::ModelPart;
use editor::import::{self, programs, returning};
use editor::project::watch::FolderChange;
use editor::user::UserFolder;
use editor::views::prop;
use engine::core::content::{FileHash, gltf};
use engine::systems::area::prop::PropDef;
use testkit::{Game, boxes_glb, png};

use crate::support;

const LANTERN_MODEL: &str = "lantern.prop.glb";

/// Two boxes apart, the second one's own light.
fn lantern(second_is: f32) -> Vec<u8> {
    let boxes = [
        (Vec3::ZERO, Vec3::splat(1.0)),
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

/// An editor on a game with a lantern that glows, its model known to this computer.
fn with_lantern(scratch: &tempfile::TempDir) -> Editor {
    let game = support::game().prop_of("lantern", lit(&lantern(1.0)), serde_json::json!({}));
    game.write_to(&scratch.path().join("game"));
    let mut editor = support::start(scratch);
    let kept = {
        let project = support::settled(&mut editor);
        project.kept_models.clone().expect("kept models")
    };
    while kept.of(LANTERN_MODEL).is_none() {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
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
    let returned = &editor.views.prop.returned[LANTERN_MODEL];
    assert_eq!(returned.repaired.kept, BTreeSet::from([ModelPart::Glow]));

    returning::choose(&mut editor, LANTERN_MODEL, &ModelPart::Glow, false).expect("chosen");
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
    let returned = &editor.views.prop.returned[LANTERN_MODEL];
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
    let scratch = tempfile::tempdir().expect("scratch");
    let game = support::game().prop_of("lantern", lit(&lantern(1.0)), serde_json::json!({}));
    let folder = scratch.path().join("game");
    game.write_to(&folder);
    std::fs::write(folder.join(LANTERN_MODEL), lantern(1.0)).expect("another's model");
    let mut editor = support::start(&scratch);
    support::settled(&mut editor);
    assert_eq!(model_in(&mut editor), lantern(1.0), "nothing is written");

    let old = scratch.path().join("old.glb");
    std::fs::write(&old, lit(&lantern(1.0))).expect("the old file");
    returning::compare_with(&mut editor, LANTERN_MODEL, &old).expect("compared");
    let compared = model_in(&mut editor);
    assert!(gltf::is_signed(&compared) && glowing(&compared) > 0);
    editor.undo();
    assert_eq!(model_in(&mut editor), lantern(1.0));

    returning::take_as_it_is(&mut editor, LANTERN_MODEL).expect("taken");
    let taken = model_in(&mut editor);
    assert!(gltf::is_signed(&taken));
    assert_eq!(glowing(&taken), 0);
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
    std::fs::write(&pictured, with_picture_and_lamp(&lone)).expect("picked");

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

/// A game folder is content from somebody else, so nothing in it says what is started, and a
/// model's name is one argument whatever it holds.
#[cfg(unix)]
#[test]
fn only_the_users_own_folder_says_what_opens_a_model_and_its_name_is_one_argument() {
    use std::os::unix::fs::PermissionsExt;

    let scratch = tempfile::tempdir().expect("scratch");
    let told = scratch.path().join("told");
    let program = scratch.path().join("sculptor");
    let script = format!(
        "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{0}.part' && mv '{0}.part' '{0}'\n",
        told.display()
    );
    std::fs::write(&program, script).expect("a program");
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).expect("runs");
    let setup = serde_json::json!({
        "title": "Sculptor",
        "find": { "names": ["sculptor"], "places": [program] },
        "arguments": ["--open", "{model}"],
    });
    let set_up = |root: &Path| {
        let folder = root.join("programs/sculptor");
        std::fs::create_dir_all(&folder).expect("a folder");
        std::fs::write(folder.join("program.json"), setup.to_string()).expect("a setup");
    };
    let game = scratch.path().join("game \"; touch owned; '");
    Game::new().write_to(&game);
    set_up(&game);
    let user = UserFolder::at(scratch.path().join("user"));
    let model = game.join("crate.prop.glb");

    let nowhere = scratch.path().join("nowhere");
    let opened = programs::open(&user, Some(&nowhere), &model);
    assert!(opened.is_err(), "a program that isn't there: {opened:?}");
    assert!(!told.exists(), "the game's folder starts nothing");

    set_up(&scratch.path().join("user"));
    let opened = programs::open(&user, Some(&program), &model);
    assert_eq!(opened, Ok("Sculptor".to_owned()));
    while !told.exists() {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let said = std::fs::read_to_string(&told).expect("what it was given");
    let given: Vec<&str> = said.lines().collect();
    assert_eq!(given, ["--open", model.to_str().expect("a path")]);
    assert!(!scratch.path().join("owned").exists());
}
