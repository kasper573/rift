use editor::app::Editor;
use editor::project::{ContentEdit, FileBytes, ProjectFiles};
use editor::rows;
use editor::schema::{self, SchemaKind};
use engine::core::audio::playback::SFX_CLIP;
use engine::core::babble::BABBLE_LETTERS;
use engine::core::content::{ContentFile, fields_file};
use engine::core::vfx::VfxDef;
use engine::field;
use engine::systems::actor::ModelDef;
use engine::systems::area::stages::PROP;
use engine::systems::liquid::stage::LIQUID;
use engine::systems::npc::NpcDef;
use engine::systems::registry;
use serde_json::{Value, json};
use testkit::{Game, path, png};

use crate::support;

fn files(editor: &mut Editor) -> ProjectFiles {
    support::files(editor).clone()
}

/// The path of the model the orc wears.
fn orc_model(editor: &mut Editor) -> String {
    support::files(editor);
    let npc = editor
        .read::<NpcDef>(&path("npc", "orc"))
        .expect("a project")
        .expect("the orc reads");
    let reader = editor.reader().expect("a reader");
    reader
        .path_of(npc.appearance.own().expect("its own look").model)
        .expect("a model")
        .to_owned()
}

fn camp() -> Game {
    support::game()
        .npc("orc", 10.0, json!([]))
        .edit("skeleton", testkit::BODY, |body| {
            body["base"]["moves"] = json!({ "chop": testkit::clip("attack") });
        })
        .prop(
            "plank",
            json!({ "type": "box", "width": 1.0, "depth": 1.0 }),
        )
        .prop_of(
            "hatch",
            testkit::glb(&[]),
            json!({ "footprint": { "type": "none" }, "opening": { "through": "z" } }),
        )
        .item("cap", json!({ "kind": { "type": "resource" } }))
        .shader_on("bark", PROP)
        .shader_on("ripple", LIQUID)
        .script(
            "roll_call",
            "command",
            json!({
                "sent": { "type": "on", "event": "invoked", "next": "list" },
                "list": { "type": "list_commands" },
            }),
        )
}

#[test]
fn an_edit_the_loader_would_refuse_is_refused_and_changes_nothing() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(camp(), &scratch);
    let before = files(&mut editor);
    let config = fields_file(&path("model", "orc"));
    let mut edit = ContentEdit::new("give the model a sheet");
    edit.update_json(&before, &config, |model| {
        model["sprites"] = json!("icons/cap.png");
        Some(())
    })
    .expect("the model is there");

    let refused = editor.try_apply(edit).expect_err("refused");
    assert!(refused.contains("unknown field"), "{refused}");
    assert_eq!(files(&mut editor).get(&config), before.get(&config));

    let mut cut = png(16, 16);
    cut.truncate(cut.len() - 20);
    let mut edit = ContentEdit::new("cut the cap short");
    edit.write("icons/cap.png", FileBytes::from(cut));
    let refused = editor.try_apply(edit).expect_err("refused");
    assert!(refused.contains("unreadable image"), "{refused}");
}

#[test]
fn a_new_file_of_any_type_names_the_content_nearest_it_and_holds_as_it_is() {
    let scratch = tempfile::tempdir().expect("scratch");
    let orc = camp().folder();
    let game = orc
        .files
        .iter()
        .filter(|(file, _)| {
            **file == path("model", "orc")
                || file.starts_with(&format!("{}/", path("model_part", "orc")))
        })
        .fold(camp(), |game, (file, bytes)| {
            game.file(
                &format!("wilds/{}", file.replace("orc", "wolf")),
                bytes.to_vec(),
            )
        });
    let game = game
        .file("wilds/wind.wav", testkit::wav())
        .babble("low")
        .skeleton_of(
            "wilds/built",
            &testkit::rig_clips(),
            json!({ "builds": ["tall", "short"] }),
        )
        .model_part("wilds/cloak", "wilds/built")
        .skeleton_of(
            "wilds/kin/draft",
            &testkit::rig_clips(),
            json!({ "rig": { "files": [] } }),
        );
    let mut editor = support::open(game, &scratch);
    let tables: Vec<String> = editor
        .shapes
        .order
        .iter()
        .filter(|table| !registry().closed(table))
        .cloned()
        .collect();

    let mut taken_back = Vec::new();
    for table in &tables {
        let made = rows::new_file(&mut editor, "wilds", table)
            .unwrap_or_else(|refused| panic!("{table}: {refused}"));

        support::settled(&mut editor);
        let project = editor.project.as_mut().expect("a project");
        if let Some(refused) = project.take_refused() {
            taken_back.push(format!("{table}: {}", refused.refusal.sentence()));
            continue;
        }
        let errors = project.reader().check(std::slice::from_ref(&made)).errors;
        assert!(errors.is_empty(), "{table}: {errors:?}");
    }
    assert!(taken_back.is_empty(), "taken back: {taken_back:#?}");
    let made = editor
        .read::<NpcDef>("wilds/npc.npc.json")
        .expect("a project")
        .expect("a new npc");
    let reader = editor.reader().expect("a reader");
    assert_eq!(
        reader.path_of(made.appearance.own().expect("its own look").model),
        Some(format!("wilds/{}", path("model", "wolf")).as_str())
    );

    let made = rows::new_file(&mut editor, "wilds/kin", ModelDef::TABLE).expect("a new model");
    support::settled(&mut editor);
    let project = editor.project.as_mut().expect("a project");
    let taken_back = project.take_refused().map(|taken| taken.refusal.sentence());
    assert!(taken_back.is_none(), "taken back: {taken_back:?}");
    let model = editor
        .read::<ModelDef>(&made)
        .expect("a project")
        .expect("the model reads");
    let reader = editor.reader().expect("a reader");
    assert_eq!(
        (
            reader.path_of(model.skeleton),
            model.build.as_ref().map(|build| build.as_str())
        ),
        (Some(path("skeleton", "wilds/built").as_str()), Some("tall")),
        "a new model wears the nearest finished skeleton, not the nearer one with no rig yet, in \
         its first build"
    );
}

#[test]
fn a_vfx_layer_switched_to_any_of_its_kinds_holds_as_it_is() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(camp(), &scratch);
    let vfx = rows::new_file(&mut editor, "icons", VfxDef::TABLE).expect("a vfx");
    support::settled(&mut editor);
    let project = editor.project.as_ref().expect("a project");
    let root = editor.shapes.shape_of(VfxDef::TABLE);
    let layers = schema::properties(root)
        .into_iter()
        .find(|(name, _)| *name == &field!(VfxDef, layers)[1..])
        .map(|(_, layers)| layers)
        .expect("the layers");
    let SchemaKind::Array(layer) = schema::kind(root, layers) else {
        panic!("a list of layers");
    };
    let nearby = schema::Nearby::of(project, Some(&vfx));
    let kinds: Vec<(String, Value)> = schema::tagged_variants(root, layer)
        .iter()
        .map(|kind| {
            let template = schema::variant_template(root, kind, nearby);
            (kind.tag.clone(), template)
        })
        .collect();
    let files = project.files.clone();
    assert_eq!(kinds.len(), 8);

    for (kind, template) in kinds {
        let mut edit = ContentEdit::new(format!("Switch to a {kind} layer"));
        edit.update_json(&files, &vfx, |row| {
            *row.pointer_mut(&format!("{}/0", field!(VfxDef, layers)))? = template;
            Some(())
        });
        let switched = editor.try_apply(edit);
        assert!(switched.is_ok(), "{kind}: {switched:?}");
    }
}

#[test]
fn a_sound_and_a_voice_take_their_clips_from_files_under_the_names_their_types_give_them() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(support::game().sfx("hit").babble("low"), &scratch);
    let mut louder = testkit::wav();
    *louder.last_mut().expect("samples") ^= 0x10;
    let delivered = |name: &str| {
        let file = scratch.path().join(name);
        std::fs::write(&file, &louder).expect("a delivered file");
        file
    };
    let (hit, low) = (path("sfx", "hit"), path("babble_bank", "low"));

    rows::put_parts(&mut editor, &hit, SFX_CLIP, &[delivered("Coin Clink.WAV")]).expect("a clip");
    rows::put_parts(
        &mut editor,
        &low,
        BABBLE_LETTERS,
        &[delivered("A.wav"), delivered("b.wav")],
    )
    .expect("two letters");
    let refused = [
        rows::put_parts(&mut editor, &hit, SFX_CLIP, &[delivered("hit.ogg")]),
        rows::put_parts(&mut editor, &low, BABBLE_LETTERS, &[delivered("a b?.wav")]),
    ];

    let files = files(&mut editor);
    for part in [
        format!("{hit}/{}", SFX_CLIP.named("", "wav")),
        format!("{low}/{}", BABBLE_LETTERS.named("a", "wav")),
        format!("{low}/{}", BABBLE_LETTERS.named("b", "wav")),
    ] {
        assert_eq!(
            files.get(&part).map(|bytes| bytes.to_vec()),
            Some(louder.clone()),
            "{part}"
        );
    }
    assert_ne!(
        files
            .get(&format!("{low}/{}", BABBLE_LETTERS.named("c", "wav")))
            .map(|bytes| bytes.to_vec()),
        Some(louder.clone())
    );
    assert!(refused.iter().all(Result::is_err), "{refused:?}");
    let project = support::settled(&mut editor);
    let errors = project.reader().check(&[hit, low]).errors;
    assert!(errors.is_empty(), "{errors:?}");
}

/// The orc's npc made to wear `model`, applied but not yet loaded.
fn orc_wearing(editor: &mut Editor, model: &str) {
    let before = editor.project.as_ref().expect("a project").files.clone();
    let mut edit = ContentEdit::new("dress the orc");
    edit.update_json(&before, &fields_file(&path("npc", "orc")), |npc| {
        npc["appearance"]["model"] = json!(path("model", model));
        Some(())
    })
    .expect("the npc is there");
    editor.try_apply(edit).expect("applies");
}

#[test]
fn removing_or_renaming_what_another_file_names_holds_to_it_even_while_that_file_is_still_loading()
{
    let scratch = tempfile::tempdir().expect("scratch");
    let game = camp()
        .model("elf", 1.5, json!([]))
        .model("imp", 1.0, json!([]));
    let mut editor = support::open(game, &scratch);
    let remove = |editor: &mut Editor, model: &str| {
        let mut edit = ContentEdit::new("remove a model");
        for file in editor
            .project
            .as_ref()
            .expect("a project")
            .files
            .files_of(model)
        {
            edit.remove(file);
        }
        let _ = editor.try_apply(edit);
        editor.finish_busy();
        editor.last_refusal.take().expect("refused").sentence()
    };

    let orc = path("model", "orc");
    let refused = remove(&mut editor, &orc);
    assert!(refused.contains("missing file"), "{refused}");
    assert!(files(&mut editor).contains(&fields_file(&orc)));

    orc_wearing(&mut editor, "elf");
    let refused = remove(&mut editor, &path("model", "elf"));
    assert!(refused.contains("missing file"), "{refused}");

    orc_wearing(&mut editor, "imp");
    let renamed = rows::rename(&mut editor, &path("model", "imp"), "fae").expect("renames");
    support::settled(&mut editor);
    assert_eq!(
        orc_model(&mut editor),
        renamed,
        "renaming what an edit still loading names rewrites that edit too"
    );
}

/// What an edit makes wrong with the world the files make is the designer's to mend there:
/// the edit stays, and what is wrong is listed with the folder's problems until it is mended.
#[test]
fn an_edit_that_leaves_the_world_flawed_stays_and_is_listed_as_a_problem() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(camp(), &scratch);
    let scene = format!("{}/scene.json", support::area());
    let orc =
        json!({ "type": "resident", "npc": path("npc", "orc"), "at": { "x": 4.0, "y": 4.0 } });
    let plank =
        json!({ "type": "prop", "prop": path("prop", "plank"), "at": { "x": 4.0, "y": 4.0 } });
    let written = |nodes: Value| FileBytes::from(serde_json::to_vec_pretty(&nodes).expect("json"));

    let mut edit = ContentEdit::new("stand an orc in a plank");
    edit.write(scene.clone(), written(json!([orc, plank])));
    editor.try_apply(edit).expect("the scene alone reads");
    let project = editor.project.as_mut().expect("a project");
    project.settle();
    assert!(project.take_refused().is_none() && project.loads());
    assert_eq!(project.history.steps().len(), 1, "the edit stays");
    let problems = editor::views::area::problems::all(&editor);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].text.contains("not walkable"), "{problems:?}");
    assert_eq!(problems[0].node.as_deref(), Some("/0"));

    let mut edit = ContentEdit::new("take the plank away");
    edit.write(scene, written(json!([orc])));
    editor.try_apply(edit).expect("applies");
    editor.project.as_mut().expect("a project").settle();
    assert_eq!(
        editor::views::area::problems::all(&editor),
        [],
        "what is mended is listed no longer"
    );
}

/// An area placing a yard blueprint, and a post blueprint the yard may place.
fn yard() -> Game {
    let post = json!([{
        "type": "object",
        "name": "post",
        "shape": { "type": "point", "x": 0.5, "y": 0.5 },
    }]);
    camp()
        .blueprint("post", (1, 1), json!({}), post)
        .blueprint("yard", (2, 2), json!({}), json!([]))
        .edit_scene("area", support::AREA, |scene| {
            scene.as_array_mut().expect("a scene").push(json!({
                "type": "blueprint",
                "label": "yard",
                "blueprint": path("blueprint", "yard"),
                "at": { "x": 3.0, "y": 3.0 },
            }));
        })
}

fn yard_scene() -> String {
    format!("{}/scene.json", path("blueprint", "yard"))
}

#[test]
fn an_edit_that_breaks_a_file_it_never_touched_is_taken_back_once_the_folder_loads() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(yard(), &scratch);
    let before = files(&mut editor);
    let post_at = |x: f32| {
        let post = json!([{
            "type": "blueprint",
            "label": "post",
            "blueprint": path("blueprint", "post"),
            "at": { "x": x, "y": x },
        }]);
        FileBytes::from(serde_json::to_vec_pretty(&post).expect("json"))
    };
    let mut edit = ContentEdit::new("place a post far out in the yard");
    edit.write(yard_scene(), post_at(6.0));

    editor.try_apply(edit).expect("the yard alone reads");
    let project = editor.project.as_mut().expect("a project");
    project.settle();

    let refused = project.take_refused().expect("the edit is taken back");
    assert_eq!(refused.label, "place a post far out in the yard");
    assert_eq!(
        refused.refusal.file,
        format!("{}/scene.json", support::area())
    );
    assert_eq!(project.files.get(&yard_scene()), before.get(&yard_scene()));
    assert!(project.history.steps().is_empty());
    assert!(project.loads());

    let near = post_at(1.0);
    let mut edit = ContentEdit::new("place a post in the yard");
    edit.write(yard_scene(), near.clone());
    editor.try_apply(edit).expect("applies");
    let project = editor.project.as_mut().expect("a project");
    project.settle();

    let refused = project.take_refused();
    assert!(
        refused.is_none(),
        "an edit keeping every file loading stays: {:?}",
        refused.map(|refused| refused.refusal.sentence())
    );
    assert_eq!(project.files.get(&yard_scene()), Some(near));
    assert_eq!(project.history.steps().len(), 1);
}
