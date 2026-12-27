use std::collections::BTreeMap;

use editor::app::Editor;
use editor::deletion;
use editor::lists;
use editor::project::watch::FolderChange;
use editor::project::{ContentEdit, RowSelection};
use editor::rows;
use editor::tabs::{EditorPage, page_in_front};
use engine::core::content::{ContentFile, default_file, fields_file};
use engine::systems::area::AreaDef;
use engine::systems::npc::NpcDef;
use engine::systems::probe::EditorSaved;
use serde_json::{Value, json};
use testkit::{Game, chain, path, script, told};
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
    editor.finish_busy();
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

/// A game whose area holds a life of a round of each of `kinds`, whose script hears the end of
/// those `heard`.
fn rounds_of(kinds: &[&str], heard: &[u32]) -> (Editor, tempfile::TempDir) {
    let rounds: Vec<Value> = kinds
        .iter()
        .map(|kind| json!({ "who": [{ "what": path("npc", &format!("wilds/{kind}")) }] }))
        .collect();
    let mut nodes = json!({ "rest": { "wait": { "seconds": 1 } } });
    for round in heard {
        nodes[format!("cleared_{round}")] =
            json!({ "when_round_cleared": { "round": round }, "to": { "next": "rest" } });
    }
    let life = json!({
        "type": "life", "name": "pack", "waves": { "rounds": rounds }, "script": script(nodes),
    });
    let game = camp().edit_scene(support::AREA, |scene| *scene = json!([life]));
    let scratch = tempfile::tempdir().expect("scratch");
    (support::open(game, &scratch), scratch)
}

/// What can't go for what else the game needs of it says so in the words of the rule it breaks.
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

    let told = support::delete(&mut editor, vec![path("floor", "loft")]).expect("why it stays");

    assert!(told.text.contains("no storey 2 there"), "{}", told.text);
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
