//! The list a reference is picked from.

use editor::app::Editor;
use editor::shown::ShownPicker;
use editor::tabs::EditorPage;
use engine::core::content::RULES_FILE;
use serde_json::{Value, json};
use testkit::{Game, path};
use ui::egui::{self, Key, Modifiers, PointerButton};

use crate::page::{Page, TallPage, file_of};
use crate::support::{self, Window, of_table};

fn smithy() -> Game {
    support::game()
        .rarity("fine", json!({}))
        .resource("ore", 10)
}

#[test]
fn what_is_typed_makes_a_new_thing_and_links_it_in_one_step_with_its_page_in_the_next_tab() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(smithy(), &scratch);
    let ore = path("item", "ore");
    let before = file_of(&mut editor, &ore);
    editor.open_page(EditorPage::for_row("item", &ore));
    let mut window = Window::new(1600.0);
    let drawn = window.frame(&mut editor, Vec::new());
    window.click_at(&mut editor, drawn.at("plain"), PointerButton::Primary);
    let drawn = window.type_text(&mut editor, "Epic");
    assert!(drawn.any(|text| text == "New rarity “Epic”"), "{drawn:?}");

    window.press(&mut editor, Key::Enter, Modifiers::NONE);

    let epics = |editor: &mut Editor| {
        let rules = support::files(editor).json(RULES_FILE).expect("the rules");
        let rows = rules["rarities"].as_array().expect("rarities").clone();
        rows.into_iter()
            .filter(|row| row["name"] == "Epic")
            .collect::<Vec<_>>()
    };
    let made = epics(&mut editor);
    assert_eq!(made, [json!({ "word": "epic", "name": "Epic" })]);
    assert_eq!(file_of(&mut editor, &ore)["rarity"], "epic");
    let tabs: Vec<_> = editor.tabs.pages().cloned().collect();
    assert_eq!(
        tabs,
        [EditorPage::for_row("item", &ore), of_table("rarities")]
    );
    let front = editor.tabs.in_front().and_then(EditorPage::file);
    assert_eq!(
        front,
        Some(ore.clone()),
        "the page worked on stays in front"
    );

    editor.undo();
    assert_eq!(epics(&mut editor), [] as [Value; 0]);
    assert_eq!(file_of(&mut editor, &ore), before);
}

fn open_picker(page: &mut Page, editor: &mut Editor, says: &str) -> ShownPicker {
    page.click_on(editor, says);
    page.picker.clone().expect("the list is open")
}

/// A list opens on what the field holds, however far down that is, and what makes a new thing
/// stays in sight over it.
#[test]
fn what_makes_a_new_thing_is_in_sight_wherever_the_list_opens() {
    let many = (1..=20).fold(smithy(), |game, at| {
        game.rarity(&format!("r{at:02}"), json!({}))
    });
    let game = many.edit("item", "ore", |ore| ore["rarity"] = json!("r20"));
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(game, &scratch);
    let mut page = Page::of(&mut editor, "item", "ore");
    open_picker(&mut page, &mut editor, "r20");
    for _ in 0..3 {
        page.settle(&mut editor);
    }
    let open = page.picker.clone().expect("the list stays open");

    let names: Vec<&str> = open.rows.iter().map(|row| row.name.as_str()).collect();
    let held = open.rows.iter().find(|row| row.lit);
    let held = held.unwrap_or_else(|| panic!("the list comes to what the field holds: {names:?}"));
    assert_eq!(held.name, "r20");
    let new = open.new.as_ref().expect("what makes a new one");
    assert!(
        open.rect.contains_rect(new.rect) && new.rect.bottom() <= held.rect.top(),
        "{:?} over {:?} in {:?}",
        new.rect,
        held.rect,
        open.rect
    );
}

/// A row added to a list of a page comes in sight and stays there while what it holds is picked: a
/// list that opens over the page's edge doesn't turn the page as it is typed in.
#[test]
fn typing_in_an_open_list_leaves_the_row_it_picks_for_in_sight() {
    let time = |name: &str, from: f64| json!({ "name": name, "from": from, "color": [255, 255, 255], "icon": "icons/time_01.png" });
    let game = (1..=30)
        .fold(support::game(), |game, at| {
            game.asset(&format!("icons/time_{at:02}.png"), testkit::png(1, 1))
        })
        .edit_settings(|settings| {
            settings["daylight"] = json!({
                "day_length": 1200.0,
                "start": 12.0,
                "times": [time("Day", 6.0), time("Dusk", 18.0), time("Night", 21.0)],
            });
        });
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(game, &scratch);
    let window = egui::vec2(1500.0, 800.0);
    let mut page = TallPage::in_window(&mut editor, EditorPage::Game, window);
    page.click_on(&mut editor, "Day and night");
    page.click_on(&mut editor, "Time");
    let added = page
        .drawn
        .seen("Time 1")
        .expect("the time added is in sight");

    let look = egui::pos2(added.left() - 24.0, added.center().y);
    page.click(&mut editor, look);
    let picture = page.drawn.following("Picture", "Time 01");
    page.click(&mut editor, picture);
    let list = page.picker.clone().expect("the list of pictures is open");
    let edge = page
        .drawn
        .rect("On this page")
        .expect("the page's top")
        .top();
    assert!(list.rect.top() < edge, "it opens over the page's edge");
    page.type_text(&mut editor, "time 2");

    assert_eq!(page.drawn.seen("Time 1"), Some(added), "{:?}", page.drawn);
}

#[test]
fn a_picker_puts_what_was_used_first_and_what_does_not_fit_last_with_why_and_offers_no_default() {
    let status = |name: &str| {
        json!({
            "name": name,
            "icon": "icons/flame.png",
            "kind": "debuff",
            "description": "It burns",
        })
    };
    let game = support::game()
        .file("icons/flame.png", testkit::png(32, 32))
        .status("ablaze", {
            let mut based = status("Ablaze");
            based["based_on"] = json!(path("status_effect", "burning"));
            based
        })
        .status("burning", status("Burning"))
        .status("wet", status("Wet"))
        .status("dry", status("Dry"));
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(game, &scratch);
    let [ablaze, burning, wet] =
        ["ablaze", "burning", "wet"].map(|name| path("status_effect", name));
    let mut page = Page::of(&mut editor, "status_effect", "wet");
    let open = open_picker(&mut page, &mut editor, "Based on —");

    let files: Vec<_> = open.rows.iter().map(|row| row.file.clone()).collect();
    let expected = [&burning, &path("status_effect", "dry"), &ablaze];
    assert_eq!(files, expected.map(|path| Some(path.clone())));
    let last = open.rows.last().expect("a row");
    let why = "is based on Burning, so nothing can be based on it";
    assert_eq!(last.refused.as_deref(), Some(why));
    assert!(open.rows[0].refused.is_none());

    page.click(&mut editor, last.rect.center());
    let own = file_of(&mut editor, &wet);
    assert!(
        own.get("based_on").is_none(),
        "what doesn't fit isn't taken"
    );
    page.click(&mut editor, open.rows[0].rect.center());
    let own = file_of(&mut editor, &wet);
    assert_eq!(own["based_on"], json!(burning));

    let mut next = Page::of(&mut editor, "status_effect", "dry");
    let open = open_picker(&mut next, &mut editor, "Based on —");
    let first = open.groups.first().map(|(title, _)| title.as_str());
    assert_eq!(first, Some("Last used"));
    assert_eq!(open.rows[0].file, Some(burning));
}

/// Things of one name are told apart by what their files are called, and those whose files are
/// called alike too by the folders they lie in.
#[test]
fn a_picker_tells_things_of_one_name_apart() {
    let dry = json!({
        "name": "Dry", "icon": "icons/flame.png", "kind": "debuff", "description": "It cracks",
    });
    let elsewhere = "moor/dry.status_effect.json";
    let game = support::game()
        .file("icons/flame.png", testkit::png(32, 32))
        .status("dry", dry.clone())
        .status("bone_dry", dry.clone())
        .status("wet", {
            let mut wet = dry.clone();
            wet["name"] = json!("Wet");
            wet
        })
        .status("damp", {
            let mut damp = dry.clone();
            damp["name"] = json!("Damp");
            damp
        })
        .file(elsewhere, dry.to_string());
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(game, &scratch);
    let mut page = Page::of(&mut editor, "status_effect", "wet");
    let open = open_picker(&mut page, &mut editor, "Based on —");
    let apart = |file: &str| {
        let mut rows = open.rows.iter();
        let row = rows.find(|row| row.file.as_deref() == Some(file));
        row.expect("a row").apart.clone()
    };
    let own = |name: &str| apart(&path("status_effect", name));
    assert_eq!(own("bone_dry").as_deref(), Some("bone dry"));
    assert_eq!(apart(elsewhere).as_deref(), Some("Moor"));
    let here = own("dry").expect("told apart from the one elsewhere");
    assert!(here != "Moor" && page.drawn.any(|text| *text == here));
    assert_eq!(own("damp"), None, "nothing else is called so");
}
