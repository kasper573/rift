use std::collections::BTreeSet;

use editor::app::Editor;
use editor::lists::{self, EditorSection, LISTS, ListedThings};
use editor::moves;
use editor::project::watch::FolderChange;
use editor::project::{ContentEdit, EditViewpoint, MovedOutside};
use editor::rows;
use editor::tabs::{EditorPage, page_in_front};
use editor::thing_menu::ThingAction;
use editor::tree::TreeRow;
use editor::views::area::nodes;
use engine::core::content::{FileShape, SETTINGS, default_file, fields_file, table_of};
use engine::systems::area::AreaModule;
use engine::systems::npc::NpcDef;
use engine::systems::registry;
use serde_json::json;
use strum::VariantArray;
use testkit::{Game, box_footprint, path, png};
use ui::egui::{self, Key, Modifiers, PointerButton};

use crate::support::{self, Window, area};

/// A game with an orc living in the start, a pew saved for reuse and the plank prop in it, a note,
/// and an icon kept in a folder of its own.
fn camp() -> Game {
    let pew = json!([
        { "type": "thing", "prop": path("prop", "plank"), "at": { "x": 0.0, "y": 0.0 } }
    ]);
    support::game()
        .npc("orc", 10.0, json!({}))
        .prop("plank", box_footprint(1.0, 1.0))
        .group("pew", pew)
        .asset("icons/cap.png", png(32, 32))
        .asset("art/badge_card.png", png(256, 180))
        .file("README.md", b"# Camp".to_vec())
        .edit_scene(support::AREA, |scene| {
            scene.as_array_mut().expect("a scene").push(
                json!({ "type": "life", "who": [{ "what": path("npc", "orc") }], "at": { "x": 2.0, "y": 2.0 } }),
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

/// Where the list panel of a wide window is over, from the left.
const LIST_ENDS: f32 = 340.0;

fn names(rows: &[(String, TreeRow)]) -> Vec<&str> {
    rows.iter().map(|(_, row)| row.name.as_str()).collect()
}

#[test]
fn every_kind_of_a_game_stands_in_exactly_one_list_and_every_section_has_lists() {
    for kind in registry().file_types() {
        let table = match registry().shape_of(kind.table) {
            Some(FileShape::RowOf(lists)) => lists,
            _ => kind.table,
        };
        let holding: Vec<&str> = LISTS
            .iter()
            .filter(|list| list.kinds().contains(&table))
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
    let defaults = index.defaults.iter();
    for path in content
        .chain(&index.media)
        .chain(&index.notes)
        .chain(defaults)
    {
        let page = table_of(path)
            .and_then(lists::list_of_kind)
            .is_some_and(|list| matches!(list.holds, ListedThings::Page(_)));
        let holding = LISTS.iter().filter(|list| list.holds(&index, path)).count();
        let settings = registry().default_of(path) == Some(SETTINGS);
        assert_eq!(holding, usize::from(!page && !settings), "{path}");
    }
    for made in [
        None,
        Some("letters/deep/a.wav"),
        Some("letters/deep/notes.md"),
    ] {
        if let Some(made) = made {
            let mut edit = ContentEdit::new("A file");
            edit.write(made, b"held".as_slice().into());
            let project = editor.project.as_mut().expect("a project");
            let _ = project.apply(edit, EditViewpoint::default());
        }
        let index = support::files(&mut editor).index();
        for list in LISTS.iter() {
            let held = (index.children.values().flatten())
                .filter(|path| list.holds(&index, path))
                .count();
            let counted = !matches!(
                list.holds,
                ListedThings::Page(_) | ListedThings::Rules | ListedThings::Defaults
            );
            if counted {
                assert_eq!(list.count(&index), held, "{} with {made:?}", list.title);
            }
        }
    }

    let defaults = LISTS
        .iter()
        .find(|list| list.holds == ListedThings::Defaults);
    lists::show_list(&mut editor, defaults.expect("a list of them"));
    let shown = everything(&mut editor);
    let creatures = shown.iter().find(|(path, _)| *path == default_file("npc"));
    assert_eq!(
        creatures.expect("a row").1.detail,
        "1",
        "one starts from it"
    );
    let defaults = |editor: &mut Editor| -> BTreeSet<String> {
        let index = support::files(editor).index();
        let of_things = index.defaults.iter().filter(|path| {
            let kind = registry().default_of(path).and_then(lists::list_of_kind);
            kind.is_some_and(|list| !matches!(list.holds, ListedThings::Page(_)))
        });
        of_things.cloned().collect()
    };
    let there = defaults(&mut editor);
    let listed: BTreeSet<String> = shown.iter().map(|(path, _)| path.clone()).collect();
    assert_eq!(listed, there);
    let mut window = Window::new(1600.0);
    window.frame(&mut editor, Vec::new());
    for _ in ["the top bar", "the menu", "the list"] {
        window.press(&mut editor, Key::F10, Modifiers::NONE);
    }
    window.press(&mut editor, Key::ArrowDown, Modifiers::NONE);
    for (key, held) in [
        (Key::Delete, Modifiers::NONE),
        (Key::D, Modifiers::COMMAND),
        (Key::N, Modifiers::COMMAND),
    ] {
        window.press(&mut editor, key, held);
    }
    assert!(editor.naming.is_none());
    assert_eq!(defaults(&mut editor), there);
}

#[test]
fn a_list_names_things_as_players_read_them_in_a_group_a_folder_once_they_lie_in_several() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = camp().npc("goblin", 8.0, json!({}));
    let mut editor = support::open(game, &scratch);
    show_kind(&mut editor, "npc");

    let shown = lists::listed(&mut editor, "");
    let read = |editor: &Editor, path: &str| {
        let npc = editor.read::<NpcDef>(path).expect("a project");
        npc.expect("an npc").name.to_string()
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

    let orc = format!("{camps}/{orc}");
    for (thing, folder) in [(orc, "moor/npc"), (goblin, "fen/creatures")] {
        rows::move_into(&mut editor, &[thing], folder).expect("moved");
        support::settled(&mut editor);
    }
    let shown = lists::listed(&mut editor, "");
    assert_eq!(
        names(&shown),
        ["Fen / creatures", "Moor / creatures"],
        "groups of one name say which each is"
    );
}

/// A prop holds no name, so its file says what it is called.
#[test]
fn a_thing_without_a_name_goes_by_its_file_in_words_and_its_file_by_what_it_is_called() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = camp().prop("log-large", box_footprint(1.0, 1.0));
    let mut editor = support::open(game, &scratch);
    let log = path("prop", "log-large");
    assert_eq!(editor.name_of(&log), "Log large");
    let kept = rows::rename(&mut editor, &log, "Log large").expect("the same");
    assert_eq!(kept, log, "a name left as it is renames nothing");

    let named = rows::rename(&mut editor, &log, "Smith's old-log").expect("renamed");
    support::settled(&mut editor);
    assert_eq!(editor.name_of(&named), "Smiths old log");

    let refused = rows::rename(&mut editor, &named, "Bål").expect_err("no file says it");
    assert!(refused.contains('å'), "{refused}");
    assert_eq!(editor.name_of(&named), "Smiths old log");
}

#[test]
fn the_filter_finds_by_name_alone_and_not_used_leaves_only_what_nothing_leads_to() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(
        camp()
            .npc("goblin", 8.0, json!({}))
            .edit("npc", "goblin", |npc| {
                npc["name"] = json!("Snarl");
            }),
        &scratch,
    );
    show_kind(&mut editor, "npc");

    for (typed, found) in [("snar", 1), ("GOBLIN", 0), ("", 2), ("no such", 0)] {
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
    window.click(&mut editor, "Not used ×");

    window.click(&mut editor, "Has problems");
    let drawn = window.frame(&mut editor, Vec::new());
    assert!(drawn.any(|text| text == "Nothing here has problems."));
    let goblin = path("npc", "goblin");
    let taken = |editor: &mut Editor, name: Option<&str>| {
        let files = support::files(editor).clone();
        let mut edit = ContentEdit::new("Name");
        edit.update_json(&files, &fields_file(&goblin), |fields| {
            let fields = fields.as_object_mut()?;
            match name {
                Some(name) => fields.insert("name".to_owned(), json!(name)),
                None => fields.shift_remove("name"),
            };
            Some(())
        })
        .expect("the goblin is there");
        assert!(editor.apply(edit));
        support::settled(editor);
        everything(editor).len()
    };
    assert_eq!(taken(&mut editor, None), 1);
    assert_eq!(taken(&mut editor, Some("Goblin")), 0);

    show_kind(&mut editor, "quest");
    let drawn = window.frame(&mut editor, Vec::new());
    assert!(drawn.any(|text| text == "No quests yet."));
}

#[test]
fn a_group_counts_what_the_filter_leaves_in_it_and_a_moved_thing_is_shown_in_its_new_one() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = (0..60).fold(camp(), |game, n| {
        game.npc(&format!("m{n:02}"), 5.0, json!({}))
    });
    let mut editor = support::open(game, &scratch);
    let mut window = Window::new(1600.0);
    show_kind(&mut editor, "npc");
    let orc = path("npc", "orc");
    let name = editor.name_of(&orc);
    let yard = rows::new_folder(&mut editor, "").expect("a folder");
    let few: Vec<String> = (0..3).map(|n| path("npc", &format!("m{n:02}"))).collect();
    rows::move_into(&mut editor, &few, &yard).expect("moved");
    support::settled(&mut editor);
    editor.open_path(&orc);
    window.frame(&mut editor, Vec::new());

    let to = rows::move_into(&mut editor, std::slice::from_ref(&orc), &yard);
    to.expect("moved");
    support::settled(&mut editor);
    let drawn = (0..10)
        .map(|_| window.frame(&mut editor, Vec::new()))
        .last()
        .expect("a frame");
    assert!(drawn.leftmost(&name).x < LIST_ENDS, "its row is in view");
    assert_eq!(
        page_in_front(&editor).and_then(|page| page.file()),
        Some(format!("{yard}/{orc}"))
    );

    let renamed = rows::rename(&mut editor, &format!("{yard}/{orc}"), "Great Ogre");
    let renamed = renamed.expect("renamed");
    let drawn = (0..10)
        .map(|_| window.frame(&mut editor, Vec::new()))
        .last()
        .expect("a frame");
    assert!(
        drawn.leftmost("Great Ogre").x < LIST_ENDS,
        "so it is once renamed, by its new name before the game has loaded again"
    );
    let list = lists::list_of_kind("npc").expect("a list");
    assert_eq!(editor.lists.marked(list), [renamed], "with the mark on it");
    support::settled(&mut editor);
    let name = "Great Ogre".to_owned();

    let count = |editor: &mut Editor| {
        let shown = lists::listed(editor, "");
        let group = shown.into_iter().find(|(path, _)| *path == yard);
        group.expect("the group").1.detail
    };
    assert_eq!(count(&mut editor), "4");
    editor.lists.filter = name;
    assert_eq!(count(&mut editor), "1");
}

#[test]
fn tab_reaches_every_control_of_the_list_and_goes_on_past_it() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(camp(), &scratch);
    let mut window = Window::new(1600.0);
    show_kind(&mut editor, "npc");
    let drawn = window.frame(&mut editor, Vec::new());
    for _ in ["the top bar", "the menu", "the list"] {
        window.press(&mut editor, Key::F10, Modifiers::NONE);
    }
    let mut reached: Vec<egui::Rect> = Vec::new();
    for _ in 0..80 {
        window.press(&mut editor, Key::Tab, Modifiers::NONE);
        reached.extend(window.focused());
    }
    for control in ["Table", "Filter…", "Not used", "orc"] {
        let at = drawn.leftmost(control);
        assert!(
            reached.iter().any(|rect| rect.contains(at)),
            "{control} at {at:?}: {reached:?}"
        );
    }
    assert!(
        reached.iter().any(|rect| rect.left() > LIST_ENDS),
        "the keys leave the list"
    );
}

#[test]
fn pasting_a_folder_copies_all_it_holds_beside_it_under_a_free_name() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(camp(), &scratch);

    let copies = rows::copy_into(&mut editor, &["icons".to_owned()], "", "Paste".to_owned())
        .expect("pasted");

    assert_eq!(copies, ["icons_2"]);
    assert!(support::files(&mut editor).contains("icons_2/cap.png"));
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
    let props: Vec<Option<&str>> = nodes::modules(&support::scene(&editor, &path("group", "pew")))
        .iter()
        .filter_map(|module| match &module.module {
            AreaModule::Thing(thing) => Some(reader.path_of(thing.prop?)),
            _ => None,
        })
        .collect();
    assert_eq!(
        props,
        [Some(path("prop", "board").as_str())],
        "renaming a prop rewrites the saved groups that name it"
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
fn a_folder_moved_on_disk_is_followed_file_by_file_and_told_as_one() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(
        camp().item("cap", json!({ "category": "material" })),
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
        summary.starts_with("Another program moved Icons into Kit, and"),
        "{summary}"
    );
    moves::repoint(&mut editor, &moved).expect("pointed");
    support::files(&mut editor);
    assert!(editor.project.as_ref().expect("a project").loads());
}

#[test]
fn a_click_on_a_group_folds_it_and_another_unfolds_it() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(camp().npc("goblin", 8.0, json!({})), &scratch);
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
fn renaming_a_group_or_a_copy_of_a_thing_leaves_the_list_open_and_its_filter_as_it_was() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = camp()
        .npc("wilds/hog", 5.0, json!({}))
        .npc("camp/hog", 5.0, json!({}))
        .quest(
            "hunt",
            json!({
                "name": "Hunt",
                "blurb": "Thin them out.",
                "goals": [{ "defeat": { "npc": path("npc", "wilds/hog"), "count": 2 } }],
                "hand_over": "Well done.",
            }),
        );
    let mut editor = support::open(game, &scratch);
    let mut window = Window::new(1600.0);
    editor.open_path(&path("quest", "hunt"));
    show_kind(&mut editor, "npc");
    editor.lists.filter = "hog".to_owned();
    let wilds = engine::core::content::parent_of(&path("npc", "wilds/hog")).to_owned();

    window.click_with(&mut editor, "Wilds", PointerButton::Secondary);
    window.click(&mut editor, "Rename");
    window.press(&mut editor, Key::A, Modifiers::COMMAND);
    window.type_text(&mut editor, "steppe");
    window.press(&mut editor, Key::Enter, Modifiers::NONE);

    assert!(!support::files(&mut editor).index().folders.contains(&wilds));
    let open = lists::open_list(&editor);
    assert_eq!(
        Some(open.title),
        lists::list_of_kind("npc").map(|list| list.title)
    );
    assert_eq!(editor.lists.filter, "hog");
    let steps = &editor.project.as_ref().expect("a project").history;
    let last = steps.steps().last().expect("a step");
    assert_eq!(last.words, "Wilds renamed to Steppe");

    let hog = path("npc", "camp/hog");
    editor::thing_menu::act(&mut editor, &hog, ThingAction::Duplicate);
    editor.finish_busy();
    assert_eq!(editor.lists.filter, "hog");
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
    window.press(&mut editor, Key::Escape, Modifiers::NONE);
    window.press(&mut editor, Key::N, Modifiers::COMMAND);
    window.type_text(&mut editor, "Hog");
    window.press(&mut editor, Key::Enter, Modifiers::NONE);
    assert_eq!(
        count(&mut editor),
        3,
        "Ctrl N makes one of the open list's kind"
    );

    window.click(&mut editor, &orc);
    window.press(&mut editor, Key::Delete, Modifiers::NONE);
    assert_eq!(count(&mut editor), 2, "Delete asks nothing");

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

    for _ in ["the top bar", "the menu", "the list"] {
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
        "the menu",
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
        editor.naming.as_ref().map(|naming| naming.name.as_str()),
        Some("orc"),
        "the arrows walk the menu of what is marked, and stay in it"
    );
}

#[test]
fn the_menu_opens_a_list_beside_the_page_and_a_page_about_the_game_alone() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(camp(), &scratch);
    let mut window = Window::tall();
    let filters = |drawn: &support::Drawn| drawn.any(|text| text == "Filter…");

    assert!(filters(&window.click(&mut editor, "Classes")));
    assert_eq!(lists::open_entry(&editor).title, "Classes");
    assert!(
        !filters(&window.click(&mut editor, "Classes")),
        "a press on the open one folds the panel away"
    );
    assert!(filters(&window.click(&mut editor, "Classes")));

    let drawn = window.click(&mut editor, "Controls");
    assert!(!filters(&drawn), "a page about the game has no list");
    assert_eq!(page_in_front(&editor), Some(EditorPage::Controls));
    assert_eq!(lists::open_entry(&editor).title, "Controls");

    editor.open_path(&path("npc", "orc"));
    assert!(filters(&window.frame(&mut editor, Vec::new())));
    assert_eq!(lists::open_entry(&editor).title, "Classes");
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
    assert_eq!(lists::open_entry(&editor).title, "Areas");
    let name = editor.name_of(&area());

    window.click(&mut editor, "Areas");
    assert!(!editor.lists.shows_scene(), "its list is brought back");
    assert_eq!(lists::open_list(&editor).title, "Areas");

    window.click(&mut editor, &name);
    assert!(
        editor.lists.shows_scene(),
        "clicked in its list, the area in front shows its things again"
    );
    editor.open_path(&path("npc", "orc"));
    assert!(!editor.lists.shows_scene(), "another page has no scene");
    editor.open_path(&area());
    assert!(editor.lists.shows_scene());
}

#[test]
fn a_new_things_row_is_scrolled_into_view_where_its_name_sorts_it() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = (0..60).fold(camp(), |game, n| {
        game.npc(&format!("m{n:02}"), 5.0, json!({}))
    });
    let mut editor = support::open(game, &scratch);
    let mut window = Window::new(1600.0);
    show_kind(&mut editor, "npc");
    window.frame(&mut editor, Vec::new());

    for typed in ["zebra", "aardvark"] {
        window.press(&mut editor, Key::N, Modifiers::COMMAND);
        let box_drawn = window.type_text(&mut editor, typed);
        assert!(box_drawn.seen(typed).is_some(), "{typed}: {box_drawn:?}");
        window.press(&mut editor, Key::Enter, Modifiers::NONE);
        support::settled(&mut editor);
        let drawn = (0..10)
            .map(|_| window.frame(&mut editor, Vec::new()))
            .last()
            .expect("a frame");
        assert!(
            drawn.leftmost(typed).x < LIST_ENDS,
            "its row is in view: {drawn:?}"
        );
    }
}

#[test]
fn a_list_narrowed_shows_its_first_rows_however_far_down_it_was_scrolled() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = (0..60).fold(camp(), |game, n| {
        game.npc(&format!("m{n:02}"), 5.0, json!({}))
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
    for entry in ["Open in a new tab", "Rename", "Move to a group…", "Delete"] {
        assert!(menu.any(|text| text == entry), "{entry}: {menu:?}");
    }
    window.press(&mut editor, Key::Escape, Modifiers::NONE);
    window.press(&mut editor, Key::F10, Modifiers::SHIFT);
    let again = window.frame(&mut editor, Vec::new());
    assert!(
        again.any(|text| text == "Move to a group…"),
        "the list has the keys again: {again:?}"
    );
    window.click(&mut editor, "Base it on…");
    let base = window.frame(&mut editor, Vec::new());
    assert!(
        base.any(|text| text == "New creature…"),
        "what it can be based on: {base:?}"
    );
    window.press(&mut editor, Key::Escape, Modifiers::NONE);

    let below = window.frame(&mut editor, Vec::new()).leftmost(&orc) + egui::vec2(0.0, 200.0);
    let menu = window.click_at(&mut editor, below, PointerButton::Secondary);
    assert!(menu.any(|text| text == "New group"), "{menu:?}");
}
