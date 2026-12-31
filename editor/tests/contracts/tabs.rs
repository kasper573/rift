use editor::app::Editor;
use editor::landing::PagePlace;
use editor::lists;
use editor::project::{ContentEdit, RowSelection, json_bytes};
use editor::tabs::{EditorPage, TabsClosed, page_in_front};
use engine::core::content::{ContentFile, SETTINGS_FILE};
use engine::systems::combat::damage_type::DamageTypeDef;
use engine::systems::messages::Messages;
use engine::systems::probe::EditorRegion;
use serde_json::{Value, json};
use testkit::{Game, chain, path};
use ui::egui::{self, Key, Modifiers, PointerButton};

use crate::page::Page;
use crate::support::{self, Drawn, Window};

fn camp() -> Game {
    ["orc", "goblin", "troll"]
        .into_iter()
        .fold(support::game(), |game, name| {
            game.npc(name, 10.0, json!({}))
        })
}

/// The files the open tabs are about, in the tabs' order.
fn tabs(editor: &Editor) -> Vec<String> {
    editor.tabs.pages().filter_map(EditorPage::file).collect()
}

fn front(editor: &Editor) -> Option<String> {
    page_in_front(editor)?.file()
}

#[test]
fn a_click_in_a_list_opens_in_the_tab_in_front_and_a_middle_click_in_one_of_its_own() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(camp(), &scratch);
    let mut window = Window::new(1600.0);
    lists::show_list(&mut editor, lists::list_of_kind("npc").expect("a list"));
    let [orc, goblin, troll] = ["orc", "goblin", "troll"].map(|name| path("npc", name));
    let [orc_name, goblin_name, troll_name] =
        [&orc, &goblin, &troll].map(|path| editor.name_of(path));

    window.click(&mut editor, &orc_name);
    window.click(&mut editor, &goblin_name);
    assert_eq!(tabs(&editor), std::slice::from_ref(&goblin));

    window.press(&mut editor, Key::ArrowDown, Modifiers::NONE);
    window.press(&mut editor, Key::Enter, Modifiers::NONE);
    assert_eq!(
        tabs(&editor),
        std::slice::from_ref(&orc),
        "the arrows go on from the thing clicked"
    );
    window.click(&mut editor, &goblin_name);

    window.click_with(&mut editor, &troll_name, PointerButton::Middle);
    assert_eq!(tabs(&editor), [goblin.clone(), troll.clone()]);
    assert_eq!(front(&editor), Some(troll.clone()));

    window.press(&mut editor, Key::Tab, Modifiers::COMMAND);
    assert_eq!(
        front(&editor),
        Some(goblin.clone()),
        "Ctrl Tab goes on to the next"
    );
    window.press(&mut editor, Key::W, Modifiers::COMMAND);
    assert_eq!(tabs(&editor), [troll]);
}

/// Whatever leads to a page does as a list does: the arrow beside a picked thing, too.
#[test]
fn a_link_on_a_page_opens_in_the_tab_in_front_and_a_middle_click_in_one_of_its_own() {
    let [orc, goblin] = ["orc", "goblin"].map(|name| path("npc", name));
    for (button, opened) in [
        (PointerButton::Primary, vec![goblin.clone()]),
        (PointerButton::Middle, vec![orc.clone(), goblin.clone()]),
    ] {
        let scratch = tempfile::tempdir().expect("scratch");
        let based = |orc: &mut Value| orc["based_on"] = json!(goblin);
        let mut editor = support::open(camp().edit("npc", "orc", based), &scratch);
        editor.open_path(&orc);
        let mut page = Page::of(&mut editor, "npc", "orc");
        let cross = page.thing.based_on.as_ref().and_then(|base| base.off);
        let arrow = cross.expect("a base").left_center() - egui::vec2(12.0, 0.0);
        page.click_with(&mut editor, arrow, button);
        assert_eq!(tabs(&editor), opened);
        assert_eq!(front(&editor), Some(goblin.clone()));
    }
}

#[test]
fn a_page_keeps_what_was_selected_on_it_while_another_tab_is_in_front() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(camp(), &scratch);
    let [orc, goblin] = ["orc", "goblin"].map(|name| path("npc", name));
    editor.open_path(&orc);
    let part = RowSelection::parts("npc", &orc, vec!["drops/0".to_owned()]);
    editor.select(part.clone());
    editor.open_page_apart(EditorPage::for_row("npc", &goblin));
    assert_ne!(*editor.selection, part);

    editor.next_tab();
    assert_eq!(front(&editor), Some(orc));
    assert_eq!(*editor.selection, part);
}

#[test]
fn back_and_forward_walk_the_places_been_to_as_they_were_left() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(camp(), &scratch);
    let mut window = Window::new(1600.0);
    let [orc, goblin, troll] = ["orc", "goblin", "troll"].map(|name| path("npc", name));
    let goes = |editor: &mut Editor, window: &mut Window, key| {
        window.press(editor, key, Modifiers::ALT);
        front(editor)
    };
    editor.open_path(&orc);
    let part = RowSelection::parts("npc", &orc, vec!["drops/0".to_owned()]);
    editor.select(part.clone());
    editor.open_path(&goblin);
    editor.open_page_apart(EditorPage::for_row("npc", &troll));
    editor.show_tab(0);
    assert!(!editor.visited.can_go_forward());

    let mut back = |editor: &mut Editor| goes(editor, &mut window, Key::ArrowLeft);
    assert_eq!(back(&mut editor), Some(troll.clone()), "to the other tab");
    assert_eq!(back(&mut editor), Some(goblin.clone()));
    assert_eq!(back(&mut editor), Some(orc.clone()));
    assert_eq!(*editor.selection, part, "with what was selected there");
    assert_eq!(
        tabs(&editor),
        [orc.clone(), troll.clone()],
        "in its own tab"
    );
    assert_eq!(back(&mut editor), Some(orc.clone()), "there is no farther");
    let next = goes(&mut editor, &mut window, Key::ArrowRight);
    assert_eq!(next, Some(goblin.clone()));

    editor.show_tab(1);
    editor.close_tabs(TabsClosed::One(1));
    editor.go_back();
    assert_eq!(
        front(&editor),
        Some(troll.clone()),
        "a closed one is opened again"
    );
    assert_eq!(tabs(&editor), [goblin.clone(), troll.clone()]);

    editor.go_back();
    editor.open_path(&orc);
    assert!(
        !editor.visited.can_go_forward(),
        "a new place drops those ahead"
    );
    editor.open_path(&orc);
    editor.go_back();
    assert_eq!(front(&editor), Some(goblin), "the same place twice is one");
}

#[test]
fn what_is_gone_leaves_the_places_been_to_and_what_is_renamed_is_followed() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(camp(), &scratch);
    let [orc, goblin, troll] = ["orc", "goblin", "troll"].map(|name| path("npc", name));
    for path in [&orc, &goblin, &orc, &troll] {
        editor.open_path(path);
    }
    support::delete(&mut editor, vec![goblin]);
    let named = editor::rows::rename(&mut editor, &orc, "chief").expect("renamed");
    editor.finish_busy();
    editor.go_back();
    assert_eq!(front(&editor), Some(named));
    assert!(!editor.visited.can_go_back(), "its two steps are one now");
    editor.go_forward();
    assert_eq!(front(&editor), Some(troll));

    for _ in 0..40 {
        editor.open_page(EditorPage::Help);
        editor.open_page(EditorPage::Problems);
    }
    let mut steps = 0;
    while editor.visited.can_go_back() {
        editor.go_back();
        steps += 1;
    }
    assert_eq!(steps, 49, "the oldest of fifty places are let go");
}

#[test]
fn a_jump_within_a_page_is_a_place_to_come_back_from() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(camp(), &scratch);
    let orc = path("npc", "orc");
    editor.open_path(&orc);
    let mut window = Window::low();
    let leash =
        |editor: &mut Editor, window: &mut Window| window.frame(editor, Vec::new()).seen("Leash");
    assert_eq!(leash(&mut editor, &mut window), None, "far down");
    let place = PagePlace {
        file: orc.clone(),
        pointer: "/leash".to_owned(),
    };
    editor.open_at(&place, false);
    support::come(&editor.work.clone(), "the jump", || {
        leash(&mut editor, &mut window)
    });
    window.frame(&mut editor, Vec::new());
    let there = leash(&mut editor, &mut window).expect("it stays there");
    let presses = |editor: &mut Editor, window: &mut Window, button| {
        let at = egui::pos2(800.0, 200.0);
        window.click_at(editor, at, button);
        assert_eq!(front(editor).as_ref(), Some(&orc));
        leash(editor, window)
    };
    let back = presses(&mut editor, &mut window, PointerButton::Extra1);
    assert_eq!(back, None, "back at its top");
    let forward = presses(&mut editor, &mut window, PointerButton::Extra2);
    assert_eq!(forward, Some(there), "and down again as it was");
}

#[test]
fn closing_a_tab_shows_the_one_beside_it_and_what_is_deleted_or_renamed_is_followed() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(camp(), &scratch);
    let [orc, goblin, troll] = ["orc", "goblin", "troll"].map(|name| path("npc", name));
    let open_all = |editor: &mut Editor| {
        editor.close_tabs(TabsClosed::All);
        for path in [&orc, &goblin, &troll] {
            editor.open_page_apart(EditorPage::for_row("npc", path));
        }
        editor.show_tab(1);
    };
    for (closed, left, shown) in [
        (TabsClosed::One(1), vec![&orc, &troll], &troll),
        (TabsClosed::One(0), vec![&goblin, &troll], &goblin),
        (TabsClosed::Others(1), vec![&goblin], &goblin),
        (TabsClosed::ToTheRight(0), vec![&orc], &orc),
    ] {
        open_all(&mut editor);
        editor.close_tabs(closed);
        assert_eq!(tabs(&editor).iter().collect::<Vec<_>>(), left, "{closed:?}");
        assert_eq!(front(&editor).as_ref(), Some(shown), "{closed:?}");
    }

    open_all(&mut editor);
    let renamed = editor::rows::rename(&mut editor, &goblin, "hob").expect("renamed");
    editor.finish_busy();
    assert_eq!(front(&editor), Some(renamed.clone()));
    support::delete(&mut editor, vec![renamed]);
    assert_eq!(tabs(&editor), [orc.clone(), troll.clone()]);

    editor.show_tab(0);
    let copy = editor::rows::duplicate(&mut editor, &orc).expect("a copy");
    assert_eq!(front(&editor), Some(copy));
    editor.undo();
    assert_eq!(tabs(&editor), [orc, troll], "what undo takes away is left");
}

#[test]
fn undo_and_redo_go_to_what_they_changed_and_a_page_stays_with_the_thing_it_is_about() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(camp(), &scratch);
    let [orc, goblin] = ["orc", "goblin"].map(|name| path("npc", name));
    editor.open_path(&orc);
    let mut page = Page::of(&mut editor, "npc", "orc");
    page.type_in(&mut editor, "/leash", "5");
    editor.open_path(&goblin);

    editor.undo();
    assert_eq!(
        front(&editor).as_ref(),
        Some(&orc),
        "another page's edit opens that page"
    );
    editor.open_path(&goblin);
    editor.redo();
    assert_eq!(front(&editor).as_ref(), Some(&orc));

    let leash = |drawn: &Drawn| drawn.seen("Leash");
    let turns_to_it = |editor: &mut Editor, window: &mut Window| {
        support::come(&editor.work.clone(), "the value in sight", || {
            leash(&window.frame(editor, Vec::new()))
        })
    };
    turns_to_it(&mut editor, &mut Window::low());
    editor.open_path(&goblin);
    editor.open_path(&orc);
    let mut window = Window::low();
    let drawn = window.frame(&mut editor, Vec::new());
    assert_eq!(leash(&drawn), None, "opened anew it stands at its top");
    editor.undo();
    turns_to_it(&mut editor, &mut window);
    let turned = leash(&window.frame(&mut editor, Vec::new()));
    editor.redo();
    let drawn = window.frame(&mut editor, Vec::new());
    assert_eq!(leash(&drawn), turned, "it stays while the value shows");

    let named = editor::rows::rename(&mut editor, &orc, "chief").expect("renamed");
    editor.finish_busy();
    for (went, stands) in [
        (Editor::undo as fn(&mut Editor), &orc),
        (Editor::redo, &named),
    ] {
        went(&mut editor);
        editor.finish_busy();
        assert_eq!(front(&editor).as_ref(), Some(stands), "the page goes along");
        assert_eq!(
            editor.selection.keys,
            std::slice::from_ref(stands),
            "and what is marked with it"
        );
    }

    let yard = editor::rows::new_folder(&mut editor, "").expect("a folder");
    editor::rows::move_into(&mut editor, std::slice::from_ref(&named), &yard).expect("moved");
    editor.finish_busy();
    editor.undo();
    editor.finish_busy();
    assert_eq!(front(&editor), Some(named));
}

#[test]
fn undo_and_redo_show_the_page_a_step_was_made_on_whichever_page_its_file_has() {
    let scratch = tempfile::tempdir().expect("scratch");
    camp()
        .asset("icons/hand.png", testkit::png(4, 4))
        .npc(
            "crier",
            8.0,
            json!({ "script": chain(json!({ "when_started": {} }), json!([
                { "wait": { "seconds": 1 } },
            ])) }),
        )
        .write_to(&scratch.path().join("game"));
    let mut editor = support::start(&scratch);
    let crier = EditorPage::for_row("npc", &path("npc", "crier"));
    let undone_and_done_again = |editor: &mut Editor, made_on: &EditorPage| {
        for went in [Editor::undo as fn(&mut Editor), Editor::redo] {
            editor.open_page(EditorPage::Game);
            went(editor);
            assert_eq!(page_in_front(editor).as_ref(), Some(made_on));
        }
    };
    let mut page = Page::of(&mut editor, "npc", "crier");
    page.type_in(&mut editor, "/leash", "5");
    undone_and_done_again(&mut editor, &crier);

    editor.open_page(EditorPage::Interface);
    let mut settings = support::files(&mut editor)
        .json_owned(SETTINGS_FILE)
        .expect("the settings");
    settings["interface"] = json!({ "icons": { "map": "icons/hand.png" } });
    let mut edit = ContentEdit::new("Another picture");
    edit.write(SETTINGS_FILE, json_bytes(&settings));
    editor.try_apply(edit).expect("applies");

    undone_and_done_again(&mut editor, &EditorPage::Interface);
    support::written(&mut editor);
    support::close(&mut editor);

    let mut again = support::start(&scratch);
    for made_on in [EditorPage::Interface, crier] {
        again.open_page(EditorPage::Game);
        again.undo();
        let front = page_in_front(&again);
        assert_eq!(front, Some(made_on), "in a later session too");
    }
}

#[test]
fn a_game_opens_again_on_the_pages_it_was_left_on() {
    let scratch = tempfile::tempdir().expect("scratch");
    let folder = support::game_folder(scratch.path().join("game"));
    let mut editor = support::open(camp(), &scratch);
    for name in ["orc", "troll"] {
        editor.open_page_apart(EditorPage::for_row("npc", &path("npc", name)));
    }
    editor.show_tab(0);
    Window::new(1600.0).frame(&mut editor, Vec::new());
    support::close(&mut editor);
    assert!(editor.tabs.is_empty());

    editor.open_folder(&folder);
    editor.finish_busy();

    assert_eq!(tabs(&editor), [path("npc", "orc"), path("npc", "troll")]);
    assert_eq!(front(&editor), Some(path("npc", "orc")));
}

#[test]
fn a_page_never_says_again_what_its_tab_says() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(camp(), &scratch);
    let orc = path("npc", "orc");
    let mut edit = ContentEdit::new("Take all but its name");
    edit.write(orc.clone(), json_bytes(&json!({ "name": "Orc" })));
    assert!(editor.apply(edit));
    support::settled(&mut editor);
    let messages = support::files(&mut editor).paths_of(Messages::TABLE);
    let table = |table: &str| EditorPage::Spreadsheet {
        table: table.to_owned(),
    };
    let mut window = Window::new(1600.0);
    for page in [
        EditorPage::Problems,
        EditorPage::Game,
        EditorPage::Interface,
        EditorPage::Controls,
        EditorPage::for_row(Messages::TABLE, &messages[0]),
        EditorPage::PlayLog,
        EditorPage::EditorSettings,
        EditorPage::Help,
        table("npc"),
        table(DamageTypeDef::TABLE),
        EditorPage::Rows {
            table: "npc".to_owned(),
            keys: vec![orc, path("npc", "troll")],
        },
    ] {
        let tab = page.title().to_lowercase();
        let title = tab.trim_end_matches(" · table");
        editor.open_page(page.clone());
        let regions = window.told(&mut editor).regions;
        let mut regions = regions.into_iter();
        let (_, within) = regions
            .find(|(region, _)| *region == EditorRegion::Page)
            .expect("the page");
        let drawn = window.frame(&mut editor, Vec::new());
        let on_page = drawn
            .0
            .iter()
            .filter(|(_, rect)| within.contains_rect(*rect));
        let again = on_page.filter(|(said, _)| said.to_lowercase() == title);
        assert_eq!(again.count(), 0, "{title}");
    }
}
