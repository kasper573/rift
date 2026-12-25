use std::io::Write;
use std::path::Path;

use editor::{import, rows};
use engine::core::content::{fields_file, gltf, parent_of};
use testkit::{path, png};

use crate::support::{self, Window};

/// An FBX file in centimetres, Z up, of one joint a metre above its root.
const HIP_FBX: &str = r#"; FBX 7.4.0 project file
FBXHeaderExtension:  {
	FBXHeaderVersion: 1003
	FBXVersion: 7400
}
GlobalSettings:  {
	Version: 1000
	Properties70:  {
		P: "UpAxis", "int", "Integer", "",2
		P: "UpAxisSign", "int", "Integer", "",1
		P: "FrontAxis", "int", "Integer", "",1
		P: "FrontAxisSign", "int", "Integer", "",-1
		P: "CoordAxis", "int", "Integer", "",0
		P: "CoordAxisSign", "int", "Integer", "",1
		P: "UnitScaleFactor", "double", "Number", "",1
	}
}
Objects:  {
	Model: 1000, "Model::root", "Null" {
		Version: 232
	}
	Model: 1001, "Model::hip", "LimbNode" {
		Version: 232
		Properties70:  {
			P: "Lcl Translation", "Lcl Translation", "", "A",0,0,100
		}
	}
}
Connections:  {
	C: "OO",1000,0
	C: "OO",1001,1000
}
"#;

#[test]
fn importing_brings_folders_whole_unpacks_archives_and_converts_fbx() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = support::game().file("art/Pack/readme.txt", b"the game's own".to_vec());
    let mut editor = support::open(game, &scratch);
    let picked = tempfile::tempdir().expect("picked");
    let pack = picked.path().join("Pack");
    write(&pack.join("Textures/Wood Planks.png"), &png(4, 4));
    write(&pack.join("readme.txt"), b"the seller's");
    write(&pack.join("Hero.fbx"), HIP_FBX.as_bytes());
    write(&pack.join("hero.item.json"), b"{}");
    write(&pack.join(".DS_Store"), b"");
    let mut archive = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    archive
        .start_file("deep/Rock.png", zip::write::SimpleFileOptions::default())
        .expect("an entry");
    archive.write_all(&png(2, 2)).expect("its bytes");
    let archive = archive.finish().expect("an archive").into_inner();
    write(&pack.join("Extras.zip"), &archive);

    let (incoming, failed) = import::review(
        &support::settled(&mut editor).files,
        "art",
        import::gather(std::slice::from_ref(&pack), &|_| {}),
    );
    let made = import::import(&mut editor, incoming).expect("imported");
    assert!(
        failed.is_empty(),
        "{:?}",
        failed.iter().map(|f| &f.why).collect::<Vec<_>>()
    );
    let mut made = made;
    made.sort();
    assert_eq!(
        made,
        [
            "art/Pack/Extras/deep/Rock.png",
            "art/Pack/Hero.glb",
            "art/Pack/Textures/Wood Planks.png",
        ],
        "a file the game holds already, one named as content and a hidden one stay out"
    );
    let files = support::files(&mut editor);
    assert_eq!(
        files.get("art/Pack/readme.txt").map(|bytes| bytes.to_vec()),
        Some(b"the game's own".to_vec())
    );
    let hero = gltf::inspect(&files.get("art/Pack/Hero.glb").expect("the converted model"))
        .expect("a glTF binary");
    let hip = hero.tree.named("hip").expect("the hip joint");
    let standing = hero.tree.worlds()[hip].w_axis;
    assert!(
        (standing.y - 1.0).abs() < 1e-4 && standing.z.abs() < 1e-4,
        "converted to metres with Y up: {standing:?}"
    );

    let project = support::settled(&mut editor);
    let (mut incoming, _) = import::review(
        &project.files,
        "art/Pack",
        import::gather(&[pack.join("readme.txt")], &|_| {}),
    );
    let readme = &mut incoming[0];
    assert!(
        readme.replaces && !readme.take,
        "a file already there is kept unless picked"
    );
    readme.take = true;
    import::import(&mut editor, incoming).expect("replaced");
    assert_eq!(
        support::files(&mut editor)
            .get("art/Pack/readme.txt")
            .map(|bytes| bytes.to_vec()),
        Some(b"the seller's".to_vec())
    );
}

fn write(path: &Path, bytes: &[u8]) {
    std::fs::create_dir_all(path.parent().expect("a folder")).expect("its folder");
    std::fs::write(path, bytes).expect("written");
}

#[test]
fn a_clip_dropped_on_the_game_comes_in_as_a_sound_of_its_name() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(support::game().sfx("growl"), &scratch);
    let folder = parent_of(&path("sound", "growl")).to_owned();
    let dropped = tempfile::tempdir().expect("dropped");
    let hit = dropped.path().join("Big Hit.wav");
    write(&hit, &testkit::wav());

    let files = &support::settled(&mut editor).files;
    let gathered = import::gather(std::slice::from_ref(&hit), &|_| {});
    let (incoming, _) = import::review(files, &folder, gathered);
    let made = import::import(&mut editor, incoming).expect("imported");

    let sound = path("sound", "big_hit");
    assert_eq!(made, [format!("{sound}.wav")]);
    assert!(support::files(&mut editor).index().is_content(&sound));
}

#[test]
fn a_sound_that_lacks_its_clip_says_so_and_takes_one_where_its_page_asks_for_it() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(support::game().sfx("growl"), &scratch);
    let step = rows::new_file(&mut editor, "sound", "Step mud", None).expect("made");
    support::settled(&mut editor);
    editor.open_path(&step);
    let mut window = Window::new(1600.0);
    let drawn = window.frame(&mut editor, Vec::new());
    let needs = "Needs a clip. The game doesn't start until it has it.";
    for said in [needs, "Choose a clip…"] {
        assert!(drawn.any(|text| text == said), "{said}: {drawn:?}");
    }

    let dropped = tempfile::tempdir().expect("dropped");
    let clip = dropped.path().join("Squelch.wav");
    write(&clip, &testkit::wav());
    let told = window.held_over(&mut editor, &[clip.to_str().expect("a path")]);
    let becomes = "Squelch.wav becomes the clip of Step mud";
    assert!(told.any(|text| text == becomes), "{told:?}");
    window.let_go(&mut editor, &clip);

    let held = support::files(&mut editor).get(&format!("{step}.wav"));
    assert_eq!(held.map(|clip| clip.to_vec()), Some(testkit::wav()));
    let stated = support::files(&mut editor).get(&fields_file(&step));
    assert_eq!(stated, None, "it states nothing of its own");
    assert!(editor::findings::stopping(&mut editor).is_empty());
    let drawn = window.frame(&mut editor, Vec::new());
    assert!(!drawn.any(|text| text == needs), "{drawn:?}");
    assert!(drawn.any(|text| text == "Replace the clip…"), "{drawn:?}");
}
