use bevy::math::Vec3;
use editor::app::Editor;
use editor::moves::{self, PathMove};
use editor::project::{ContentEdit, FileBytes, ProjectFiles};
use editor::rows;
use editor::schema::{self, SchemaKind};
use editor::views::{sound, vfx::fresh_layer};
use engine::core::content::{ContentFile, RULES_FILE, SETTINGS_FILE, fields_file};
use engine::core::vfx::{Stage, VfxDef, VfxShaderDef};
use engine::field;
use engine::systems::area::stages::PROP;
use engine::systems::area::weather::WeatherDef;
use engine::systems::command::TerminalCommandDef;
use engine::systems::liquid::stage::LIQUID;
use engine::systems::messages::Messages;
use engine::systems::npc::NpcDef;
use engine::systems::registry;
use engine::systems::skill::SkillDef;
use serde_json::{Value, json};
use testkit::{Game, box_footprint, chain, path, png};
use ui::egui::{self, Key, Modifiers};

use crate::page::{Page, Sheet, file_of};
use crate::support;

fn files(editor: &mut Editor) -> ProjectFiles {
    support::files(editor).clone()
}

/// The path of the orc's body.
fn orc_body(editor: &mut Editor) -> String {
    support::files(editor);
    let npc = editor
        .read::<NpcDef>(&path("npc", "orc"))
        .expect("a project")
        .expect("the orc reads");
    let reader = editor.reader().expect("a reader");
    reader
        .path_of(npc.look.body.expect("a body of its own"))
        .expect("a body")
        .to_owned()
}

fn camp() -> Game {
    support::game()
        .npc("orc", 10.0, json!({}))
        .plays("orc", json!({ "chop": "attack" }))
        .prop("plank", box_footprint(1.0, 1.0))
        .prop_of(
            "hatch",
            testkit::box_glb(Vec3::new(1.0, 2.0, 0.1), "wood", [0.5, 0.5, 0.5, 1.0]),
            json!({ "footprint": [], "opening": { "passes": "shut" } }),
        )
        .item("cap", json!({ "category": "material" }))
        .shader_on("bark", PROP)
        .shader_on("ripple", LIQUID)
        .row(
            "command",
            "roll_call",
            json!({ "script": chain(json!({ "when_sent": {} }), json!([
                { "list_commands": { "who": { "type": "sender" } } },
            ])) }),
        )
}

#[test]
fn an_edit_the_loader_would_refuse_is_refused_and_one_that_leaves_a_thing_lacking_is_taken() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(camp(), &scratch);
    let before = files(&mut editor);
    let config = fields_file(&path("body", "orc"));
    let mut edit = ContentEdit::new("give the body a sheet");
    edit.update_json(&before, &config, |body| {
        body["sprites"] = json!("icons/cap.png");
        Some(())
    })
    .expect("the body is there");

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
        let made = rows::new_file(&mut editor, table, "Wild")
            .unwrap_or_else(|refused| panic!("{table}: {refused}"));
        assert!(files(&mut editor).index().is_content(&made), "{table}");
        let held = files(&mut editor).json(&fields_file(&made));
        let held = held.expect("what the new file states");
        let held: Vec<&String> = held.as_object().expect("fields").keys().collect();
        let named: Vec<&str> = registry().name_field(table).into_iter().collect();
        let starts_whole = [
            SkillDef::TABLE,
            VfxShaderDef::TABLE,
            TerminalCommandDef::TABLE,
        ]
        .contains(&table.as_str());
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
    let game = camp()
        .vfx("spark")
        .shader_on("blade", Stage::EFFECT)
        .asset("models/shard.glb", testkit::glb(&[]))
        .default_file(
            VfxDef::TABLE,
            json!({
                "lasts": 1.0,
                "layers": [
                    {
                        "type": "shader",
                        "on": { "type": "ring", "inner": 0.8, "outer": 1.0 },
                        "blend": "add",
                    },
                    {
                        "type": "particles",
                        "emit": { "type": "burst", "count": 24 },
                        "from": { "type": "sphere", "radius": 0.1 },
                        "velocity": { "type": "out", "speed": [1.0, 2.0] },
                        "life": [0.4, 0.8],
                        "size": [[0.0, 0.1], [1.0, 0.0]],
                        "size_spread": [0.7, 1.3],
                        "color": [[0.0, [255, 255, 255]]],
                        "look": { "type": "glow" },
                        "blend": "add",
                    },
                    { "type": "light", "color": [255, 255, 255], "intensity": { "keys": [[0.0, 1.0]] }, "radius": 4.0 },
                    { "type": "shake", "strength": 0.05, "reach": 8.0 },
                ],
            }),
        );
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

/// The orc's npc given `body`, applied but not yet loaded.
fn orc_of(editor: &mut Editor, body: &str) {
    let before = editor.project.as_ref().expect("a project").files.clone();
    let mut edit = ContentEdit::new("dress the orc");
    edit.update_json(&before, &fields_file(&path("npc", "orc")), |npc| {
        npc["look"]["body"] = json!(path("body", body));
        Some(())
    })
    .expect("the npc is there");
    editor.try_apply(edit).expect("applies");
}

#[test]
fn removing_or_renaming_what_another_file_names_holds_to_it_even_while_that_file_is_still_loading()
{
    let scratch = tempfile::tempdir().expect("scratch");
    let game = camp().body("elf", 1.5).body("imp", 1.0);
    let mut editor = support::open(game, &scratch);
    let remove = |editor: &mut Editor, body: &str| {
        let mut edit = ContentEdit::new("remove a body");
        for file in editor
            .project
            .as_ref()
            .expect("a project")
            .files
            .files_of(body)
        {
            edit.remove(file);
        }
        let _ = editor.try_apply(edit);
        editor.finish_busy();
        editor.last_refusal.take().expect("refused").sentence()
    };

    let orc = path("body", "orc");
    let refused = remove(&mut editor, &orc);
    assert!(refused.contains("missing file"), "{refused}");
    assert!(files(&mut editor).contains(&fields_file(&orc)));

    orc_of(&mut editor, "elf");
    let refused = remove(&mut editor, &path("body", "elf"));
    assert!(refused.contains("missing file"), "{refused}");

    orc_of(&mut editor, "imp");
    let renamed = rows::rename(&mut editor, &path("body", "imp"), "fae").expect("renames");
    support::settled(&mut editor);
    assert_eq!(
        orc_body(&mut editor),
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
        json!({ "type": "thing", "prop": path("prop", "plank"), "at": { "x": 4.0, "y": 4.0 } });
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
    let stops = editor::findings::problems(&mut editor);
    assert!(stops.is_empty(), "the game still starts: {stops:?}");
    let looks = editor::findings::warnings(&mut editor);
    assert_eq!(looks.len(), 1, "it is to look at: {looks:?}");

    let mut edit = ContentEdit::new("take the plank away");
    edit.write(scene, written(json!([orc])));
    editor.try_apply(edit).expect("applies");
    editor.project.as_mut().expect("a project").settle();
    assert_eq!(
        editor::views::area::problems::all(&editor),
        [],
        "what is mended is listed no longer"
    );
    assert!(editor::findings::warnings(&mut editor).is_empty());
}

/// An area with a copy of a yard, a saved group of one post, and a post saved to lay in it.
fn yard() -> Game {
    let post = json!([{
        "type": "thing",
        "name": "post",
        "at": { "x": 0.5, "y": 0.5 },
        "use": {},
    }]);
    camp()
        .group("post", post.clone())
        .group("yard", post)
        .edit_scene(support::AREA, |scene| {
            scene.as_array_mut().expect("a scene").push(json!({
                "type": "group",
                "name": "yard",
                "based_on": path("group", "yard"),
                "at": { "x": 3.0, "y": 3.0 },
            }));
        })
}

#[test]
fn an_edit_that_breaks_a_file_it_never_touched_is_taken_back_once_the_folder_loads() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(yard(), &scratch);
    let before = files(&mut editor);
    let yard = path("group", "yard");
    let post_at = |x: f32| {
        let post = json!({ "children": [{
            "type": "group",
            "name": "post",
            "based_on": path("group", "post"),
            "at": { "x": x, "y": x },
        }] });
        FileBytes::from(serde_json::to_vec_pretty(&post).expect("json"))
    };
    let mut edit = ContentEdit::new("place a post far out in the yard");
    edit.write(yard.clone(), post_at(6.0));

    let on_disk = || support::bytes_under(&scratch.path().join("game"));
    let as_it_was = on_disk();
    editor.try_apply(edit).expect("the yard alone reads");
    let project = editor.project.as_mut().expect("a project");
    support::come(&project.work.clone(), "the load", || {
        if project.poll() {
            return Some(());
        }
        assert_eq!(
            on_disk(),
            as_it_was,
            "nothing is written before it is checked"
        );
        None
    });
    support::written(&mut editor);
    assert_eq!(on_disk(), as_it_was);
    let project = editor.project.as_mut().expect("a project");

    let refused = project.take_refused().expect("the edit is taken back");
    assert_eq!(refused.label, "place a post far out in the yard");
    assert_eq!(
        refused.refusal.file,
        format!("{}/scene.json", support::area())
    );
    assert_eq!(project.files.get(&yard), before.get(&yard));
    assert!(project.history.steps().is_empty());
    assert!(project.loads());

    let mut edit = ContentEdit::new("place a post in the yard");
    edit.write(yard.clone(), post_at(1.0));
    editor.try_apply(edit).expect("applies");
    let project = editor.project.as_mut().expect("a project");
    project.settle();

    let refused = project.take_refused();
    assert!(
        refused.is_none(),
        "an edit keeping every file loading stays: {:?}",
        refused.map(|refused| refused.refusal.sentence())
    );
    let held = project.files.json(&yard).expect("the yard");
    assert_eq!(held["children"][0]["at"], json!({ "x": 1.0, "y": 1.0 }));
    assert_eq!(project.history.steps().len(), 1);
}

/// Holds what `act`, the last step, wrote to what the game writes, which it must have written.
fn held_as_the_game_writes_it(editor: &mut Editor, act: &str) {
    let held = support::written_as_the_game_writes_it(editor, act);
    assert!(held > 0, "{act} writes a file");
}

/// A wolf that states what its kind's default states too, a cub based on it and a fox that stands
/// alone, in a game whose default states a creature's numbers in another order than their type
/// has them; the wolf drops ore, and stands in the start with the fox. Beside them an effect, a
/// shader, a sound that says how loud it is, and two bodies, two materials and two skills.
fn pack() -> Game {
    let drops = json!({ "drops": [{ "count": 2, "item": path("item", "ore") }] });
    let lives = |name: &str| json!({ "type": "life", "who": [{ "what": path("npc", name) }], "at": { "x": 3.0, "y": 3.0 } });
    let skill = |name: &str| json!({ "name": name, "icon": "icons/hero.png", "points": [1] });
    support::game()
        .resource("ore", 10)
        .resource("gem", 10)
        .row("skill", "slash", skill("Slash"))
        .row("skill", "cleave", skill("Cleave"))
        .rarity("fine", json!({}))
        .npc("wolf", 10.0, drops)
        .edit("npc", "wolf", |wolf| wolf["name"] = json!("Wolf"))
        .npc("fox", 7.0, json!({}))
        .edit("npc", "fox", |fox| fox["stats"]["armor"] = json!(2.0))
        .row(
            "npc",
            "cub",
            json!({ "name": "Cub", "leash": 6.0, "stats": { "armor": 1.0, "health": 4.0 }, "based_on": path("npc", "wolf") }),
        )
        .edit_default("npc", |default| default["stats"] = turned_about(&default["stats"]))
        .edit_scene(support::AREA, |scene| {
            let scene = scene.as_array_mut().expect("a scene");
            scene.extend([lives("wolf"), lives("fox")]);
        })
        .vfx("spark")
        .shader_on("bark", PROP)
        .sfx("hit")
        .row("sound", "hit", json!({ "volume": 0.5 }))
        .body("elf", 1.5)
        .body("imp", 1.0)
}

#[test]
fn whatever_writes_a_file_it_holds_what_it_states_as_the_game_writes_it() {
    let [wolf, cub, fox] = ["wolf", "cub", "fox"].map(|name| path("npc", name));
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(pack(), &scratch);

    for (key, stated) in [(&wolf, "/leash"), (&cub, "/leash"), (&cub, "/size")] {
        let mut page = Page::at(&mut editor, "npc", vec![key.clone()]);
        let typed = match (stated, key == &wolf) {
            ("/size", _) => "2",
            (_, true) => "5",
            (_, false) => "4",
        };
        page.type_in(&mut editor, stated, typed);
        assert!(
            file_of(&mut editor, key).pointer(stated).is_some(),
            "{key} states {stated}"
        );
        held_as_the_game_writes_it(&mut editor, &format!("{key} {stated} typed"));
    }

    let mut page = Page::at(&mut editor, "npc", vec![wolf.clone()]);
    let turns = |page: &Page, editor: &mut Editor| {
        let stats = page.file(editor)["stats"].clone();
        let stats = stats.as_object().expect("its numbers").clone();
        stats.keys().cloned().collect::<Vec<_>>()
    };
    let before = turns(&page, &mut editor);
    page.click_on(&mut editor, "+ Add");
    page.type_text(&mut editor, "voice");
    page.press(&mut editor, Key::Enter, Modifiers::NONE);
    assert!(page.file(&mut editor)["voice"].is_object());
    assert_eq!(
        turns(&page, &mut editor),
        before,
        "one that lacks its letters is still written as it was"
    );
    editor.undo();

    let mut page = Page::at(&mut editor, "npc", vec![cub.clone()]);
    page.mark(&mut editor, "/leash");
    held_as_the_game_writes_it(&mut editor, "a value given back");
    let alone = page.thing.based_on.as_ref().and_then(|based| based.off);
    page.click(
        &mut editor,
        alone.expect("a cross beside the base").center(),
    );
    assert_eq!(page.file(&mut editor).get("based_on"), None);
    held_as_the_game_writes_it(&mut editor, "made to stand alone");

    let mut page = Page::at(&mut editor, "npc", vec![fox.clone()]);
    page.click_on(&mut editor, "Based on —");
    page.click_on(&mut editor, "Wolf");
    assert_eq!(page.file(&mut editor)["based_on"], json!(wolf));
    held_as_the_game_writes_it(&mut editor, "based on another");

    let mut page = Page::at(&mut editor, "npc", vec![wolf.clone(), cub.clone()]);
    page.type_in(&mut editor, "/leash", "7");
    held_as_the_game_writes_it(&mut editor, "a value typed into several");

    rows::duplicate(&mut editor, &wolf).expect("copied");
    held_as_the_game_writes_it(&mut editor, "duplicated");
    let renamed = rows::rename(&mut editor, &wolf, "Grey wolf").expect("renamed");
    held_as_the_game_writes_it(&mut editor, "renamed");

    support::delete(&mut editor, vec![renamed]);
    assert_eq!(file_of(&mut editor, &fox).get("based_on"), None);
    held_as_the_game_writes_it(&mut editor, "deleted");

    for (table, name, other) in [
        ("body", "elf", "imp"),
        ("item", "ore", "gem"),
        ("skill", "slash", "cleave"),
    ] {
        let [key, other] = [name, other].map(|name| path(table, name));
        let mut page = Page::at(&mut editor, table, vec![key]);
        page.click_on(&mut editor, "Based on —");
        let picker = page.picker.clone().expect("the things to base it on");
        let mut rows = picker.rows.iter();
        let row = rows.find(|row| row.file.as_ref() == Some(&other));
        page.click(&mut editor, row.expect("the other").rect.center());
        assert_eq!(page.file(&mut editor)["based_on"], json!(other));
        held_as_the_game_writes_it(&mut editor, &format!("{table} based on another"));
    }

    let kinds = [
        ("effect", "spark"),
        ("shader", "bark"),
        ("sound", "hit"),
        ("body", "elf"),
        ("item", "ore"),
        ("skill", "slash"),
    ];
    for (table, name) in kinds {
        let key = path(table, name);
        let copy = rows::duplicate(&mut editor, &key).expect("copied");
        assert!(files(&mut editor).index().is_content(&copy), "{table}");
        held_as_the_game_writes_it(&mut editor, &format!("{table} duplicated"));
        let renamed = rows::rename(&mut editor, &key, "Other").expect("renamed");
        held_as_the_game_writes_it(&mut editor, &format!("{table} renamed"));
        let kept = [PathMove::new(&renamed, format!("kept/{renamed}"))];
        moves::apply(&mut editor, &kept, "Kept".to_owned()).expect("moved");
        held_as_the_game_writes_it(&mut editor, &format!("{table} moved"));
        support::delete(&mut editor, vec![copy.clone()]);
        let left = files(&mut editor);
        let left = left.paths().find(|file| file.starts_with(&copy));
        assert_eq!(left, None, "{table}: every file of its copy went");
    }

    for (table, name) in [("rarities", "fine"), ("sounds", "Quiet")] {
        let mut sheet = Sheet::of(&mut editor, table);
        let (_, at) = sheet.named(name);
        sheet.drag(&mut editor, at.center(), at.center(), Modifiers::COMMAND);
        let had = sheet.shown.names.clone();
        sheet.press(&mut editor, Key::D, Modifiers::COMMAND);
        held_as_the_game_writes_it(&mut editor, &format!("a row of {table} duplicated"));
        let mut names = sheet.shown.names.iter();
        let copy = names.find(|(path, ..)| had.iter().all(|(known, ..)| known != path));
        let copy = copy.expect("a copy").0.clone();

        sheet.click(&mut editor, at.center());
        sheet.type_over(&mut editor, "Other", Key::Enter);
        held_as_the_game_writes_it(&mut editor, &format!("a row of {table} renamed"));
        let (_, renamed) = sheet.named("Other");
        if table == "rarities" {
            let grip = egui::pos2(renamed.left() + 18.0, renamed.center().y);
            let (_, first) = sheet.named("plain");
            sheet.drag(&mut editor, grip, first.left_top(), Modifiers::NONE);
            assert_eq!(sheet.shown.names[0].1, "Other");
            held_as_the_game_writes_it(&mut editor, "a row of the rules moved");
        }
        support::delete(&mut editor, vec![copy]);
        held_as_the_game_writes_it(&mut editor, &format!("a row of {table} deleted"));
    }

    let before = files(&mut editor);
    let mut edit = ContentEdit::new("Turned about");
    for file in [SETTINGS_FILE, RULES_FILE, fields_file(&fox).as_str()] {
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
    held_as_the_game_writes_it(&mut editor, "every field turned about");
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
