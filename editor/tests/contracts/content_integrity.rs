use editor::app::Editor;
use editor::project::{ContentEdit, FileBytes, ProjectFiles};
use editor::rows;
use editor::schema::{self, SchemaKind};
use editor::templates;
use editor::views::{sound, vfx::fresh_layer};
use engine::core::content::{
    ContentFile, RULES_FILE, SETTINGS_FILE, default_file, fields_file, write,
};
use engine::core::vfx::{Stage, VfxDef, VfxShaderDef};
use engine::field;
use engine::systems::area::stages::PROP;
use engine::systems::area::weather::WeatherDef;
use engine::systems::liquid::stage::LIQUID;
use engine::systems::messages::Messages;
use engine::systems::npc::NpcDef;
use engine::systems::registry;
use engine::systems::skill::SkillDef;
use serde_json::{Value, json};
use testkit::{Game, path, png};

use crate::page::{Page, file_of};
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
        .item("cap", json!({ "category": "material" }))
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
fn an_edit_the_loader_would_refuse_is_refused_and_one_that_leaves_a_thing_lacking_is_taken() {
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

    let cap = path("item", "cap");
    let mut edit = ContentEdit::new("take the cap's look");
    edit.update_json(&before, &cap, |item| {
        item.as_object_mut()?.shift_remove("look");
        Some(())
    })
    .expect("the cap is there");
    editor.try_apply(edit).expect("taken");
    assert_ne!(files(&mut editor).get(&cap), before.get(&cap));
    let project = editor.project.as_ref().expect("a project");
    assert!(project.gaps.iter().any(|gap| gap.file == cap));
}

#[test]
fn a_new_file_of_any_type_says_its_name_alone_and_is_listed_until_it_says_the_rest() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = camp().row(WeatherDef::TABLE, "still", json!({}));
    let mut editor = support::open(game, &scratch);
    // A game's words are one file of a set name, so no more of them are made.
    let made = |table: &&String| *table != Messages::TABLE;
    let tables: Vec<String> = editor.shapes.order.iter().filter(made).cloned().collect();

    let mut wrong = Vec::new();
    for table in &tables {
        let made = rows::new_file(&mut editor, table, "Wild", None)
            .unwrap_or_else(|refused| panic!("{table}: {refused}"));
        assert!(files(&mut editor).index().is_content(&made), "{table}");
        let held = files(&mut editor).json(&fields_file(&made));
        let held = held.expect("what the new file states");
        let held: Vec<&String> = held.as_object().expect("fields").keys().collect();
        let named: Vec<&str> = registry().name_field(table).into_iter().collect();
        let starts_whole = [SkillDef::TABLE, VfxShaderDef::TABLE].contains(&table.as_str());
        if held != named && !starts_whole {
            wrong.push(format!("{table} says {held:?}"));
        }
        let project = editor.project.as_mut().expect("a project");
        project.settle();
        if let Some(refused) = project.take_refused() {
            wrong.push(format!("{table}: {}", refused.refusal.sentence()));
        }
        if let Some(report) = &project.report {
            wrong.push(format!("{table}: {report}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    let project = editor.project.as_ref().expect("a project");
    let lacking = |table: &str| {
        project
            .gaps
            .iter()
            .any(|gap| gap.file.ends_with(&path(table, "wild")))
    };
    assert!(lacking(NpcDef::TABLE), "{:?}", project.gaps);
    let made = editor.read::<NpcDef>(&path(NpcDef::TABLE, "wilds/npc"));
    assert!(
        made.expect("a project").is_err(),
        "it reads as no npc until it says the rest"
    );
}

#[test]
fn a_vfx_layer_switched_to_any_of_its_kinds_holds_as_it_is() {
    let scratch = tempfile::tempdir().expect("scratch");
    let effect = templates::starters_default(VfxDef::TABLE).expect("the starter's");
    let game = camp().vfx("spark").shader_on("blade", Stage::EFFECT);
    let game = game.file(&default_file(VfxDef::TABLE), effect.to_vec());
    let mut editor = support::open(game, &scratch);
    let vfx = path("effect", "spark");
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
            let template = fresh_layer(&project.files, root, kind, nearby);
            (kind.tag.clone(), template)
        })
        .collect();
    let files = project.files.clone();
    assert_eq!(kinds.len(), 6);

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
fn a_clip_put_in_place_of_a_sounds_leaves_one_under_the_name_everything_calls_it_by() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(support::game().sfx("hit"), &scratch);
    let mut louder = testkit::wav();
    *louder.last_mut().expect("samples") ^= 0x10;
    let hit = path("sound", "hit");
    let before = files(&mut editor);
    let delivered = |name: &str, bytes: &[u8]| {
        let file = scratch.path().join(name);
        std::fs::write(&file, bytes).expect("a delivered file");
        file
    };

    let clip = delivered("Coin Clink.WAV", &louder);
    sound::replace_clip(&mut editor, &hit, &clip).expect("a clip");
    let held = |editor: &mut Editor, ext: &str| {
        let file = format!("{hit}.{ext}");
        files(editor).get(&file).map(|bytes| bytes.to_vec())
    };
    assert_eq!(held(&mut editor, "wav"), Some(louder));
    support::settled(&mut editor);

    let clip = delivered("other.flac", &testkit::wav());
    sound::replace_clip(&mut editor, &hit, &clip).expect("a clip");
    assert_eq!(held(&mut editor, "flac"), Some(testkit::wav()));
    assert_eq!(held(&mut editor, "wav"), None, "a sound has one clip");
    support::settled(&mut editor);

    editor.undo();
    editor.undo();
    assert_eq!(
        held(&mut editor, "wav"),
        before.get(&format!("{hit}.wav")).map(|b| b.to_vec())
    );
    assert_eq!(held(&mut editor, "flac"), None);

    let refused = delivered("hit.ogg", b"OggS");
    let refused = sound::replace_clip(&mut editor, &hit, &refused).expect_err("refused");
    assert!(refused.contains("a WAV or a FLAC"), "{refused}");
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
    let orc = json!({ "type": "life", "who": [{ "what": path("npc", "orc") }], "at": { "x": 4.0, "y": 4.0 } });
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

    let on_disk = || support::bytes_under(&scratch.path().join("game"));
    let as_it_was = on_disk();
    editor.try_apply(edit).expect("the yard alone reads");
    let project = editor.project.as_mut().expect("a project");
    while !project.poll() {
        assert_eq!(
            on_disk(),
            as_it_was,
            "nothing is written before it is checked"
        );
        std::thread::yield_now();
    }
    support::written(&mut editor);
    assert_eq!(on_disk(), as_it_was);
    let project = editor.project.as_mut().expect("a project");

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

/// The bytes of `file` as the loader's writer writes the game it reads there, which is what the check
/// of a whole game holds every file to.
fn as_the_game_writes(editor: &mut Editor, file: &str) -> FileBytes {
    let folder = tempfile::tempdir().expect("a folder to write to");
    let content = support::content(editor).clone();
    write(registry(), content, folder.path()).expect("the game writes");
    let bytes = std::fs::read(folder.path().join(file)).expect("it writes the file");
    FileBytes::from(bytes)
}

#[test]
fn whatever_is_edited_a_file_holds_what_it_states_as_the_game_writes_it() {
    let bite = json!({ "type": "loot", "items": [{ "count": 2, "item": path("item", "ore") }] });
    let game = support::game()
        .resource("ore", 10)
        .npc("wolf", 10.0, json!([bite]))
        .row(
            "npc",
            "cub",
            json!({ "name": "Cub", "leash": 6.0, "based_on": path("npc", "wolf") }),
        );
    let [wolf, cub] = ["wolf", "cub"].map(|name| path("npc", name));
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(game, &scratch);

    for (key, stated) in [(&wolf, "/leash"), (&cub, "/leash"), (&cub, "/name")] {
        let mut page = Page::at(&mut editor, "npc", vec![key.clone()]);
        let typed = if stated == "/name" { "Pup" } else { "5" };
        page.type_in(&mut editor, stated, typed);
        let written = support::files(&mut editor).get(key);
        assert!(
            file_of(&mut editor, key).pointer(stated).is_some(),
            "{key} states {stated}"
        );
        assert_eq!(
            written,
            Some(as_the_game_writes(&mut editor, key)),
            "{key} {stated}"
        );
    }

    let before = files(&mut editor);
    let mut edit = ContentEdit::new("Turned about");
    for file in [SETTINGS_FILE, RULES_FILE, fields_file(&wolf).as_str()] {
        edit.update_json(&before, file, |held| {
            *held = turned_about(held);
            Some(())
        });
    }
    edit.update_json(&before, RULES_FILE, |rules| {
        let row = json!({ "name": "Epic", "word": "epic", "colours": { "to": [9, 9, 9], "from": [1, 1, 1] } });
        rules["rarities"].as_array_mut()?.push(row);
        Some(())
    });
    editor.try_apply(edit).expect("applies");
    for file in [SETTINGS_FILE, RULES_FILE, fields_file(&wolf).as_str()] {
        let written = support::files(&mut editor).get(file);
        assert_eq!(
            written,
            Some(as_the_game_writes(&mut editor, file)),
            "{file}"
        );
    }
}

/// `value` with the fields of every object in it in the opposite order.
fn turned_about(value: &Value) -> Value {
    match value {
        Value::Object(fields) => {
            let turned = fields.iter().rev();
            Value::Object(
                turned
                    .map(|(key, value)| (key.clone(), turned_about(value)))
                    .collect(),
            )
        }
        Value::Array(items) => items.iter().map(turned_about).collect(),
        value => value.clone(),
    }
}
