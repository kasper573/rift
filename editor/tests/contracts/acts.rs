use std::collections::BTreeMap;
use std::sync::mpsc;

use editor::app::Editor;
use editor::deletion;
use editor::lists;
use editor::project::watch::FolderChange;
use editor::project::{ContentEdit, Project, RowSelection};
use editor::rows;
use editor::tabs::{EditorPage, page_in_front};
use editor::views::area::nodes;
use engine::core::content::{
    ContentFile, LoadError, RULES_FILE, SETTINGS_FILE, default_file, fields_file,
};
use engine::core::ground::RainMap;
use engine::systems::area::AreaDef;
use engine::systems::area::scene::SceneNode;
use engine::systems::messages::MESSAGES_FILE;
use engine::systems::npc::NpcDef;
use engine::systems::probe::EditorSaved;
use serde_json::{Value, json};
use testkit::{Game, YARD, box_footprint, chain, held_otherwise, one_of_each, path, script, told};
use ui::egui::{Key, Modifiers};
use ui::field::FieldState;

use crate::page::Page;
use crate::support::{self, Window, area};

/// Creatures in a folder of their own and one elsewhere, the orc living in the start and followed
/// by its chief, and a plank standing there, shown by a sign and by a cap.
fn camp() -> Game {
    let named = |name: &'static str| move |fields: &mut Value| fields["name"] = json!(name);
    support::game()
        .npc("orc", 10.0, json!({}))
        .edit("npc", "orc", named("Orc"))
        .npc("wilds/wolf", 8.0, json!({}))
        .edit("npc", "wilds/wolf", named("Wolf"))
        .npc("wilds/boar", 8.0, json!({}))
        .edit("npc", "wilds/boar", named("Boar"))
        .npc("wilds/stag", 8.0, json!({}))
        .row(
            "npc",
            "chief",
            json!({ "based_on": path("npc", "orc"), "name": "Chief" }),
        )
        .prop("plank", json!([]))
        .item(
            "cap",
            json!({ "category": "material", "look": path("prop", "plank") }),
        )
        .edit_scene(support::AREA, |scene| {
            let at = json!({ "x": 2.0, "y": 2.0 });
            let spot = json!({ "x": 4.0, "y": 4.0 });
            scene.as_array_mut().expect("a scene").extend([
                json!({ "type": "life", "who": [{ "what": path("npc", "orc") }], "at": at }),
                json!({ "type": "life", "who": [{ "what": path("npc", "wilds/wolf") }], "at": at }),
                json!({ "type": "thing", "prop": path("prop", "plank"), "at": { "x": 6.0, "y": 6.0 } }),
                json!({ "type": "thing", "name": "sign", "at": spot, "use": {}, "prop": path("prop", "plank") }),
            ]);
        })
}

fn bytes_of(editor: &mut Editor) -> BTreeMap<String, Vec<u8>> {
    let files = support::files(editor);
    files
        .paths()
        .filter_map(|file| Some((file.clone(), files.get(file)?.to_vec())))
        .collect()
}

fn scene(editor: &mut Editor) -> Value {
    let file = format!("{}/scene.json", area());
    (*support::files(editor).json(&file).expect("the scene")).clone()
}

fn front(editor: &Editor) -> Option<String> {
    page_in_front(editor).and_then(|page| page.file())
}

#[test]
fn a_new_thing_asks_its_name_alone_lies_where_its_kind_does_and_stops_the_game_until_it_is_whole() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = camp().default_file("quest", json!({ "category": "Side" }));
    let mut editor = support::open(game, &scratch);
    let mut window = Window::new(1600.0);
    lists::show_list(&mut editor, lists::list_of_kind("npc").expect("a list"));
    window.frame(&mut editor, Vec::new());
    let before = bytes_of(&mut editor);

    window.press(&mut editor, Key::N, Modifiers::COMMAND);
    window.type_text(&mut editor, "Dire bear");
    window.press(&mut editor, Key::Escape, Modifiers::NONE);
    assert_eq!(bytes_of(&mut editor), before, "Esc leaves no trace");
    assert_eq!(front(&editor), None);

    let bear = path("npc", "wilds/dire_bear");
    window.press(&mut editor, Key::N, Modifiers::COMMAND);
    window.type_text(&mut editor, "Dire bear");
    window.press(&mut editor, Key::Enter, Modifiers::NONE);

    let made = support::files(&mut editor).json(&bear).expect("a file");
    assert_eq!(*made, json!({ "name": "Dire bear" }));
    assert_eq!(front(&editor).as_ref(), Some(&bear));

    let second = rows::new_file(&mut editor, "item", "Rag & bone").expect("made");
    assert_eq!(second, path("item", "rag_bone"));
    assert_eq!(
        rows::new_file(&mut editor, "item", "Rag, bone"),
        Ok(path("item", "rag_bone_2"))
    );
    let quest = rows::new_file(&mut editor, "quest", "Hunt").expect("made");
    assert_eq!(quest, "quest/hunt.quest.json", "the first of its kind");
    let cub = rows::new_file(&mut editor, "npc", "../../Cub").expect("any name will do");
    assert_eq!(cub, path("npc", "wilds/cub"));
    support::files(&mut editor);

    let stopping = editor::findings::problems(&mut editor);
    let things: Vec<&str> = stopping.iter().map(|at| at.thing.as_str()).collect();
    let second_bone = path("item", "rag_bone_2");
    assert_eq!(things, [&*cub, &*bear, &*quest, &*second, &*second_bone]);
    let drawn = window.frame(&mut editor, Vec::new());
    assert!(drawn.any(|text| text == "Problems: 5"), "{drawn:?}");
    let rag = stopping
        .iter()
        .find(|finding| finding.thing == second)
        .expect("what the item needs");
    for field in ["icon", "category"] {
        assert!(rag.fields.iter().any(|lacks| lacks == field), "{rag:?}");
    }
    window.press(&mut editor, Key::F5, Modifiers::NONE);
    let told = editor.messages.newest().expect("why play doesn't start");
    assert_eq!(
        told.text,
        "All problems must be fixed before the game can be played"
    );
}

#[test]
fn a_thing_renamed_takes_its_file_and_all_that_names_it_along_and_saves_still_know_it() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = camp()
        .quest(
            "hunt",
            json!({ "name": "Hunt", "blurb": "Cull.", "hand_over": "Done.",
                "goals": [{ "defeat": { "npc": path("npc", "wilds/boar") } }] }),
        )
        .row(
            "test_character",
            "juno",
            json!({ "name": "Juno", "class": path("class", "hero"),
                "quests": { path("quest", "hunt"): "completed" } }),
        );
    let mut editor = support::open(game, &scratch);
    let before = bytes_of(&mut editor);
    let (orc, ork) = (path("npc", "orc"), path("npc", "great_ork"));
    editor.open_path(&orc);

    assert_eq!(
        rows::rename(&mut editor, &orc, "Great Ork"),
        Ok(ork.clone())
    );

    let drawn = Window::new(1600.0).frame(&mut editor, Vec::new());
    assert!(
        drawn.rect("Used by 2").is_some(),
        "what is known of it stays told while the game loads again: {drawn:?}"
    );
    let fields = |editor: &mut Editor, path: &str| {
        let fields = support::files(editor).json(path).expect("a file");
        (*fields).clone()
    };
    let renamed = fields(&mut editor, &ork);
    assert_eq!(renamed["name"], json!("Great Ork"));
    assert_eq!(renamed["id"], json!(orc));
    assert_eq!(
        fields(&mut editor, &path("npc", "chief"))["based_on"],
        json!(ork)
    );
    assert_eq!(support::residents(&mut editor)[0], ork);
    support::settled(&mut editor);
    editor.undo();
    assert_eq!(bytes_of(&mut editor), before, "one undo takes it all back");

    let juno = path("test_character", "juno");
    let cull = rows::rename(&mut editor, &path("quest", "hunt"), "Cull").expect("renamed");
    support::settled(&mut editor);
    assert_eq!(
        fields(&mut editor, &juno)["quests"],
        json!({ &*cull: "completed" }),
        "so does the key a map has it by"
    );
    assert_eq!(support::delete(&mut editor, vec![cull]), None);
    let left = fields(&mut editor, &juno);
    assert!(
        left.get("quests").is_none_or(|left| *left == json!({})),
        "{left}"
    );
}

#[test]
fn a_duplicate_stands_beside_its_original_under_the_next_free_name_with_that_name_up_for_typing() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(camp(), &scratch);
    let mut window = Window::new(1600.0);
    let wolf = path("npc", "wilds/wolf");
    editor.open_path(&wolf);
    window.frame(&mut editor, Vec::new());

    window.press(&mut editor, Key::D, Modifiers::COMMAND);
    window.type_text(&mut editor, "Vixen");
    window.press(&mut editor, Key::Enter, Modifiers::NONE);

    let vixen = path("npc", "wilds/vixen");
    let copy = support::files(&mut editor).json(&vixen).expect("the copy");
    let mut expected = (*support::files(&mut editor).json(&wolf).expect("the wolf")).clone();
    expected["name"] = json!("Vixen");
    assert_eq!(*copy, expected, "it says all it holds itself");
    editor.undo();
    assert!(!support::files(&mut editor).contains(&vixen), "one step");

    for (number, name) in [(2, "Wolf 2"), (3, "Wolf 3")] {
        let copy = rows::duplicate(&mut editor, &wolf).expect("a copy");
        assert_eq!(copy, path("npc", &format!("wilds/wolf_{number}")));
        support::settled(&mut editor);
        assert_eq!(editor.name_of(&copy), name);
    }
}

#[test]
fn deleting_takes_a_thing_out_of_all_that_named_it_and_one_undo_brings_every_byte_back() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(camp(), &scratch);
    let before = bytes_of(&mut editor);
    let (orc, plank) = (path("npc", "orc"), path("prop", "plank"));
    let chief = |editor: &mut Editor| {
        support::settled(editor);
        let read = editor.read::<NpcDef>(&path("npc", "chief"));
        let chief = read.expect("a project").expect("the chief reads");
        serde_json::to_value(&chief.stats).expect("its stats")
    };
    let was = chief(&mut editor);

    editor.open_path(&orc);
    let drawn = Window::new(1600.0).frame(&mut editor, Vec::new());
    assert!(drawn.rect("Used by 2").is_some(), "{drawn:?}");
    let told = support::delete(&mut editor, vec![orc.clone()]);
    assert_eq!(told, None, "it left nothing wrong");
    assert!(
        !support::residents(&mut editor).contains(&orc),
        "its line in the area's list is taken out"
    );
    assert_eq!(chief(&mut editor), was, "what followed it stands alone");
    editor.undo();
    assert_eq!(bytes_of(&mut editor), before);

    let boar = fields_file(&path("npc", "wilds/boar"));
    let mut edit = ContentEdit::new("Rename the boar");
    edit.update_json(support::files(&mut editor), &boar, |fields| {
        fields["name"] = json!("Old Boar");
        Some(())
    })
    .expect("the boar is there");
    editor.try_apply(edit).expect("it takes another name");
    let project = editor.project.as_mut().expect("a project");
    project.settle();
    project.poll();
    assert_eq!(project.saved(), EditorSaved::Saving);
    let told = support::delete(&mut editor, vec![orc.clone()]);
    assert_eq!(told, None, "nor while an edit is saved");
    let on_disk = support::written(&mut editor).root.join(&orc);
    assert!(!on_disk.exists(), "{}", on_disk.display());
    editor.undo();
    editor.undo();
    assert_eq!(bytes_of(&mut editor), before);

    support::settled(&mut editor);
    let told = support::delete(&mut editor, vec![plank.clone()]);
    let told = told.expect("the cap can't do without it");
    assert_eq!(told.text, "cap needs a prop since Plank was deleted");
    let places: Vec<&str> = told.places.iter().map(|at| at.file.as_str()).collect();
    assert_eq!(places, [path("item", "cap")]);
    let nodes = scene(&mut editor);
    let sign = nodes
        .as_array()
        .and_then(|nodes| nodes.last())
        .expect("the sign stays");
    assert_eq!((&sign["name"], sign.get("prop")), (&json!("sign"), None));
    let cap = support::files(&mut editor)
        .json(&path("item", "cap"))
        .expect("the cap");
    assert_eq!(cap.get("look"), None, "a gap for its designer");
    let stopping = editor::findings::problems(&mut editor);
    assert_eq!(stopping.len(), 1, "{stopping:?}");
    assert_eq!(stopping[0].fields, ["look"]);
    editor.undo();
    assert_eq!(bytes_of(&mut editor), before);

    support::settled(&mut editor);
    let wilds = ["wolf", "boar"].map(|name| path("npc", &format!("wilds/{name}")));
    let told = support::delete(&mut editor, wilds.to_vec());
    assert_eq!(told, None);
}

#[test]
fn what_named_a_deleted_thing_can_name_another_instead_where_the_game_takes_it() {
    let scratch = tempfile::tempdir().expect("scratch");
    let (crier, orc) = (path("npc", "crier"), path("npc", "orc"));
    let (plank, board) = (path("prop", "plank"), path("prop", "board"));
    let game = camp()
        .letters("low")
        .npc(
            "crier",
            8.0,
            json!({ "voice": { "letters": testkit::letters("low") } }),
        )
        .prop("board", json!([]))
        .edit_scene(support::AREA, |scene| {
            let calls = json!({
                "type": "place",
                "name": "call",
                "script": chain(json!({ "when_entered": { "first": true } }), json!([{ "notify": {
                    "notice": { "text": "Hear ye!", "as": { "speech": { "by": crier } } },
                    "who": told("visitor"),
                } }])),
            });
            scene.as_array_mut().expect("a scene").push(calls);
        });
    let mut editor = support::open(game, &scratch);
    let before = bytes_of(&mut editor);

    let told = support::delete(&mut editor, vec![plank.clone()]).expect("what it left");
    let steps = editor
        .project
        .as_ref()
        .expect("a project")
        .history
        .applied();
    let mut window = Window::new(1600.0);
    window.click(&mut editor, "Replace usages with...");
    let asked = window.told(&mut editor).picker;
    let asked = asked.expect("the others to choose from are told as a list to pick in");
    let offered: Vec<&str> = asked.rows.iter().map(|row| row.name.as_str()).collect();
    assert!(
        offered.contains(&"Board") && !offered.contains(&"Plank"),
        "{offered:?}"
    );
    window.press(&mut editor, Key::Escape, Modifiers::NONE);
    deletion::use_another(&mut editor, &told.deletion.expect("what went"), &board);
    support::settled(&mut editor);
    editor.tell_of_load();
    assert_eq!(support::told(&editor), "", "nothing is wrong any more");
    let files = support::files(&mut editor);
    assert!(!files.contains(&plank));
    let cap = files.json(&path("item", "cap")).expect("the cap");
    assert_eq!(cap["look"], json!(board));
    let nodes = scene(&mut editor);
    let sign = nodes.as_array().and_then(|nodes| {
        let mut nodes = nodes.iter();
        nodes.find(|node| node["name"] == json!("sign"))
    });
    assert_eq!(sign.expect("the sign stays")["prop"], json!(board));
    let project = support::settled(&mut editor);
    assert_eq!(
        project.history.applied(),
        steps,
        "one step in the other's place"
    );
    editor.undo();
    assert_eq!(bytes_of(&mut editor), before);

    support::settled(&mut editor);
    let told = support::delete(&mut editor, vec![crier.clone()]).expect("what it left");
    let after = bytes_of(&mut editor);
    deletion::use_another(&mut editor, &told.deletion.expect("what went"), &orc);
    support::judged(&mut editor);
    let refused = editor.messages.newest().expect("the line tells it");
    assert!(
        refused.text.contains("voice"),
        "a speaker with no voice is refused: {}",
        refused.text
    );
    let now = bytes_of(&mut editor);
    assert!(now == before || now == after, "nothing is half done");
}

#[test]
fn deleting_goes_by_a_file_as_another_program_just_left_it() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(camp(), &scratch);
    let root = editor.project.as_ref().expect("a project").root.clone();
    let file = format!("{}/scene.json", area());
    let mut nodes = scene(&mut editor);
    nodes.as_array_mut().expect("a scene").insert(
        0,
        json!({ "type": "life", "who": [{ "what": path("npc", "ghost") }], "at": { "x": 1.0, "y": 1.0 } }),
    );
    let changed = serde_json::to_vec_pretty(&nodes).expect("written");
    std::fs::write(root.join(&file), &changed).expect("changed by hand");
    let project = editor.project.as_mut().expect("a project");
    project.outside_changes(FolderChange::Files(vec![file.clone()]));

    support::delete(&mut editor, vec![path("npc", "orc")]);

    let left = support::files(&mut editor).get(&file).expect("the scene");
    let left = String::from_utf8_lossy(&left).into_owned();
    assert!(left.contains(&path("npc", "ghost")), "{left}");
    assert!(!left.contains(&path("npc", "orc")), "{left}");
}

#[test]
fn a_line_left_without_what_it_asks_for_stays_to_be_filled_in() {
    let scratch = tempfile::tempdir().expect("scratch");
    let goal =
        |name: &str, count: u32| json!({ "defeat": { "npc": path("npc", name), "count": count } });
    let game = camp().quest(
        "hunt",
        json!({
            "name": "Hunt",
            "blurb": "Thin them out.",
            "goals": [goal("wilds/wolf", 2), goal("wilds/boar", 1)],
            "hand_over": "Well done.",
        }),
    );
    let both =
        ["wolf", "boar"].map(|name| json!({ "what": path("npc", &format!("wilds/{name}")) }));
    let game = game.edit_scene(support::AREA, |scene| {
        let ground =
            json!([{ "x": 1.0, "y": 1.0 }, { "x": 7.0, "y": 1.0 }, { "x": 7.0, "y": 7.0 }]);
        let life = json!({ "type": "life", "who": both, "outline": ground, "count": 2 });
        scene.as_array_mut().expect("a scene").push(life);
    });
    let mut editor = support::open(game, &scratch);
    let hunt = path("quest", "hunt");

    let told = support::delete(&mut editor, vec![path("npc", "wilds/boar")]);

    let told = told.expect("what it left").text;
    assert!(told.starts_with("Hunt needs"), "{told}");
    let left = support::files(&mut editor).json(&hunt).expect("the quest");
    assert_eq!(left["goals"][1], json!({ "defeat": { "count": 1 } }));
    let nodes = scene(&mut editor);
    let pack = nodes.as_array().and_then(|nodes| nodes.last());
    let alone = json!([{ "what": path("npc", "wilds/wolf") }]);
    assert_eq!(
        pack.expect("the pack stays")["who"],
        alone,
        "those left live on"
    );
    assert!(told.contains("a creature for Defeat"), "{told}");

    let mut page = Page::of(&mut editor, "quest", "hunt");
    let does = page
        .thing
        .lists
        .iter()
        .find(|list| list.pointer == "/goals");
    assert_eq!(
        does.map(|list| list.rows.len()),
        Some(2),
        "{:?}",
        page.drawn
    );
    let needed = |page: &Page, at: usize| {
        let creature = page.field(&format!("/goals/{at}/defeat/npc"));
        creature.stands.state() == FieldState::Needed
    };
    assert!(needed(&page, 1), "{:?}", page.drawn);
    assert!(!needed(&page, 0), "the others stand");
    let tall = |page: &Page| -> Vec<f32> {
        let goals = page
            .thing
            .lists
            .iter()
            .find(|list| list.pointer == "/goals");
        let rows = goals.expect("the goals").rows.iter();
        rows.map(|row| row.rect.height()).collect()
    };
    let goals = tall(&page);
    assert_eq!(
        goals[0], goals[1],
        "what a row lacks moves nothing under it"
    );

    page.type_in(&mut editor, "/blurb", "Cull them.");
    let left = page.file(&mut editor);
    assert_eq!(left["blurb"], "Cull them.");
    assert_eq!(
        left["goals"][1],
        json!({ "defeat": { "count": 1 } }),
        "the gap stays"
    );

    for (counted, who) in [("round 1", 0), ("the last round", 2)] {
        let (mut editor, _scratch) = rounds_of(&["wolf", "boar", "stag"], &[3]);
        let kinds = ["wolf", "boar", "stag"].map(|name| path("npc", &format!("wilds/{name}")));
        let told = support::delete(&mut editor, vec![kinds[who].clone()]).expect("what it left");
        assert!(
            told.text
                .starts_with("start needs a creature for pack since"),
            "{counted}, which the script counts on: {}",
            told.text
        );
        let mut rounds = kinds
            .clone()
            .map(|kind| json!({ "who": [{ "what": kind }] }));
        rounds[who] = json!({ "who": [{}] });
        let nodes = scene(&mut editor);
        assert_eq!(nodes[0]["waves"]["rounds"], json!(rounds), "{counted}");

        let life = vec!["/0".to_owned()];
        editor.open_page(EditorPage::for_row(AreaDef::TABLE, &area()));
        editor.selection = RowSelection::parts(AreaDef::TABLE, &area(), life);
        let mut window = Window::tall();
        support::shown(&mut editor, &area());
        support::settle(&mut editor, |editor| window.frame(editor, Vec::new()));
        window.click(&mut editor, "nobody yet");
        let place = format!("/waves/rounds/{who}/who/0/what");
        let fields = window.told(&mut editor).thing.expect("the life").fields;
        let shown = fields.iter().find(|field| field.pointer.ends_with(&place));
        assert_eq!(
            shown.map(|field| field.stands.state()),
            Some(FieldState::Needed),
            "{counted}, unfolded"
        );
    }

    let wears = |name: &str| json!({ "type": "wears", "item": path("item", name) });
    let any_of = |of: &[&str]| json!({ "type": "or", "of": of.iter().map(|one| wears(one)).collect::<Vec<_>>() });
    let asks =
        |holds: Value, then: &str| json!({ "if": { "holds": holds }, "to": { "yes": then } });
    let game = camp()
        .item("hood", json!({ "category": "material" }))
        .status(
            "lit",
            json!({ "name": "Lit", "icon": "icons/hero.png", "kind": "buff", "script": script(json!({
                "ended": { "when_ended": {}, "to": { "next": "one" } },
                "one": asks(wears("cap"), "several"),
                "several": asks(any_of(&["cap", "hood"]), "alike"),
                "alike": asks(any_of(&["cap", "cap"]), "rest"),
                "rest": { "wait": { "seconds": 1 } },
            })) }),
        )
        .row(
            "shop",
            "tackle",
            json!({ "name": "Tackle", "buys": [{ "item": path("item", "cap"), "pays": [] }] }),
        )
        .plays("hero", json!({ "pick": "attack" }))
        .row("work", "pick", json!({ "move": "pick" }))
        .prop_of(
            "bush",
            testkit::glb(&[]),
            json!({ "harvest": {
                "name": "Bush", "work": "pick", "holds": 1, "takes": 1.0,
                "drops": [{ "item": path("item", "cap") }],
            } }),
        );
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open_as_is(game, &scratch);
    support::delete(&mut editor, vec![path("item", "cap")]);
    let mut left = |table: &str, name: &str| {
        let fields = support::files(&mut editor).json(&fields_file(&path(table, name)));
        (*fields.expect(name)).clone()
    };
    let nodes = left("status_effect", "lit")["script"]["nodes"].clone();
    for (step, then) in [("one", "several"), ("alike", "rest")] {
        assert_eq!(
            nodes[step],
            json!({ "if": {}, "to": { "yes": then } }),
            "a formula that says nothing any more goes whole, and its step stays"
        );
    }
    assert_eq!(nodes["several"], asks(any_of(&["hood"]), "alike"));
    assert_eq!(left("shop", "tackle")["buys"], json!([{ "pays": [] }]));
    assert_eq!(left("prop", "bush")["harvest"]["drops"], json!([]));
    let stopping = editor::findings::problems(&mut editor);
    for lacking in [
        path("status_effect", "lit"),
        path("shop", "tackle"),
        path("prop", "bush"),
    ] {
        assert!(
            stopping.iter().any(|at| at.thing == lacking),
            "{lacking}: {stopping:?}"
        );
    }

    let (mut editor, _scratch) = rounds_of(&["wolf", "boar"], &[1]);
    let told = support::delete(&mut editor, vec![path("npc", "wilds/boar")]);
    assert_eq!(
        told, None,
        "a round nothing counts on goes with its creature"
    );
    let nodes = scene(&mut editor);
    let rounds = nodes[0]["waves"]["rounds"].as_array().map(Vec::len);
    assert_eq!(rounds, Some(1));
}

/// What is deleted is gone from the frame it is deleted, while the game still loads. Where that load
/// finds a line the game can't be without taken out, the thing doesn't come back for it: its line
/// stands empty from the frame the load is in, and what was done meanwhile stands.
#[test]
fn what_is_deleted_is_gone_at_once_and_never_seen_again_though_its_line_comes_back_empty() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(den(), &scratch);
    let stag = path("npc", "wilds/stag");
    let before = bytes_of(&mut editor);

    deletion::delete(&mut editor, vec![stag.clone()]);

    assert!(!editor.busy.is_busy(), "the editor waits on nothing");
    support::followed(&mut editor);
    assert!(!holds(&editor, &stag), "it is gone before a load judges it");
    name(&mut editor, "orc");
    while editor.project.as_ref().is_some_and(Project::loading) {
        editor.poll_project();
        assert!(!holds(&editor, &stag), "it doesn't come back");
        std::thread::yield_now();
    }

    assert_eq!(herd(&mut editor)[0]["who"], json!([{}]));
    assert_eq!(called(&mut editor, "orc"), "Old orc", "what was done since");
    assert_eq!(steps(&editor), ["Delete wilds/stag", "Name orc"]);
    editor.undo();
    editor.undo();
    assert_eq!(bytes_of(&mut editor), before);
}

/// A deletion the game doesn't load with is done again on the game as it stands by then, its line
/// left empty. What was done since stands as it was made, except where the deletion now leaves the
/// files it changed otherwise: that goes back, and is told of.
#[test]
fn what_was_done_after_a_deletion_stands_as_it_was_made_or_goes_back_and_is_told_of() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(den(), &scratch);
    let before = bytes_of(&mut editor);
    let laid = herd(&mut editor);
    deletion::delete(&mut editor, vec![path("npc", "wilds/stag")]);
    let group = path("group", "herd");
    let named = nodes::change_scene(&mut editor, &group, |scene| {
        scene.rename("/0", Some("Gate".to_owned()))?;
        Some("Name the post".to_owned())
    });
    assert!(named);
    name(&mut editor, "wilds/wolf");
    support::judged(&mut editor);

    let left = herd(&mut editor);
    assert_eq!(left[0]["name"], "den", "none takes another's name");
    assert_eq!(left[1], laid[1]);
    assert_eq!(steps(&editor), ["Delete wilds/stag", "Name wilds/wolf"]);
    editor.close_message();
    assert_eq!(
        support::told(&editor),
        "“Name the post” went back since the game didn't load with “wilds/stag deleted”"
    );
    editor.undo();
    editor.undo();
    assert_eq!(bytes_of(&mut editor), before);
}

/// A deletion the game can't be without what goes is refused alone: what was done since stands without
/// it, as it was made. What no longer fits the game goes back, and is told of by what it was: what was
/// done to a file as the deletion left it, what names a thing that went back with it, and what took
/// away or called otherwise something that came back named.
#[test]
fn what_was_done_after_a_deletion_that_is_refused_stands_where_it_still_fits() {
    let mark = |editor: &mut Editor| {
        let furs = path("recipe_book", "furs");
        state(
            editor,
            "Mark the furs",
            (&furs, "mark"),
            testkit::mark("anvil"),
        );
    };
    let wolf = |editor: &mut Editor| name(editor, "wilds/wolf");
    let changed = |editor: &mut Editor| {
        mark(editor);
        wolf(editor);
        let hood = json!([{ "item": path("item", "hood") }]);
        let hood = json!([{ "key": "hood", "makes": hood, "from": hood, "takes": 1.0 }]);
        state(
            editor,
            "Sew a hood",
            (&path("recipe_book", "furs"), "recipes"),
            hood,
        );
    };
    let renamed = |editor: &mut Editor| {
        rows::rename(editor, &path("prop", "plank"), "Board").expect("renamed");
        wolf(editor);
    };
    let unlisted = |editor: &mut Editor| {
        let files = editor.project.as_ref().expect("a project").files.clone();
        let mut edit = ContentEdit::new("Drop the fine ones");
        edit.update_json(&files, RULES_FILE, |rules| {
            let rarities = rules["rarities"].as_array_mut()?;
            rarities.retain(|rarity| rarity["word"] != "fine");
            Some(())
        })
        .expect("the rules are there");
        editor.try_apply(edit).expect("only the cap was fine");
        wolf(editor);
    };
    let made = |editor: &mut Editor| {
        let files = editor.project.as_ref().expect("a project").files.clone();
        let mut edit = ContentEdit::new("Sew for a pup");
        let mut pup = files.json_owned(&path("npc", "orc")).expect("the orc");
        pup["name"] = json!("Pup");
        edit.write(path("npc", "pup"), pup.to_string().into_bytes().into());
        edit.update_json(&files, &path("recipe_book", "furs"), |furs| {
            furs["mark"] = testkit::mark("anvil");
            Some(())
        })
        .expect("the furs are there");
        editor.try_apply(edit).expect("the pup is whole");
        let follows = json!(path("npc", "pup"));
        state(
            editor,
            "Follow the pup",
            (&path("npc", "chief"), "based_on"),
            follows,
        );
        wolf(editor);
    };
    let undone = |editor: &mut Editor| {
        wolf(editor);
        mark(editor);
        editor.undo();
    };
    let undone_name = |editor: &mut Editor| {
        wolf(editor);
        rows::rename(editor, &path("prop", "plank"), "Board").expect("renamed");
        editor.undo();
    };
    let cases = [
        (
            &changed as &dyn Fn(&mut Editor),
            "“Furs · Mark” and “Furs · Recipes” went back",
        ),
        (&renamed, "“Rename Plank to Board” went back"),
        (&unlisted, "“Drop the fine ones” went back"),
        (
            &made,
            "“Pup added” and “Chief · Based on Orc → Pup” went back",
        ),
        (&undone, "“Furs · Mark” can't be done again"),
        (&undone_name, "“Rename Plank to Board” can't be done again"),
    ];
    let mut unfit = Vec::new();
    for (done_since, _) in cases {
        let scratch = tempfile::tempdir().expect("scratch");
        let mut editor = support::open(furs(), &scratch);
        let before = bytes_of(&mut editor);

        deletion::delete(&mut editor, vec![path("item", "cap")]);
        done_since(&mut editor);
        support::judged(&mut editor);

        assert_eq!(steps(&editor), ["Name wilds/wolf"]);
        let told = support::told(&editor);
        assert!(told.starts_with("cap stays"), "{told}");
        editor.close_message();
        unfit.push(support::told(&editor));
        editor.redo();
        assert_eq!(steps(&editor), ["Name wilds/wolf"]);
        editor.undo();
        assert_eq!(bytes_of(&mut editor), before, "nothing of either is left");
    }
    let since = "since the game didn't load with “cap deleted”";
    assert_eq!(unfit, cases.map(|(_, unfit)| format!("{unfit} {since}")));
}

/// An act is judged by what its files hold, as whoever opens the game next finds them, whatever else
/// was loading as it was done. One that leaves a game that wouldn't open goes back, though all it does
/// is take a value away; one that leaves a game that opens stands, and what the game lacks since is
/// told as opening it tells it. All the game holds goes on being what its files do, whatever is done
/// next: taking the act back, an edit of something else, loading it again, a change another program
/// makes, and undo and redo.
#[test]
fn an_act_is_judged_as_opening_the_game_judges_it() {
    let gone = |fields: &mut Value, field: &str| {
        fields.as_object_mut().expect("fields").remove(field);
    };
    let nameless = |fields: &mut Value| gone(fields, "name");
    let iconless = |fields: &mut Value| gone(fields, "icon");
    let nameless_hats = |rules: &mut Value| {
        let rows = rules["categories"].as_array_mut().expect("categories");
        nameless(
            rows.iter_mut()
                .find(|row| row["word"] == "hats")
                .expect("hats"),
        );
    };
    let holds = |held: Value| {
        let held = chain(
            json!({ "when_started": {} }),
            json!([{ "hold_prop": held }]),
        );
        move |fields: &mut Value| fields["script"] = held
    };
    let (cap, plank) = (path("item", "cap"), path("prop", "plank"));
    let (boar, wolf) = (path("npc", "wilds/boar"), path("npc", "wilds/wolf"));
    let (greets, mend) = (path("routine", "greets"), path("skill", "mend"));
    let asks_more = |routine: &mut Value| routine["asks"]["tip"] = json!({});
    let asks_other = |routine: &mut Value| routine["asks"] = json!({ "tip": {} });
    type Act<'a> = Box<dyn Fn(&mut Editor) + 'a>;
    enum Opened<'a> {
        /// It opens, and tells this of what it lacks.
        Lacking(&'a [&'a str]),
        /// It doesn't, made so by hand.
        Refused(Box<dyn Fn(Game) -> Game + 'a>),
    }
    let rains_there = |editor: &mut Editor| {
        let project = editor.project.as_ref().expect("a project");
        let mut land = AreaDef::clone(&project.read(&area()).expect("it reads"));
        land.rain = RainMap::from_fn(land.size, |column, _| if column < 4 { 1.0 } else { 0.0 });
        let mut edit = ContentEdit::new("Paint the rain");
        edit.write_content(project, &area(), &land)
            .expect("it writes");
        let tiles = format!("{}/rain/", area());
        edit.changes
            .retain(|change| change.file.starts_with(&tiles));
        editor.try_apply(edit).expect("it holds it");
    };
    let acts: [(&str, Vec<Act>, Opened); 13] = [
        (
            "a value of a file goes that what others name rests on",
            vec![Box::new(|editor| change_file(editor, &cap, nameless))],
            Opened::Refused(Box::new(|game| game.edit("item", "cap", nameless))),
        ),
        (
            "a value of a row of the rules goes that what others name rests on",
            vec![Box::new(|editor| {
                change_file(editor, RULES_FILE, nameless_hats);
            })],
            Opened::Refused(Box::new(|game| game.edit("categories", "hats", nameless))),
        ),
        (
            "what gives a value that others rest on is deleted",
            vec![Box::new(|editor| {
                deletion::delete(editor, vec!["icons/cap.png".to_owned()]);
            })],
            Opened::Refused(Box::new(|game| game.edit("item", "cap", iconless))),
        ),
        (
            "what hats are seen as is deleted",
            vec![Box::new(|editor| {
                deletion::delete(editor, vec![plank.clone()]);
            })],
            Opened::Lacking(&["cap needs a prop"]),
        ),
        (
            "what hats are seen as is deleted, which a script holds too",
            vec![
                Box::new(|editor| change_file(editor, &boar, holds(json!({ "prop": plank })))),
                Box::new(|editor| {
                    deletion::delete(editor, vec![plank.clone()]);
                }),
            ],
            Opened::Refused(Box::new(|game| {
                let hats = |hats: &mut Value| gone(hats, "look");
                game.edit("categories", "hats", hats)
                    .edit("npc", "wilds/boar", holds(json!({})))
            })),
        ),
        (
            "a value goes that nothing rests on",
            vec![Box::new(|editor| change_file(editor, &wolf, nameless))],
            Opened::Lacking(&["Wolf needs a name"]),
        ),
        (
            "what others use asks for more",
            vec![Box::new(|editor| change_file(editor, &greets, asks_more))],
            Opened::Lacking(&["wilds/stag needs tip"]),
        ),
        (
            "what others use asks for more, then no more for what they give it",
            vec![
                Box::new(|editor| change_file(editor, &greets, asks_more)),
                Box::new(|editor| change_file(editor, &greets, asks_other)),
            ],
            Opened::Refused(Box::new(|game| game.edit("routine", "greets", asks_other))),
        ),
        (
            "what others use has to be aimed",
            vec![Box::new(|editor| {
                change_file(editor, &mend, |mend| mend["target"] = json!("enemy"));
            })],
            Opened::Lacking(&["Boar needs someone or a spot to use it at"]),
        ),
        (
            "the first rain is painted where others lack a value",
            vec![
                Box::new(|editor| change_file(editor, &greets, asks_more)),
                Box::new(rains_there),
            ],
            Opened::Lacking(&["wilds/stag needs tip"]),
        ),
        (
            "what others name is renamed",
            vec![Box::new(|editor| {
                drop(rows::rename(editor, &plank, "Board").expect("renamed"))
            })],
            Opened::Lacking(&[]),
        ),
        (
            "what others name is moved",
            vec![Box::new(|editor| {
                rows::move_into(editor, std::slice::from_ref(&plank), "wood").expect("moved")
            })],
            Opened::Lacking(&[]),
        ),
        (
            "a thing of a scene goes",
            vec![Box::new(|editor| {
                let changed = nodes::change_scene(editor, &area(), |scene| {
                    nodes::restructure(scene, |tree| tree.remove(&["/0".to_owned()]));
                    Some("Take it away".to_owned())
                });
                assert!(changed);
            })],
            Opened::Lacking(&[]),
        ),
    ];
    for (what, acts, opened) in &acts {
        let (act, before_it) = acts.split_last().expect("an act");
        for loading in [false, true] {
            let what = format!("{what}, with another edit loading: {loading}");
            let scratch = tempfile::tempdir().expect("scratch");
            let mut editor = support::open(guild(), &scratch);
            for act in before_it {
                act(&mut editor);
                support::judged(&mut editor);
            }
            if loading {
                name(&mut editor, "orc");
            }
            let before = steps(&editor).len();
            act(&mut editor);
            support::judged(&mut editor);

            let stands = steps(&editor).len() > before;
            as_opened(&mut editor, &scratch, &what);
            match opened {
                Opened::Lacking(lacking) => {
                    assert!(stands, "{what}");
                    assert_eq!(told_wrong(&mut editor), *lacking, "{what}");
                }
                Opened::Refused(made) => {
                    assert!(!stands, "{what}");
                    let scratch = tempfile::tempdir().expect("scratch");
                    let opened = support::open_as_is(made(guild()), &scratch);
                    let loads = opened.project.as_ref().is_some_and(Project::loads);
                    assert!(!loads, "{what}: it opens");
                }
            }
        }

        let scratch = tempfile::tempdir().expect("scratch");
        let mut editor = support::open(guild(), &scratch);
        for act in acts {
            act(&mut editor);
            support::judged(&mut editor);
        }
        let lamp_model = format!("{}.glb", path("prop", "lamp"));
        let next: [(&str, Act); 8] = [
            ("taking it back", Box::new(Editor::undo)),
            ("doing it again", Box::new(Editor::redo)),
            ("another edit", Box::new(|editor| name(editor, "chief"))),
            ("one more", Box::new(|editor| name(editor, "orc"))),
            (
                "loading it again",
                Box::new(|editor| editor.project.as_mut().expect("a project").reload()),
            ),
            (
                "a change on disk",
                Box::new(|editor| {
                    let mut fields = support::files(editor).json_owned(&boar).expect("the boar");
                    fields["name"] = json!("Tusker");
                    let game = scratch.path().join("game");
                    std::fs::write(game.join(&boar), fields.to_string()).expect("saved");
                    std::fs::remove_file(game.join(&lamp_model)).expect("its model");
                    let changed = FolderChange::Files(vec![boar.clone(), lamp_model.clone()]);
                    let project = editor.project.as_mut().expect("a project");
                    project.outside_changes(changed);
                }),
            ),
            (
                "undo to the start",
                Box::new(|editor| {
                    editor.project.as_mut().expect("a project").jump(0);
                }),
            ),
            (
                "redo to the end",
                Box::new(|editor| {
                    editor.project.as_mut().expect("a project").jump(usize::MAX);
                }),
            ),
        ];
        for (then, act) in next {
            act(&mut editor);
            support::judged(&mut editor);
            as_opened(&mut editor, &scratch, &format!("{what}, then {then}"));
        }
    }
}

/// What the engine finds at a place of its own in every game stays there.
#[test]
fn what_every_game_has_is_not_deleted() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(one_of_each(), &scratch);
    for file in [SETTINGS_FILE, RULES_FILE, MESSAGES_FILE] {
        let told = support::delete(&mut editor, vec![file.to_owned()]);
        let told = told.expect("it is told").text;
        assert!(told.contains(" stays: every game has its "), "{told}");
        assert!(support::files(&mut editor).contains(file), "{file} stays");
    }
}

/// Another program may take a file away while the game is checked with an edit. The edit stands and is
/// written, since the file is none of its doing, and the file is told of: by the check where that
/// reads it, and by the folder's watch where nothing the edit led to does.
#[test]
fn an_edit_stands_though_a_file_goes_while_the_game_is_checked_with_it() {
    // One is read again once what its name tells of is called something else, the other isn't.
    let items = [
        ("rod", "<ref>boar.npc.json</ref>'s Rod", true),
        ("cap", "Cap", false),
    ];
    let cases =
        items.map(|(item, _, reads_again)| [true, false].map(|whole| (item, reads_again, whole)));
    for (item, reads_again, whole) in cases.into_iter().flatten() {
        let case = format!(
            "{item} of a game {}",
            if whole {
                "that is whole"
            } else {
                "something is wrong with"
            }
        );
        let scratch = tempfile::tempdir().expect("scratch");
        let game = items
            .iter()
            .fold(Game::new().sword(), |game, (item, name, _)| {
                game.item(item, json!({ "name": name, "category": "material" }))
            });
        let drops = items.map(|(item, ..)| json!({ "item": path("item", item) }));
        let at = json!({ "x": 5.0, "y": 5.0 });
        let lives = json!({ "type": "life", "who": [{ "what": path("npc", "boar") }], "at": at });
        let in_its_way = json!({ "type": "thing", "prop": path("prop", "plank"), "at": at });
        let game = support::game_from(game)
            .npc("boar", 8.0, json!({}))
            .edit("npc", "boar", |boar| boar["drops"] = json!(drops))
            .prop("plank", box_footprint(1.0, 1.0))
            .edit_scene(support::AREA, |scene| {
                let nodes = scene.as_array_mut().expect("nodes");
                nodes.push(lives);
                nodes.extend((!whole).then_some(in_its_way));
            });
        let mut editor = support::open(game, &scratch);
        support::judged(&mut editor);
        let wrong = editor::views::area::problems::all(&editor);
        assert_eq!(wrong.is_empty(), whole, "{case}: {wrong:?}");
        let file = fields_file(&path("item", item));
        let there = scratch.path().join("game").join(&file);
        let held = std::fs::read(&there).expect("the item");
        let boar = fields_file(&path("npc", "boar"));
        let stands = |project: &Project| {
            let boar = project.files.json_owned(&boar).expect("the boar");
            assert_eq!(boar["name"], "Old boar", "{case}");
        };

        std::fs::remove_file(&there).expect("taken away");
        name(&mut editor, "boar");
        support::judged(&mut editor);
        let project = editor.project.as_ref().expect("a project");
        let told = project.report.iter().flat_map(|report| &report.errors);
        let told = told.filter(|error| error.problem.rule == "file gone");
        let gone: Vec<&str> = told.map(|error| error.file.as_str()).collect();
        assert!(gone.iter().all(|gone| *gone == file), "{case}: {gone:?}");
        assert!(
            !reads_again || !gone.is_empty(),
            "{case}: it is told at once"
        );
        let written = support::written(&mut editor);
        stands(written);

        written.outside_changes(FolderChange::Files(vec![file.clone()]));
        let report = written.report.as_ref().expect("what is missing is told");
        let mut told = report.errors.iter();
        let names = |error: &LoadError| error.file == boar && error.problem.found.contains(item);
        assert!(told.any(names), "{case}: {report}");
        stands(written);

        std::fs::write(&there, held).expect("put back");
        written.outside_changes(FolderChange::Files(vec![file]));
        assert!(written.loads(), "{case}: it loads again");
        stands(written);
    }
}

/// What another program saves while a deletion is being judged stands as it saved it, whatever becomes
/// of the deletion.
#[test]
fn what_is_saved_elsewhere_while_a_deletion_is_judged_stands() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(furs(), &scratch);
    let (cap, wolf) = (path("item", "cap"), path("npc", "wilds/wolf"));
    let mut grey = (*support::files(&mut editor).json(&wolf).expect("the wolf")).clone();
    grey["name"] = json!("Grey");

    deletion::delete(&mut editor, vec![cap.clone()]);
    std::fs::write(scratch.path().join("game").join(&wolf), grey.to_string()).expect("saved");
    let project = editor.project.as_mut().expect("a project");
    let taken = project.outside_changes(FolderChange::Files(vec![wolf.clone()]));
    support::judged(&mut editor);

    assert_eq!(taken, [wolf]);
    assert_eq!(called(&mut editor, "wilds/wolf"), "Grey");
    assert!(support::files(&mut editor).contains(&cap), "the cap stays");
}

/// The game loaded again by hand judges a deletion no load has yet.
#[test]
fn a_deletion_is_judged_though_the_game_is_loaded_again_meanwhile() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(furs(), &scratch);
    let before = bytes_of(&mut editor);
    editor.open_page(EditorPage::Problems);

    deletion::delete(&mut editor, vec![path("item", "cap")]);
    Window::new(1600.0).click(&mut editor, "Load again");
    support::judged(&mut editor);

    let told = support::told(&editor);
    assert!(told.starts_with("cap stays"), "{told}");
    assert_eq!(bytes_of(&mut editor), before);
}

/// What was done after a deletion and undone again stays undone when the deletion is done again:
/// only doing it again does it. So does the deletion itself, which is judged once it is.
#[test]
fn what_was_undone_after_a_deletion_stays_undone() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(den(), &scratch);

    deletion::delete(&mut editor, vec![path("npc", "wilds/stag")]);
    name(&mut editor, "orc");
    editor.undo();
    support::judged(&mut editor);

    assert_eq!(herd(&mut editor)[0]["who"], json!([{}]));
    assert_eq!(steps(&editor), ["Delete wilds/stag"]);
    assert_eq!(called(&mut editor, "orc"), "Orc");
    editor.redo();
    assert_eq!(steps(&editor), ["Delete wilds/stag", "Name orc"]);
    assert_eq!(called(&mut editor, "orc"), "Old orc");

    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(den(), &scratch);
    let laid = herd(&mut editor);
    deletion::delete(&mut editor, vec![path("npc", "wilds/stag")]);
    editor.undo();
    support::judged(&mut editor);
    assert_eq!(steps(&editor), [""; 0]);
    assert_eq!(herd(&mut editor), laid);
    editor.redo();
    support::judged(&mut editor);
    assert_eq!(steps(&editor), ["Delete wilds/stag"]);
    assert_eq!(herd(&mut editor)[0]["who"], json!([{}]));
}

/// Of several deletions the one the game doesn't load with is done again alone: the lines of the
/// others stay out.
#[test]
fn only_the_deletion_the_game_does_not_load_with_leaves_its_line_empty() {
    let game = den().edit_scene(support::AREA, |scene| {
        let nodes = scene.as_array_mut().expect("a scene");
        nodes.push(pack(&["wolf", "boar"], &[]));
    });
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(game, &scratch);
    let before = bytes_of(&mut editor);

    deletion::delete(&mut editor, vec![path("npc", "wilds/boar")]);
    deletion::delete(&mut editor, vec![path("npc", "wilds/stag")]);
    support::judged(&mut editor);

    let rounds = scene(&mut editor)[1]["waves"]["rounds"].clone();
    let wolf = json!({ "what": path("npc", "wilds/wolf") });
    assert_eq!(rounds, json!([{ "who": [wolf] }]));
    assert_eq!(herd(&mut editor)[0]["who"], json!([{}]));
    assert_eq!(steps(&editor), ["Delete Boar", "Delete wilds/stag"]);
    editor.undo();
    editor.undo();
    assert_eq!(bytes_of(&mut editor), before);
}

/// A step the editor waits on neither has what was deleted seen again nor loses what became of it.
#[test]
fn a_deletion_is_judged_while_the_editor_waits_on_something_else() {
    let stag = path("npc", "wilds/stag");
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(den(), &scratch);
    let (finish, finished) = mpsc::channel::<()>();
    deletion::delete(&mut editor, vec![stag.clone()]);
    support::followed(&mut editor);
    editor.run_busy(
        "Pondering",
        move |_, _| {
            let _ = finished.recv();
        },
        |editor, ()| name(editor, "orc"),
    );
    while editor.project.as_ref().is_some_and(Project::loading) {
        editor.poll_project();
        assert!(!holds(&editor, &stag), "it doesn't come back meanwhile");
        std::thread::yield_now();
    }
    assert_eq!(support::told(&editor), LEFT_BY_THE_STAG);
    finish.send(()).expect("the step waits");
    support::judged(&mut editor);
    assert_eq!(steps(&editor), ["Delete wilds/stag", "Name orc"]);
    assert_eq!(herd(&mut editor)[0]["who"], json!([{}]));
}

/// Closing the game waits for what was last deleted to be judged, and stays where there is something
/// to tell of it.
#[test]
fn a_game_closed_right_after_a_deletion_stays_open_to_tell_what_became_of_it() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(den(), &scratch);
    let mut window = Window::new(1600.0);
    let game = support::game_name(&scratch.path().join("game"));
    window.click(&mut editor, &game);
    deletion::delete(&mut editor, vec![path("npc", "wilds/stag")]);
    window.click(&mut editor, "Close this game");
    assert!(editor.project.is_some(), "it stays open to tell of it");
    assert_eq!(support::told(&editor), LEFT_BY_THE_STAG);
    window.click(&mut editor, &game);
    window.click(&mut editor, "Close this game");
    assert!(editor.project.is_none(), "it closes once that was told");
}

/// What is wrong with a game already lets no deletion through that breaks it further, and keeps none
/// from being done that doesn't.
#[test]
fn a_deletion_in_a_game_that_already_has_a_problem_is_held_to_what_it_breaks_itself() {
    let game = den().edit_scene(support::AREA, |scene| {
        scene[0]["own"]["burrow"] = json!({ "facing": 90.0 });
    });
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open_as_is(game, &scratch);
    assert!(!editor.project.as_ref().expect("a project").loads());
    let before = bytes_of(&mut editor);

    let told = support::delete(&mut editor, vec![path("npc", "wilds/stag")]);

    let told = told.expect("why it stays").text;
    assert!(told.starts_with("wilds/stag stays"), "{told}");
    assert_eq!(bytes_of(&mut editor), before);
    let told = support::delete(&mut editor, vec![path("npc", "wilds/boar")]);
    assert_eq!(told, None);
    assert_eq!(steps(&editor), ["Delete Boar"]);
}

/// What is told once the stag of a [`den`] is gone from it.
const LEFT_BY_THE_STAG: &str = "2 other things have problems since wilds/stag was deleted";

/// A camp whose area lays a group of the den of a stag and a post, and says something of the den by
/// its name: what only the game's load finds the den can't go for.
fn den() -> Game {
    let den = json!({
        "type": "life", "name": "den", "at": { "x": 0.0, "y": 0.0 },
        "who": [{ "what": path("npc", "wilds/stag") }],
    });
    let post = json!({
        "type": "thing", "name": "post", "at": { "x": 1.0, "y": 1.0 }, "prop": path("prop", "plank"),
    });
    let copy = json!({
        "type": "group", "based_on": path("group", "herd"), "at": { "x": 3.0, "y": 3.0 },
        "own": { "den": { "facing": 90.0 } },
    });
    (camp().group("herd", json!([den, post])))
        .edit_scene(support::AREA, |scene| *scene = json!([copy]))
}

/// A camp whose cap, the only fine thing in it, is all there is to sew of the furs the orc shows: what
/// only the game's load finds they can't be without.
fn furs() -> Game {
    let stack = |name: &str| json!([{ "item": path("item", name) }]);
    let recipe =
        json!({ "key": "cap", "makes": stack("cap"), "from": stack("hood"), "takes": 1.0 });
    let books = json!([{ "book": path("recipe_book", "furs") }]);
    let opens = json!({ "title": "Furs", "books": books, "who": told("player") });
    camp()
        .rarity("fine", json!({}))
        .edit("item", "cap", |cap| cap["rarity"] = json!("fine"))
        .item("hood", json!({ "category": "material" }))
        .mark("sign")
        .mark("anvil")
        .row("work", "sew", json!({ "move": "sew" }))
        .plays("hero", json!({ "sew": "attack" }))
        .row(
            "recipe_book",
            "furs",
            json!({ "mark": testkit::mark("sign"), "work": "sew", "recipes": [recipe] }),
        )
        .edit("npc", "orc", |orc| {
            orc["script"] = chain(
                json!({ "when_talked_to": { "reach": 2.0 } }),
                json!([{ "open_crafting": opens }]),
            );
        })
}

/// Those who sew [`furs`], where only who has the skill for it sews the cap, which looks as all hats
/// do. A stag shares a way to greet, which it gives what that asks for, and a boar mends itself. A
/// lantern looks as the lamp it is based on does, which would shine without its model.
fn guild() -> Game {
    let icon = "icons/hero.png";
    let greets = chain(
        json!({ "when_talked_to": { "reach": 2.0 } }),
        json!([{ "heal": { "amount": "full", "who": told("player") } }]),
    );
    let mends = chain(
        json!({ "when_started": {} }),
        json!([{ "use_skill": { "skill": path("skill", "mend"), "lent": true } }]),
    );
    let masters = json!([{ "book": path("recipe_book", "furs"), "recipe": "cap" }]);
    furs()
        .equipment_category("hats")
        .edit("categories", "hats", |hats| hats["look"] = json!(path("prop", "plank")))
        .edit("item", "cap", |cap| {
            cap["category"] = json!("hats");
            cap.as_object_mut().expect("fields").remove("look");
        })
        .edit("recipe_book", "furs", |furs| furs["recipes"][0]["mastery"] = json!(true))
        .row(
            "skill",
            "sewing",
            json!({ "name": "Sewing", "icon": icon, "target": "self", "points": [1], "masters": masters }),
        )
        .row(
            "skill",
            "mend",
            json!({ "name": "Mend", "icon": icon, "target": "self", "points": [1] }),
        )
        .prop("lamp", json!([]))
        .edit("prop", "lamp", |lamp| {
            lamp["light"] = json!({ "color": [255, 200, 120], "brightness": 4.0, "radius": 3.0, "height": 2.0 });
        })
        .row("prop", "lantern", json!({ "based_on": path("prop", "lamp") }))
        .routine("greets", json!({ "asks": { "fee": {} }, "script": greets }))
        .edit("npc", "wilds/stag", |stag| {
            stag["routines"] = json!([{ "routine": path("routine", "greets"), "with": { "fee": 1 } }]);
        })
        .edit("npc", "wilds/boar", |boar| boar["script"] = mends)
        .edit("class", "hero", |hero| {
            hero["tree"] = json!([{ "key": "sewing", "skill": path("skill", "sewing"), "at": [0.0, 0.0] }]);
        })
}

/// What the group of a [`den`] holds.
fn herd(editor: &mut Editor) -> Value {
    let fields = support::files(editor).json(&path("group", "herd"));
    fields.expect("the group")["children"].clone()
}

/// The name of the creature at `at`.
fn called(editor: &mut Editor, at: &str) -> Value {
    let fields = support::files(editor).json(&path("npc", at));
    fields.expect("the creature")["name"].clone()
}

/// The steps that stand, by what they are called.
fn steps(editor: &Editor) -> Vec<String> {
    let history = &editor.project.as_ref().expect("a project").history;
    let standing = history.steps()[..history.applied()].iter();
    standing.map(|step| step.label.clone()).collect()
}

/// Names the creature at `at` old, as a step.
fn name(editor: &mut Editor, at: &str) {
    let named = json!(format!("Old {at}"));
    state(
        editor,
        &format!("Name {at}"),
        (&path("npc", at), "name"),
        named,
    );
}

/// Has a field of the thing at a path hold `value`, as a step called `label`.
fn state(editor: &mut Editor, label: &str, (path, field): (&str, &str), value: Value) {
    let files = editor.project.as_ref().expect("a project").files.clone();
    let mut edit = ContentEdit::new(label);
    edit.update_json(&files, &fields_file(path), |fields| {
        fields[field] = value;
        Some(())
    })
    .expect("its fields are there");
    editor.try_apply(edit).expect("it holds it");
}

/// Has what the file at `path` states changed as `change` does.
fn change_file(editor: &mut Editor, path: &str, change: impl FnOnce(&mut Value)) {
    let files = editor.project.as_ref().expect("a project").files.clone();
    let mut edit = ContentEdit::new("Change it");
    edit.update_json(&files, &fields_file(path), |fields| {
        change(fields);
        Some(())
    })
    .expect("its fields are there");
    editor.try_apply(edit).expect("it reads");
}

/// Holds the game in `editor`, and what is told of it, to what opening it anew from where `scratch`
/// holds it comes to.
fn as_opened(editor: &mut Editor, scratch: &tempfile::TempDir, what: &str) {
    support::written(editor);
    let mut opened = support::reopen(scratch);
    let loads = opened.project.as_ref().is_some_and(Project::loads);
    assert!(loads, "{what}: it opens");
    let told = |editor: &mut Editor| (told_wrong(editor), warned(editor));
    assert_eq!(told(editor), told(&mut opened), "{what}");
    let [held, anew] = [&*editor, &opened].map(|editor| {
        let project = editor.project.as_ref().expect("a project");
        project.content.as_ref().expect("a game").as_files_hold()
    });
    assert_eq!(held_otherwise(anew, held), [""; 0], "{what}");
}

/// What is told to be wrong with the game, what it lacks included.
fn told_wrong(editor: &mut Editor) -> Vec<String> {
    let problems = editor::findings::problems(editor);
    problems.iter().map(|finding| finding.sentence()).collect()
}

fn warned(editor: &mut Editor) -> Vec<String> {
    let warnings = editor::findings::warnings(editor);
    warnings.iter().map(|finding| finding.sentence()).collect()
}

/// Whether the game in hand, which every view shows, holds the creature at `path`.
fn holds(editor: &Editor, path: &str) -> bool {
    let content = (editor.project.as_ref()).and_then(|project| project.content.as_ref());
    content.is_some_and(|content| content.by_path::<NpcDef>(path).is_some())
}

/// A game whose area holds a [`pack`] alone.
fn rounds_of(kinds: &[&str], heard: &[u32]) -> (Editor, tempfile::TempDir) {
    let game = camp().edit_scene(support::AREA, |scene| *scene = json!([pack(kinds, heard)]));
    let scratch = tempfile::tempdir().expect("scratch");
    (support::open(game, &scratch), scratch)
}

/// A life of a round of each of `kinds`, whose script hears the end of those `heard`.
fn pack(kinds: &[&str], heard: &[u32]) -> Value {
    let rounds: Vec<Value> = kinds
        .iter()
        .map(|kind| json!({ "who": [{ "what": path("npc", &format!("wilds/{kind}")) }] }))
        .collect();
    let mut nodes = json!({ "rest": { "wait": { "seconds": 1 } } });
    for round in heard {
        nodes[format!("cleared_{round}")] =
            json!({ "when_round_cleared": { "round": round }, "to": { "next": "rest" } });
    }
    json!({
        "type": "life", "name": "pack", "waves": { "rounds": rounds }, "script": script(nodes),
    })
}

/// What can't go for what else the game needs of it is back, with its page, once the game was found
/// not to load without it, and says so in the words of the rule it breaks.
#[test]
fn a_thing_that_must_stay_says_why_in_the_words_of_what_needs_it() {
    let game = camp()
        .shader_on("stone", engine::systems::area::stages::PROP)
        .sfx("creak")
        .row(
            "material",
            "stone",
            json!({ "drawn_by": { "shader": path("shader", "stone") }, "footstep": path("sound", "creak") }),
        )
        .row("floor", "loft", json!({ "made_of": path("material", "stone") }))
        .edit_scene(support::AREA, |scene| {
            scene.as_array_mut().expect("a scene").extend([
                json!({
                    "type": "floor", "floor": path("floor", "loft"), "height": 2.0, "storey": 1,
                    "outline": [[3.0, 3.0], [5.0, 3.0], [5.0, 5.0], [3.0, 5.0]],
                }),
                json!({
                    "type": "thing", "prop": path("prop", "plank"), "storey": 1,
                    "at": { "x": 4.0, "y": 4.0 },
                }),
            ]);
        });
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(game, &scratch);
    let before = bytes_of(&mut editor);

    let loft = path("floor", "loft");
    editor.open_path(&loft);

    let told = support::delete(&mut editor, vec![loft.clone()]).expect("why it stays");

    assert!(told.text.contains("no storey 2 there"), "{}", told.text);
    assert_eq!(front(&editor), Some(loft));
    assert_eq!(bytes_of(&mut editor), before);
}

/// The steps call a thing what its designer reads: what every creature starts from by its kind, a
/// group as its list words it. Neither what is done nor what is taken back is told of.
#[test]
fn an_act_goes_by_the_names_things_go_by_and_is_never_told_of() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(camp(), &scratch);
    let last = |editor: &Editor| {
        let project = editor.project.as_ref().expect("a project");
        let step = project.history.steps().last().expect("a step");
        step.words.clone()
    };
    let mut page = Page::at(&mut editor, "npc", vec![default_file("npc")]);
    page.type_in(&mut editor, "/leash", "5");
    assert_eq!(last(&editor), "Edit leash of Creature default");
    editor.undo();
    editor.redo();

    lists::show_list(&mut editor, lists::list_of_kind("npc").expect("a list"));
    rows::rename(&mut editor, "wilds", "wastes").expect("renamed");
    editor.finish_busy();
    assert_eq!(last(&editor), "Wilds renamed to Wastes");
    rows::duplicate(&mut editor, &path("npc", "orc")).expect("a copy");
    support::settled(&mut editor);
    editor.tell_of_load();
    assert_eq!(editor.messages.newest(), None);
}

/// What names a thing is told of an area's scene as its nodes come, go and move about, and that is
/// what the game opened anew tells of it.
#[test]
fn what_a_scene_names_is_told_as_the_game_opened_anew_tells_it() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(one_of_each(), &scratch);
    let yard = path("area", YARD);
    let at = |pointer: &str| pointer.to_owned();
    type Act = Box<dyn Fn(&mut nodes::SceneTree)>;
    let acts: [(&str, Act); 7] = [
        ("one goes", Box::new(move |tree| tree.remove(&[at("/1")]))),
        (
            "one is doubled",
            Box::new(move |tree| _ = tree.duplicate(&[at("/0")], SceneNode::clone)),
        ),
        (
            "some are grouped",
            Box::new(move |tree| _ = tree.group(&[at("/2"), at("/4")], "Held")),
        ),
        (
            "one is put in the group",
            Box::new(move |tree| {
                let group = held_in(tree);
                _ = tree.move_nodes(&[at("/0")], &group, &nodes::Landing::First);
            }),
        ),
        (
            "one within it goes",
            Box::new(move |tree| {
                let group = held_in(tree);
                tree.remove(&[format!("{group}/children/1")]);
            }),
        ),
        (
            "one moves up",
            Box::new(move |tree| tree.reorder(&[at("/3")], -1)),
        ),
        (
            "the group comes apart",
            Box::new(move |tree| {
                let group = held_in(tree);
                tree.ungroup(&[group]);
            }),
        ),
    ];
    let told_alike = |editor: &mut Editor, what: &str| {
        support::written(editor);
        let held = names_told(support::followed(editor));
        let mut anew = support::reopen(&scratch);
        assert_eq!(held, names_told(support::settled(&mut anew)), "{what}");
    };
    for (what, act) in &acts {
        let changed = nodes::change_scene(&mut editor, &yard, |scene| {
            nodes::restructure(scene, act);
            Some((*what).to_owned())
        });
        assert!(changed, "{what}");
        told_alike(&mut editor, what);
    }
    for _ in &acts {
        editor.undo();
    }
    told_alike(&mut editor, "all of it is taken back");
}

/// Where the scene's one group of nodes is.
fn held_in(tree: &nodes::SceneTree) -> String {
    let mut nodes = tree.nodes().iter();
    let group = nodes.position(|node| matches!(node, SceneNode::Group(_)));
    format!("/{}", group.expect("a group"))
}

/// Every place that names anything, by what it names.
fn names_told(project: &Project) -> Vec<(String, String, String)> {
    let usages = project.usages.content().chain(project.usages.media());
    let told = usages.flat_map(|(named, uses)| {
        uses.iter()
            .map(|usage| (named.to_owned(), usage.file, usage.pointer))
    });
    told.collect()
}
