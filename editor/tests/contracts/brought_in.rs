//! Models with joints, clips and masks let go of over the editor: what each becomes where it was
//! let go of, all of it one step that the sheet's answers make again and *Cancel* takes back.

use std::path::PathBuf;

use bevy::math::{Quat, Vec3};
use editor::app::Editor;
use editor::import;
use editor::import::sheet::{self, Becomes, SheetPlace};
use editor::lists;
use engine::core::content::ContentFile;
use engine::core::content::files::part_file;
use engine::core::content::gltf::{self, NodeTree, Rest, TreeNode};
use engine::core::units::{Millis, Seconds};
use engine::systems::actor::BodyDef;
use engine::systems::actor::body::Play;
use engine::systems::actor::skeleton::{
    ClipName, JointName, PieceGroupKey, PieceKey, PlayName, TintName,
};
use engine::systems::npc::NpcDef;
use serde_json::json;
use tempfile::TempDir;
use testkit::{Game, path};

use crate::support::{self, Window};

const BODY: &str = "dummy";

fn game() -> Game {
    support::game()
        .npc("guard", 10.0, json!({}))
        .body_of(BODY, &testkit::body_clips(), json!({}))
        .plays(BODY, json!({ "sit": "talk" }))
        .pieces(BODY, "head", &["cap"])
}

/// A creature another program made, on joints no body of the game has: it holds in a hand, and is
/// sat on.
fn beast() -> NodeTree {
    let mut rig = testkit::rig();
    for node in &mut rig.nodes {
        node.name = match node.name.as_str() {
            "hand.r" => "hand_right".to_owned(),
            name => format!("beast_{}", name.replace('.', "_")),
        };
    }
    rig.nodes.push(TreeNode {
        name: "seat".to_owned(),
        parent: Some(1),
        rest: Rest {
            translation: Vec3::new(0.0, 0.3, 0.0),
            rotation: Quat::IDENTITY,
            scale: Vec3::ONE,
        },
        mesh: false,
    });
    rig
}

const BEAST_CLIPS: [(&str, Seconds); 6] = [
    ("Beast_Idle", Seconds(1.0)),
    ("Beast_Walk", Seconds(0.8)),
    ("Beast_Run", Seconds(0.6)),
    ("Beast_Bite", Seconds(0.4)),
    ("Beast_Death", Seconds(1.2)),
    ("Beast_Sniff", Seconds(0.7)),
];

/// Lets go of `files` over `place`.
fn let_go(editor: &mut Editor, scratch: &TempDir, place: SheetPlace, files: &[(&str, Vec<u8>)]) {
    let folder = scratch.path().join("downloads");
    std::fs::create_dir_all(&folder).expect("a folder");
    let sources = files.iter().map(|(name, bytes)| {
        let file = folder.join(name);
        std::fs::write(&file, bytes).expect("a file");
        file
    });
    let sources: Vec<PathBuf> = sources.collect();
    import::begin(editor, place, sources);
    assert_eq!(support::refused(editor), None, "the game loads with it");
    if steps(editor) > 0 {
        support::written_as_the_game_writes_it(editor, "what was let go of");
    }
}

fn on_body(group: Option<&str>) -> SheetPlace {
    SheetPlace::Body {
        body: path("body", BODY),
        group: group.map(PieceGroupKey::new),
    }
}

fn body(editor: &mut Editor, key: &str) -> BodyDef {
    assert_eq!(support::refused(editor), None, "the game loads with it");
    let read = editor.read::<BodyDef>(key).expect("in the project");
    (*read.expect("reads")).clone()
}

fn steps(editor: &Editor) -> usize {
    let project = editor.project.as_ref().expect("a project");
    project.history.applied()
}

fn paths(editor: &mut Editor) -> Vec<String> {
    support::files(editor).paths().cloned().collect()
}

#[test]
fn a_creature_let_go_of_over_the_bodies_is_a_body_that_moves_and_somebody_who_has_it() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(game(), &scratch);
    let before = paths(&mut editor);
    let done = steps(&editor);
    let beast = testkit::skin_glb(&beast(), &BEAST_CLIPS);
    let bodies = SheetPlace::Folder("bodies".to_owned());
    let_go(
        &mut editor,
        &scratch,
        bodies.clone(),
        &[("Beast.glb", beast.clone())],
    );

    let open = editor.views.sheet.as_ref().expect("the sheet");
    let key = open.page.clone();
    assert_eq!(open.becomes, Becomes::NewBody);
    let made = body(&mut editor, &key);
    let play = |play: &str| made.plays.0.get(&PlayName::new(play)).cloned();
    for (name, clip) in [
        ("idle", "Beast_Idle"),
        ("walk", "Beast_Walk"),
        ("run", "Beast_Run"),
        ("attack", "Beast_Bite"),
        ("death", "Beast_Death"),
    ] {
        assert_eq!(play(name), Some(Play::Clip(ClipName::new(clip))), "{name}");
    }
    let bite = &made.marks[&ClipName::new("Beast_Bite")];
    assert_eq!(bite.hit, Some(Millis(200.0)), "halfway through");
    assert_eq!(made.hands.len(), 1, "the hand it holds things in");
    assert!(made.ridden.is_some(), "it is sat on");
    let bytes = support::files(&mut editor).get(&part_file(&key, ".glb"));
    assert!(gltf::is_signed(&bytes.expect("its model")));
    let wearer = path(NpcDef::TABLE, "beast");
    assert!(
        paths(&mut editor)
            .iter()
            .any(|path| path.ends_with("beast.npc.json")),
        "{wearer}"
    );

    let drawn = Window::tall().frame(&mut editor, Vec::new());
    for text in ["Brought in", "Beast_Sniff", "Create", "Cancel"] {
        assert!(drawn.any(|drawn| drawn == text), "{text}: {drawn:?}");
    }

    sheet::answer(&mut editor, |sheet| {
        sheet.name = "Hound".to_owned();
        sheet.worn = false;
        sheet.hit = Some(Millis(150.0));
        let sniff = ClipName::new("Beast_Sniff");
        sheet.plays.insert(PlayName::new("talk"), sniff);
    });
    let renamed = editor.views.sheet.as_ref().expect("the sheet").page.clone();
    assert!(renamed.contains("hound"), "{renamed}");
    let made = body(&mut editor, &renamed);
    let bite = &made.marks[&ClipName::new("Beast_Bite")];
    assert_eq!(bite.hit, Some(Millis(150.0)));
    let now = paths(&mut editor);
    assert!(!now.iter().any(|path| path.contains("beast")), "{now:?}");
    assert_eq!(
        steps(&editor),
        done + 1,
        "every answer makes the one step again"
    );

    sheet::cancel(&mut editor);
    support::settled(&mut editor);
    assert_eq!(paths(&mut editor), before);

    let_go(&mut editor, &scratch, bodies, &[("Beast.glb", beast)]);
    sheet::keep(&mut editor);
    editor.undo();
    support::settled(&mut editor);
    assert_eq!(paths(&mut editor), before, "one step takes all of it back");
}

#[test]
fn a_model_on_the_joints_of_a_body_is_proposed_as_a_variant_of_it() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(game(), &scratch);
    let twin = testkit::skin_glb(&testkit::rig(), &[]);
    let bodies = SheetPlace::Folder("bodies".to_owned());
    let_go(&mut editor, &scratch, bodies, &[("Pale.glb", twin)]);
    let open = editor.views.sheet.as_ref().expect("the sheet");
    let key = open.page.clone();
    let of_dummy = Becomes::VariantOf(path("body", BODY));
    assert!(open.offered.contains(&of_dummy), "{:?}", open.offered);
    sheet::answer(&mut editor, |sheet| sheet.becomes = of_dummy);
    let base = body(&mut editor, &path("body", BODY));
    let made = body(&mut editor, &key);
    assert_eq!(made.plays, base.plays, "it moves as that one does");
}

#[test]
fn a_file_let_go_of_over_a_creature_becomes_its_body() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(game(), &scratch);
    let guard = path("npc", "guard");
    let beast = testkit::skin_glb(&beast(), &BEAST_CLIPS);
    let place = SheetPlace::Wearer(guard.clone());
    let_go(&mut editor, &scratch, place, &[("Beast.glb", beast)]);
    let page = editor.views.sheet.as_ref().expect("the sheet").page.clone();
    let reader = editor.reader().expect("a reader");
    let npc = editor
        .read::<NpcDef>(&guard)
        .expect("there")
        .expect("reads");
    let has = npc.look.body.and_then(|body| reader.path_of(body));
    assert_eq!(has, Some(page.as_str()));
}

/// A display server may tell of one file more than once while it is held over the window.
#[test]
fn what_letting_go_of_files_does_is_said_while_they_are_held_over_each_counted_once() {
    let scratch = tempfile::tempdir().expect("scratch");
    let stock = |of: u8| format!("stock/crosshairs/{of}.png");
    let stocked = (0..20).fold(game(), |game, of| {
        game.asset(&stock(of), testkit::png(1, 1))
    });
    let mut editor = support::open(stocked, &scratch);
    let mut window = Window::new(1600.0);
    let held = tempfile::tempdir().expect("a folder");
    let file = |name: &str, bytes: Vec<u8>| {
        let file = held.path().join(name);
        std::fs::write(&file, bytes).expect("a file");
        file.to_string_lossy().into_owned()
    };
    let beast = testkit::skin_glb(&beast(), &BEAST_CLIPS);
    let broken = beast[..beast.len() - 40].to_vec();
    let candle = testkit::box_glb(Vec3::ONE, "wax", [1.0; 4]);
    let beast = file("Beast.glb", beast);
    let broken = file("Broken.glb", broken);
    let (candle, lamp) = (file("Candle.glb", candle.clone()), file("Lamp.glb", candle));
    let apple = file("Apple.png", testkit::png(1, 1));

    let mut said = |editor: &mut Editor, files: &[&String], said: &str| {
        let files: Vec<&str> = files.iter().map(|file| file.as_str()).collect();
        let drawn = window.held_over(editor, &files);
        let told = drawn.0.iter().any(|(text, _)| text.starts_with(said));
        assert!(told, "{said}: {drawn:?}");
    };
    let guard = path("npc", "guard");
    for beside in [None, Some(guard.as_str()), Some(&stock(3))] {
        if let Some(listed) = beside {
            lists::reveal(&mut editor, listed);
        }
        said(&mut editor, &[&apple], "Apple.png comes into Interface");
        said(&mut editor, &[&beast], "Beast.glb comes in as a body");
        said(&mut editor, &[&candle], "Candle.glb comes in as a prop");
    }
    let both = [&candle, &lamp, &candle, &lamp];
    said(&mut editor, &both, "2 files come in as props");
    let refused = "Broken.glb can't come in: the model doesn't read";
    said(&mut editor, &[&broken], refused);
    let some = "1 of 2 files can't come in, such as Broken.glb: the model doesn't read";
    said(&mut editor, &[&candle, &broken], some);

    editor.open_row(NpcDef::TABLE, &guard);
    let becomes = "Beast.glb becomes the body of guard";
    said(&mut editor, &[&beast, &beast], becomes);
    said(&mut editor, &[&candle], "Candle.glb comes in as a prop");
    said(&mut editor, &[&apple], "Apple.png comes into Interface");
}

#[test]
fn a_second_file_hangs_from_a_joint_of_the_first() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(game(), &scratch);
    let mut horn = testkit::rig();
    horn.nodes.truncate(2);
    horn.nodes[0].name = "horn_root".to_owned();
    horn.nodes[1].name = "horn".to_owned();
    let files = [
        ("Beast.glb", testkit::skin_glb(&beast(), &BEAST_CLIPS)),
        ("Horn.glb", testkit::skin_glb(&horn, &[])),
    ];
    let_go(
        &mut editor,
        &scratch,
        SheetPlace::Folder("bodies".to_owned()),
        &files,
    );
    let open = editor.views.sheet.as_mut().expect("the sheet");
    assert_eq!(open.models.len(), 2);
    assert!(
        open.models[1].hangs_from.is_some(),
        "somewhere to begin with"
    );
    sheet::answer(&mut editor, |sheet| {
        sheet.models[1].hangs_from = Some("hand_right".to_owned());
    });
    let open = editor.views.sheet.as_ref().expect("the sheet");
    assert_eq!(open.refused, None);
    let page = open.page.clone();
    let bytes = support::files(&mut editor).get(&part_file(&page, ".glb"));
    let tree = gltf::inspect(&bytes.expect("its model"))
        .expect("a model")
        .tree;
    let horn = tree.named("horn").expect("the horn came with it");
    let hand = tree.named("hand_right").expect("the hand");
    let above = std::iter::successors(Some(horn), |node| tree.nodes[*node].parent);
    assert!(above.into_iter().any(|node| node == hand));
}

/// A file of clips on a body's page: those on its own joints join its file, and those made on
/// another rig are a file of their own whose joints are paired.
#[test]
fn clips_let_go_of_over_a_body_are_clips_it_can_play() {
    let mut theirs = testkit::rig();
    for node in &mut theirs.nodes {
        node.name = format!("Rig|{}", node.name.to_uppercase().replace('.', "_"));
    }
    for (called, rig, borrowed) in [
        ("its joints", testkit::rig(), 0),
        ("another rig", theirs, 1),
    ] {
        let scratch = tempfile::tempdir().expect("scratch");
        let mut editor = support::open(game(), &scratch);
        let clips = testkit::library_glb(&rig, &[("shrug", Seconds(0.5)), ("idle", Seconds(0.9))]);
        let_go(
            &mut editor,
            &scratch,
            on_body(None),
            &[("moves.glb", clips)],
        );
        let open = editor.views.sheet.as_ref().expect("the sheet");
        assert_eq!(
            open.becomes,
            Becomes::ClipsOf(path("body", BODY)),
            "{called}"
        );
        let strange = borrowed > 0;
        let (theirs, own) = (open.theirs.clone(), open.joints(&editor));
        let drawn = Window::tall().frame(&mut editor, Vec::new());
        let warned = drawn.any(|text| text.contains("move nothing"));
        assert_eq!(warned, strange, "{called}: {drawn:?}");
        if strange {
            assert!(
                drawn.any(|text| theirs.contains(text)),
                "what each of its joints moves is asked: {drawn:?}"
            );
            sheet::answer(&mut editor, |sheet| {
                let pairs = sheet.theirs.iter().zip(&own);
                sheet.pairs = pairs
                    .map(|(his, own)| (JointName::new(his.clone()), JointName::new(own.clone())))
                    .collect();
            });
        }
        let made = body(&mut editor, &path("body", BODY));
        assert_eq!(made.retarget.len(), borrowed, "{called}");
        assert!(
            made.retarget.iter().all(|from| !from.joints.is_empty()),
            "{called}: every file of clips moves something"
        );
        let shrug = Play::Clip(ClipName::new("shrug"));
        let edit = editor::project::ContentEdit::new("Play it");
        let key = path("body", BODY);
        let played = editor.change(edit, &key, move |body: &mut BodyDef| {
            body.plays.0.insert(PlayName::new("attack"), shrug);
            body.marks.clear();
            Ok(())
        });
        assert!(played, "{called}");
        support::settled(&mut editor);
    }
}

#[test]
fn pieces_let_go_of_over_a_group_hang_in_it_and_the_same_model_can_be_the_bodys() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(game(), &scratch);
    let skin = testkit::skin_glb(&testkit::rig(), &[]);
    let files = [("dummy_hood.glb", skin.clone())];
    let_go(&mut editor, &scratch, on_body(Some("head")), &files);
    let made = body(&mut editor, &path("body", BODY));
    let head = &made.wardrobe[&PieceGroupKey::new("head")];
    let names: Vec<&str> = head.pieces.keys().map(PieceKey::as_str).collect();
    assert_eq!(names, ["cap", "hood"], "called without the body's own name");

    let before = steps(&editor);
    let_go(&mut editor, &scratch, on_body(Some("head")), &files);
    support::settled(&mut editor);
    assert_eq!(
        steps(&editor),
        before,
        "a name that is taken writes nothing"
    );

    let whole = testkit::skin_glb(&testkit::rig(), &testkit::body_clips());
    let_go(
        &mut editor,
        &scratch,
        on_body(Some("head")),
        &[("dummy.glb", whole)],
    );
    let files = &editor.project.as_ref().expect("a project").files;
    let model = part_file(&path("body", BODY), ".glb");
    let returned = editor.views.returned.of(files, &model);
    assert!(
        returned.is_some(),
        "its model is compared with the one it had"
    );
}

/// The left and the right of a piece for a body and for one based on it: one piece of two models,
/// and a model by the swapped name in place of each.
#[test]
fn the_models_of_a_piece_for_two_bodies_are_one_piece_and_its_twins() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = game().row(
        "body",
        "pale",
        json!({ "based_on": path("body", BODY), "swap": { "Male": "Female" } }),
    );
    let mut editor = support::open(game, &scratch);
    let skin = testkit::skin_glb(&testkit::rig(), &[]);
    let files = [
        "Bracer_Left_Female.glb",
        "Bracer_Left_Male.glb",
        "bracer_right_male.glb",
        "BracerRightFemale.glb",
    ]
    .map(|name| (name, skin.clone()));
    let_go(&mut editor, &scratch, on_body(Some("head")), &files);
    let mut worn = |of: &str| -> Vec<String> {
        let made = body(&mut editor, &path("body", of));
        let head = &made.wardrobe[&PieceGroupKey::new("head")];
        let bracer = &head.pieces[&PieceKey::new("bracer")];
        let files = bracer.files.iter();
        files.map(|file| file.as_str().to_owned()).collect()
    };
    let (own, twins) = (worn(BODY), worn("pale"));
    assert_eq!(own.len(), 2, "{own:?}");
    assert!(own.iter().all(|file| file.contains("Male")), "{own:?}");
    let swapped: Vec<String> = own
        .iter()
        .map(|file| file.replace("Male", "Female"))
        .collect();
    assert_eq!(twins, swapped);
}

#[test]
fn a_mask_of_several_colours_is_a_mask_for_each_paint() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = game().edit("body", BODY, |body| {
        body["paints"] =
            json!({ "skin": { "colour": [192, 144, 112] }, "hair": { "colour": [64, 32, 16] } });
    });
    let mut editor = support::open(game, &scratch);
    let picture = image::RgbaImage::from_fn(4, 4, |x, _| {
        image::Rgba(if x < 2 {
            [255, 0, 0, 255]
        } else {
            [0, 255, 0, 255]
        })
    });
    let mut bytes = std::io::Cursor::new(Vec::new());
    picture
        .write_to(&mut bytes, image::ImageFormat::Png)
        .expect("a picture");
    let_go(
        &mut editor,
        &scratch,
        on_body(None),
        &[("mask.png", bytes.into_inner())],
    );
    let made = body(&mut editor, &path("body", BODY));
    let masks: Vec<_> = ["skin", "hair"]
        .map(|paint| made.paints[&TintName::new(paint)].mask.clone())
        .into_iter()
        .flatten()
        .collect();
    assert_eq!(masks.len(), 2);
    assert_ne!(masks[0], masks[1]);
}
