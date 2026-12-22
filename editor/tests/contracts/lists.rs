use std::collections::BTreeSet;

use editor::app::Editor;
use editor::lists::{self, EditorSection, LISTS, ListedThings};
use editor::modal::ModalDialog;
use editor::moves;
use editor::project::MovedOutside;
use editor::project::watch::FolderChange;
use editor::rows::{self, UsageDecision};
use editor::tabs::{EditorPage, page_in_front};
use editor::tree::TreeRow;
use editor::views::area::nodes;
use engine::core::content::table_of;
use engine::systems::area::AreaModule;
use engine::systems::npc::NpcDef;
use engine::systems::registry;
use serde_json::json;
use strum::VariantArray;
use testkit::{Game, path, png};
use ui::egui::{self, Key, Modifiers, PointerButton};

use crate::support::{self, Window, area};

/// A game with an orc living in the start, a pew blueprint and the plank prop it places, a note,
/// and an icon kept in a folder of its own.
fn camp() -> Game {
    let pew = json!([
        { "type": "prop", "prop": path("prop", "plank"), "at": { "x": 0.0, "y": 0.0 } }
    ]);
    support::game()
        .npc("orc", 10.0, json!([]))
        .prop("plank", json!({ "type": "box", "width": 1.0, "depth": 1.0 }))
        .blueprint("pew", (1, 1), json!({}), pew)
        .asset("icons/cap.png", png(32, 32))
        .asset("art/badge_card.png", png(256, 180))
        .file("README.md", b"# Camp".to_vec())
        .edit_scene("area", support::AREA, |scene| {
            scene.as_array_mut().expect("a scene").push(
                json!({ "type": "resident", "npc": path("npc", "orc"), "at": { "x": 2.0, "y": 2.0 } }),
            );
        })
}

fn show_kind(editor: &mut Editor, table: &str) {
    lists::show_list(editor, lists::list_of_kind(table).expect("a list"));
}

/// Every thing the open list shows, those in its groups among them.
fn everything(editor: &mut Editor) -> Vec<(String, TreeRow)> {
    let top = lists::listed(editor, "");
    let groups: Vec<String> = top
        .iter()
        .filter(|(_, row)| row.folder)
        .map(|(path, _)| path.clone())
        .collect();
    let inside: Vec<_> = groups
        .iter()
        .flat_map(|group| lists::listed(editor, group))
        .collect();
    let loose = top.into_iter().filter(|(_, row)| !row.folder);
    loose.chain(inside).collect()
}

fn names(rows: &[(String, TreeRow)]) -> Vec<&str> {
    rows.iter().map(|(_, row)| row.name.as_str()).collect()
}

#[test]
fn every_kind_of_a_game_stands_in_exactly_one_list_and_every_section_has_lists() {
    for kind in registry().file_types() {
        let holding: Vec<&str> = LISTS
            .iter()
            .filter(|list| list.kinds().contains(&kind.table))
            .map(|list| list.title)
            .collect();
        assert_eq!(holding.len(), 1, "{} stands in {holding:?}", kind.table);
    }
    let titles: BTreeSet<&str> = LISTS.iter().map(|list| list.title).collect();
    assert_eq!(titles.len(), LISTS.len(), "no two lists go by one title");
    for section in EditorSection::VARIANTS {
        assert!(section.lists().next().is_some(), "{section:?}");
    }

    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(camp(), &scratch);
    let index = support::files(&mut editor).index();
    let content = index.content.values().flatten();
    for path in content.chain(&index.media).chain(&index.notes) {
        let page = table_of(path)
            .and_then(lists::list_of_kind)
            .is_some_and(|list| list.holds == ListedThings::Pages);
        let holding = LISTS.iter().filter(|list| list.holds(&index, path)).count();
        assert_eq!(holding, usize::from(!page), "{path}");
    }
}

#[test]
fn a_list_names_things_as_players_read_them_in_a_group_a_folder_once_they_lie_in_several() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = camp().npc("goblin", 8.0, json!([]));
    let mut editor = support::open(game, &scratch);
    show_kind(&mut editor, "npc");

    let shown = lists::listed(&mut editor, "");
    let read = |editor: &Editor, path: &str| {
        let npc = editor.read::<NpcDef>(path).expect("a project");
        npc.expect("an npc").name.clone()
    };
    let (orc, goblin) = (path("npc", "orc"), path("npc", "goblin"));
    let expected = [read(&editor, &goblin), read(&editor, &orc)];
    assert_eq!(names(&shown), expected, "one folder needs no groups");
    assert!(shown.iter().all(|(_, row)| !row.folder));

    let camps = rows::new_folder(&mut editor, "").expect("a folder");
    rows::move_into(&mut editor, std::slice::from_ref(&orc), &camps).expect("moved");
    support::settled(&mut editor);
    let shown = lists::listed(&mut editor, "");
    let (_, group) = shown
        .iter()
        .find(|(path, _)| *path == camps)
        .expect("a group for the folder");
    assert!(group.folder);
    assert_eq!(group.detail, "1");
    assert_eq!(
        names(&lists::listed(&mut editor, &camps)),
        [expected[1].as_str()]
    );
    assert_eq!(everything(&mut editor).len(), 2);
}

#[test]
fn the_filter_finds_by_name_and_by_file_and_not_used_leaves_only_what_nothing_leads_to() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(
        camp()
            .npc("goblin", 8.0, json!([]))
            .edit("npc", "goblin", |npc| {
                npc["name"] = json!("Snarl");
            }),
        &scratch,
    );
    show_kind(&mut editor, "npc");

    for (typed, found) in [("snar", 1), ("GOBLIN", 1), ("", 2), ("no such", 0)] {
        editor.lists.filter = typed.to_owned();
        assert_eq!(everything(&mut editor).len(), found, "{typed}");
    }
    let mut window = Window::new(1600.0);
    editor.lists.filter = "barel".to_owned();
    let drawn = window.frame(&mut editor, Vec::new());
    assert!(drawn.any(|text| text == "Nothing here is called 'barel'."));
    window.click(&mut editor, "Search everything for it →");
    assert_eq!(editor.search.text, "barel");

    editor.lists.filter.clear();
    window.press(&mut editor, Key::Escape, Modifiers::NONE);
    window.click(&mut editor, "Not used");
    assert_eq!(names(&everything(&mut editor)), ["Snarl"]);

    show_kind(&mut editor, "quest");
    let drawn = window.frame(&mut editor, Vec::new());
    assert!(drawn.any(|text| text.starts_with("No quests yet. A quest asks")));
}

#[test]
fn a_missing_fixture_shows_where_it_belongs_and_making_it_writes_its_default() {
    let mut tables: Vec<&str> = registry().fixture_paths().filter_map(table_of).collect();
    tables.dedup();
    let fixtures: Vec<String> = tables
        .into_iter()
        .map(|table| {
            registry()
                .fixture_paths()
                .find(|path| table_of(path) == Some(table))
                .expect("a fixture")
                .to_owned()
        })
        .collect();
    let game = camp();
    let gone: Vec<String> = game
        .folder()
        .files
        .keys()
        .filter(|file| {
            fixtures
                .iter()
                .any(|fixture| *file == fixture || file.starts_with(&format!("{fixture}/")))
        })
        .cloned()
        .collect();
    let scratch = tempfile::tempdir().expect("scratch");
    let folder = scratch.path().join("game");
    game.write_to(&folder);
    for file in gone {
        std::fs::remove_file(folder.join(file)).expect("removed");
    }
    let mut editor = support::reopen(&scratch);

    for fixture in &fixtures {
        let Some(list) = table_of(fixture).and_then(lists::list_of_kind) else {
            panic!("{fixture} stands in no list");
        };
        if list.holds == ListedThings::Pages {
            continue;
        }
        lists::show_list(&mut editor, list);
        let (_, row) = everything(&mut editor)
            .into_iter()
            .find(|(path, _)| path == fixture)
            .expect("a placeholder where the fixture belongs");
        assert!(row.dim, "{fixture}");
        assert!(row.problem.is_some(), "{fixture}");
    }
    for fixture in &fixtures {
        rows::make_fixture(&mut editor, fixture).expect("made");
    }
    editor.finish_busy();
    let project = editor.project.as_mut().expect("a project");
    project.settle();
    for fixture in &fixtures {
        assert!(project.files.index().is_content(fixture), "{fixture}");
    }
    let report = project
        .report
        .as_ref()
        .expect("a new file is still to be filled in");
    let rules: BTreeSet<&str> = report
        .errors
        .iter()
        .map(|error| error.problem.rule)
        .collect();
    assert_eq!(rules, BTreeSet::from(["needed"]), "{report}");
}

#[test]
fn new_makes_the_type_at_once_numbered_past_a_taken_name_with_its_name_up_for_typing_and_named_in_its_step()
 {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(camp(), &scratch);

    lists::new_file(&mut editor, "icons", "npc");
    lists::new_file(&mut editor, "icons", "npc");

    let made = "icons/npc (1).npc.json";
    assert!(support::files(&mut editor).contains("icons/npc.npc.json"));
    assert!(support::files(&mut editor).contains(made));
    assert_eq!(lists::renaming(&editor), Some(made));
    rows::rename(&mut editor, made, "frost_wolf").expect("named");
    let wolf = "icons/frost_wolf.npc.json";
    let named = support::files(&mut editor).json(wolf).expect("an npc");
    assert_eq!(*named, json!({ "name": "Frost wolf" }));
    editor.undo();
    assert!(!support::files(&mut editor).contains(wolf));
    assert!(!support::files(&mut editor).contains(made));
    assert!(support::files(&mut editor).contains("icons/npc.npc.json"));

    lists::new_file(&mut editor, "icons", "skill");
    rows::rename(&mut editor, "icons/skill.skill.json", "lunge").expect("named");
    let files = support::files(&mut editor);
    assert!(files.contains("icons/lunge.skill.json"));
    assert!(files.contains("icons/lunge_used.script.json"));
    assert!(!files.contains("icons/skill_used.script.json"));
}

#[test]
fn a_name_taken_by_a_thing_of_the_same_kind_stays_in_its_box_to_be_put_right() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(camp(), &scratch);
    lists::new_file(&mut editor, "icons", "npc");
    rows::rename(&mut editor, "icons/npc.npc.json", "cap").expect("an npc beside cap.png");
    editor.finish_busy();
    lists::new_file(&mut editor, "icons", "npc");
    let mut window = Window::new(1600.0);
    window.frame(&mut editor, Vec::new());

    window.press(&mut editor, Key::A, Modifiers::COMMAND);
    window.type_text(&mut editor, "cap");
    window.press(&mut editor, Key::Enter, Modifiers::NONE);

    let files = support::files(&mut editor);
    assert!(files.contains("icons/cap.npc.json"));
    assert!(
        files.contains("icons/npc.npc.json"),
        "the second npc keeps its name"
    );
    assert_eq!(lists::renaming(&editor), Some("icons/npc.npc.json"));
    assert!(
        window
            .frame(&mut editor, Vec::new())
            .any(|text| text == "cap")
    );
}

#[test]
fn pasting_a_folder_copies_all_it_holds_beside_it_under_a_free_name() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(camp(), &scratch);

    let copies = rows::copy_into(&mut editor, &["icons".to_owned()], "", "Paste".to_owned())
        .expect("pasted");

    assert_eq!(copies, ["icons (1)"]);
    assert!(support::files(&mut editor).contains("icons (1)/cap.png"));
    assert!(support::files(&mut editor).contains("icons/cap.png"));
}

#[test]
fn moving_or_renaming_a_file_rewrites_what_names_it_in_one_undo_step() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(camp(), &scratch);
    let orc = path("npc", "orc");

    rows::move_into(&mut editor, std::slice::from_ref(&orc), "icons").expect("moved");

    assert_eq!(support::residents(&mut editor), [format!("icons/{orc}")]);
    support::settled(&mut editor);
    editor.undo();
    assert_eq!(support::residents(&mut editor), std::slice::from_ref(&orc));
    assert!(support::files(&mut editor).contains(&orc));

    rows::rename(&mut editor, &path("prop", "plank"), "board").expect("renamed");
    support::settled(&mut editor);
    let reader = editor.reader().expect("a reader");
    let props: Vec<Option<&str>> =
        nodes::modules(&support::scene(&editor, &path("blueprint", "pew")))
            .iter()
            .filter_map(|module| match module.module() {
                AreaModule::Prop(prop) => Some(reader.path_of(prop.prop)),
                _ => None,
            })
            .collect();
    assert_eq!(
        props,
        [Some(path("prop", "board").as_str())],
        "renaming a prop rewrites the blueprint scenes that name it"
    );
}

#[test]
fn deleting_a_file_can_point_what_named_it_at_another_in_one_step_where_the_game_takes_it() {
    let scratch = tempfile::tempdir().expect("scratch");
    let crier = path("npc", "crier");
    let game = camp()
        .npc("goblin", 8.0, json!([]))
        .babble("crier")
        .npc(
            "crier",
            8.0,
            json!([{ "type": "voice", "babble": path("babble", "crier") }]),
        )
        .row(
            "notification",
            "call",
            json!({ "kind": { "type": "speech", "speaker": crier }, "text": ["Hear ye!"] }),
        );
    let mut editor = support::open(game, &scratch);
    let (orc, goblin) = (path("npc", "orc"), path("npc", "goblin"));
    let repointed = |editor: &mut Editor, gone: &str, to: &str| {
        rows::delete_dialog(editor, vec![gone.to_owned()]);
        let Some(ModalDialog::Delete(mut dialog)) = editor.dialogs.pop() else {
            panic!("a delete dialog");
        };
        for group in &mut dialog.groups {
            group.decision = UsageDecision::Repoint(to.to_owned());
        }
        support::delete(editor, dialog)
    };

    let refused = repointed(&mut editor, &crier, &orc);
    assert!(
        refused
            .as_ref()
            .is_err_and(|reason| reason.contains("voice")),
        "a speaker with no voice is refused: {refused:?}"
    );
    assert!(support::files(&mut editor).contains(&crier));
    assert!(editor.project.as_ref().expect("a project").loads());

    repointed(&mut editor, &orc, &goblin).expect("deleted");
    assert!(!support::files(&mut editor).contains(&orc));
    assert_eq!(support::residents(&mut editor), [goblin]);
    support::settled(&mut editor);
}

#[test]
fn deleting_files_removes_exactly_the_entries_that_named_them_wherever_they_sit() {
    let scratch = tempfile::tempdir().expect("scratch");
    let names: Vec<String> = (0..12).map(|n| format!("villager_{n}")).collect();
    let game = names.iter().fold(camp(), |game, name| {
        game.npc(name, 5.0, json!([])).edit_scene("area", support::AREA, |scene| {
            scene.as_array_mut().expect("a scene").push(
                json!({ "type": "resident", "npc": path("npc", name), "at": { "x": 3.0, "y": 3.0 } }),
            );
        })
    });
    let mut editor = support::open(game, &scratch);
    let before = support::residents(&mut editor);
    // Entries past the ninth are where ordering them by text and by number part ways.
    let gone = [path("npc", "villager_7"), path("npc", "villager_8")];

    rows::delete_dialog(&mut editor, gone.to_vec());
    let Some(ModalDialog::Delete(mut dialog)) = editor.dialogs.pop() else {
        panic!("a delete dialog");
    };
    for group in &mut dialog.groups {
        group.decision = UsageDecision::Remove;
    }
    support::delete(&mut editor, dialog).expect("deleted");

    let kept: Vec<String> = before
        .into_iter()
        .filter(|named| !gone.contains(named))
        .collect();
    assert_eq!(support::residents(&mut editor), kept);
    support::settled(&mut editor);
}

#[test]
fn deleting_refuses_to_take_entries_from_a_file_changed_on_disk_since_it_was_read() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = camp().npc("villager", 5.0, json!([])).edit_scene("area", support::AREA, |scene| {
        scene.as_array_mut().expect("a scene").push(
            json!({ "type": "resident", "npc": path("npc", "villager"), "at": { "x": 3.0, "y": 3.0 } }),
        );
    });
    let mut editor = support::open(game, &scratch);
    let root = editor.project.as_ref().expect("a project").root.clone();
    let scene_file = format!("{}/scene.json", area());
    let mut scene: serde_json::Value =
        serde_json::from_slice(&std::fs::read(root.join(&scene_file)).expect("the scene"))
            .expect("a scene");
    scene.as_array_mut().expect("a scene").insert(
        0,
        json!({ "type": "resident", "npc": path("npc", "ghost"), "at": { "x": 1.0, "y": 1.0 } }),
    );
    let changed = serde_json::to_vec_pretty(&scene).expect("written");
    std::fs::write(root.join(&scene_file), &changed).expect("changed by hand");
    let project = editor.project.as_mut().expect("a project");
    project.outside_changes(FolderChange::Files(vec![scene_file.clone()]));
    assert!(!project.loads());

    rows::delete_dialog(&mut editor, vec![path("npc", "villager")]);
    let Some(ModalDialog::Delete(mut dialog)) = editor.dialogs.pop() else {
        panic!("a delete dialog");
    };
    for group in &mut dialog.groups {
        group.decision = UsageDecision::Remove;
    }
    let refused = support::delete(&mut editor, dialog);

    assert!(
        refused
            .as_ref()
            .is_err_and(|reason| reason.contains("changed")),
        "{refused:?}"
    );
    let files = support::files(&mut editor);
    assert_eq!(
        files.text(&scene_file).as_deref(),
        std::str::from_utf8(&changed).ok()
    );
}

#[test]
fn a_file_moved_on_disk_breaks_what_names_it_until_it_is_pointed_there_in_one_step() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(camp(), &scratch);
    let root = editor.project.as_ref().expect("a project").root.clone();
    let orc = path("npc", "orc");
    let moved = format!("icons/{orc}");
    std::fs::rename(root.join(&orc), root.join(&moved)).expect("moved by hand");

    let project = editor.project.as_mut().expect("a project");
    project.outside_changes(FolderChange::Files(vec![orc.clone(), moved.clone()]));

    assert!(!project.loads());
    assert!(
        !project.broken_on_disk(),
        "a move alone leaves the editor open"
    );
    assert_eq!(
        project.moved_outside,
        [MovedOutside {
            from: orc.clone(),
            to: moved.clone(),
            references: 1
        }]
    );
    lists::show_list(&mut editor, lists::list_of_kind("area").expect("a list"));
    let shown = lists::listed(&mut editor, "");
    let (_, start) = shown
        .iter()
        .find(|(path, _)| *path == area())
        .expect("the start");
    assert!(
        start.problem.is_some(),
        "what names the moved file shows it"
    );

    let found = editor
        .project
        .as_ref()
        .expect("a project")
        .moved_outside
        .clone();
    assert_eq!(moves::repoint(&mut editor, &found), Ok(()));
    let fields = support::files(&mut editor).json(&moved).expect("the orc");
    assert_eq!(fields["id"], json!(orc), "saves know it as they did");
    assert_eq!(support::residents(&mut editor), [moved]);
    assert!(support::settled(&mut editor).moved_outside.is_empty());
    editor.undo();
    let scene = support::files(&mut editor)
        .text(&format!("{}/scene.json", area()))
        .expect("the scene");
    assert!(
        scene.contains(&format!("\"{orc}\"")),
        "undo names the moved file where it was again: {scene}"
    );
}

#[test]
fn a_folder_moved_on_disk_is_followed_file_by_file_and_said_to_be_a_folder() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(
        camp().item("cap", json!({ "kind": { "type": "resource" } })),
        &scratch,
    );
    let root = editor.project.as_ref().expect("a project").root.clone();
    std::fs::create_dir_all(root.join("kit")).expect("a folder");
    std::fs::rename(root.join("icons"), root.join("kit/icons")).expect("moved by hand");

    let project = editor.project.as_mut().expect("a project");
    project.outside_changes(FolderChange::Files(vec![
        "icons".to_owned(),
        "kit".to_owned(),
    ]));

    assert!(project.files.contains("kit/icons/cap.png"));
    assert!(!project.files.contains("icons/cap.png"));
    assert!(!project.broken_on_disk());
    let moved = project.moved_outside.clone();
    assert!(
        moved
            .iter()
            .any(|step| step.from == "icons/cap.png" && step.to == "kit/icons/cap.png")
    );
    let summary = moves::moved_outside_summary(&moved, &project.files.index());
    assert!(
        summary.starts_with("A folder moved on disk, icons to kit/icons"),
        "{summary}"
    );
    moves::repoint(&mut editor, &moved).expect("pointed");
    support::files(&mut editor);
    assert!(editor.project.as_ref().expect("a project").loads());
}

#[test]
fn a_click_on_a_group_folds_it_and_another_unfolds_it() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(camp().npc("goblin", 8.0, json!([])), &scratch);
    let mut window = Window::new(1600.0);
    show_kind(&mut editor, "npc");
    let orc = path("npc", "orc");
    let named = everything(&mut editor);
    let name = &named
        .iter()
        .find(|(id, _)| *id == orc)
        .expect("the orc")
        .1
        .name;
    let camps = rows::new_folder(&mut editor, "").expect("a folder");
    rows::move_into(&mut editor, std::slice::from_ref(&orc), &camps).expect("moved");
    support::settled(&mut editor);
    let groups = lists::listed(&mut editor, "");
    let group = &groups
        .iter()
        .find(|(id, _)| *id == camps)
        .expect("a group")
        .1
        .name;
    let shows_orc = |drawn: &support::Drawn| drawn.seen(name).is_some();
    assert!(shows_orc(&window.frame(&mut editor, Vec::new())));

    assert!(!shows_orc(&window.click(&mut editor, group)));
    assert!(shows_orc(&window.click(&mut editor, group)));
}

#[test]
fn the_keys_of_a_list_make_copy_and_move_what_is_marked_and_table_shows_it_side_by_side() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(camp(), &scratch);
    let mut window = Window::new(1600.0);
    show_kind(&mut editor, "npc");
    let orc = everything(&mut editor)[0].1.name.clone();
    let count = |editor: &mut Editor| support::files(editor).paths_of("npc").len();

    window.click(&mut editor, &orc);
    window.press(&mut editor, Key::D, Modifiers::COMMAND);
    assert_eq!(count(&mut editor), 2, "Ctrl D duplicates");
    window.press(&mut editor, Key::N, Modifiers::COMMAND);
    assert_eq!(
        count(&mut editor),
        3,
        "Ctrl N makes one of the open list's kind"
    );
    window.press(&mut editor, Key::Escape, Modifiers::NONE);

    window.click(&mut editor, &orc);
    window.press(&mut editor, Key::Delete, Modifiers::NONE);
    assert!(matches!(editor.dialogs.pop(), Some(ModalDialog::Delete(_))));

    window.click(&mut editor, "Table");
    assert_eq!(
        page_in_front(&editor),
        Some(EditorPage::Spreadsheet {
            table: "npc".to_owned()
        })
    );
}

#[test]
fn the_keys_walk_the_window_to_the_list_and_open_a_thing_from_it() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(camp(), &scratch);
    let mut window = Window::new(1600.0);
    show_kind(&mut editor, "npc");
    window.frame(&mut editor, Vec::new());

    for _ in ["the top bar", "the rail", "the list"] {
        window.press(&mut editor, Key::F10, Modifiers::NONE);
    }
    window.press(&mut editor, Key::ArrowDown, Modifiers::NONE);
    window.press(&mut editor, Key::Enter, Modifiers::NONE);

    let shown = page_in_front(&editor).and_then(|page| page.file());
    assert_eq!(shown, Some(path("npc", "orc")));

    for _ in [
        "the page",
        "its preview",
        "the top bar",
        "the rail",
        "the list",
    ] {
        window.press(&mut editor, Key::F10, Modifiers::NONE);
    }
    window.press(&mut editor, Key::F10, Modifiers::SHIFT);
    for _ in ["Open in a new tab", "Rename"] {
        window.press(&mut editor, Key::ArrowDown, Modifiers::NONE);
    }
    window.press(&mut editor, Key::Enter, Modifiers::NONE);
    assert_eq!(
        lists::renaming(&editor),
        Some(path("npc", "orc").as_str()),
        "the arrows walk the menu of what is marked, and stay in it"
    );
}

#[test]
fn a_section_opens_the_list_last_open_in_it_and_a_press_on_the_lit_one_folds_the_panel_away() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(camp(), &scratch);
    let mut window = Window::new(1600.0);
    let filters = |drawn: &support::Drawn| drawn.any(|text| text == "Filter…");

    window.click(&mut editor, "Abilities");
    show_kind(&mut editor, "class");
    window.click(&mut editor, "Story");
    assert_eq!(lists::open_list(&editor).title, "Quests");
    let drawn = window.click(&mut editor, "Abilities");
    assert_eq!(lists::open_list(&editor).title, "Classes");
    assert!(filters(&drawn));

    assert!(!filters(&window.click(&mut editor, "Abilities")));
    assert!(filters(&window.click(&mut editor, "Abilities")));
}

#[test]
fn in_a_narrow_window_the_list_stands_over_the_page_until_a_thing_is_picked() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(camp(), &scratch);
    let mut window = Window::new(1000.0);
    let filters = |drawn: &support::Drawn| drawn.any(|text| text == "Filter…");
    assert!(!filters(&window.frame(&mut editor, Vec::new())));

    assert!(filters(&window.click(&mut editor, "Creatures")));
    let orc = everything(&mut editor)[0].1.name.clone();
    let drawn = window.click(&mut editor, &orc);

    assert!(!filters(&drawn));
    assert_eq!(
        page_in_front(&editor).and_then(|page| page.file()),
        Some(path("npc", "orc"))
    );
}

#[test]
fn an_areas_things_stand_where_the_list_does_while_its_page_is_in_front() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(camp(), &scratch);
    let mut window = Window::new(1600.0);

    editor.open_path(&area());
    window.frame(&mut editor, Vec::new());
    assert!(editor.lists.shows_scene());
    assert_eq!(editor.lists.section(), EditorSection::World);

    window.click(&mut editor, "World");
    assert!(!editor.lists.shows_scene(), "World brings the lists back");
    assert_eq!(lists::open_list(&editor).title, "Areas");

    lists::show_scene(&mut editor);
    assert!(editor.lists.shows_scene());
    editor.open_path(&path("npc", "orc"));
    assert!(!editor.lists.shows_scene(), "another page has no scene");
    editor.go_back();
    assert!(editor.lists.shows_scene());
}

#[test]
fn a_new_things_name_box_is_scrolled_into_view_and_so_is_where_its_name_sorts_it() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = (0..60).fold(camp(), |game, n| {
        game.npc(&format!("m{n:02}"), 5.0, json!([]))
    });
    let mut editor = support::open(game, &scratch);
    let mut window = Window::new(1600.0);
    show_kind(&mut editor, "npc");
    window.frame(&mut editor, Vec::new());

    for (typed, name) in [("zebra", "Zebra"), ("aardvark", "Aardvark")] {
        window.press(&mut editor, Key::N, Modifiers::COMMAND);
        window.press(&mut editor, Key::A, Modifiers::COMMAND);
        let box_drawn = window.type_text(&mut editor, typed);
        assert!(box_drawn.seen(typed).is_some(), "{typed}: {box_drawn:?}");
        window.press(&mut editor, Key::Enter, Modifiers::NONE);
        support::settled(&mut editor);
        let drawn = (0..10)
            .map(|_| window.frame(&mut editor, Vec::new()))
            .last()
            .expect("a frame");
        assert!(drawn.seen(name).is_some(), "{name}: {drawn:?}");
    }
}

#[test]
fn a_list_narrowed_shows_its_first_rows_however_far_down_it_was_scrolled() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = (0..60).fold(camp(), |game, n| {
        game.npc(&format!("m{n:02}"), 5.0, json!([]))
    });
    let mut editor = support::open(game, &scratch);
    let mut window = Window::new(1600.0);
    show_kind(&mut editor, "npc");
    let first = everything(&mut editor)[0].1.name.clone();
    let over = window.frame(&mut editor, Vec::new()).leftmost(&first);
    for _ in 0..10 {
        let wheel = egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -400.0),
            modifiers: Modifiers::NONE,
            phase: egui::TouchPhase::Move,
        };
        window.frame(&mut editor, vec![egui::Event::PointerMoved(over), wheel]);
    }

    editor.lists.filter = "orc".to_owned();
    let drawn = (0..10)
        .map(|_| window.frame(&mut editor, Vec::new()))
        .last()
        .expect("a frame");

    let found = everything(&mut editor)[0].1.name.clone();
    assert!(drawn.seen(&found).is_some(), "{found}: {drawn:?}");
}

#[test]
fn the_menu_of_a_thing_and_of_the_space_below_the_rows_open_on_a_right_click() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(camp(), &scratch);
    let mut window = Window::new(1600.0);
    show_kind(&mut editor, "npc");
    let orc = everything(&mut editor)[0].1.name.clone();

    let menu = window.click_with(&mut editor, &orc, PointerButton::Secondary);
    for entry in [
        "Open in a new tab",
        "Rename",
        "Move to a group…",
        "Show file",
        "Delete…",
    ] {
        assert!(menu.any(|text| text == entry), "{entry}: {menu:?}");
    }
    window.press(&mut editor, Key::Escape, Modifiers::NONE);

    let below = window.frame(&mut editor, Vec::new()).leftmost(&orc) + egui::vec2(0.0, 200.0);
    let menu = window.click_at(&mut editor, below, PointerButton::Secondary);
    assert!(menu.any(|text| text == "New group"), "{menu:?}");
}
