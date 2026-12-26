//! The table of a kind: its cells typed over, pasted into and picked in, each as the page of its row
//! would write it.

use editor::app::Editor;
use editor::project::ContentEdit;
use editor::shown::ShownPasteAnswer;
use editor::user::{FilterTest, TableFilter};
use engine::core::content::fields_file;
use engine::systems::player::test_character::TestCharacterDef;
use serde_json::{Value, json};
use std::sync::Arc;
use testkit::{GEAR, Game, chain, path, told};
use ui::egui::{self, Key, Modifiers};

use crate::page::{Page, Sheet, file_of};
use crate::support;

/// Three helms and a cape, each seen on a human, and a lizard that wears nothing of a human's.
fn worn() -> Game {
    let seen = |pieces: &[&str]| json!([{ "body": path("body", "human"), "wears": pieces }]);
    let bodies = support::game()
        .body_of("human", &testkit::body_clips(), json!({}))
        .slots("human", &["head"])
        .pieces("human", "head", &["cap", "crown", "plume"])
        .body_of("lizard", &testkit::body_clips(), json!({}))
        .slots("lizard", &["head"])
        .pieces("lizard", "head", &["crest", "spikes"]);
    let items = [
        ("iron_helm", &["cap"][..]),
        ("steel_helm", &["cap", "plume"]),
        ("gold_helm", &["crown"]),
    ];
    items.into_iter().fold(bodies, |game, (name, pieces)| {
        game.worn(name, json!({ "category": "head", "looks": seen(pieces) }))
    })
}

/// What the item called `name` states it shows on a lizard.
fn on_lizard(editor: &mut Editor, name: &str) -> Option<Value> {
    let file = file_of(editor, &path("item", name));
    let lizard = path("body", "lizard");
    let mut looks = file["looks"].as_array().into_iter().flatten();
    let look = looks.find(|look| look["body"] == lizard)?;
    Some(look.get("wears").cloned().unwrap_or_default())
}

const HELMS: [&str; 3] = ["iron_helm", "steel_helm", "gold_helm"];

#[test]
fn the_looks_of_one_body_are_pasted_on_another_asking_once_for_each_piece_it_lacks() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(worn(), &scratch);
    let columns = ["human", "lizard"].map(|body| format!("looks/{}", path("body", body)));
    editor.remember(|game| {
        let view = game.tables.entry("item".to_owned()).or_default();
        view.columns = columns.to_vec();
    });
    let [human, lizard] = ["Worn look · Human", "Worn look · Lizard"];
    let mut sheet = Sheet::of(&mut editor, "item");
    let rows: Vec<String> = sheet
        .shown
        .names
        .iter()
        .map(|(row, ..)| row.clone())
        .collect();
    let steel = path("item", "steel_helm");
    assert_eq!(sheet.cell(&steel, human).0, "cap, plume");
    assert_eq!(sheet.cell(&steel, lizard).0, "");
    let all = |sheet: &mut Sheet, editor: &mut Editor, column: &str| {
        let [first, last] = [0, 2].map(|row| sheet.cell(&rows[row], column).1.center());
        sheet.drag(editor, first, last, Modifiers::NONE);
    };
    all(&mut sheet, &mut editor, human);
    let copied = sheet.copy(&mut editor);
    all(&mut sheet, &mut editor, lizard);
    sheet.send(&mut editor, egui::Event::Paste(copied.clone()));
    let nothing =
        |editor: &mut Editor| HELMS.map(|helm| on_lizard(editor, helm)) == [const { None }; 3];
    assert!(nothing(&mut editor), "nothing before an answer");
    assert_eq!(
        sheet
            .drawn
            .0
            .iter()
            .filter(|(text, _)| text == "Choose…")
            .count(),
        3,
        "each piece once, however many name it: {:?}",
        sheet.drawn
    );
    let cancel = sheet.drawn.at("Cancel");
    sheet.click(&mut editor, cancel);
    assert!(nothing(&mut editor));

    sheet.send(&mut editor, egui::Event::Paste(copied));
    // Its pieces are asked about in the order the rows name them: the crown, the cap, the plume.
    for piece in ["spikes", "crest"] {
        let open = sheet.drawn.nth("Choose…", 0);
        sheet.click(&mut editor, open);
        let pick = sheet.drawn.at(piece);
        sheet.click(&mut editor, pick);
    }
    let leave = sheet.drawn.at("Leave it out");
    sheet.click(&mut editor, leave);
    let apply = sheet.drawn.at("Apply");
    sheet.click(&mut editor, apply);
    let dressed = HELMS.map(|helm| on_lizard(&mut editor, helm));
    let wears = |piece: &str| Some(json!([piece]));
    assert_eq!(dressed, [wears("crest"), wears("crest"), wears("spikes")]);
    assert_eq!(
        sheet.cell(&steel, human).0,
        "cap, plume",
        "the human's stays"
    );
    let written = support::written_as_the_game_writes_it(&mut editor, "looks pasted");
    assert_eq!(written, 3);
    editor.undo();
    assert!(nothing(&mut editor), "one step");
}

#[test]
fn a_look_copied_off_one_goes_into_every_marked_cell_and_on_all_of_a_page_of_several() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = ["guard", "smith", "miller"]
        .into_iter()
        .fold(worn(), |game, name| game.npc(name, 10.0, json!({})))
        .edit("npc", "guard", |npc| {
            npc["look"] = json!({ "body": path("body", "human"), "wears": ["cap"] });
        });
    let mut editor = support::open(game, &scratch);
    editor.remember(|game| {
        let view = game.tables.entry("npc".to_owned()).or_default();
        view.columns = vec!["look".to_owned()];
    });
    let look = json!({ "body": path("body", "human"), "wears": ["cap"] });
    let others = ["smith", "miller"].map(|name| path("npc", name));
    let looks = |editor: &mut Editor| {
        others
            .each_ref()
            .map(|npc| file_of(editor, npc)["look"].clone())
    };
    let before = looks(&mut editor);

    let mut sheet = Sheet::of(&mut editor, "npc");
    sheet.mark(&mut editor, &path("npc", "guard"), "Look");
    let copied = sheet.copy(&mut editor);
    assert_eq!(copied, "Human · cap");
    let ends = others
        .each_ref()
        .map(|npc| sheet.cell(npc, "Look").1.center());
    sheet.drag(&mut editor, ends[1], ends[0], Modifiers::NONE);
    sheet.send(&mut editor, egui::Event::Paste(copied));
    assert_eq!(looks(&mut editor), [look.clone(), look.clone()]);
    editor.undo();
    assert_eq!(looks(&mut editor), before, "one step");

    let mut page = Page::at(&mut editor, "npc", others.to_vec());
    page.click_on(&mut editor, "Paste look");
    page.click_on(&mut editor, "With its body");
    assert_eq!(looks(&mut editor), [look.clone(), look]);

    let helms = HELMS.map(|helm| path("item", helm)).to_vec();
    let mut page = Page::at(&mut editor, "item", helms);
    page.click_on(&mut editor, "Paste look");
    page.click_on(&mut editor, "As Lizard wears it");
    let open = page.drawn.at("Choose…");
    page.click(&mut editor, open);
    page.click_on(&mut editor, "spikes");
    page.click_on(&mut editor, "Apply");
    for helm in HELMS {
        assert_eq!(
            on_lizard(&mut editor, helm),
            Some(json!(["spikes"])),
            "{helm}"
        );
    }
    let written = support::written_as_the_game_writes_it(&mut editor, "a look on several");
    assert_eq!(written, 3);
}

/// A class beside the hero's, starting with a hero's body, and a test character of the hero's.
fn testers() -> Game {
    support::game()
        .row(
            "class",
            "rogue",
            json!({
                "name": "Rogue",
                "icon": "icons/hero.png",
                "look": { "body": path("body", "hero") },
                "xp": [0],
                "skill_points": [1],
            }),
        )
        .row(
            "test_character",
            "juno",
            json!({ "name": "Juno", "class": path("class", "hero") }),
        )
}

#[test]
fn a_cell_is_typed_over_and_picked_in_from_the_keyboard_alone() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(testers(), &scratch);
    let juno = path("test_character", "juno");
    let mut sheet = Sheet::of(&mut editor, "test_character");
    assert!(sheet.drawn.rect("Juno").is_some(), "{:?}", sheet.drawn);

    sheet.mark(&mut editor, &juno, "Xp");
    sheet.type_over(&mut editor, "12", Key::Enter);
    assert_eq!(sheet.cell(&juno, "Xp").0, "12");
    sheet.mark(&mut editor, &juno, "Class");
    sheet.press(&mut editor, Key::Enter, Modifiers::NONE);
    sheet.press(&mut editor, Key::Escape, Modifiers::NONE);
    sheet.type_over(&mut editor, "Rogue", Key::Enter);

    let file = file_of(&mut editor, &juno);
    assert_eq!(file["xp"], 12);
    assert_eq!(file["class"], path("class", "rogue"));
}

/// The card a filter is made in holds the list of what to filter by: opening that list and picking
/// from it leaves the card open, so a filter is made on any column.
#[test]
fn a_filter_is_made_on_the_column_picked_in_its_card() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(support::game().equipment("charm", json!({})), &scratch);
    let mut sheet = Sheet::of(&mut editor, "item");
    let [first, second] = [0, 1].map(|at| sheet.shown.columns[at].1.clone());
    let add = sheet.shown.add_filter.expect("what adds a filter");
    sheet.click(&mut editor, add.center());
    let open = |sheet: &Sheet| {
        let said = sheet.drawn.0.iter();
        said.filter(|(text, _)| text == "Filter").count() == 2
    };
    assert!(open(&sheet), "the card is open: {:?}", sheet.drawn);

    let column = sheet.drawn.at(&first);
    sheet.click(&mut editor, column);
    let other = sheet.drawn.at(&second);
    sheet.click(&mut editor, other);
    assert!(open(&sheet), "the card stays: {:?}", sheet.drawn);

    let asks = sheet.shown.filter_form.as_ref().expect("the card").tests;
    sheet.click(&mut editor, asks.center());
    let set = sheet.drawn.at("is set");
    sheet.click(&mut editor, set);
    assert!(open(&sheet), "the card stays: {:?}", sheet.drawn);
    let filter = sheet.drawn.at("Filter");
    sheet.click(&mut editor, filter);
    let filters: Vec<&str> = (sheet.shown.filters.iter())
        .map(|(said, ..)| said.as_str())
        .collect();
    assert_eq!(filters, [format!("{second} is set")]);
}

#[test]
fn a_cell_that_holds_a_thing_or_a_word_is_typed_as_either() {
    let scratch = tempfile::tempdir().expect("scratch");
    let clothing = |slot: &str| json!({ "name": "Clothing", "slot": slot, "sounds": "quiet" });
    let game = support::game()
        .body_of("human", &testkit::body_clips(), json!({}))
        .slots("human", &["chest", "legs"])
        .equipment("charm", json!({}))
        .row("categories", "shirts", clothing("chest"))
        .row("categories", "trousers", clothing("legs"));
    let mut editor = support::open(game, &scratch);
    let charm = path("item", "charm");
    let mut sheet = Sheet::of(&mut editor, "item");

    for (typed, held) in [
        ("Not worn or held", "material"),
        (GEAR, GEAR),
        ("Clothing · Legs", "trousers"),
    ] {
        sheet.mark(&mut editor, &charm, "Category");
        sheet.type_over(&mut editor, typed, Key::Enter);
        assert_eq!(file_of(&mut editor, &charm)["category"], held, "{typed}");
        assert_eq!(
            sheet.cell(&charm, "Category").0.to_lowercase(),
            typed.to_lowercase()
        );
    }
}

#[test]
fn everything_in_a_table_is_marked_at_once_and_a_new_filter_begins_on_the_column_marked_last() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(testers(), &scratch);
    let juno = path("test_character", "juno");
    let mut sheet = Sheet::of(&mut editor, "test_character");
    let begins_on = |sheet: &mut Sheet, editor: &mut Editor| {
        let add = sheet.shown.add_filter.expect("a button that adds a filter");
        sheet.click(editor, add.center());
        let form = sheet
            .shown
            .filter_form
            .clone()
            .expect("a filter being made");
        sheet.click(editor, add.center());
        form.column
    };
    let added = sheet.shown.columns.last().expect("a column").1.clone();
    assert_eq!(begins_on(&mut sheet, &mut editor), added);

    sheet.mark(&mut editor, &juno, "Class");
    assert_eq!(begins_on(&mut sheet, &mut editor), "Class");

    sheet.mark(&mut editor, &juno, "Class");
    sheet.press(&mut editor, Key::A, Modifiers::COMMAND);
    let cells = &sheet.shown.cells;
    assert!(cells.len() > 1 && cells.iter().all(|cell| cell.marked));
}

#[test]
fn a_paste_asks_once_what_stands_for_a_name_it_cannot_find_before_it_writes_any() {
    let shortcut = egui::Event::Key {
        key: Key::V,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::COMMAND,
    };
    let text = "off hand\nsometimes".to_owned();
    let scratch = tempfile::tempdir().expect("scratch");
    let game = ["bribed", "fled", "taunted", "warned"]
        .into_iter()
        .fold(support::game(), |game, name| game.stance(name, "main_hand"));
    let mut editor = support::open(game, &scratch);
    for (paste, pasted, below) in [
        (vec![egui::Event::Paste(text.clone())], "bribed", "fled"),
        (vec![shortcut, egui::Event::Text(text)], "taunted", "warned"),
    ] {
        let rows = [pasted, below].map(|stance| format!("rules.json/stances/{stance}"));
        let hands = |editor: &mut Editor| {
            let sheet = Sheet::of(editor, "stances");
            rows.each_ref()
                .map(|row| sheet.cell(row, "Held in").0.to_owned())
        };
        let mut sheet = Sheet::of(&mut editor, "stances");
        sheet.mark(&mut editor, &rows[0], "Held in");
        sheet.run(&mut editor, paste);
        support::files(&mut editor);
        sheet.settle(&mut editor);
        if let Some(leave) = sheet.drawn.rect("Leave it out") {
            assert!(sheet.drawn.rect("sometimes").is_some());
            assert!(sheet.asked[0].answer.is_none());
            assert_eq!(hands(&mut editor), ["Main hand", "Main hand"]);
            sheet.click(&mut editor, leave.center());
        }
        let answer = sheet.asked[0].answer.as_ref();
        assert!(matches!(answer, Some(ShownPasteAnswer::LeftOut)));
        let apply = sheet.drawn.at("Apply");
        sheet.click(&mut editor, apply);

        assert_eq!(hands(&mut editor), ["Off hand", "Main hand"]);
    }
}

#[test]
fn a_paste_with_a_number_that_is_none_writes_nothing() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = testers().row(
        "test_character",
        "mira",
        json!({ "name": "Mira", "class": path("class", "hero") }),
    );
    let mut editor = support::open(game, &scratch);
    let mut sheet = Sheet::of(&mut editor, "test_character");
    let both = ["juno", "mira"].map(|name| path("test_character", name));

    for (pasted, xp) in [("12\nmany", [None, None]), ("12\n30", [Some(12), Some(30)])] {
        sheet.mark(&mut editor, &both[0], "Xp");
        sheet.send(&mut editor, egui::Event::Paste(pasted.to_owned()));
        let held = both
            .each_ref()
            .map(|key| file_of(&mut editor, key).get("xp").and_then(Value::as_u64));
        assert_eq!(held, xp, "{pasted}");
    }
}

#[test]
fn a_new_thing_is_made_from_a_cell_that_names_one() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(testers(), &scratch);
    let juno = path("test_character", "juno");
    let mut sheet = Sheet::of(&mut editor, "test_character");

    sheet.mark(&mut editor, &juno, "Class");
    sheet.press(&mut editor, Key::Enter, Modifiers::NONE);
    sheet.send(&mut editor, egui::Event::Text("Mage".to_owned()));
    let new = sheet.drawn.at("New class “Mage”");
    sheet.click(&mut editor, new);

    let read = editor.read::<TestCharacterDef>(&juno);
    let character = read.expect("a project").expect("the test character reads");
    let reader = editor.reader().expect("a project");
    assert_eq!(
        character.class.and_then(|class| reader.path_of(class)),
        Some(path("class", "mage").as_str())
    );
}

#[test]
fn a_table_shows_each_row_as_its_file_holds_it_after_any_edit() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = testers().row("test_character", "mira", json!({ "name": "Mira", "xp": 5 }));
    let mut editor = support::open(game, &scratch);
    let told = |editor: &mut Editor| -> Vec<(String, String)> {
        let sheet = Sheet::of(editor, "test_character");
        let rows = sheet.shown.names.iter();
        rows.map(|(row, ..)| (row.clone(), sheet.cell(row, "Xp").0.to_owned()))
            .collect()
    };
    let xp_of = |told: &[(String, String)], character: &str| {
        let row = path("test_character", character);
        let row = told.iter().find(|(key, _)| *key == row);
        row.map(|(_, xp)| xp.clone())
    };
    let before = told(&mut editor);

    for (from, to, xp) in [("juno", "juno", 9), ("mira", "tess", 7)] {
        let mut fields: Value = file_of(&mut editor, &path("test_character", from));
        fields["xp"] = json!(xp);
        let mut edit = ContentEdit::new("Write a test character");
        edit.write(
            fields_file(&path("test_character", to)),
            Arc::from(serde_json::to_vec_pretty(&fields).expect("json")),
        );
        assert!(editor.apply(edit));
    }

    let after = told(&mut editor);
    assert_eq!(xp_of(&after, "juno").as_deref(), Some("9"));
    assert_eq!(xp_of(&after, "mira"), xp_of(&before, "mira"));
    assert_eq!(xp_of(&after, "tess").as_deref(), Some("7"));
    editor.undo();
    editor.undo();
    assert_eq!(told(&mut editor), before);
}

#[test]
fn a_change_typed_over_marked_cells_is_worked_out_for_each_and_taken_back_as_one() {
    let scratch = tempfile::tempdir().expect("scratch");
    let testers = [("ada", 10), ("bea", 20), ("cid", 50), ("dov", 100)];
    let game = testers.iter().fold(support::game(), |game, (name, xp)| {
        game.row("test_character", name, json!({ "name": name, "xp": xp }))
    });
    let new = path("test_character", "bo");
    let game = game.row("test_character", "bo", json!({ "name": "bo" }));
    let mut editor = support::open(game, &scratch);
    let held = |editor: &mut Editor| {
        testers.map(|(name, _)| {
            let xp = file_of(editor, &path("test_character", name))["xp"].as_f64();
            xp.expect("its experience")
        })
    };
    let mut sheet = Sheet::of(&mut editor, "test_character");
    sheet.mark(&mut editor, &path("test_character", "ada"), "Xp");
    for _ in 0..3 {
        sheet.press(&mut editor, Key::ArrowDown, Modifiers::SHIFT);
    }

    sheet.send(&mut editor, egui::Event::Text("+20%".to_owned()));
    let marked = sheet.shown.cells.iter().filter(|cell| cell.marked);
    let becomes: Vec<_> = marked.map(|cell| cell.becomes.as_deref()).collect();
    assert_eq!(
        becomes,
        [Some("12"), Some("24"), None, Some("60")],
        "one that holds none has nothing to work on"
    );
    assert_eq!(held(&mut editor), [10.0, 20.0, 50.0, 100.0]);

    sheet.press(&mut editor, Key::Enter, Modifiers::NONE);
    assert_eq!(held(&mut editor), [12.0, 24.0, 60.0, 100.0]);
    assert!(file_of(&mut editor, &new).get("xp").is_none());
    editor.undo();
    assert_eq!(held(&mut editor), [10.0, 20.0, 50.0, 100.0]);
}

#[test]
fn a_row_of_the_rules_is_renamed_with_all_that_names_it_and_the_texts_picked() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = ["fire", "smoke"]
        .into_iter()
        .fold(support::game(), |game, name| {
            game.row(
                "skill_types",
                name,
                json!({ "name": name, "icon": "icons/hero.png" }),
            )
        })
        .row(
            "skill",
            "strike",
            json!({
                "name": "Strike",
                "icon": "icons/hero.png",
                "points": [1],
                "types": ["fire", "smoke"],
            }),
        )
        .resource("ash", 20)
        .edit("item", "ash", |ash| ash["flavour"] = json!("Left by fire"))
        .resource("poker", 20)
        .edit("item", "poker", |poker| {
            poker["flavour"] = json!("For a fire")
        });
    let mut editor = support::open(game, &scratch);
    let mut sheet = Sheet::of(&mut editor, "skill_types");
    let types = |editor: &mut Editor| file_of(editor, &path("skill", "strike"))["types"].clone();
    let flavour =
        |editor: &mut Editor, item: &str| file_of(editor, &path("item", item))["flavour"].clone();

    let fire = sheet.named("fire").1.center();
    sheet.click(&mut editor, fire);
    sheet.type_over(&mut editor, "flame", Key::Enter);
    assert_eq!(types(&mut editor), json!(["fire", "smoke"]));
    assert_eq!(flavour(&mut editor, "ash"), "Left by fire");

    let mut written = sheet.shown.also_written.iter();
    let (.., tick) = written
        .find(|(text, ..)| text == "Left by fire")
        .expect("the text is listed");
    let tick = tick.center();
    sheet.click(&mut editor, tick);
    let change = sheet.shown.change_ticked.expect("what changes them");
    sheet.click(&mut editor, change.center());
    assert_eq!(flavour(&mut editor, "ash"), "Left by flame");
    assert_eq!(flavour(&mut editor, "poker"), "For a fire");

    let mut sheet = Sheet::of(&mut editor, "sounds");
    let quiet = sheet.named("Quiet").1.center();
    sheet.click(&mut editor, quiet);
    sheet.type_over(&mut editor, "hushed", Key::Enter);
    let sounds = file_of(&mut editor, &path("item", "ash"))["sounds"].clone();
    assert_eq!(sounds, "hushed", "its word is all it goes by");
    support::settled(&mut editor);
}

#[test]
fn a_cell_no_line_of_text_can_say_is_changed_on_what_opens_over_it() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = support::game()
        .stance("blade", "main_hand")
        .stance("buckler", "off_hand")
        .stance("fencer", "main_hand")
        .body("giant", 3.0)
        .row(
            "looks",
            "guard",
            json!({ "name": "Guard", "look": { "body": path("body", "hero") } }),
        );
    let mut editor = support::open(game, &scratch);

    for (table, row, column, clicks, said) in [
        (
            "stances",
            "fencer",
            "Made of",
            ["+ Pair", "+ Pair"],
            "blade and blade · blade and buckler",
        ),
        ("looks", "guard", "Look", ["Hero", "Giant"], "Giant"),
    ] {
        let row = format!("rules.json/{table}/{row}");
        let mut sheet = Sheet::of(&mut editor, table);
        sheet.mark(&mut editor, &row, column);
        sheet.press(&mut editor, Key::Enter, Modifiers::NONE);
        for text in clicks {
            let at = sheet.drawn.at(text);
            sheet.click(&mut editor, at);
            support::settled(&mut editor);
        }
        let sheet = Sheet::of(&mut editor, table);
        assert_eq!(sheet.cell(&row, column).0, said);
    }
}

/// Two plates and a pair of boots that boost their wearer, and a cape that boosts nothing.
fn boosting() -> Game {
    let boost = |stat: &str, by: f64| json!({ "boost": { "stat": stat, "by": by } });
    let slowing = json!({ "boost": { "stat": "movement_speed", "by": -0.1, "share": true } });
    let items = [
        ("cuirass", json!([boost("armor", 20.0)])),
        ("greaves", json!([boost("armor", 8.0), slowing])),
        ("boots", json!([boost("movement_speed", 0.5)])),
        ("cape", json!([])),
    ];
    items
        .into_iter()
        .fold(support::game(), |game, (name, rows)| {
            game.equipment(name, json!({ "while_active": rows }))
        })
}

const ARMOR: &str = "While equipped · boost armor";
const ARMOR_UNIT: &str = "While equipped · boost armor · unit";
const RESIST: &str = "While equipped · resist every damage · percent";
const SPEED: &str = "While equipped · boost movement speed";
const SPEED_UNIT: &str = "While equipped · boost movement speed · unit";

/// Ticks what is called `column` in the list of all there is to show.
fn tick(sheet: &mut Sheet, editor: &mut Editor, column: &str) {
    let open = sheet.shown.columns_button.expect("the list of columns");
    sheet.click(editor, open.center());
    sheet.send(editor, egui::Event::Text(column.to_owned()));
    let line = sheet.drawn.at(column);
    sheet.click(editor, line);
    sheet.press(editor, Key::Escape, Modifiers::NONE);
}

/// Has the table of `table` show the one column `column`, so all that is ticked beside it is in sight.
fn show_only(editor: &mut Editor, table: &str, column: &str) {
    editor.remember(|game| {
        let view = game.tables.entry(table.to_owned()).or_default();
        view.columns = vec![column.to_owned()];
    });
}

fn rows_shown(sheet: &Sheet) -> Vec<String> {
    let mut names: Vec<String> = (sheet.shown.names.iter())
        .map(|(_, name, _)| name.clone())
        .collect();
    names.sort();
    names
}

#[test]
fn a_row_of_what_a_thing_does_is_a_column_that_gives_it_changes_it_and_takes_it_away() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(boosting(), &scratch);
    let [cuirass, greaves, boots, cape] =
        ["cuirass", "greaves", "boots", "cape"].map(|name| path("item", name));
    let held = |editor: &mut Editor, item: &str| file_of(editor, item)["while_active"].clone();

    show_only(&mut editor, "item", "category");
    let mut sheet = Sheet::of(&mut editor, "item");
    tick(&mut sheet, &mut editor, ARMOR);
    tick(&mut sheet, &mut editor, SPEED);
    for (item, armor, unit) in [
        (&cuirass, "20", "points"),
        (&greaves, "8", "points"),
        (&cape, "", ""),
    ] {
        assert_eq!(sheet.cell(item, ARMOR).0, armor);
        assert_eq!(sheet.cell(item, ARMOR_UNIT).0, unit, "ticked with it");
    }
    assert_eq!(sheet.cell(&greaves, SPEED).0, "-10");
    assert_eq!(sheet.cell(&greaves, SPEED_UNIT).0, "percent");
    assert_eq!(sheet.cell(&boots, SPEED).0, "0.5");

    sheet.mark(&mut editor, &cape, ARMOR);
    sheet.type_over(&mut editor, "6", Key::Enter);
    let six = json!([{ "boost": { "stat": "armor", "by": 6.0 } }]);
    assert_eq!(held(&mut editor, &cape), six);
    support::written_as_the_game_writes_it(&mut editor, "a boost typed");

    sheet.mark(&mut editor, &cape, ARMOR_UNIT);
    sheet.press(&mut editor, Key::Enter, Modifiers::NONE);
    let share = sheet.drawn.at("percent");
    sheet.click(&mut editor, share);
    let share = json!([{ "boost": { "stat": "armor", "by": 0.06, "share": true } }]);
    assert_eq!(held(&mut editor, &cape), share);
    assert_eq!(
        sheet.cell(&cape, ARMOR).0,
        "6",
        "the number stays as it reads"
    );
    sheet.mark(&mut editor, &cape, ARMOR);
    sheet.type_over(&mut editor, "level(user) * 2", Key::Enter);
    let formula = held(&mut editor, &cape)[0]["boost"]["by"].clone();
    assert!(formula.is_object(), "{formula}");
    assert_eq!(sheet.cell(&cape, ARMOR).0, "level(user) * 2");
    sheet.type_over(&mut editor, "25%", Key::Enter);
    assert_eq!(held(&mut editor, &cape)[0]["boost"]["by"], 0.25);
    for _ in 0..3 {
        editor.undo();
    }
    assert_eq!(held(&mut editor, &cape), six);

    sheet.mark(&mut editor, &cape, ARMOR);
    sheet.press(&mut editor, Key::Delete, Modifiers::NONE);
    assert_eq!(
        held(&mut editor, &cape),
        Value::Null,
        "with the last row the list goes"
    );

    // A cell opened and left as it was takes nothing, though what it says reads as a change.
    sheet.mark(&mut editor, &greaves, SPEED);
    let slowed = held(&mut editor, &greaves);
    sheet.press(&mut editor, Key::Enter, Modifiers::NONE);
    sheet.press(&mut editor, Key::Enter, Modifiers::NONE);
    assert_eq!(held(&mut editor, &greaves), slowed);
    sheet.type_over(&mut editor, "=-25", Key::Enter);
    assert_eq!(held(&mut editor, &greaves)[1]["boost"]["by"], -0.25);

    tick(&mut sheet, &mut editor, RESIST);
    sheet.mark(&mut editor, &cape, RESIST);
    sheet.type_over(&mut editor, "30", Key::Enter);
    let resists = json!([{ "resist": { "by": 0.3 } }]);
    assert_eq!(held(&mut editor, &cape), resists);
    assert_eq!(sheet.cell(&cape, RESIST).0, "30");
}

#[test]
fn a_column_found_by_its_name_is_ticked_by_enter_and_comes_in_sight() {
    const WIDTH: f32 = 800.0;
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(boosting(), &scratch);
    editor.remember(|game| {
        let view = game.tables.entry("item".to_owned()).or_default();
        view.columns = ["category", "rarity", "stack", "used_up"]
            .map(str::to_owned)
            .into();
    });
    let mut sheet = Sheet::within(&mut editor, "item", WIDTH);
    let open = sheet.shown.columns_button.expect("the list of columns");
    sheet.click(&mut editor, open.center());
    sheet.send(&mut editor, egui::Event::Text(ARMOR.to_owned()));
    sheet.press(&mut editor, Key::Enter, Modifiers::NONE);
    sheet.press(&mut editor, Key::Escape, Modifiers::NONE);
    let cuirass = path("item", "cuirass");
    let (said, rect) = sheet.cell(&cuirass, ARMOR);
    assert_eq!(said, "20");
    assert!(rect.width() > 100.0 && rect.right() < WIDTH, "{rect:?}");

    sheet.mark(&mut editor, &cuirass, ARMOR);
    sheet.press(&mut editor, Key::ArrowRight, Modifiers::NONE);
    sheet.press(&mut editor, Key::Enter, Modifiers::NONE);
    let line = sheet.drawn.at("percent");
    assert!(sheet.covered(line), "the units are listed");
    let edge = egui::pos2(WIDTH - 2.0, line.y);
    assert!(!sheet.covered(edge), "the list ends within the window");
}

#[test]
fn a_table_is_narrowed_to_the_things_that_have_a_row_and_a_formula_works_on_its_number() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(boosting(), &scratch);
    for (field, test, value, left) in [
        (
            "while_active",
            FilterTest::Has,
            "boost armor",
            &["cuirass", "greaves"][..],
        ),
        (
            "while_active",
            FilterTest::HasNot,
            "boost armor",
            &["boots", "cape"],
        ),
        (
            "while_active/boost/stat=armor",
            FilterTest::Above,
            "10",
            &["cuirass"],
        ),
    ] {
        editor.remember(|game| {
            let view = game.tables.entry("item".to_owned()).or_default();
            view.columns = vec!["while_active/boost/stat=armor".to_owned()];
            view.filters = vec![TableFilter {
                field: field.to_owned(),
                test,
                value: value.to_owned(),
            }];
            view.formulas = vec!["boost armor / 2".to_owned()];
            view.columns.push("=boost armor / 2".to_owned());
        });
        let sheet = Sheet::of(&mut editor, "item");
        assert_eq!(rows_shown(&sheet), left, "{field} {value}");
        if left.contains(&"cuirass") {
            let half = sheet.cell(&path("item", "cuirass"), "boost armor / 2").0;
            assert_eq!(half, "10");
        }
    }

    editor.remember(|game| {
        game.tables.clear();
    });
    show_only(&mut editor, "item", "category");
    let mut sheet = Sheet::of(&mut editor, "item");
    tick(&mut sheet, &mut editor, "While equipped");
    let add = sheet.shown.add_filter.expect("what adds a filter");
    sheet.click(&mut editor, add.center());
    let armor = sheet.drawn.at("boost armor");
    sheet.click(&mut editor, armor);
    assert_eq!(rows_shown(&sheet), ["cuirass", "greaves"]);
}

/// The expression of a column is typed as every other is: among the columns of numbers, which it
/// lists by their signatures, and refused with why while it doesn't read.
#[test]
fn a_column_is_worked_out_by_an_expression_that_lists_the_other_columns() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(boosting(), &scratch);
    show_only(&mut editor, "item", "while_active/boost/stat=armor");
    let mut sheet = Sheet::of(&mut editor, "item");
    let begin = |sheet: &mut Sheet, editor: &mut Editor| {
        let adds = sheet.shown.work_out.expect("what adds a column");
        sheet.click(editor, adds.center());
    };
    begin(&mut sheet, &mut editor);
    sheet.type_text(&mut editor, "boost ar");
    let offered = &sheet.formulas[0].offers;
    assert_eq!(offered.first(), Some(&format!("{ARMOR}: number")));
    sheet.press(&mut editor, Key::Enter, Modifiers::NONE);
    sheet.type_text(&mut editor, " / 2");
    sheet.press(&mut editor, Key::Enter, Modifiers::NONE);
    let half = sheet.cell(&path("item", "cuirass"), &format!("{ARMOR} / 2"));
    assert_eq!(half.0, "10");

    begin(&mut sheet, &mut editor);
    sheet.type_text(&mut editor, "category * 2");
    sheet.press(&mut editor, Key::Enter, Modifiers::NONE);
    let refused = sheet.formulas[0].wrong.as_ref().expect("it is refused");
    assert_eq!((refused.0, refused.1), (0, "category".len()));
    assert!(sheet.drawn.rect(&refused.2).is_some(), "{:?}", sheet.drawn);
}

#[test]
fn a_step_after_a_trigger_is_a_column_of_the_kinds_that_can_do_it() {
    let scratch = tempfile::tempdir().expect("scratch");
    let damage = |amount: f64| json!({ "damage": { "type": "none", "amount": amount, "who": told("target") } });
    let skill = |steps: Value| {
        json!({
            "name": "Strike",
            "icon": "icons/hero.png",
            "points": [1],
            "script": chain(json!({ "when_used": {} }), steps),
        })
    };
    let game = support::game()
        .row("skill", "strike", skill(json!([damage(5.0)])))
        .row("skill", "twice", skill(json!([damage(4.0), damage(6.0)])));
    let mut editor = support::open(game, &scratch);
    let [strike, twice] = ["strike", "twice"].map(|name| path("skill", name));
    let [first, second] = ["When used · damage", "When used · damage 2"];
    show_only(&mut editor, "skill", "types");
    let mut sheet = Sheet::of(&mut editor, "skill");
    tick(&mut sheet, &mut editor, first);
    tick(&mut sheet, &mut editor, second);
    assert_eq!(sheet.cell(&twice, second).0, "6");
    assert_eq!(sheet.cell(&strike, second).0, "");

    let ends = [&strike, &twice].map(|skill| sheet.cell(skill, first).1.center());
    sheet.drag(&mut editor, ends[0], ends[1], Modifiers::NONE);
    sheet.type_over(&mut editor, "+50%", Key::Enter);
    let amounts = |editor: &mut Editor, skill: &str| -> Vec<Value> {
        let file = file_of(editor, skill);
        let nodes = file["script"]["nodes"].as_object().expect("its nodes");
        let blows = nodes.values().filter_map(|node| node.get("damage"));
        blows.map(|blow| blow["amount"].clone()).collect()
    };
    assert_eq!(amounts(&mut editor, &strike), [7.5]);
    assert_eq!(amounts(&mut editor, &twice), [6.0, 6.0]);
    sheet.mark(&mut editor, &twice, first);
    sheet.press(&mut editor, Key::Delete, Modifiers::NONE);
    assert_eq!(amounts(&mut editor, &twice), [6.0]);
}
