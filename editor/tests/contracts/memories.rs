//! The memories of a game in the lists a designer makes: on the page of each list, on the pages of
//! the things that use them, and where one is picked.

use editor::app::Editor;
use editor::lists;
use editor::tabs::EditorPage;
use serde_json::{Value, json};
use testkit::{Game, chain, leads, path, script, told};
use ui::egui::{self, Key, Modifiers};

use crate::page::{Page, TallPage, file_of, node};
use crate::support::{self, Drawn, Window};

/// Two storylines. The miller sets one memory of his own, reads another, and leaves the third to
/// the guard, who is where the well's only one is read; the crier does things too, and uses none.
fn village() -> Game {
    let player = || told("player");
    let remembers = |memory: &str| json!({ "type": "about", "who": player(), "value": { "type": "remembers", "memory": memory } });
    let talks = || json!({ "when_talked_to": { "reach": 2.0 } });
    let miller = script(json!({
        "talk": leads(talks(), json!({ "next": "asks" })),
        "asks": { "if": { "holds": remembers("grudge") }, "to": { "no": "bribe" } },
        "bribe": { "remember": { "memory": "bribed", "who": player() } },
    }));
    let guard = script(json!({
        "talk": leads(talks(), json!({ "next": "asks" })),
        "asks": { "if": { "holds": remembers("seen") }, "to": { "no": "sees" } },
        "sees": { "remember": { "memory": "caught", "who": player() } },
    }));
    let crier = chain(talks(), json!([{ "dialogue": { "text": "Hear ye!" } }]));
    support::game()
        .row(
            "memory_list",
            "miller",
            json!({ "name": "The miller", "memories": [
                { "word": "caught", "name": "Caught at it" },
                { "word": "bribed", "name": "Bribed the miller" },
                { "word": "grudge", "name": "Holds a grudge", "forgets": "daily" },
            ] }),
        )
        .row(
            "memory_list",
            "well",
            json!({ "name": "The well", "memories": [{ "word": "seen", "name": "Seen the well" }] }),
        )
        .npc("miller", 8.0, json!({ "script": miller }))
        .npc("guard", 8.0, json!({ "script": guard }))
        .npc("crier", 8.0, json!({ "script": crier }))
        .row("test_character", "juno", json!({ "name": "Juno" }))
}

fn list(name: &str) -> String {
    path("memory_list", name)
}

/// The words of the memories the list at `path` holds, in its order.
fn words(editor: &mut Editor, path: &str) -> Vec<String> {
    let rows = file_of(editor, path)["memories"].clone();
    let rows = rows.as_array().cloned().unwrap_or_default().into_iter();
    rows.map(|row| row["word"].as_str().expect("a word").to_owned())
        .collect()
}

/// What the row of the memory called `name` says after its name.
fn row<'d>(drawn: &'d Drawn, name: &str) -> Vec<&'d str> {
    let at = drawn.at(name);
    let icon = |text: &str| {
        text.chars()
            .all(|letter| ('\u{e000}'..='\u{f8ff}').contains(&letter))
    };
    let mut cells: Vec<_> = (drawn.0.iter())
        .filter(|(text, rect)| {
            !icon(text) && (rect.center().y - at.y).abs() < 6.0 && rect.center().x > at.x
        })
        .collect();
    cells.sort_by(|(_, a), (_, b)| a.left().total_cmp(&b.left()));
    cells.into_iter().map(|(text, _)| text.as_str()).collect()
}

/// Opens the menu of the memory called `name` and picks `act`.
fn act(page: &mut Page, editor: &mut Editor, name: &str, act: &str) {
    let more = page.called(editor, &format!("What can be done to {name}"));
    page.click(editor, more.center());
    page.click(editor, page.drawn.choice(act));
}

#[test]
fn a_page_shows_whole_the_lists_whose_memories_it_uses_and_changes_them() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(village(), &scratch);
    let mut page = Page::of(&mut editor, "npc", "miller");

    let said = |page: &Page, text: &str| page.drawn.rect(text).is_some();
    assert!(said(&page, "The miller") && said(&page, "a list of 3"));
    assert!(!said(&page, "The well"), "nothing here uses it");
    let used = |page: &Page, name: &str| row(&page.drawn, name).join(" · ");
    assert_eq!(
        used(&page, "Bribed the miller"),
        "Yes or no · Never · set · 1"
    );
    assert_eq!(
        used(&page, "Holds a grudge"),
        "Yes or no · Every day · read · 1"
    );
    assert_eq!(used(&page, "Caught at it"), "Yes or no · Never · – · 1");
    assert!(
        page.drawn.at("Bribed the miller").y < page.drawn.at("Caught at it").y,
        "its own come first"
    );

    let holds = page.drawn.following("Bribed the miller", "Yes or no");
    page.click(&mut editor, holds);
    page.click(&mut editor, page.drawn.choice("A whole number"));
    assert_eq!(
        file_of(&mut editor, &list("miller"))["memories"][1],
        json!({ "word": "bribed", "name": "Bribed the miller", "holds": "integer" })
    );
    page.type_over(&mut editor, "Bribed the miller", "Paid {miller}");
    assert_eq!(
        file_of(&mut editor, &list("miller"))["memories"][1]["name"],
        "Paid <ref>miller.npc.json</ref>"
    );
    let called = page.called(&mut editor, "The name of Paid miller");
    page.click(&mut editor, called.center());
    assert!(
        page.drawn.rect("Paid {miller}").is_some(),
        "its box opens with whom it names: {:?}",
        page.drawn
    );
    page.press(&mut editor, Key::Enter, Modifiers::NONE);
    assert_eq!(
        file_of(&mut editor, &list("miller"))["memories"][1]["name"],
        "Paid <ref>miller.npc.json</ref>"
    );
    assert!(page.drawn.rect("Paid miller").is_some());

    let miller = vec![path("npc", "miller")];
    let narrow = egui::vec2(560.0, 3000.0);
    let mut page = Page::in_window(&mut editor, "npc", miller, narrow);
    for shown in [
        "What Paid miller holds",
        "When Paid miller is forgotten",
        "Paid miller is used by 1",
        "What can be done to Paid miller",
    ] {
        let shown = page.called(&mut editor, shown);
        assert!(shown.right() <= narrow.x, "{shown:?} is cut off");
    }

    page.click_on(&mut editor, "The miller");
    assert_eq!(
        editor.tabs.in_front().and_then(|page| page.file()),
        Some(list("miller"))
    );
}

/// A thing that does things and uses no memory has the button alone, which asks for the list too;
/// the list begun with it stays on the page before anything there uses it, and goes on being called
/// as the thing is.
#[test]
fn a_page_that_uses_no_memory_begins_a_list_called_as_it_is() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(village(), &scratch);
    let mut page = Page::of(&mut editor, "npc", "crier");
    assert!(page.drawn.rect("Memories").is_some(), "{:?}", page.drawn);
    assert!(page.drawn.rect("The miller").is_none());

    page.click_on(&mut editor, "Memory");
    page.type_text(&mut editor, "Heard the news");
    assert!(page.drawn.rect("a new list, crier").is_some());
    page.press(&mut editor, Key::Enter, Modifiers::NONE);

    let made = file_of(&mut editor, &list("crier"));
    assert_eq!(
        made,
        json!({ "name": "<ref>crier.npc.json</ref>", "memories": [{ "word": "heard_the_news", "name": "Heard the news" }] })
    );
    assert!(page.drawn.rect("a list of 1").is_some());
    editor::rows::rename(&mut editor, &path("npc", "crier"), "herald").expect("renamed");
    support::settled(&mut editor);
    assert_eq!(editor.name_of(&list("crier")), "herald");
    editor.undo();
    editor.undo();
    let files = support::files(&mut editor);
    assert!(!files.contains(&list("crier")), "both went in one step");

    let has_none = Page::of(&mut editor, "test_character", "juno");
    assert!(has_none.drawn.rect("Memories").is_none());
}

/// Which list a memory made while picking one goes into: by itself, and once another is picked.
#[test]
fn a_memory_made_where_one_is_picked_goes_into_the_list_beside_it() {
    let picks: [(&str, &[&str], &str, &str); 4] = [
        ("by itself", &[], "Juno", "juno"),
        ("into another", &["The well"], "The well", "well"),
        (
            "into one of a new name",
            &["a new list…", "Pranks"],
            "Pranks",
            "pranks",
        ),
        (
            "into one there is, by its name",
            &["a new list…", "the well"],
            "The well",
            "well",
        ),
    ];
    for (case, picked, name, file) in picks {
        let scratch = tempfile::tempdir().expect("scratch");
        let mut editor = support::open(village(), &scratch);
        let mut page = Page::of(&mut editor, "test_character", "juno");
        page.add(&mut editor, "Memories");
        page.add_to(&mut editor, "/memories");
        page.type_text(&mut editor, "Danced");
        let new = page.picker.as_ref().and_then(|picker| picker.new.clone());
        assert_eq!(new.expect("a line makes it").name, "New memory “Danced”");
        if !picked.is_empty() {
            page.click_on(&mut editor, "a new list, Juno");
        }
        for pick in picked {
            match page.drawn.rect(pick) {
                Some(at) => page.click(&mut editor, at.center()),
                None => page.pick(&mut editor, pick),
            }
        }

        page.press(&mut editor, Key::Enter, Modifiers::NONE);

        let made = file_of(&mut editor, &list(file));
        assert_eq!(made["name"], name, "{case}");
        let last = words(&mut editor, &list(file)).pop();
        assert_eq!(last.as_deref(), Some("danced"), "{case}");
        let held = page.file(&mut editor)["memories"].clone();
        assert_eq!(held, json!({ "danced": true }), "{case}");
        editor.undo();
        let held = page.file(&mut editor)["memories"].clone();
        assert_eq!(held.get("danced"), None, "{case}: one step made it");
        assert!(
            !words(&mut editor, &list("well")).contains(&"danced".to_owned()),
            "{case}"
        );
    }
}

/// A step's memory is made and picked in the step itself, as anywhere.
#[test]
fn a_memory_made_for_a_step_goes_into_the_list_its_script_uses_most() {
    let bribed = json!([{ "remember": { "memory": "bribed", "who": told("player") } }]);
    let thief = chain(json!({ "when_talked_to": { "reach": 2.0 } }), bribed);
    let game = village().npc("thief", 8.0, json!({ "script": thief }));
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(game, &scratch);
    let mut page = Page::of(&mut editor, "npc", "thief");
    let head = node(&page.thing, "remember").rect.center_top() + egui::vec2(0.0, 18.0);
    page.click(&mut editor, head);
    let memory = "/script/nodes/remember/remember/memory";
    let field = page.field(memory).rect;
    page.click(&mut editor, field.center());
    page.type_text(&mut editor, "Danced");
    page.press(&mut editor, Key::Enter, Modifiers::NONE);

    assert_eq!(
        words(&mut editor, &list("miller")),
        ["caught", "bribed", "grudge", "danced"]
    );
    let named = |page: &Page, editor: &mut Editor| page.file(editor).pointer(memory).cloned();
    assert_eq!(named(&page, &mut editor), Some(json!("danced")));

    let field = page.field(memory).rect;
    page.click(&mut editor, field.center());
    page.type_text(&mut editor, "Threatened");
    page.click(&mut editor, page.drawn.choice("The miller"));
    page.pick(&mut editor, "The well");
    page.press(&mut editor, Key::Enter, Modifiers::NONE);
    assert_eq!(words(&mut editor, &list("well")), ["seen", "threatened"]);
    assert_eq!(named(&page, &mut editor), Some(json!("threatened")));
}

/// The lists of the memories the page already has come first, each under its name, and what is typed
/// finds the memories of every list.
#[test]
fn memories_are_picked_by_the_list_they_are_in() {
    let game = village().edit("test_character", "juno", |juno| {
        juno["memories"] = json!({ "seen": true });
    });
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(game, &scratch);
    let mut page = Page::of(&mut editor, "test_character", "juno");
    page.add_to(&mut editor, "/memories");

    let picker = page.picker.clone().expect("the list is open");
    let groups: Vec<&str> = (picker.groups.iter())
        .map(|(name, _)| name.as_str())
        .collect();
    assert_eq!(groups, ["The well", "The miller"]);

    page.type_text(&mut editor, "grudge");
    let picker = page.picker.clone().expect("the list is open");
    let found: Vec<(Option<&str>, &str)> = (picker.rows.iter())
        .map(|row| (row.group.as_deref(), row.name.as_str()))
        .collect();
    assert_eq!(found, [(Some("The miller"), "Holds a grudge")]);
    page.type_text(&mut editor, "s");
    assert!(
        page.drawn.rect("The well").is_some(),
        "a new one goes into the list the page uses: {:?}",
        page.drawn
    );
}

/// What a step or a save names a memory by never changes, whatever is done with it in its list or
/// between them.
#[test]
fn the_page_of_a_list_adds_copies_and_moves_its_memories() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(village(), &scratch);
    let mut page = Page::of(&mut editor, "memory_list", "miller");
    let guard = file_of(&mut editor, &path("npc", "guard"));

    page.click_on(&mut editor, "Memory");
    page.type_text(&mut editor, "Danced");
    page.press(&mut editor, Key::Enter, Modifiers::NONE);
    let miller = |editor: &mut Editor| words(editor, &list("miller"));
    assert_eq!(
        miller(&mut editor),
        ["caught", "bribed", "grudge", "danced"]
    );

    act(&mut page, &mut editor, "Danced", "Duplicate");
    assert_eq!(miller(&mut editor).len(), 5);
    editor.undo();
    page.settle(&mut editor);
    act(&mut page, &mut editor, "Danced", "Delete");
    assert_eq!(miller(&mut editor), ["caught", "bribed", "grudge"]);

    page.settle(&mut editor);
    act(&mut page, &mut editor, "Caught at it", "Move to a list…");
    let mut window = Window::new(1600.0);
    window.click(&mut editor, "The well");
    window.press(&mut editor, Key::Enter, Modifiers::NONE);
    assert_eq!(words(&mut editor, &list("well")), ["seen", "caught"]);
    assert_eq!(miller(&mut editor), ["bribed", "grudge"]);
    assert_eq!(file_of(&mut editor, &path("npc", "guard")), guard);
    support::settled(&mut editor);
}

#[test]
fn a_memory_is_dragged_onto_another_list() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(village(), &scratch);
    let of_memories = lists::list_of_kind("memory_list").expect("a list");
    lists::show_list(&mut editor, of_memories);
    editor.open_path(&list("miller"));
    let mut window = Window::new(1600.0);
    let drawn = window.frame(&mut editor, Vec::new());
    let name = drawn.at("Caught at it");
    let grip = egui::pos2(
        drawn.rect("Caught at it").expect("its name").left() - 24.0,
        name.y,
    );
    let well = drawn.leftmost("The well");

    for events in support::drag(grip, well) {
        window.frame(&mut editor, events);
    }

    assert_eq!(words(&mut editor, &list("well")), ["seen", "caught"]);
    assert_eq!(words(&mut editor, &list("miller")), ["bribed", "grudge"]);
}

/// What a memory's going leaves is told with what puts another in its place. A step on a page stays,
/// a problem until it is mended, and one who is somewhere only for who remembers it is there on
/// what else they are asked.
#[test]
fn a_step_whose_memory_was_deleted_is_a_problem_until_another_takes_its_place() {
    let step = json!({ "remember": { "memory": "grudge", "who": told("visitor") } });
    let game = village().edit_scene(support::AREA, |scene| {
        let place = json!({
            "type": "place",
            "name": "gate",
            "script": chain(json!({ "when_entered": { "first": true } }), json!([step])),
        });
        let remembers = |memory: &str| json!({ "type": "remembers", "memory": memory });
        let not = |of: Value| json!({ "type": "not", "of": of });
        let life = json!({
            "type": "life",
            "who": [{ "what": path("npc", "crier") }],
            "at": { "x": 3.0, "y": 3.0 },
            "when": { "type": "and", "of": [not(remembers("grudge")), not(remembers("caught"))] },
        });
        let inn = json!({ "type": "group", "name": "Inn", "children": [life] });
        scene.as_array_mut().expect("a scene").extend([place, inn]);
    });
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(game, &scratch);
    let grudge = "rules.json/memories/grudge".to_owned();

    let told = support::delete(&mut editor, vec![grudge]).expect("what it left");

    let mut window = Window::new(1600.0);
    let line = window.frame(&mut editor, Vec::new());
    for act in ["Show", "Replace usages with...", "Undo"] {
        assert!(line.any(|text| text == act), "{act} in {:?}", told.text);
    }
    let mut problems = |thing: &str| editor::findings::of_thing(&mut editor, thing).is_some();
    assert!(problems(&path("npc", "miller")), "the condition lacks one");
    assert!(!problems(&path("npc", "guard")));

    let seen = "rules.json/memories/seen";
    editor::deletion::use_another(&mut editor, &told.deletion.expect("what went"), seen);
    support::settled(&mut editor);
    let miller = file_of(&mut editor, &path("npc", "miller")).to_string();
    let scene = support::files(&mut editor).json(&format!("{}/scene.json", support::area()));
    for named in [miller, scene.expect("the scene").to_string()] {
        assert!(named.contains("\"seen\""), "{named}");
        assert!(!named.contains("\"grudge\""), "{named}");
    }
    let mut problems = |thing: &str| editor::findings::of_thing(&mut editor, thing).is_some();
    assert!(!problems(&path("npc", "miller")) && !problems(&support::area()));
}

/// A list goes with its memories, and one copied from it is of memories of its own.
#[test]
fn a_list_is_copied_and_deleted_with_its_memories() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(village(), &scratch);
    let copied = editor::rows::duplicate(&mut editor, &list("miller")).expect("copied");
    support::settled(&mut editor);
    let copies = words(&mut editor, &copied);
    assert_eq!(copies.len(), 3);
    let own = words(&mut editor, &list("miller"));
    assert!(copies.iter().all(|word| !own.contains(word)), "{copies:?}");
    assert_eq!(support::delete(&mut editor, vec![copied]), None);

    support::delete(&mut editor, vec![list("miller")]).expect("what it left");
    let guard = editor::findings::of_thing(&mut editor, &path("npc", "guard"));
    assert!(guard.is_some(), "it set one of them");
}

/// What is remembered before a play is set list by list, the page's own first.
#[test]
fn a_play_is_set_up_from_the_lists_of_its_page_first() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(village(), &scratch);
    for (thing, first, second) in [
        ("miller", "The miller", "The well"),
        ("crier", "The miller", "The well"),
    ] {
        let mut page = TallPage::of(&mut editor, EditorPage::for_row("npc", &path("npc", thing)));
        let none = page.drawn.following("Memories", "none");
        page.click(&mut editor, none);
        let at = |name: &str| page.drawn.at(name).y;
        assert!(at(first) < at(second), "{thing}");
        assert!(at("Bribed the miller") > at(first), "{thing}");
    }
}
