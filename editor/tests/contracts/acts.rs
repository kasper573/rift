use std::collections::BTreeMap;

use editor::app::Editor;
use editor::deletion::{self, PlaceLeft};
use editor::lists;
use editor::messages::MessageAction;
use editor::project::watch::FolderChange;
use editor::project::{ContentEdit, FileBytes};
use editor::rows;
use editor::tabs::page_in_front;
use editor::templates;
use engine::core::content::{default_file, fields_file};
use engine::systems::npc::NpcDef;
use engine::systems::probe::EditorSaved;
use serde_json::{Value, json};
use testkit::{Game, path};
use ui::egui::{self, Key, Modifiers};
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
    let quests = templates::starters_default("quest").expect("the starter's");
    let game = camp().file(&default_file("quest"), quests.to_vec());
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
    let typed = window.type_text(&mut editor, "Dire bear");
    assert!(typed.any(|text| text == bear), "its path shows: {typed:?}");
    window.press(&mut editor, Key::Enter, Modifiers::NONE);

    let made = support::files(&mut editor).json(&bear).expect("a file");
    assert_eq!(*made, json!({ "name": "Dire bear" }));
    assert_eq!(front(&editor).as_ref(), Some(&bear));

    let second = rows::new_file(&mut editor, "item", "Rag & bone", None).expect("made");
    assert_eq!(second, path("item", "rag_bone"));
    assert_eq!(
        rows::new_file(&mut editor, "item", "Rag, bone", None),
        Ok(path("item", "rag_bone_2"))
    );
    let quest = rows::new_file(&mut editor, "quest", "Hunt", None).expect("made");
    assert_eq!(quest, "quest/hunt.quest.json", "the first of its kind");
    let typed = format!("deep/den/{}", path("npc", "cub"));
    let cub = rows::new_file(&mut editor, "npc", "Cub", Some(&typed)).expect("made");
    assert_eq!(cub, typed);
    for outside in ["../cub", "/tmp/cub", "wilds/../../cub", "..\\cub", ""] {
        let made = rows::new_file(&mut editor, "npc", "Cub", Some(outside));
        assert!(made.is_err(), "{outside}: {made:?}");
    }
    support::files(&mut editor);

    let stopping = editor::findings::stopping(&mut editor);
    let things: Vec<&str> = stopping.iter().map(|at| at.thing.as_str()).collect();
    let second_bone = path("item", "rag_bone_2");
    assert_eq!(things, [&*cub, &*bear, &*quest, &*second, &*second_bone]);
    let drawn = window.frame(&mut editor, Vec::new());
    assert!(drawn.any(|text| text == "Stops the game: 5"), "{drawn:?}");
    let rag = stopping
        .iter()
        .find(|finding| finding.thing == second)
        .expect("what the item needs");
    for field in ["icon", "category"] {
        assert!(rag.fields.iter().any(|lacks| lacks == field), "{rag:?}");
    }
    window.press(&mut editor, Key::F5, Modifiers::NONE);
    let told = editor.messages.newest().expect("why play doesn't start");
    assert!(
        told.alarming && told.text.contains("needs"),
        "{}",
        told.text
    );
}

#[test]
fn a_thing_renamed_takes_its_file_and_all_that_names_it_along_and_saves_still_know_it() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(camp(), &scratch);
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
    assert_eq!(told.text, "Orc was deleted. It was in 2 places");
    let listed = told.deletion.as_ref().expect("what went").places.iter();
    let listed: usize = listed.map(|place| place.times).sum();
    assert_eq!(
        listed, 2,
        "its page, the line and the places shown count alike"
    );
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
    assert_eq!(
        told.text, "Orc was deleted. It was in 2 places",
        "one asked for while an edit is saved is answered as any other"
    );
    let on_disk = support::written(&mut editor).root.join(&orc);
    assert!(!on_disk.exists(), "{}", on_disk.display());
    editor.undo();
    editor.undo();
    assert_eq!(bytes_of(&mut editor), before);

    support::settled(&mut editor);
    let told = support::delete(&mut editor, vec![plank.clone()]);
    let deletion = told.deletion.expect("what went");
    let left: Vec<(String, PlaceLeft)> = deletion
        .places
        .into_iter()
        .map(|place| (place.file, place.left))
        .collect();
    assert_eq!(
        left,
        [
            (area(), PlaceLeft::TakenOut),
            (area(), PlaceLeft::WentBack),
            (path("item", "cap"), PlaceLeft::Empty),
        ]
    );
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
    let stopping = editor::findings::stopping(&mut editor);
    assert_eq!(stopping.len(), 1, "{stopping:?}");
    assert_eq!(stopping[0].fields, ["look"]);
    editor.undo();
    assert_eq!(bytes_of(&mut editor), before);

    support::settled(&mut editor);
    let wilds = ["wolf", "boar"].map(|name| path("npc", &format!("wilds/{name}")));
    let told = support::delete(&mut editor, wilds.to_vec());
    assert_eq!(told.text, "2 creatures were deleted");
    editor.undo();
    let told = support::delete(&mut editor, vec![path("item", "cap")]);
    assert!(
        told.text.contains("keep it set aside until it comes back"),
        "{}",
        told.text
    );
}

#[test]
fn what_named_a_deleted_thing_can_name_another_instead_where_the_game_takes_it() {
    let scratch = tempfile::tempdir().expect("scratch");
    let (crier, orc) = (path("npc", "crier"), path("npc", "orc"));
    let game = camp()
        .letters("low")
        .npc(
            "crier",
            8.0,
            json!({ "voice": { "letters": testkit::letters("low") } }),
        )
        .edit_scene(support::AREA, |scene| {
            let calls = json!({
                "type": "place",
                "name": "call",
                "does": [{ "when_entered": { "first": true, "do": [
                    { "notify": { "notice": {
                        "text": "Hear ye!",
                        "as": { "speech": { "by": crier } },
                    } } },
                ] } }],
            });
            scene.as_array_mut().expect("a scene").push(calls);
        });
    let mut editor = support::open(game, &scratch);
    let before = bytes_of(&mut editor);

    let told = support::delete(&mut editor, vec![orc.clone()]);
    assert!(told.actions.contains(&MessageAction::UseAnother));
    let steps = editor
        .project
        .as_ref()
        .expect("a project")
        .history
        .applied();
    let (boar, wolf) = (path("npc", "wilds/boar"), path("npc", "wilds/wolf"));
    editor.answer_message(MessageAction::UseAnother);
    let mut window = Window::new(1600.0);
    let asked = window.told(&mut editor).picker;
    let asked = asked.expect("the others to choose from are told as a list to pick in");
    let offered: Vec<&str> = asked.rows.iter().map(|row| row.name.as_str()).collect();
    assert!(
        offered.contains(&"Boar") && !offered.contains(&"Orc"),
        "{offered:?}"
    );
    window.press(&mut editor, Key::Escape, Modifiers::NONE);
    deletion::use_another(&mut editor, &told.deletion.expect("what went"), &boar);
    editor.finish_busy();
    let line = editor.messages.newest().map(|told| told.text.as_str());
    assert_eq!(
        line,
        Some("Orc was deleted. It was in 2 places, and 1 of them names Boar now")
    );
    assert_eq!(support::residents(&mut editor), [boar, wolf]);
    assert!(!support::files(&mut editor).contains(&orc));
    let project = support::settled(&mut editor);
    assert_eq!(
        project.history.applied(),
        steps,
        "one step in the other's place"
    );
    editor.undo();
    assert_eq!(bytes_of(&mut editor), before);

    support::settled(&mut editor);
    let told = support::delete(&mut editor, vec![crier.clone()]);
    let after = bytes_of(&mut editor);
    deletion::use_another(&mut editor, &told.deletion.expect("what went"), &orc);
    editor.finish_busy();
    let refused = editor.messages.newest().expect("the line tells it");
    assert!(
        refused.alarming && refused.text.contains("voice"),
        "a speaker with no voice is refused: {}",
        refused.text
    );
    let now = bytes_of(&mut editor);
    assert!(now == before || now == after, "nothing is half done");
}

#[test]
fn deleting_leaves_a_file_changed_on_disk_since_it_was_read_alone() {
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

    let told = support::delete(&mut editor, vec![path("npc", "orc")]);

    assert!(
        told.alarming && told.text.contains("changed"),
        "{}",
        told.text
    );
    assert_eq!(
        support::files(&mut editor).get(&file),
        Some(FileBytes::from(changed))
    );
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

    assert!(!told.alarming, "{}", told.text);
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
    let needs = editor::findings::needs(&mut editor, &hunt).expect("what it needs");
    assert!(needs.contains("a creature for Defeat"), "{needs}");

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
    let narrow = egui::vec2(560.0, 3000.0);
    let narrow = Page::in_window(&mut editor, "quest", vec![hunt], narrow);
    let said = narrow
        .drawn
        .rect("Creature: needed, the game waits for it")
        .expect("what the goal lacks");
    assert!(said.width() > said.height(), "in lines of words: {said}");

    page.type_in(&mut editor, "/blurb", "Cull them.");
    let left = page.file(&mut editor);
    assert_eq!(left["blurb"], "Cull them.");
    assert_eq!(
        left["goals"][1],
        json!({ "defeat": { "count": 1 } }),
        "the gap stays"
    );
}

/// The line and the steps call a thing what its designer reads: what every creature starts from
/// by its kind, a group as its list words it.
#[test]
fn what_was_done_is_told_in_the_names_things_go_by() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(camp(), &scratch);
    let mut page = Page::at(&mut editor, "npc", vec![default_file("npc")]);
    page.type_in(&mut editor, "/leash", "5");
    editor.undo();
    let undone = editor.messages.newest().map(|told| told.text.as_str());
    assert_eq!(undone, Some("Undone: Edit leash of Creature default"));

    lists::show_list(&mut editor, lists::list_of_kind("npc").expect("a list"));
    rows::rename(&mut editor, "wilds", "wastes").expect("renamed");
    editor.finish_busy();
    let told = editor.messages.newest().map(|told| told.text.clone());
    let told = told.unwrap_or_default();
    assert!(told.starts_with("Wilds is now called Wastes"), "{told}");
}
